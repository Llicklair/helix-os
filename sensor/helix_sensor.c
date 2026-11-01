// SPDX-License-Identifier: GPL-2.0
/* Hélix sensor loader. Loads the BPF programs, fills the watched cgroups, and prints
 * one line per event in the format helix reads (crates/helix/src/sensor.rs):
 *
 *   READY                              programs attached
 *   S <tid> <syscall nr>               every syscall entry
 *   F <parent tid> <child tid> <tgid>  fork/clone (processes and threads); tgid of the child
 *   E <tid> <comm> <filename>          execve succeeded
 *   X <tid>                            task exit
 *   O <tid> <flags> <path>             open (policy: read/write)
 *   C <tid> <port>                     connect to an IPv4/IPv6 port (policy)
 *   L <count>                          records lost so far (ring buffer full); at most
 *                                      once a second, and once more on exit
 *
 * usage: helix-sensor <cgroup id>...
 *
 * Output is fully buffered and written after each batch read from the ring buffer;
 * the ring buffer is read at least every 10 ms.
 * Control characters in paths and names become '?', and spaces in names '_', so no
 * file or program name can forge a line. It dies with its parent (PR_SET_PDEATHSIG). */
#include <errno.h>
#include <linux/types.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <time.h>
#include <unistd.h>

#include <bpf/bpf.h>
#include <bpf/libbpf.h>

#include "helix_sensor.h"
#include "helix_sensor.skel.h"

static volatile sig_atomic_t stop;

static void on_signal(int sig)
{
	(void)sig;
	stop = 1;
}

static int on_libbpf(enum libbpf_print_level level, const char *fmt, va_list args)
{
	if (level == LIBBPF_DEBUG)
		return 0;
	return vfprintf(stderr, fmt, args);
}

static char out[1 << 16];
static size_t used;

static void flush(void)
{
	size_t done = 0;
	while (done < used) {
		ssize_t n = write(STDOUT_FILENO, out + done, used - done);
		if (n < 0) {
			if (errno == EINTR)
				continue;
			exit(1); /* helix is gone: there is no one left to report to */
		}
		done += (size_t)n;
	}
	used = 0;
}

static void put_char(char c)
{
	out[used++] = c;
}

static void put_u32(__u32 v)
{
	char digits[10];
	int n = 0;
	do {
		digits[n++] = (char)('0' + v % 10);
		v /= 10;
	} while (v);
	while (n)
		put_char(digits[--n]);
}

/* A NUL-terminated field of at most `max` bytes, with nothing that could end the line
 * or (for a name, which must stay one word) split it. */
static void put_text(const char *s, size_t max, bool name)
{
	for (size_t i = 0; i < max && s[i]; i++) {
		unsigned char c = (unsigned char)s[i];
		if (c < 0x20 || c == 0x7f)
			c = '?';
		else if (name && c == ' ')
			c = '_';
		put_char((char)c);
	}
}

static void put_head(char tag, __u32 tid)
{
	put_char(tag);
	put_char(' ');
	put_u32(tid);
}

static void put_arg(__u32 v)
{
	put_char(' ');
	put_u32(v);
}

static int on_event(void *ctx, void *data, size_t size)
{
	(void)ctx;
	if (size < sizeof(struct sensor_small))
		return 0;
	if (used + SENSOR_PATH + SENSOR_COMM + 64 > sizeof(out))
		flush();
	const struct sensor_small *s = data;
	const struct sensor_named *n = data;
	bool is_named = size >= sizeof(struct sensor_named);
	switch (s->kind) {
	case EV_SYSCALL:
		put_head('S', s->tid);
		put_arg(s->a);
		break;
	case EV_FORK:
		put_head('F', s->tid);
		put_arg(s->a);
		put_arg(s->b);
		break;
	case EV_EXIT:
		put_head('X', s->tid);
		break;
	case EV_CONNECT:
		put_head('C', s->tid);
		put_arg(s->a);
		break;
	case EV_EXEC:
		if (!is_named)
			return 0;
		put_head('E', n->tid);
		put_char(' ');
		put_text(n->comm, SENSOR_COMM, true);
		put_char(' ');
		put_text(n->path, SENSOR_PATH, false);
		break;
	case EV_OPEN:
		if (!is_named)
			return 0;
		put_head('O', n->tid);
		put_arg(n->a);
		put_char(' ');
		put_text(n->path, SENSOR_PATH, false);
		break;
	default:
		return 0;
	}
	put_char('\n');
	return 0;
}

static __u64 lost_so_far(struct helix_sensor_bpf *skel, __u64 *per_cpu, int cpus)
{
	__u32 zero = 0;
	if (bpf_map__lookup_elem(skel->maps.lost, &zero, sizeof(zero), per_cpu, sizeof(__u64) * cpus, 0))
		return 0;
	__u64 total = 0;
	for (int i = 0; i < cpus; i++)
		total += per_cpu[i];
	return total;
}

static void report_lost(__u64 lost)
{
	char line[32];
	int n = snprintf(line, sizeof(line), "L %llu\n", (unsigned long long)lost);
	if (used + (size_t)n > sizeof(out))
		flush();
	memcpy(out + used, line, (size_t)n);
	used += (size_t)n;
}

static double now_s(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

int main(int argc, char **argv)
{
	if (argc < 2) {
		fprintf(stderr, "usage: %s <cgroup id>...\n", argv[0]);
		return 2;
	}
	prctl(PR_SET_PDEATHSIG, SIGTERM);
	signal(SIGINT, on_signal);
	signal(SIGTERM, on_signal);
	libbpf_set_print(on_libbpf);

	struct helix_sensor_bpf *skel = helix_sensor_bpf__open_and_load();
	if (!skel) {
		fprintf(stderr, "helix-sensor: cannot load the BPF programs (does the kernel have BTF?)\n");
		return 1;
	}
	int code = 1;
	struct ring_buffer *rb = NULL;
	int cpus = libbpf_num_possible_cpus();
	__u64 *per_cpu = cpus > 0 ? calloc((size_t)cpus, sizeof(__u64)) : NULL;
	if (!per_cpu) {
		fprintf(stderr, "helix-sensor: cannot count the CPUs\n");
		goto out;
	}
	__u8 one = 1;
	for (int i = 1; i < argc; i++) {
		__u64 id = strtoull(argv[i], NULL, 10);
		if (bpf_map__update_elem(skel->maps.watched, &id, sizeof(id), &one, sizeof(one), BPF_ANY)) {
			fprintf(stderr, "helix-sensor: cannot watch cgroup %s\n", argv[i]);
			goto out;
		}
	}
	if (helix_sensor_bpf__attach(skel)) {
		fprintf(stderr, "helix-sensor: cannot attach the BPF programs\n");
		goto out;
	}
	rb = ring_buffer__new(bpf_map__fd(skel->maps.events), on_event, NULL, NULL);
	if (!rb) {
		fprintf(stderr, "helix-sensor: cannot open the ring buffer\n");
		goto out;
	}
	fputs("READY\n", stdout);
	fflush(stdout);

	__u64 reported = 0;
	double last_report = 0;
	while (!stop) {
		/* The kernel only wakes us for a full batch (see WAKE_AFTER): read what is
		 * there every 10 ms anyway, so no event waits longer than that. */
		int err = ring_buffer__poll(rb, 10);
		if (err >= 0 || err == -EINTR)
			err = ring_buffer__consume(rb);
		if (err < 0 && err != -EINTR) {
			fprintf(stderr, "helix-sensor: ring buffer: %d\n", err);
			break;
		}
		__u64 lost = lost_so_far(skel, per_cpu, cpus);
		if (lost != reported && now_s() - last_report >= 1.0) {
			report_lost(lost);
			reported = lost;
			last_report = now_s();
		}
		flush();
	}
	/* Asked to stop: hand over what is still in the ring buffer, and the final count. */
	ring_buffer__consume(rb);
	__u64 lost = lost_so_far(skel, per_cpu, cpus);
	if (lost != reported)
		report_lost(lost);
	flush();
	code = 0;
out:
	ring_buffer__free(rb);
	helix_sensor_bpf__destroy(skel);
	free(per_cpu);
	return code;
}

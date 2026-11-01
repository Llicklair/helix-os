// SPDX-License-Identifier: GPL-2.0
/* Hélix enforcer loader. Loads the BPF LSM programs, fills the rules and the watched
 * cgroups, and prints one line per event for helix to record:
 *
 *   READY <rules>                                 programs attached, rules loaded
 *   D <tid> <tgid> <line> <kind> <comm> <what>    a denied call (what: path or port)
 *   L <count>                                     denials that could not be reported
 *
 * usage: helix-enforcer <rules file> <cgroup id>...
 *
 * Rules file, one per line (written by helix from the policy):
 *   <read|write|connect> <policy line> <*|comm> <exact|prefix|-> <path|port>
 *
 * It dies with its parent (PR_SET_PDEATHSIG): when it exits the BPF links are
 * released and nothing stays attached to the kernel. */
#include <errno.h>
#include <linux/types.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>

#include <bpf/bpf.h>
#include <bpf/libbpf.h>

#include "helix_enforcer.h"
#include "helix_enforcer.skel.h"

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

static const char *kind_name(__u32 kind)
{
	switch (kind) {
	case KIND_READ:
		return "read";
	case KIND_WRITE:
		return "write";
	case KIND_CONNECT:
		return "connect";
	default:
		return "?";
	}
}

/* Copies a NUL-terminated field of at most `max` bytes into `out` (max + 1 bytes), with
 * control characters as '?' and, for a name (one word), spaces as '_': no file or
 * program name can end the line or forge another one. */
static void clean(char *out, const char *in, size_t max, int name)
{
	size_t i = 0;
	for (; i < max && in[i]; i++) {
		unsigned char c = (unsigned char)in[i];
		out[i] = c < 0x20 || c == 0x7f ? '?' : name && c == ' ' ? '_' : (char)c;
	}
	out[i] = 0;
}

static int on_event(void *ctx, void *data, size_t size)
{
	(void)ctx;
	const struct helix_event *e = data;
	if (size < sizeof(*e))
		return 0;
	char comm[17], path[EVENT_PATH + 1];
	clean(comm, e->comm, 16, 1);
	if (e->kind == KIND_CONNECT) {
		printf("D %u %u %u %s %s %u\n", e->tid, e->tgid, e->line, kind_name(e->kind), comm, e->port);
	} else {
		clean(path, e->path, EVENT_PATH, 0);
		printf("D %u %u %u %s %s %s\n", e->tid, e->tgid, e->line, kind_name(e->kind), comm, path);
	}
	fflush(stdout);
	return 0;
}

/* Parses one rules-file line into `r`. Returns 0 on success. */
static int parse_rule(char *line, struct helix_rule *r)
{
	char kind[16], subject[32], form[16], target[RULE_PATH + 1];
	unsigned int policy_line;
	memset(r, 0, sizeof(*r));
	if (sscanf(line, "%15s %u %31s %15s %128s", kind, &policy_line, subject, form, target) != 5)
		return -1;
	r->line = policy_line;
	if (strcmp(subject, "*") == 0)
		r->any = 1;
	else /* the kernel keeps 15 characters of a program name (TASK_COMM_LEN - 1) */
		memcpy(r->comm, subject, strnlen(subject, sizeof(r->comm) - 1));
	if (strcmp(kind, "connect") == 0) {
		r->kind = KIND_CONNECT;
		r->port = (__u32)strtoul(target, NULL, 10);
		return r->port > 65535 ? -1 : 0;
	}
	if (strcmp(kind, "read") == 0)
		r->kind = KIND_READ;
	else if (strcmp(kind, "write") == 0)
		r->kind = KIND_WRITE;
	else
		return -1;
	r->prefix = strcmp(form, "prefix") == 0;
	r->len = (__u32)strlen(target);
	if (r->len == 0 || r->len >= RULE_PATH)
		return -1;
	memcpy(r->path, target, r->len);
	return 0;
}

int main(int argc, char **argv)
{
	if (argc < 3) {
		fprintf(stderr, "usage: %s <rules file> <cgroup id>...\n", argv[0]);
		return 2;
	}
	prctl(PR_SET_PDEATHSIG, SIGTERM);
	signal(SIGINT, on_signal);
	signal(SIGTERM, on_signal);
	libbpf_set_print(on_libbpf);

	struct helix_enforcer_bpf *skel = helix_enforcer_bpf__open_and_load();
	if (!skel) {
		fprintf(stderr, "helix-enforcer: cannot load the BPF programs (is the bpf LSM active?)\n");
		return 1;
	}
	int code = 1;
	struct ring_buffer *rb = NULL;
	__u8 one = 1;
	for (int i = 2; i < argc; i++) {
		__u64 id = strtoull(argv[i], NULL, 10);
		if (bpf_map__update_elem(skel->maps.watched, &id, sizeof(id), &one, sizeof(one), BPF_ANY)) {
			fprintf(stderr, "helix-enforcer: cannot watch cgroup %s\n", argv[i]);
			goto out;
		}
	}

	FILE *f = fopen(argv[1], "r");
	if (!f) {
		fprintf(stderr, "helix-enforcer: %s: %s\n", argv[1], strerror(errno));
		goto out;
	}
	char line[512];
	__u32 n = 0;
	int line_no = 0;
	while (fgets(line, sizeof(line), f)) {
		line_no++;
		if (line[0] == '\n' || line[0] == '#')
			continue;
		struct helix_rule r;
		if (n >= MAX_RULES || parse_rule(line, &r)) {
			/* The law does not fail silently: a rule we cannot load stops us. */
			fprintf(stderr, "helix-enforcer: %s line %d: bad or too many rules\n", argv[1], line_no);
			fclose(f);
			goto out;
		}
		if (bpf_map__update_elem(skel->maps.rules, &n, sizeof(n), &r, sizeof(r), BPF_ANY)) {
			fprintf(stderr, "helix-enforcer: cannot load rule %u\n", n);
			fclose(f);
			goto out;
		}
		n++;
	}
	fclose(f);

	if (helix_enforcer_bpf__attach(skel)) {
		fprintf(stderr, "helix-enforcer: cannot attach to the LSM hooks\n");
		goto out;
	}
	rb = ring_buffer__new(bpf_map__fd(skel->maps.events), on_event, NULL, NULL);
	if (!rb) {
		fprintf(stderr, "helix-enforcer: cannot open the ring buffer\n");
		goto out;
	}
	printf("READY %u\n", n);
	fflush(stdout);

	__u64 reported_lost = 0;
	__u32 zero = 0;
	while (!stop) {
		int err = ring_buffer__poll(rb, 200);
		if (err < 0 && err != -EINTR) {
			fprintf(stderr, "helix-enforcer: ring buffer: %d\n", err);
			break;
		}
		__u64 lost = 0;
		if (!bpf_map__lookup_elem(skel->maps.lost, &zero, sizeof(zero), &lost, sizeof(lost), 0) &&
		    lost != reported_lost) {
			printf("L %llu\n", (unsigned long long)lost);
			fflush(stdout);
			reported_lost = lost;
		}
	}
	code = 0;
out:
	ring_buffer__free(rb);
	helix_enforcer_bpf__destroy(skel);
	return code;
}

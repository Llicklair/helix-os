// SPDX-License-Identifier: GPL-2.0
/* Hélix sensor: the observation bus, from the kernel, for the watched cgroups only.
 *
 * Every syscall entry, fork, exec, exit, open and connect of a task in the watched
 * cgroups goes, as a binary record, into one ring buffer shared by all CPUs. The
 * loader reads records in the order they were reserved, so a child's fork comes
 * before its first syscall whatever CPUs they ran on. A record that does not fit is
 * counted, never dropped in silence.
 *
 * Paths come from the kernel's own copies (the name open copied in, the address
 * connect copied in), not from the caller's memory, which may not be paged in yet.
 * Reading the open in do_filp_open also covers open, openat and openat2 alike.
 *
 * GPL-2.0 because the kernel only lets GPL-compatible BPF programs read kernel
 * memory; the loader and the rest of Hélix are licensed separately. */
#include "vmlinux.h"
#include <bpf/bpf_core_read.h>
#include <bpf/bpf_endian.h>
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>

#include "helix_sensor.h"

#define AF_INET 2
#define AF_INET6 10

char LICENSE[] SEC("license") = "GPL";

/* cgroup v2 ids of the watched cgroups (watched, limited, quarantine). */
struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 8);
	__type(key, __u64);
	__type(value, __u8);
} watched SEC(".maps");

struct {
	__uint(type, BPF_MAP_TYPE_RINGBUF);
	__uint(max_entries, 16 * 1024 * 1024);
} events SEC(".maps");

/* Records that did not fit in the ring buffer, per CPU (the loader adds them up). */
struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, 1);
	__type(key, __u32);
	__type(value, __u64);
} lost SEC(".maps");

static __always_inline bool is_watched(void)
{
	__u64 cg = bpf_get_current_cgroup_id();
	return bpf_map_lookup_elem(&watched, &cg) != NULL;
}

/* The pid as the task's own namespace sees it (what /proc shows inside a container). */
static __always_inline __u32 ns_nr(struct pid *p)
{
	unsigned int level = BPF_CORE_READ(p, level);
	struct upid up = {};
	bpf_probe_read_kernel(&up, sizeof(up), &p->numbers[level & 7]);
	return up.nr;
}

static __always_inline __u32 current_tid(void)
{
	struct task_struct *t = bpf_get_current_task_btf();
	return ns_nr(BPF_CORE_READ(t, thread_pid));
}

/* Waking the reader for every record costs an interrupt each, and in a VM an
 * expensive one: it slowed a syscall-bound process to a quarter of its speed. The
 * reader is woken once a batch has piled up, and reads every 10 ms on its own. */
#define WAKE_AFTER (256 * 1024)

static __always_inline __u64 wake(void)
{
	return bpf_ringbuf_query(&events, BPF_RB_AVAIL_DATA) >= WAKE_AFTER ? BPF_RB_FORCE_WAKEUP : BPF_RB_NO_WAKEUP;
}

static __always_inline void count_lost(void)
{
	__u32 zero = 0;
	__u64 *n = bpf_map_lookup_elem(&lost, &zero);
	if (n)
		*n += 1;
}

static __always_inline void small(__u32 kind, __u32 tid, __u32 a, __u32 b)
{
	struct sensor_small *e = bpf_ringbuf_reserve(&events, sizeof(*e), 0);
	if (!e) {
		count_lost();
		return;
	}
	e->kind = kind;
	e->tid = tid;
	e->a = a;
	e->b = b;
	bpf_ringbuf_submit(e, wake());
}

static __always_inline struct sensor_named *named(__u32 kind, __u32 a)
{
	struct sensor_named *e = bpf_ringbuf_reserve(&events, sizeof(*e), 0);
	if (!e) {
		count_lost();
		return NULL;
	}
	e->kind = kind;
	e->tid = current_tid();
	e->a = a;
	e->b = 0;
	e->comm[0] = 0;
	e->path[0] = 0;
	return e;
}

SEC("tp_btf/sys_enter")
int BPF_PROG(on_sys_enter, struct pt_regs *regs, long id)
{
	if (is_watched())
		small(EV_SYSCALL, current_tid(), (__u32)id, 0);
	return 0;
}

/* Before the child can run: its fork always comes first. */
SEC("tp_btf/sched_process_fork")
int BPF_PROG(on_fork, struct task_struct *parent, struct task_struct *child)
{
	if (is_watched())
		small(EV_FORK, current_tid(), ns_nr(BPF_CORE_READ(child, thread_pid)),
		      ns_nr(BPF_CORE_READ(child, group_leader, thread_pid)));
	return 0;
}

SEC("tp_btf/sched_process_exec")
int BPF_PROG(on_exec, struct task_struct *p, pid_t old_pid, struct linux_binprm *bprm)
{
	if (!is_watched())
		return 0;
	struct sensor_named *e = named(EV_EXEC, 0);
	if (!e)
		return 0;
	bpf_get_current_comm(e->comm, sizeof(e->comm));
	bpf_probe_read_kernel_str(e->path, sizeof(e->path), BPF_CORE_READ(bprm, filename));
	bpf_ringbuf_submit(e, wake());
	return 0;
}

SEC("tp_btf/sched_process_exit")
int BPF_PROG(on_exit, struct task_struct *p)
{
	if (is_watched())
		small(EV_EXIT, current_tid(), 0, 0);
	return 0;
}

SEC("fentry/do_filp_open")
int BPF_PROG(on_open, int dfd, struct filename *pathname, const struct open_flags *op)
{
	if (!is_watched())
		return 0;
	struct sensor_named *e = named(EV_OPEN, BPF_CORE_READ(op, open_flag));
	if (!e)
		return 0;
	bpf_probe_read_kernel_str(e->path, sizeof(e->path), BPF_CORE_READ(pathname, name));
	bpf_ringbuf_submit(e, wake());
	return 0;
}

SEC("fentry/security_socket_connect")
int BPF_PROG(on_connect, struct socket *sock, struct sockaddr *address, int addrlen)
{
	if (!is_watched())
		return 0;
	__u16 family = BPF_CORE_READ(address, sa_family);
	if (family != AF_INET && family != AF_INET6)
		return 0;
	/* sin_port and sin6_port sit at the same offset. */
	small(EV_CONNECT, current_tid(), bpf_ntohs(BPF_CORE_READ((struct sockaddr_in *)address, sin_port)), 0);
	return 0;
}

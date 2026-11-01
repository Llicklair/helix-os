// SPDX-License-Identifier: GPL-2.0
/* Hélix enforcer: the law, enforced in the kernel *before* the call takes effect.
 *
 * BPF LSM programs deny the opens and connects that a policy rule forbids, only for
 * tasks in the watched cgroups (the LSM hooks are global to the kernel, which other
 * containers and WSL distros share), and report every denial through a ring buffer.
 * Paths are the ones the kernel resolved (bpf_d_path), so `../` tricks do not help.
 *
 * GPL-2.0 because the kernel only lets GPL-compatible BPF programs use these hooks
 * and helpers; the loader and the rest of Hélix are licensed separately. */
#include "vmlinux.h"
#include <bpf/bpf_core_read.h>
#include <bpf/bpf_endian.h>
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>

#include "helix_enforcer.h"

#define EPERM 1
#define FMODE_READ 0x1
#define FMODE_WRITE 0x2
#define AF_INET 2
#define AF_INET6 10

char LICENSE[] SEC("license") = "GPL";

struct {
	__uint(type, BPF_MAP_TYPE_ARRAY);
	__uint(max_entries, MAX_RULES);
	__type(key, __u32);
	__type(value, struct helix_rule);
} rules SEC(".maps");

/* cgroup v2 ids of the watched cgroups (watched, limited, quarantine). */
struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 8);
	__type(key, __u64);
	__type(value, __u8);
} watched SEC(".maps");

struct {
	__uint(type, BPF_MAP_TYPE_RINGBUF);
	__uint(max_entries, 64 * 1024);
} events SEC(".maps");

/* Denials that could not be reported (ring buffer full). They are still denied. */
struct {
	__uint(type, BPF_MAP_TYPE_ARRAY);
	__uint(max_entries, 1);
	__type(key, __u32);
	__type(value, __u64);
} lost SEC(".maps");

/* Per-CPU scratch: an event is too big for the BPF stack. */
struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, 1);
	__type(key, __u32);
	__type(value, struct helix_event);
} scratch SEC(".maps");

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

static __always_inline struct helix_event *start_event(void)
{
	__u32 zero = 0;
	struct helix_event *e = bpf_map_lookup_elem(&scratch, &zero);
	if (!e)
		return NULL;
	struct task_struct *t = bpf_get_current_task_btf();
	e->tid = ns_nr(BPF_CORE_READ(t, thread_pid));
	e->tgid = ns_nr(BPF_CORE_READ(t, group_leader, thread_pid));
	e->port = 0;
	e->path[0] = 0;
	bpf_get_current_comm(e->comm, sizeof(e->comm));
	return e;
}

static __always_inline bool comm_eq(const char *a, const char *b)
{
	for (int i = 0; i < 16; i++) {
		if (a[i] != b[i])
			return false;
		if (a[i] == 0)
			return true;
	}
	return true;
}

static __always_inline bool path_matches(const struct helix_rule *r, const char *path)
{
	__u32 len = r->len;
	if (len >= RULE_PATH)
		return false;
	for (int i = 0; i < RULE_PATH; i++) {
		if (i >= len)
			break;
		if (path[i] != r->path[i])
			return false;
	}
	if (r->prefix)
		return true;
	return path[len & (RULE_PATH - 1)] == 0;
}

static __always_inline void report(const struct helix_rule *r, struct helix_event *s)
{
	struct helix_event *e = bpf_ringbuf_reserve(&events, sizeof(*e), 0);
	if (!e) {
		__u32 zero = 0;
		__u64 *n = bpf_map_lookup_elem(&lost, &zero);
		if (n)
			__sync_fetch_and_add(n, 1);
		return;
	}
	bpf_probe_read_kernel(e, sizeof(*e), s);
	e->line = r->line;
	e->kind = r->kind;
	bpf_ringbuf_submit(e, 0);
}

SEC("lsm/file_open")
int BPF_PROG(helix_file_open, struct file *file, int ret)
{
	if (ret != 0 || !is_watched())
		return ret;
	unsigned int mode = BPF_CORE_READ(file, f_mode);
	struct helix_event *s = start_event();
	if (!s)
		return 0;
	/* bpf_d_path only reads the path; its prototype just lacks the const. */
	if (bpf_d_path((struct path *)&file->f_path, s->path, sizeof(s->path)) < 0)
		return 0;
	/* A 64-bit counter, and a 32-bit copy as the map key: older verifiers (Linux 6.8)
	 * do not track a 32-bit value spilled to the stack, lose the loop's bound and
	 * reject it as infinite. */
	for (__u64 n = 0; n < MAX_RULES; n++) {
		__u32 i = (__u32)n;
		struct helix_rule *r = bpf_map_lookup_elem(&rules, &i);
		if (!r || r->kind == KIND_NONE)
			break;
		if (r->kind == KIND_READ && !(mode & FMODE_READ))
			continue;
		if (r->kind == KIND_WRITE && !(mode & FMODE_WRITE))
			continue;
		if (r->kind != KIND_READ && r->kind != KIND_WRITE)
			continue;
		if (!r->any && !comm_eq(r->comm, s->comm))
			continue;
		if (!path_matches(r, s->path))
			continue;
		report(r, s);
		return -EPERM;
	}
	return 0;
}

SEC("lsm/socket_connect")
int BPF_PROG(helix_socket_connect, struct socket *sock, struct sockaddr *address, int addrlen, int ret)
{
	if (ret != 0 || !is_watched())
		return ret;
	__u16 family = BPF_CORE_READ(address, sa_family);
	__u16 port;
	if (family == AF_INET)
		port = bpf_ntohs(BPF_CORE_READ((struct sockaddr_in *)address, sin_port));
	else if (family == AF_INET6)
		port = bpf_ntohs(BPF_CORE_READ((struct sockaddr_in6 *)address, sin6_port));
	else
		return 0;
	struct helix_event *s = start_event();
	if (!s)
		return 0;
	s->port = port;
	/* A 64-bit counter, and a 32-bit copy as the map key: older verifiers (Linux 6.8)
	 * do not track a 32-bit value spilled to the stack, lose the loop's bound and
	 * reject it as infinite. */
	for (__u64 n = 0; n < MAX_RULES; n++) {
		__u32 i = (__u32)n;
		struct helix_rule *r = bpf_map_lookup_elem(&rules, &i);
		if (!r || r->kind == KIND_NONE)
			break;
		if (r->kind != KIND_CONNECT || r->port != port)
			continue;
		if (!r->any && !comm_eq(r->comm, s->comm))
			continue;
		report(r, s);
		return -EPERM;
	}
	return 0;
}

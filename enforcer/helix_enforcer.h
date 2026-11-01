/* Shared between the BPF programs and their loader: the layout of a rule and of a
 * denial event. Keep both sides in sync (they are compiled from this one header). */
#ifndef HELIX_ENFORCER_H
#define HELIX_ENFORCER_H

#define MAX_RULES 16
#define RULE_PATH 128 /* longest path a kernel rule can hold (power of two) */
#define EVENT_PATH 256

enum helix_kind {
	KIND_NONE = 0,
	KIND_READ = 1,
	KIND_WRITE = 2,
	KIND_CONNECT = 3,
};

struct helix_rule {
	__u32 kind;
	__u32 line;   /* line in the policy file, for the audit log */
	__u32 any;    /* 1: applies to every process; 0: only to `comm` */
	__u32 prefix; /* 1: `path` is a directory prefix ending in '/' */
	__u32 len;    /* length of `path`, without the NUL */
	__u32 port;
	char comm[16];
	char path[RULE_PATH];
};

struct helix_event {
	__u32 tid;  /* as the task's own pid namespace sees it */
	__u32 tgid;
	__u32 line;
	__u32 kind;
	__u32 port;
	char comm[16];
	char path[EVENT_PATH];
};

#endif

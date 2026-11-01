/* Shared between the BPF programs and their loader: the layout of the records in the
 * ring buffer. Keep both sides in sync (they are compiled from this one header). */
#ifndef HELIX_SENSOR_H
#define HELIX_SENSOR_H

#define SENSOR_COMM 16
#define SENSOR_PATH 256 /* longer paths are cut */

enum sensor_kind {
	EV_SYSCALL = 1,
	EV_FORK = 2,
	EV_EXEC = 3,
	EV_EXIT = 4,
	EV_OPEN = 5,
	EV_CONNECT = 6,
};

/* Syscall (a: number), fork (tid: parent, a: child, b: the child's tgid), exit, and
 * connect (a: port). Every task id is as the task's own pid namespace sees it. */
struct sensor_small {
	__u32 kind;
	__u32 tid;
	__u32 a;
	__u32 b;
};

/* Exec (comm: the name after the exec, path: the file run) and open (a: flags, path:
 * as the caller gave it). Starts like sensor_small, so the loader can read `kind`. */
struct sensor_named {
	__u32 kind;
	__u32 tid;
	__u32 a;
	__u32 b;
	char comm[SENSOR_COMM];
	char path[SENSOR_PATH];
};

#endif

/* Workload for the sensor self-test (lab/sensor-selftest.sh): calls whose number and
 * arguments are known, so what the sensor reports can be checked exactly by
 * lab/sensor-check.py. Run it inside the watched cgroup.
 *
 *   selftest <report.json> <hostile exe>   the workload; the hostile exe is a copy of
 *                                          /bin/true whose name holds newlines
 *   selftest --outside                     1000 getppid calls, to run outside the cgroup
 *
 * Besides the known calls it tries to forge sensor lines: a path and a program name
 * with newlines in them, and a path that is not UTF-8. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>

static void getppid_n(int n)
{
	for (int i = 0; i < n; i++)
		syscall(SYS_getppid);
}

static void *thread_main(void *tid)
{
	*(pid_t *)tid = gettid();
	getppid_n(5);
	return NULL;
}

int main(int argc, char **argv)
{
	if (argc == 2 && strcmp(argv[1], "--outside") == 0) {
		getppid_n(1000);
		printf("%d\n", getpid());
		return 0;
	}
	if (argc != 3) {
		fprintf(stderr, "usage: %s <report.json> <hostile exe> | --outside\n", argv[0]);
		return 2;
	}
	pid_t pid = getpid();
	getppid_n(997);

	close(syscall(SYS_openat, AT_FDCWD, "/etc/hostname", O_RDONLY | O_CLOEXEC));
	close(open("/tmp/helix-selftest-written", O_WRONLY | O_CREAT | O_TRUNC, 0600));

	int s = socket(AF_INET, SOCK_STREAM, 0);
	struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(9), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
	connect(s, (struct sockaddr *)&to, sizeof(to)); /* refused: only the attempt matters */
	close(s);

	pid_t child = fork();
	if (child == 0) {
		getppid_n(7);
		_exit(0);
	}
	waitpid(child, NULL, 0);

	pthread_t t;
	pid_t thread = 0;
	pthread_create(&t, NULL, thread_main, &thread);
	pthread_join(t, NULL);

	/* Forgery attempts: "X <pid>" would make helix forget this process, "D ..." would
	 * be a denial the enforcer never made, and a byte that is not UTF-8 used to stop
	 * helix from reading the sensor at all. None of these files exist. */
	char forged[160];
	snprintf(forged, sizeof(forged), "/tmp/helix-nl\nX %d\nD %d %d 1 read forged /etc/shadow", pid, pid, pid);
	close(open(forged, O_RDONLY));
	close(open("/tmp/helix-\xff\xfe-not-utf8", O_RDONLY));
	getppid_n(3); /* the sensor must still be reporting after the forgery attempts */

	pid_t exec_child = fork();
	if (exec_child == 0) {
		execl(argv[2], argv[2], (char *)NULL);
		_exit(127);
	}
	waitpid(exec_child, NULL, 0);

	FILE *f = fopen(argv[1], "w");
	if (!f)
		return 1;
	fprintf(f, "{\"pid\": %d, \"child\": %d, \"thread\": %d, \"exec\": %d}\n", pid, child, thread, exec_child);
	fclose(f);
	return 0;
}

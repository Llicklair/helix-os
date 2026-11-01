/* Syscall load for the sensor bench (lab/sensor-bench.sh): <threads> threads make
 * getppid calls at <rate> calls/s in total (0: as fast as they can) for <seconds>,
 * then print "<calls> <seconds taken>". Pacing busy-waits on clock_gettime, which
 * the vDSO serves without a syscall, so getppid is the only call in the hot loop.
 *
 *   load <rate> <seconds> <threads> */
#define _GNU_SOURCE
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

static double rate_each;
static double seconds;

static uint64_t now_ns(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec;
}

static void *run(void *calls)
{
	uint64_t start = now_ns(), end = start + (uint64_t)(seconds * 1e9), done = 0;
	for (uint64_t t = start; t < end; t = now_ns()) {
		uint64_t due = rate_each > 0 ? (uint64_t)((double)(t - start) * rate_each / 1e9) : done + 256;
		while (done < due) {
			syscall(SYS_getppid);
			done++;
		}
	}
	*(uint64_t *)calls = done;
	return NULL;
}

int main(int argc, char **argv)
{
	if (argc != 4) {
		fprintf(stderr, "usage: %s <rate> <seconds> <threads>\n", argv[0]);
		return 2;
	}
	int threads = atoi(argv[3]);
	if (threads < 1 || threads > 64)
		return 2;
	rate_each = atof(argv[1]) / threads;
	seconds = atof(argv[2]);
	pthread_t t[64];
	uint64_t calls[64];
	uint64_t start = now_ns();
	for (int i = 0; i < threads; i++)
		pthread_create(&t[i], NULL, run, &calls[i]);
	uint64_t total = 0;
	for (int i = 0; i < threads; i++) {
		pthread_join(t[i], NULL);
		total += calls[i];
	}
	printf("%llu %.3f\n", (unsigned long long)total, (double)(now_ns() - start) / 1e9);
	return 0;
}

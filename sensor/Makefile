# Builds helix-sensor (BPF tracing programs + loader) on Linux, inside the lab image:
#   make OUT=<dir>
# vmlinux.h is generated from the running kernel's BTF, so CO-RE adapts the programs
# to whatever kernel loads them.
OUT ?= ../target/sensor
BPFTOOL ?= $(firstword $(wildcard /usr/lib/linux-tools/*/bpftool) $(shell command -v bpftool))
CLANG ?= clang
CC ?= cc

all: $(OUT)/helix-sensor

$(OUT):
	mkdir -p $(OUT)

$(OUT)/vmlinux.h: | $(OUT)
	$(BPFTOOL) btf dump file /sys/kernel/btf/vmlinux format c > $@

$(OUT)/helix_sensor.bpf.o: helix_sensor.bpf.c helix_sensor.h $(OUT)/vmlinux.h
	$(CLANG) -g -O2 -Wall -fms-extensions -Wno-microsoft-anon-tag -target bpf -D__TARGET_ARCH_x86 -I$(OUT) -I. -c $< -o $@

$(OUT)/helix_sensor.skel.h: $(OUT)/helix_sensor.bpf.o
	$(BPFTOOL) gen skeleton $< > $@

$(OUT)/helix-sensor: helix_sensor.c helix_sensor.h $(OUT)/helix_sensor.skel.h
	$(CC) -O2 -Wall -Wextra -I$(OUT) -I. $< -o $@ -lbpf -lelf -lz

clean:
	rm -rf $(OUT)

.PHONY: all clean

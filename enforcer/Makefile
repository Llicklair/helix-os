# Builds helix-enforcer (BPF LSM programs + loader) on Linux, inside the lab image:
#   make OUT=<dir>
# vmlinux.h is generated from the running kernel's BTF, so CO-RE adapts the programs
# to whatever kernel loads them.
OUT ?= ../target/enforcer
BPFTOOL ?= $(firstword $(wildcard /usr/lib/linux-tools/*/bpftool) $(shell command -v bpftool))
CLANG ?= clang
CC ?= cc

all: $(OUT)/helix-enforcer

$(OUT):
	mkdir -p $(OUT)

$(OUT)/vmlinux.h: | $(OUT)
	$(BPFTOOL) btf dump file /sys/kernel/btf/vmlinux format c > $@

$(OUT)/helix_enforcer.bpf.o: helix_enforcer.bpf.c helix_enforcer.h $(OUT)/vmlinux.h
	$(CLANG) -g -O2 -Wall -fms-extensions -Wno-microsoft-anon-tag -target bpf -D__TARGET_ARCH_x86 -I$(OUT) -I. -c $< -o $@

$(OUT)/helix_enforcer.skel.h: $(OUT)/helix_enforcer.bpf.o
	$(BPFTOOL) gen skeleton $< > $@

$(OUT)/helix-enforcer: helix_enforcer.c helix_enforcer.h $(OUT)/helix_enforcer.skel.h
	$(CC) -O2 -Wall -Wextra -I$(OUT) -I. $< -o $@ -lbpf -lelf -lz

clean:
	rm -rf $(OUT)

.PHONY: all clean

#!/usr/bin/env bash
# E2 (docs/ampliacion.md): the ext2, ext3 and ext4 sticks of the `fat` server's host tests
# (helix-user/src/bin/fat/tests.rs), made by e2fsprogs' mke2fs -d from one tree, in kernel/out/e2:
#
#   e2-ext4.img      ext4, 4 KiB blocks, 64bit, extents, 256-byte inodes (nanoseconds, past 2038);
#                    `muchos` reindexed as an htree by e2fsck -D, and `reservado` with an
#                    uninitialized extent (debugfs fallocate), which reads as zeros
#   e2-ext4-mbr.img  the same volume in the first partition of an MBR, at sector 2048
#   e2-ext2.img      ext2, 1 KiB blocks, block maps up to triple indirection, 128-byte inodes
#   e2-ext3.img      ext3, a journal and block maps
#   tree.list        what each file and folder of the tree is (d8.py listing's fields): path, mode,
#                    links, size, mtime, mtime_ns and SHA-256
#
# mke2fs -d (1.47) keeps seconds only, and stops at 2038: on ext4 and ext3 (256-byte inodes) the
# dates of the tree are put back after it with debugfs (tree.fix), as Linux writes them (the low
# 32 bits, then the epoch bits and the nanoseconds in the extra field). On ext2 (128-byte inodes)
# they stay as mke2fs left them: no nanoseconds, and 2038-01-19 for what comes after.
#
# On the Mac, `brew install e2fsprogs` (it is not put on the PATH); on Linux, e2fsprogs.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="$here/out/e2"
for d in "${E2FSPROGS:-}" /opt/homebrew/opt/e2fsprogs/sbin /usr/local/opt/e2fsprogs/sbin /sbin /usr/sbin; do
    if [ -n "$d" ] && [ -x "$d/mke2fs" ]; then E2="$d"; break; fi
done
[ -n "${E2:-}" ] || { echo "no mke2fs: brew install e2fsprogs (or E2FSPROGS=its sbin folder)" >&2; exit 1; }
rm -rf "$out"
mkdir -p "$out"
tree="$out/tree"

# The tree, with its dates, modes and contents fixed.
python3 - "$tree" "$out/tree.list" "$out/tree.fix" <<'EOF'
import hashlib, json, os, random, sys
tree, listing, fix = sys.argv[1], sys.argv[2], sys.argv[3]
rnd = random.Random(2026_12_11)
def put(path, data, mode=0o644, ns=1_796_032_800_000_000_000):
    p = os.path.join(tree, path)
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, 'wb') as f:
        f.write(data)
    os.chmod(p, mode)
    os.utime(p, ns=(ns, ns))
os.makedirs(tree)
put('hola.txt', b'Hola, ext4\n', ns=1_796_032_800_123_456_789)
put('Canción de cuna.txt', 'Duérmete, niño\n'.encode() * 40, ns=1_796_032_801_000_000_001)
put('vacío', b'')
put('grande.bin', rnd.randbytes(3 << 20), ns=1_796_032_802_999_999_999)
put('docs/a/b/c/profundo.txt', b'muy dentro\n')
put('docs/leeme.md', b'# E2\n\nSolo lectura.\n')
put('n' * 251 + '.txt', b'un nombre de 255 bytes\n')
put('solo-lectura.txt', b'no se escribe\n', mode=0o444)
put('ejecutable.sh', b'#!/bin/sh\necho hola\n', mode=0o755)
put('2040.txt', b'del futuro\n', ns=2_209_075_200_500_000_000)
for i in range(3000):
    put(f'muchos/f{i:04d}', f'fichero {i}\n'.encode())
# Sparse: islands of data, the last past 64 MiB (triple indirection with 1 KiB blocks).
p = os.path.join(tree, 'disperso.bin')
with open(p, 'wb') as f:
    for at in [0, 1 << 20, 3 << 20, 5 << 20, 9 << 20, 13 << 20, 17 << 20, 21 << 20, 33 << 20, 70 << 20]:
        f.seek(at)
        f.write(rnd.randbytes(8192))
os.utime(p, ns=(1_796_032_803_250_000_000,) * 2)
os.link(os.path.join(tree, 'hola.txt'), os.path.join(tree, 'docs/duro.txt'))
os.symlink('hola.txt', os.path.join(tree, 'enlace'))
for d in ['docs/a/b/c', 'docs/a/b', 'docs/a', 'muchos']:
    os.utime(os.path.join(tree, d), ns=(1_796_032_900_000_000_000,) * 2)
os.utime(os.path.join(tree, 'docs'), ns=(1_796_032_900_750_000_000,) * 2)

rows = []
for root, dirs, files in os.walk(tree):
    for name in dirs + files:
        full = os.path.join(root, name)
        st = os.lstat(full)
        if os.path.islink(full):
            continue
        rel = os.path.relpath(full, tree)
        folder = os.path.isdir(full)
        row = {'path': rel, 'mode': st.st_mode,
               'nlink': 2 + sum(os.path.isdir(os.path.join(full, c)) and not os.path.islink(os.path.join(full, c)) for c in os.listdir(full)) if folder else st.st_nlink,
               'size': st.st_size, 'mtime': st.st_mtime_ns // 10**9, 'mtime_ns': st.st_mtime_ns % 10**9}
        if not folder:
            row['sha256'] = hashlib.sha256(open(full, 'rb').read()).hexdigest()
        rows.append(row)
rows.sort(key=lambda r: r['path'])
with open(listing, 'w', newline='\n') as f:
    for r in rows:
        f.write(json.dumps(r, ensure_ascii=True) + '\n')
# The dates mke2fs cannot write, as Linux's ext4_encode_extra_time.
with open(fix, 'w', newline='\n') as f:
    for r in rows:
        secs, ns = r['mtime'], r['mtime_ns']
        if ns or secs > 0x7fffffff:
            low = secs & 0xffffffff
            signed = low - (1 << 32) if low >= 1 << 31 else low
            epoch = ((secs - signed) >> 32) & 3
            f.write(f'sif "/{r["path"]}" mtime @{secs}\nsif "/{r["path"]}" mtime_extra {ns << 2 | epoch}\n')
EOF

uuid=4c696e75-7820-4865-6c69-782045322121
export E2FSPROGS_FAKE_TIME=1796032800
"$E2/mke2fs" -q -F -t ext4 -b 4096 -I 256 -O 64bit,extent -L HELIXEXT4 -U "$uuid" -E hash_seed="$uuid" \
    -d "$tree" "$out/e2-ext4.img" 96M
# muchos as an htree; then `reservado`, 64 KiB with its last 48 preallocated (unwritten).
"$E2/e2fsck" -fyD "$out/e2-ext4.img" >/dev/null || [ $? -le 1 ]
printf 'cd docs\nwrite %s reservado\nfallocate reservado 4 15\nsif reservado size 65536\nsif reservado mtime 20261211100000\n' \
    "$tree/docs/leeme.md" | "$E2/debugfs" -w -f - "$out/e2-ext4.img" >/dev/null 2>&1
"$E2/debugfs" -R "stat /muchos" "$out/e2-ext4.img" 2>/dev/null | grep -q "Flags: 0x81000" \
    || { echo "muchos is not an htree"; exit 1; }
"$E2/debugfs" -R "stat /docs/reservado" "$out/e2-ext4.img" 2>/dev/null | grep -q "\[u\]" \
    || { echo "reservado has no uninitialized extent"; "$E2/debugfs" -R "stat /docs/reservado" "$out/e2-ext4.img"; exit 1; }
"$E2/debugfs" -w -f "$out/tree.fix" "$out/e2-ext4.img" >/dev/null 2>&1
"$E2/e2fsck" -fn "$out/e2-ext4.img" >/dev/null

# The same volume in a partition: an MBR, type 0x83, at sector 2048.
python3 - "$out/e2-ext4.img" "$out/e2-ext4-mbr.img" <<'EOF'
import struct, sys
fs = open(sys.argv[1], 'rb').read()
mbr = bytearray(512)
mbr[446:462] = struct.pack('<B3sB3sII', 0, b'\0\0\0', 0x83, b'\0\0\0', 2048, len(fs) // 512)
mbr[510:512] = b'\x55\xaa'
with open(sys.argv[2], 'wb') as f:
    f.write(bytes(mbr) + bytes(2047 * 512) + fs)
EOF

"$E2/mke2fs" -q -F -t ext2 -b 1024 -I 128 -N 4096 -L viejo -U 65787432-0000-4000-8000-000000000002 \
    -d "$tree" "$out/e2-ext2.img" 48M
"$E2/e2fsck" -fn "$out/e2-ext2.img" >/dev/null
"$E2/mke2fs" -q -F -t ext3 -b 4096 -I 256 -L diario -U 65787433-0000-4000-8000-000000000003 \
    -d "$tree" "$out/e2-ext3.img" 48M
"$E2/debugfs" -w -f "$out/tree.fix" "$out/e2-ext3.img" >/dev/null 2>&1
"$E2/e2fsck" -fn "$out/e2-ext3.img" >/dev/null
echo "E2 images in $out:"
ls -la "$out"

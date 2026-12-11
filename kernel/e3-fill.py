#!/usr/bin/env python3
"""E3 (docs/ampliacion.md): fills an NTFS image that mkntfs made with a fixed tree, through Ubuntu's
libntfs-3g called with ctypes (no FUSE, no compiler: kernel/e3-images.sh runs it in a container),
and writes what each file and folder of it is, for the host's tests of the `fat` server
(kernel/helix-user/src/bin/fat/tests.rs):

    e3-fill.py IMAGE LISTING CLUSTER-BYTES [compress]

The tree has what an NTFS of Windows has that a reader can get wrong:
- small files (resident: their data in the MFT's record), large ones, empty ones;
- a sparse file (holes), and with `compress`, a compressed folder (LZNT1, units stored compressed,
  as they are, or as holes);
- a file of 900 islands of data and holes between, whose run list needs an attribute list;
- a folder of 3000 files (an index of more than one level), names of 255 characters and not ASCII;
- a hard link, a symbolic link (a reparse point, not shown), a DOS short name (not shown twice), the
  read-only and hidden attributes, dates before 1970 and after 2038, in 100 ns.

The listing has a line per file or folder (d8.py listing's fields): path, mode and links as the
server shows a FAT-like volume (folders 0700 and 2 plus their subfolders; files 0600, 0400 if
read-only, 1 link), size, date and SHA-256.
"""
import ctypes
import hashlib
import json
import random
import sys

IMAGE, LISTING, CLUSTER = sys.argv[1], sys.argv[2], int(sys.argv[3])
COMPRESS = len(sys.argv) > 4 and sys.argv[4] == 'compress'

lib = ctypes.CDLL('libntfs-3g.so.89', use_errno=True)
P = ctypes.c_void_p


def fn(name, res, *args):
    f = getattr(lib, name)
    f.restype = res
    f.argtypes = list(args)
    return f


mount = fn('ntfs_mount', P, ctypes.c_char_p, ctypes.c_ulong)
umount = fn('ntfs_umount', ctypes.c_int, P, ctypes.c_int)
to_inode = fn('ntfs_pathname_to_inode', P, P, P, ctypes.c_char_p)
create = fn('ntfs_create', P, P, ctypes.c_uint32, P, ctypes.c_uint8, ctypes.c_uint32)
link = fn('ntfs_link', ctypes.c_int, P, P, P, ctypes.c_uint8)
symlink = fn('ntfs_create_symlink', P, P, ctypes.c_uint32, P, ctypes.c_uint8, P, ctypes.c_int)
attr_open = fn('ntfs_attr_open', P, P, ctypes.c_uint32, P, ctypes.c_uint32)
pwrite = fn('ntfs_attr_pwrite', ctypes.c_int64, P, ctypes.c_int64, ctypes.c_int64, ctypes.c_char_p)
pclose = fn('ntfs_attr_pclose', ctypes.c_int, P)
truncate = fn('ntfs_attr_truncate', ctypes.c_int, P, ctypes.c_int64)
attr_close = fn('ntfs_attr_close', None, P)
close = fn('ntfs_inode_close', ctypes.c_int, P)
set_times = fn('ntfs_inode_set_times', ctypes.c_int, P, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int)
set_attrib = fn('ntfs_set_ntfs_attrib', ctypes.c_int, P, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int)
set_dos = fn('ntfs_set_ntfs_dos_name', ctypes.c_int, P, P, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int)
AT_UNNAMED = ctypes.addressof(ctypes.c_uint16.in_dll(lib, 'AT_UNNAMED'))
AT_DATA = 0x80
S_IFDIR, S_IFREG = 0o040000, 0o100000
READ_ONLY, HIDDEN, COMPRESSED = 0x1, 0x2, 0x800
EPOCH_1601 = 116_444_736_000_000_000
BASE = 1_796_032_800  # 2026-11-30 10:00 UTC

rnd = random.Random(2026_12_11)
rows = {}  # path -> row


def check(ok, what):
    if not ok:
        raise SystemExit(f'e3-fill: {what} failed (errno {ctypes.get_errno()})')


def utf16(name):
    b = name.encode('utf-16-le')
    return ctypes.create_string_buffer(b, len(b) + 2), len(b) // 2


def filetime(ns):
    return ns // 100 + EPOCH_1601


def times(ni, ns, what):
    t = filetime(ns).to_bytes(8, 'little')
    check(set_times(ni, t * 3, 24, 0) == 0, f'times of {what}')


vol = mount(IMAGE.encode(), 0)
check(vol, 'mount')
if COMPRESS:
    # ntfs_volume: two pointers, then `state`, whose bit 6 (NV_Compression) lets new files in a
    # compressed folder be compressed (ntfs-3g's mount option `compression`).
    ctypes.c_ulong.from_address(vol + 16).value |= 1 << 6


close_in = fn('ntfs_inode_close_in_dir', ctypes.c_int, P, P)
# Every folder stays open, as ntfs_create gave it, until the end; each file is closed through its
# folder (ntfs_inode_close_in_dir, as ntfs-3g's own driver does): a second copy of a folder opened
# meanwhile (by a path, or by ntfs_inode_close looking for it) would not see the first one's
# changes, or would be refused (EBUSY).
dirs = {}


def make_dir(path):
    parent, name = path.rsplit('/', 1) if '/' in path else ('', path)
    name, n = utf16(name)
    ni = create(dirs[parent], 0, name, n, S_IFDIR)
    check(ni, f'mkdir {path}')
    dirs[path] = ni
    rows[path] = {'folder': True}


def write_file(path, data: 'bytes | int' = b'', ns=BASE * 10**9, attrs=0, pieces=None, links=()):
    """A file of `data`; or of `pieces` [(offset, bytes)] and size `data` (an int): a sparse one.
    `links`: other paths it has too (hard links)."""
    parent, name = path.rsplit('/', 1) if '/' in path else ('', path)
    name, n = utf16(name)
    ni = create(dirs[parent], 0, name, n, S_IFREG)
    check(ni, f'create {path}')
    if pieces is None:
        pieces, size = [(0, data)], len(data)
    else:
        size = data
    na = attr_open(ni, AT_DATA, AT_UNNAMED, 0)
    check(na, f'open {path}')
    content = bytearray(size)
    for at, piece in pieces:
        if piece:
            check(pwrite(na, at, len(piece), piece) == len(piece), f'write {path}')
            content[at:at + len(piece)] = piece
    # A sparse file ends where it is said to, past its last island: a hole up to there.
    end = max((at + len(piece) for at, piece in pieces), default=0)
    if size > end:
        check(truncate(na, size) == 0, f'truncate {path}')
    check(pclose(na) == 0, f'pclose {path}')
    attr_close(na)
    if attrs:
        check(set_attrib(ni, attrs.to_bytes(4, 'little'), 4, 0) == 0, f'attributes of {path}')
    row = {'folder': False, 'content': bytes(content), 'ns': ns, 'read_only': bool(attrs & READ_ONLY)}
    for other in links:
        where, other_name = other.rsplit('/', 1)
        other_name, on = utf16(other_name)
        check(link(ni, dirs[where], other_name, on) == 0, f'link {other}')
        rows[other] = dict(row)
    times(ni, ns, path)
    check(close_in(ni, dirs[parent]) == 0, f'close {path}')
    rows[path] = row


dirs[''] = to_inode(vol, None, b'/')
check(dirs[''], 'root')
for d in ['docs', 'docs/a', 'docs/a/b', 'docs/a/b/c', 'muchos', 'fragmentos'] + (['comprimido'] if COMPRESS else []):
    make_dir(d)
write_file('docs/a/b/c/profundo.txt', b'muy dentro\n')
write_file('docs/leeme.md', b'# E3\n\nSolo lectura.\n')
write_file('hola.txt', b'Hola, NTFS\n', ns=BASE * 10**9 + 123_456_700)
write_file('Canción de cuna.txt', 'Duérmete, niño\n'.encode() * 40, ns=(BASE + 1) * 10**9 + 100)
write_file('vacío', b'')
write_file('grande.bin', rnd.randbytes(3 << 20), ns=(BASE + 2) * 10**9 + 999_999_900)
write_file('n' * 251 + '.txt', b'un nombre de 255 caracteres\n')
write_file('solo-lectura.txt', b'no se escribe\n', attrs=READ_ONLY | 0x20)
write_file('oculto.txt', b'se ve igual\n', attrs=HIDDEN | 0x20)
write_file('1969.txt', b'de antes\n', ns=-86_400 * 10**9 * 200 + 500)
write_file('2040.txt', b'del futuro\n', ns=2_209_075_200 * 10**9 + 500_000_000)
write_file('Documento largo de Windows.txt', b'con nombre corto\n')
# Sparse: islands of data, holes between them (ntfs-3g leaves them as holes).
islands = [(at, rnd.randbytes(8192)) for at in [0, 1 << 20, 5 << 20, 33 << 20]]
write_file('disperso.bin', (40 << 20) + 4096, pieces=islands, ns=(BASE + 3) * 10**9 + 250_000_000)
for i in range(3000):
    write_file(f'muchos/fichero número {i:04d}.txt', f'fichero {i}\n'.encode())

if COMPRESS:
    check(set_attrib(dirs['comprimido'], (COMPRESSED | 0x10).to_bytes(4, 'little'), 4, 0) == 0, 'compress comprimido')
    text = ''.join(f'línea {i}: el veloz murciélago hindú comía feliz cardillo y kiwi\n' for i in range(4000)).encode()
    write_file('comprimido/texto.txt', text)
    write_file('comprimido/aleatorio.bin', rnd.randbytes(150_000))
    # A unit that compresses, one that does not, one of zeros (a hole), and a short end.
    mixed = (b'abc' * 30000)[:65536] + rnd.randbytes(65536) + bytes(65536) + b'final' * 1000
    write_file('comprimido/mezcla.bin', mixed)

# Data in every other cluster's worth and holes between: some 1800 runs, more than a record holds,
# so its run list goes on in other records, which an attribute list names. (Written in turns with
# another file, ntfs-3g still gives each one run: it grows each file where it is.)
# (With 64 KiB clusters each island takes one: 128 of them, 8 MiB.)
step = 2 * max(CLUSTER, 4096)
count = min(900, (8 << 20) // max(CLUSTER, 4096))
islands = [(k * step, rnd.randbytes(4096)) for k in range(count)]
write_file('fragmentos/salteado.bin', count * step, pieces=islands)

# A symbolic link: a reparse point, not shown.
name, n = utf16('enlace')
target, tn = utf16('hola.txt')
ni = symlink(dirs[''], 0, name, n, target, tn)
check(ni, 'symlink')
check(close_in(ni, dirs['']) == 0, 'close enlace')

# The folders' dates, from the deepest up, once nothing more changes in them; then each closed
# through its own folder.
for path in sorted((d for d in dirs if d), key=lambda d: -d.count('/')):
    ns = (BASE + 100) * 10**9 + 750_000_000
    times(dirs[path], ns, path)
    rows[path]['ns'] = ns
    parent = path.rsplit('/', 1)[0] if '/' in path else ''
    check(close_in(dirs[path], dirs[parent]) == 0, f'close {path}')
check(close(dirs['']) == 0, 'close root')
# A hard link, with nothing else open: closing a file updates every one of its names, each in its
# folder (docs's through the copy given, the root's by opening it).
hola = to_inode(vol, None, b'/hola.txt')
docs = to_inode(vol, None, b'/docs')
check(hola and docs, 'open for the link')
name, n = utf16('duro.txt')
check(link(hola, docs, name, n) == 0, 'link')
rows['docs/duro.txt'] = dict(rows['hola.txt'])
check(close_in(hola, docs) == 0, 'close hola.txt')
times(docs, rows['docs']['ns'], 'docs')
check(close(docs) == 0, 'close docs')
# A DOS short name, alone: ntfs_set_ntfs_dos_name closes the two inodes it is given.
long_one = to_inode(vol, None, b'/Documento largo de Windows.txt')
here = to_inode(vol, None, b'/')
check(long_one and here, 'open for the DOS name')
check(set_dos(long_one, here, b'DOCUME~1.TXT', 12, 0) == 0, 'DOS name')
check(umount(vol, 0) == 0, 'umount')

with open(LISTING, 'w', newline='\n') as f:
    for path in sorted(rows):
        r = rows[path]
        subfolders = sum(1 for p, q in rows.items() if q['folder'] and p.rsplit('/', 1)[0] == path and '/' in p)
        if r['folder']:
            row = {'path': path, 'mode': 0o040700, 'nlink': 2 + subfolders, 'size': 0,
                   'mtime': r['ns'] // 10**9, 'mtime_ns': r['ns'] % 10**9}
        else:
            row = {'path': path, 'mode': 0o100400 if r['read_only'] else 0o100600, 'nlink': 1,
                   'size': len(r['content']), 'mtime': r['ns'] // 10**9, 'mtime_ns': r['ns'] % 10**9,
                   'sha256': hashlib.sha256(r['content']).hexdigest()}
        f.write(json.dumps(row, ensure_ascii=True) + '\n')
print(f'e3-fill: {IMAGE}: {len(rows)} files and folders')

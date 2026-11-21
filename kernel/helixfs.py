#!/usr/bin/env python3
"""Makes the disk of hitos N5 to N9 (docs/nucleo.md) in helixfs, Hélix's own disk format
(docs/helixfs.md), from a fixed tree: the same owner, modes and date for everything, so
that the same image comes out every time, anywhere.

    helixfs.py IMAGE [--file DEST=SOURCE ...] [--link DEST=TARGET ...] [--import DIR ...]
               [--cpio FILE] [--tree DIR]

The disk is the root of Linux tasks (hito N6): N5's tree is under /disk, and each --file
puts SOURCE's bytes at DEST, as a program (0755): Ubuntu's loader, glibc and coreutils, which
kernel/run.sh takes from their packages with every SHA-256 checked. --cpio writes the same
tree as a newc cpio archive, for Linux's initramfs: Linux cannot read helixfs, and it is the
yardstick (it gets the same files, with the same owner, modes and dates). --tree writes the
files to a folder, for the host to hash them with its own tools. Nothing here uses anything
of Linux.

Hito N9: version 1, with symbolic links (--link puts a link at DEST that points to TARGET),
and /tmp, a folder anyone may write in (1777), where the file server's writable layer is
used.

Hito N10: --import puts a whole folder of this machine into the tree, at the same paths (Wine,
from its packages, and its prefix): programs (any x bit) 0755, other files 0644, links as they
are. What the tree has already has to be the same, but a folder wins over a link (Ubuntu's /lib
is a link to usr/lib; here it is a folder). And identical contents are kept once: inodes with
the same SHA-256 share their blocks (the prefix's DLLs are copies of Wine's).
Mejora 7: version 2 (--version 2), a disk the file server writes, copy on write: two
superblocks, each with its generation and its own SHA-256, and --free-mib MiB of free blocks
after the tree. And --check, which reads any image (versions 0 to 2) as a mount does, with
code of its own: the superblock that counts, the inode table against its SHA-256, and every
inode reached from the root against the SHA-256 it keeps, with no orphans and no extent where
it should not be. With --tree, it writes out the files it found.

    helixfs.py --check IMAGE [--tree DIR]

Hito N11: the sealed system. /etc/helix/data lists the places of the disk that can be written
when it is sealed (the rest is read-only). --seal FILE writes the disk's seal, the SHA-256 of
its inode table, the root of its Merkle tree, which kernel/run.sh builds the kernel with. And
--tamper OUT makes a copy of IMAGE with one byte changed in the middle of each --path, for the
boots of kernel/n11.sh: as it is (T1: the file no longer matches its inode), or with --rehash,
every SHA-256 above it made again (T2: a disk that matches itself but not the seal).

Hito N13: --import-disk puts a folder into the tree as --import does, but only on the disk: its
files are not in --cpio or --tree (the desktop's 450 MiB, which the Linux of the other hitos
does not need, and has 1 GiB for; kernel/n13.sh gives its Linux a root of its own).

Hito N15 (R7, N5.2 again): --manifest FILE writes the SHA-256 of every file of the disk, those
of --import-disk too, as sha256sum writes them from the root of the tree, in the order of
their paths' bytes. It was the tree's, through find and sha256sum, and the disk-only files
were not in it.

    helixfs.py IMAGE --tamper OUT --path PATH [--path PATH ...] [--rehash]

Mejora 9: each --text puts SOURCE's bytes at DEST as a file to read (0644), not a program:
the services of /etc/helix/services.

Mejora 8: version 3 (--version 3) is version 2 with a list of snapshots, each the inode table of
a state kept, under the superblock: it starts empty, and --check checks every snapshot's tree as
the live one's.
"""
import argparse
import hashlib
import os
import struct

BLOCK = 4096
INODE = 128
MAGIC = b"HELIXFS\0"
VERSION = 1
FILE, DIRECTORY, SYMLINK = 1, 2, 3
OWNER = 1000
# ampliacion.md, U1: the paths with another owner, group or permissions (--owner): path ->
# (uid, gid, mode).
OWNERS = {}
# 2026-11-02 00:00:00 UTC.
MTIME = 1793577600

# Ubuntu 24.04's /usr/lib/os-release, byte for byte (its SHA-256 is checked below).
OS_RELEASE = (
    b'PRETTY_NAME="Ubuntu 24.04.5 LTS"\n'
    b'NAME="Ubuntu"\n'
    b'VERSION_ID="24.04"\n'
    b'VERSION="24.04.5 LTS (Noble Numbat)"\n'
    b"VERSION_CODENAME=noble\n"
    b"ID=ubuntu\n"
    b"ID_LIKE=debian\n"
    b'HOME_URL="https://www.ubuntu.com/"\n'
    b'SUPPORT_URL="https://help.ubuntu.com/"\n'
    b'BUG_REPORT_URL="https://bugs.launchpad.net/ubuntu/"\n'
    b'PRIVACY_POLICY_URL="https://www.ubuntu.com/legal/terms-and-policies/privacy-policy"\n'
    b"UBUNTU_CODENAME=noble\n"
    b"LOGO=ubuntu-logo\n"
)
OS_RELEASE_SHA256 = "87458b3b1f1ca0e5c693ade771de7007c3783bdc692fa6b39eb6414bf2af2763"

# Hito N8: the numbers from 1 to 400 000, one a line, each with its first digit moved to its end
# (what sort --parallel sorts), outside /disk.
LINES = "".join(f"{str(i)[1:]}{str(i)[0]}\n" for i in range(1, 400001)).encode()
LINES_SHA256 = "7c9d2033fb1ce8786ba8d0f571843e5a49dafe45003e46d64683a4f49d29c175"


def random_bytes(size, seed=b"helixfs random.bin"):
    """`size` pseudo-random bytes from a fixed seed: SHA-256 of the seed and a counter."""
    out = bytearray()
    counter = 0
    while len(out) < size:
        out += hashlib.sha256(seed + struct.pack("<Q", counter)).digest()
        counter += 1
    return bytes(out[:size])


class Program(bytes):
    """A file to be run: 0755, where a plain file is 0644."""


class Link(bytes):
    """A symbolic link (hito N9): its content is where it points."""


class Sticky(dict):
    """A folder anyone may write in, where only a file's owner may remove it: 1777 (/tmp)."""


def owner_of(node):
    """U1: a node's owner, group and permissions: those --owner gave its path, else the fixed
    ones."""
    return OWNERS.get(node.path, (OWNER, OWNER, mode_of(node.content)))


def mode_of(content):
    """The permissions of a node, as helixfs and the cpio archive keep them."""
    if isinstance(content, Sticky):
        return 0o1777
    if isinstance(content, dict) or isinstance(content, Program):
        return 0o755
    if isinstance(content, Link):
        return 0o777
    return 0o644


def kind_of(content):
    return DIRECTORY if isinstance(content, dict) else SYMLINK if isinstance(content, Link) else FILE


# Hito N11: the data places of the sealed system, one per line (docs/nucleo.md). ampliacion.md, D8:
# /media, where the kernel makes the USB sticks' places (only it may: /media is nobody's).
DATA_PLACES = b"/tmp\n/w\n/wine\n/media\n"


def tree(extra=(), links=(), texts=(), folders=(), empty=False):
    """The fixed tree: {name: bytes} for a file, {name: dict} for a folder. N5's under /disk,
    each (path, bytes) of `extra` as a program, each (path, target) of `links` as a symbolic
    link, and each path of `folders` as an empty folder (ampliacion.md, V1: /home, where the
    data volume goes). With `empty`, none of the fixed tree: only what the others say (V1: a
    data volume, as an installer would make it)."""
    assert hashlib.sha256(OS_RELEASE).hexdigest() == OS_RELEASE_SHA256
    assert hashlib.sha256(LINES).hexdigest() == LINES_SHA256
    root = {} if empty else {
        "disk": {
            "etc": {"os-release": OS_RELEASE},
            "data": {"random.bin": random_bytes(8 << 20)},
            "dir": {
                "a.txt": "primera línea\nsegunda línea\ntercera línea\n".encode(),
                "sub": {"señal.txt": "La señal: este disco es de Hélix.\n".encode()},
            },
        },
        "usr": {"share": {"helix": {"lines.txt": LINES}}},
        "tmp": Sticky(),
        # Hito N11: what can be written on the sealed system.
        "etc": {"helix": {"data": DATA_PLACES}},
    }
    entries = [(p, Program(d)) for p, d in extra] + [(p, Link(t)) for p, t in links] + [(p, bytes(d)) for p, d in texts]
    for path, content in entries:
        *parents, name = [p for p in path.split("/") if p]
        here = root
        for folder in parents:
            here = here.setdefault(folder, {})
            assert isinstance(here, dict), f"{path}: a file is in the way"
        assert name not in here, f"{path}: twice"
        here[name] = content
    for path in folders:
        here = root
        for folder in [p for p in path.split("/") if p]:
            here = here.setdefault(folder, {})
            assert isinstance(here, dict), f"{path}: a file is in the way"
    return root


def import_tree(root, folder):
    """Every folder, file and link under `folder` (of this machine) into `root`, at the same
    paths."""
    for here_path, folders, files in os.walk(folder):
        rel = os.path.relpath(here_path, folder)
        here = root
        for part in [] if rel == "." else rel.split(os.sep):
            here = here.setdefault(part, {})
            assert isinstance(here, dict), f"{here_path}: a file is in the way"
        for name in sorted(folders + files):
            full = os.path.join(here_path, name)
            if os.path.islink(full):
                content = Link(os.readlink(full).encode())
            elif os.path.isdir(full):
                assert isinstance(here.setdefault(name, {}), dict), f"{full}: a file is in the way"
                continue
            else:
                with open(full, "rb") as f:
                    data = f.read()
                content = Program(data) if os.stat(full).st_mode & 0o111 else data
            if name in here:
                old = here[name]
                if isinstance(old, dict) and isinstance(content, Link):
                    continue  # a folder here wins over a link there
                assert type(old) is type(content) and old == content, f"{full}: not what the tree has"
                continue
            here[name] = content


def paths_of(root, at="/"):
    """Every path of the tree, as walk() names its nodes."""
    yield at
    for name, content in root.items():
        path = at.rstrip("/") + "/" + name
        if isinstance(content, dict):
            yield from paths_of(content, path)
        else:
            yield path


class Node:
    def __init__(self, path, content):
        self.path = path
        self.content = content  # bytes for a file, dict for a folder
        self.number = 0
        self.data = b""


def walk(root):
    """Every node, breadth first, each folder's entries in name order (as bytes): the
    order inodes get their numbers, starting with the root at 1."""
    nodes = [Node("/", root)]
    i = 0
    while i < len(nodes):
        node = nodes[i]
        if isinstance(node.content, dict):
            for name in sorted(node.content, key=lambda n: n.encode()):
                prefix = node.path if node.path.endswith("/") else node.path + "/"
                nodes.append(Node(prefix + name, node.content[name]))
        i += 1
    for n, node in enumerate(nodes, start=1):
        node.number = n
    return nodes


def folder_data(node, by_path):
    """A folder's content: its entries in name order, each the inode (u64), the kind (u8),
    the name's length (u8) and the name in UTF-8, padded to 8 bytes."""
    out = bytearray()
    prefix = node.path if node.path.endswith("/") else node.path + "/"
    for name in sorted(node.content, key=lambda n: n.encode()):
        child = by_path[prefix + name]
        raw = name.encode()
        assert 0 < len(raw) <= 255
        entry = struct.pack("<QBB", child.number, kind_of(child.content), len(raw)) + raw
        out += entry + b"\0" * (-len(entry) % 8)
    return bytes(out)


def superblock_v2(blocks, inodes, table_first, table_blocks, table_sha256, generation):
    """A superblock of version 2 (mejora 7): the fields of version 1 with the table where it
    is, then the generation, then the SHA-256 of all that (96 bytes)."""
    head = struct.pack(
        "<8sIIQQQQQ32sQ", MAGIC, 2, BLOCK, blocks, inodes, table_first, table_blocks, 1, table_sha256, generation
    )
    return head + hashlib.sha256(head).digest()


def superblock_v3(blocks, inodes, table_first, table_blocks, table_sha256, generation):
    """A superblock of version 3 (mejora 8): version 2's fields, then where the list of
    snapshots is (0: none), how many and the SHA-256 of their entries (of nothing, with none),
    then the SHA-256 of all that (144 bytes)."""
    head = struct.pack(
        "<8sIIQQQQQ32sQQQ32s", MAGIC, 3, BLOCK, blocks, inodes, table_first, table_blocks, 1, table_sha256,
        generation, 0, 0, hashlib.sha256(b"").digest(),
    )
    return head + hashlib.sha256(head).digest()


def build(root, version=VERSION, free_blocks=0):
    nodes = walk(root)
    by_path = {n.path: n for n in nodes}
    for node in nodes:
        node.data = folder_data(node, by_path) if isinstance(node.content, dict) else node.content
    table_blocks = -(-len(nodes) * INODE // BLOCK)
    # Version 2 has two superblocks, in blocks 0 and 1; the table comes after them.
    table_first = 2 if version >= 2 else 1
    next_block = table_first + table_blocks
    table = bytearray()
    stored = {}  # SHA-256 -> first block: identical contents are kept once
    for node in nodes:
        is_dir = isinstance(node.content, dict)
        blocks = -(-len(node.data) // BLOCK)
        digest = hashlib.sha256(node.data).digest()
        # N5's tree (/disk) shares its blocks with nothing: hito N11's T1 changes a byte of
        # /disk/etc/os-release, and Ubuntu's /usr/lib/os-release (the trees of N13 and N15)
        # has the same bytes.
        key = (digest, node.path) if node.path.startswith("/disk/") else digest
        node.written = blocks and key not in stored
        if node.written:
            stored[key] = next_block
            next_block += blocks
        first = stored[key] if blocks else 0
        node.first = first
        links = 2 + sum(isinstance(c, dict) for c in node.content.values()) if is_dir else 1
        uid, gid, mode = owner_of(node)
        inode = struct.pack(
            "<HHIIIQqIIQQ32s",
            kind_of(node.content),
            mode,
            uid,
            gid,
            links,
            len(node.data),
            MTIME,
            0,
            0,
            first,
            blocks,
            digest,
        )
        table += inode + b"\0" * (INODE - len(inode))
    blocks = next_block + free_blocks
    image = bytearray(blocks * BLOCK)
    if version >= 2:
        # Generation 1 in the first superblock; the second is empty, so not good, until the
        # first commit writes it.
        make = superblock_v3 if version == 3 else superblock_v2
        superblock = make(blocks, len(nodes), table_first, table_blocks, hashlib.sha256(table).digest(), 1)
    else:
        superblock = struct.pack(
            "<8sIIQQQQQ32s",
            MAGIC,
            version,
            BLOCK,
            blocks,
            len(nodes),
            1,
            table_blocks,
            1,
            hashlib.sha256(table).digest(),
        )
    image[: len(superblock)] = superblock
    image[table_first * BLOCK : table_first * BLOCK + len(table)] = table
    for node in nodes:
        if node.written:
            image[node.first * BLOCK : node.first * BLOCK + len(node.data)] = node.data
    return bytes(image), nodes


def manifest(nodes):
    """Every file of the disk, one line "<sha256>  ./<path>" each, in the order of the paths'
    bytes."""
    files = sorted((n.path.encode(), n.data) for n in nodes if kind_of(n.content) == FILE)
    return b"".join(hashlib.sha256(data).hexdigest().encode() + b"  ." + path + b"\n" for path, data in files)


def cpio(nodes):
    """The tree, from the root, as newc entries with the same owner, modes and date."""
    out = bytearray()

    def entry(name, mode, nlink, data, ino, uid=OWNER, gid=OWNER):
        nonlocal out
        raw = name.encode()
        fields = [ino, mode, uid, gid, nlink, MTIME, len(data), 0, 0, 0, 0, len(raw) + 1, 0]
        out += ("070701" + "".join(f"{x:08x}" for x in fields)).encode() + raw + b"\0"
        out += b"\0" * (-len(out) % 4)
        out += data + b"\0" * (-len(data) % 4)

    for node in nodes:
        if node.path == "/":
            continue  # the initramfs has its root already
        is_dir = isinstance(node.content, dict)
        links = 2 + sum(isinstance(c, dict) for c in node.content.values()) if is_dir else 1
        kind = 0o040000 if is_dir else 0o120000 if isinstance(node.content, Link) else 0o100000
        uid, gid, mode = owner_of(node)
        entry(node.path.lstrip("/"), kind | mode, links, b"" if is_dir else node.data, 100000 + node.number, uid, gid)
    entry("TRAILER!!!", 0, 1, b"", 0)
    return bytes(out)


def write_tree(nodes, folder):
    for node in nodes:
        path = os.path.join(folder, node.path.lstrip("/"))
        if isinstance(node.content, dict):
            os.makedirs(path, exist_ok=True)
        elif isinstance(node.content, Link):
            os.symlink(node.content.decode(), path)
        else:
            with open(path, "wb") as f:
                f.write(node.data)


class Bad(Exception):
    """What makes an image not good."""


def superblock_of(raw):
    """A superblock's fields, or None if it is not one (or, in version 2 or 3, not whole)."""
    if len(raw) < 176 or raw[:8] != MAGIC:
        return None
    version, block = struct.unpack_from("<II", raw, 8)
    if block != BLOCK or version > 3:
        return None
    blocks, inodes, table_first, table_blocks, root = struct.unpack_from("<QQQQQ", raw, 16)
    sb = {
        "version": version,
        "blocks": blocks,
        "inodes": inodes,
        "table_first": table_first,
        "table_blocks": table_blocks,
        "root": root,
        "table_sha256": raw[56:88],
        "generation": 0,
        "list_first": 0,
        "snapshots": 0,
        "list_sha256": b"",
    }
    if version == 2:
        if hashlib.sha256(raw[:96]).digest() != raw[96:128]:
            return None
        sb["generation"] = struct.unpack_from("<Q", raw, 88)[0]
    if version == 3:
        if hashlib.sha256(raw[:144]).digest() != raw[144:176]:
            return None
        sb["generation"], sb["list_first"], sb["snapshots"] = struct.unpack_from("<QQQ", raw, 88)
        sb["list_sha256"] = raw[112:144]
    return sb


def check(img):
    """Reads `img` as a mount does, with nothing of the file server's: the superblock that
    counts (in version 2, the good one with the highest generation), the inode table against
    the SHA-256 it keeps, and every inode from the root down against its own. Every inode in
    use is reached once, no content reaches outside the image, and no two overlap but the
    same content shared. Gives what it found, or raises Bad."""
    if len(img) % BLOCK or len(img) < 2 * BLOCK:
        raise Bad("not a whole number of blocks")
    slots = [superblock_of(img[n * BLOCK : (n + 1) * BLOCK]) for n in (0, 1)]
    if slots[0] is not None and slots[0]["version"] < 2:
        sb, slot = slots[0], 0  # versions 0 and 1: one superblock, and the table in block 1
    else:
        good = [(s, n) for n, s in enumerate(slots) if s is not None and s["version"] >= 2]
        if not good:
            raise Bad("no good superblock")
        sb, slot = max(good, key=lambda g: g[0]["generation"])
    blocks, count = sb["blocks"], sb["inodes"]
    if blocks * BLOCK > len(img) or sb["root"] != 1 or count == 0:
        raise Bad("a superblock this image cannot have")
    if sb["table_blocks"] * BLOCK < count * INODE or sb["table_first"] + sb["table_blocks"] > blocks:
        raise Bad("the inode table does not fit")
    superblocks = 2 if sb["version"] >= 2 else 1
    extents = [(0, superblocks, "superblocks")]
    # Mejora 8: the trees, the live one and each snapshot's: (name, generation, first, blocks,
    # inodes, table SHA-256).
    trees = [(None, sb["generation"], sb["table_first"], sb["table_blocks"], count, sb["table_sha256"])]
    snapshots = []
    if sb["version"] == 3 and sb["snapshots"]:
        n, at = sb["snapshots"], sb["list_first"]
        if n > BLOCK // 128 or at < superblocks or at >= blocks:
            raise Bad("a list of snapshots this image cannot have")
        listed = img[at * BLOCK : at * BLOCK + n * 128]
        if hashlib.sha256(listed).digest() != sb["list_sha256"]:
            raise Bad("the list of snapshots does not match the SHA-256 its superblock keeps")
        extents.append((at, 1, "list"))
        for i in range(n):
            e = listed[i * 128 : (i + 1) * 128]
            name = e[:64].split(b"\0")[0].decode()
            generation, first, used, inodes = struct.unpack_from("<QQQQ", e, 64)
            trees.append((name, generation, first, used, inodes, e[96:128]))
            snapshots.append(name)
    elif sb["version"] == 3 and sb["list_first"]:
        raise Bad("a list of snapshots with none in it")
    found_live = None
    for name, _, first, used, inodes, table_sha in trees:
        where = "snapshot " + name if name is not None else "the live tree"
        if used * BLOCK < inodes * INODE or first + used > blocks or inodes == 0:
            raise Bad(f"{where}: an inode table that does not fit")
        table = img[first * BLOCK : first * BLOCK + inodes * INODE]
        if hashlib.sha256(table).digest() != table_sha:
            what = "superblock" if name is None else "list"
            raise Bad(f"{where}: the inode table does not match the SHA-256 its {what} keeps")
        extents.append((first, used, table_sha))
        found = check_tree(img, table, inodes, blocks, superblocks, where, extents)
        if name is None:
            found_live = found
    files, folders, links, where, records = found_live
    # No two extents overlap, but the very same content shared (with one SHA-256: two inodes,
    # or two trees with the same table or content).
    extents = sorted(set(extents), key=lambda e: (e[0], e[1]))
    for (a, an, asha), (b, bn, bsha) in zip(extents, extents[1:]):
        if b < a + an:
            raise Bad(f"blocks {b}-{b + bn - 1} are used twice")
    used_blocks = set()
    for a, an, _ in extents:
        used_blocks.update(range(a, a + an))
    return {
        "records": records,
        "snapshots": snapshots,
        "list_sha256": sb["list_sha256"].hex(),
        "version": sb["version"],
        "generation": sb["generation"],
        "slot": slot,
        "blocks": blocks,
        "free": blocks - len(used_blocks),
        "inodes": count,
        "in_use": len(records),
        "table_sha256": sb["table_sha256"].hex(),
        "files": files,
        "folders": folders,
        "links": links,
        "where": where,
        "extents": extents,
        "table_first": sb["table_first"],
    }


def check_tree(img, table, count, blocks, superblocks, where, extents):
    """The tree of `table` (`count` inodes) from the root: every inode in use reached once and
    whole, each content against its SHA-256; its contents go into `extents`. Gives (files,
    folders, links, where each path is, records), or raises Bad."""
    records = {}
    for n in range(1, count + 1):
        kind, mode, uid, gid, links, size, mtime, ns, _, first_block, used, sha = struct.unpack_from(
            "<HHIIIQqIIQQ32s", table, (n - 1) * INODE
        )
        if kind:
            records[n] = (kind, mode, size, first_block, used, sha)
    files, folders, links = {}, [], {}
    places = {}  # path -> (inode, first block, size), for --tamper
    seen = set()
    queue = [(1, "/")]
    while queue:
        n, path = queue.pop(0)
        if n not in records:
            raise Bad(f"{where}: {path}: inode {n} is not in use")
        if n in seen:
            raise Bad(f"{where}: {path}: inode {n} is reached twice")
        seen.add(n)
        kind, mode, size, first_block, used, sha = records[n]
        if (
            used != -(-size // BLOCK)
            or (used and (first_block < superblocks or first_block + used > blocks))
            or (not used and first_block)
        ):
            raise Bad(f"{where}: {path}: its content is not where it says")
        data = img[first_block * BLOCK : first_block * BLOCK + size]
        if hashlib.sha256(data).digest() != sha:
            raise Bad(f"{where}: {path}: its content does not match the SHA-256 its inode keeps")
        if used:
            extents.append((first_block, used, sha))
        places[path] = (n, first_block, size)
        if kind == FILE:
            files[path] = data
        elif kind == SYMLINK:
            links[path] = data
        elif kind == DIRECTORY:
            folders.append(path)
            at, last = 0, b""
            while at < len(data):
                child, child_kind, length = struct.unpack_from("<QBB", data, at)
                name = data[at + 10 : at + 10 + length]
                if not 0 < length <= 255 or b"/" in name or b"\0" in name or name <= last:
                    raise Bad(f"{where}: {path}: a bad entry, or entries out of order")
                if child not in records or records[child][0] != child_kind:
                    raise Bad(f"{where}: {path}: an entry for an inode not in use, or of another kind")
                last = name
                queue.append((child, (path if path.endswith("/") else path + "/") + name.decode()))
                at += -(-(10 + length) // 8) * 8
        else:
            raise Bad(f"{where}: {path}: a kind helixfs does not have")
    orphans = sorted(set(records) - seen)
    if orphans:
        raise Bad(f"{where}: inodes in use that no folder reaches: {orphans[:10]}")
    return files, folders, links, places, records


def check_main(args):
    with open(args.image, "rb") as f:
        img = f.read()
    try:
        found = check(img)
    except Bad as why:
        print(f"helixfs: {args.image}: BAD: {why}")
        raise SystemExit(1)
    if args.tree:
        for path in found["folders"]:
            os.makedirs(os.path.join(args.tree, path.lstrip("/")), exist_ok=True)
        for path, data in found["files"].items():
            with open(os.path.join(args.tree, path.lstrip("/")), "wb") as f:
                f.write(data)
        for path, target in found["links"].items():
            os.symlink(target.decode(), os.path.join(args.tree, path.lstrip("/")))
    print(
        f"helixfs: {args.image}: version {found['version']}, generation {found['generation']} (superblock "
        f"{found['slot']}), {found['in_use']} of {found['inodes']} inodes in use ({len(found['files'])} files, "
        f"{len(found['folders'])} folders, {len(found['links'])} links), {found['blocks']} blocks, {found['free']} "
        f"free; {len(found['snapshots'])} snapshots {found['snapshots']}, list SHA-256 {found['list_sha256'] or '-'}; "
        f"table SHA-256 {found['table_sha256']}: good"
    )


def tamper(img, paths, rehash):
    """A copy of `img` (version 1) with one byte changed in the middle of each of `paths`, which
    share their blocks with no other content; with `rehash`, each inode's SHA-256, the table's
    and the superblock made again to match."""
    found = check(bytes(img))
    if found["version"] != 1:
        raise Bad("--tamper takes a disk of version 1, the sealed system's")
    img = bytearray(img)
    table_at = found["table_first"] * BLOCK
    for path in paths:
        if path not in found["files"]:
            raise Bad(f"{path}: not a file of this disk")
        n, first, size = found["where"][path]
        if size == 0:
            raise Bad(f"{path}: empty, nothing to change")
        if sum(1 for r in found["records"].values() if r[3] == first) != 1:
            raise Bad(f"{path}: its blocks are shared with another content")
        at = first * BLOCK + size // 2
        img[at] ^= 0xFF
        if rehash:
            record = table_at + (n - 1) * INODE
            img[record + 56 : record + 88] = hashlib.sha256(bytes(img[first * BLOCK : first * BLOCK + size])).digest()
    if rehash:
        table = bytes(img[table_at : table_at + found["inodes"] * INODE])
        img[56:88] = hashlib.sha256(table).digest()
    return bytes(img)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("image")
    ap.add_argument("--file", action="append", default=[], metavar="DEST=SOURCE")
    ap.add_argument("--text", action="append", default=[], metavar="DEST=SOURCE")
    ap.add_argument("--link", action="append", default=[], metavar="DEST=TARGET")
    ap.add_argument("--import", dest="imports", action="append", default=[], metavar="DIR")
    ap.add_argument("--folder", action="append", default=[], metavar="DEST", help="an empty folder (V1: /home)")
    ap.add_argument("--empty", action="store_true", help="without the fixed tree (V1: a data volume)")
    ap.add_argument("--owner", action="append", default=[], metavar="PATH=UID:GID:MODE",
                    help="another owner, group and permissions (octal) for a path (U1)")
    ap.add_argument("--import-disk", dest="disk_imports", action="append", default=[], metavar="DIR")
    ap.add_argument("--cpio")
    ap.add_argument("--tree")
    ap.add_argument("--manifest")
    ap.add_argument("--version", type=int, default=VERSION, choices=(1, 2, 3))
    ap.add_argument("--free-mib", type=int, default=0)
    ap.add_argument("--check", action="store_true", help="read IMAGE and check it, instead of making it")
    ap.add_argument("--seal", metavar="FILE", help="write the disk's seal (hito N11)")
    ap.add_argument("--tamper", metavar="OUT", help="a changed copy of IMAGE (hito N11)")
    ap.add_argument("--path", action="append", default=[])
    ap.add_argument("--rehash", action="store_true")
    args = ap.parse_args()
    if args.check:
        return check_main(args)
    if args.tamper:
        with open(args.image, "rb") as f:
            img = f.read()
        try:
            changed = tamper(img, args.path, args.rehash)
        except Bad as why:
            print(f"helixfs: {args.image}: cannot change it: {why}")
            raise SystemExit(1)
        with open(args.tamper, "wb") as f:
            f.write(changed)
        how = "every SHA-256 above made again" if args.rehash else "nothing else"
        print(f"helixfs: {args.tamper}: {args.image} with a byte changed in {', '.join(args.path)}; {how}")
        return
    extra = []
    for spec in args.file:
        dest, source = spec.split("=", 1)
        with open(source, "rb") as f:
            extra.append((dest, f.read()))
    links = [tuple(spec.split("=", 1)) for spec in args.link]
    texts = []
    for spec in args.text:
        dest, source = spec.split("=", 1)
        with open(source, "rb") as f:
            texts.append((dest, f.read()))
    for spec in args.owner:
        path, ids = spec.split("=", 1)
        uid, gid, mode = ids.split(":")
        OWNERS[path] = (int(uid), int(gid), int(mode, 8))
    root = tree(extra, [(dest, target.encode()) for dest, target in links], texts, args.folder, args.empty)
    for folder in args.imports:
        import_tree(root, folder)
    before = set(paths_of(root))
    for folder in args.disk_imports:
        import_tree(root, folder)
    image, nodes = build(root, args.version, args.free_mib * (1 << 20) // BLOCK)
    shown = [n for n in nodes if n.path in before]
    with open(args.image, "wb") as f:
        f.write(image)
    if args.seal:
        with open(args.seal, "w") as f:
            f.write(image[56:88].hex() + "\n")
    if args.cpio:
        with open(args.cpio, "wb") as f:
            f.write(cpio(shown))
    if args.tree:
        write_tree(shown, args.tree)
    if args.manifest:
        with open(args.manifest, "wb") as f:
            f.write(manifest(nodes))
    files = sum(kind_of(n.content) == FILE for n in nodes)
    links = sum(kind_of(n.content) == SYMLINK for n in nodes)
    print(f"helixfs: {args.image}: {len(image) // BLOCK} blocks of {BLOCK} bytes, {len(nodes)} inodes ({files} files, {links} links)")


if __name__ == "__main__":
    main()

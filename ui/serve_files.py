"""F1 (docs/ampliacion.md): the person's own files, under /files, for Archivos, Notas, the
Papelera and the image viewer. serve.py hands /files here when it runs with --home DIR (the
session's HOME, L1); without it, the desktop keeps the prototype's test files (vfs.js).

Paths are relative to the home, with "/" ("" is the home). An absolute one, one with "..", "."
or empty parts, or a NUL, is refused (400); what resolves outside the home, through a link, too
(403). What is read or written is resolved whole; what is renamed, moved or trashed is the entry
itself: a link moves as a link, and is never followed out of the home. Permissions are the
kernel's: serve.py runs as the person, and EACCES comes back as 403.

Writes go in one go (a temporary file in the same folder, fsync, rename over it, fsync of the
folder); the trash is freedesktop.org's (Trash 1.0, ~/.local/share/Trash, files/ and info/ with
.trashinfo files); and the usual folders are the XDG user dirs (~/.config/user-dirs.dirs), in
Spanish when there is no such file. Only Python's standard library, as serve.py.

D8 (docs/ampliacion.md): the USB sticks too, at /media/<name>. Their paths are absolute and only
those, "/media/<name>/...", with the same checks against their stick's folder; GET /files/media
says which there are, and POST /files/eject ejects one (umount2, through ctypes: no program runs).
There is no trash on a stick.
"""

import errno
import json
import os
import re
import secrets
import stat
import time
import unicodedata
import urllib.parse

import serve_guard

HOME = None          # the home, resolved (realpath); None: no real files (the prototype)
MEDIA = "/media"     # D8: where the USB sticks are
TRASH = None         # HOME/.local/share/Trash
USER = None
MAX_TEXT = 8 * 1024 * 1024
MAX_IMAGE = 64 * 1024 * 1024
MAX_BODY = 2 * MAX_TEXT + 64 * 1024
MAX_LIST = 10000
NOFOLLOW = getattr(os, "O_NOFOLLOW", 0)
BINARY = getattr(os, "O_BINARY", 0)

# The usual folders: what the page calls them, their XDG variable, and their name when
# ~/.config/user-dirs.dirs does not say another.
PLACES = (("desktop", "XDG_DESKTOP_DIR", "Escritorio"), ("documents", "XDG_DOCUMENTS_DIR", "Documentos"),
          ("downloads", "XDG_DOWNLOAD_DIR", "Descargas"), ("pictures", "XDG_PICTURES_DIR", "Imágenes"),
          ("music", "XDG_MUSIC_DIR", "Música"), ("videos", "XDG_VIDEOS_DIR", "Vídeos"))
IMAGES = {".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".gif": "image/gif",
          ".webp": "image/webp", ".svg": "image/svg+xml"}
TEXTS = {".txt", ".text", ".md", ".markdown", ".log", ".csv", ".tsv", ".json", ".xml", ".html", ".htm", ".css",
         ".js", ".mjs", ".ts", ".py", ".sh", ".rs", ".c", ".h", ".cc", ".cpp", ".hpp", ".java", ".go", ".rb", ".pl",
         ".lua", ".toml", ".yaml", ".yml", ".ini", ".conf", ".cfg", ".desktop", ".service", ".tex", ".srt", ".sql",
         ".diff", ".patch", ".trashinfo", ".dirs"}
# What errno says, as HTTP.
STATUS = {errno.ENOENT: 404, errno.EACCES: 403, errno.EPERM: 403, errno.EROFS: 403, errno.EEXIST: 409,
          errno.ENOTEMPTY: 409, errno.EXDEV: 409, errno.EBUSY: 409, errno.ENOTDIR: 400, errno.EISDIR: 400,
          errno.EINVAL: 400, errno.ENAMETOOLONG: 400, errno.ELOOP: 400, errno.ENOSPC: 507, errno.EFBIG: 413}
if hasattr(errno, "EDQUOT"):
    STATUS[errno.EDQUOT] = 507


class Refused(Exception):
    """A request refused before it reaches the disk: its HTTP status and why, in a word."""

    def __init__(self, code, error):
        super().__init__(error)
        self.code, self.error = code, error


def add_arguments(ap):
    ap.add_argument("--home", help="F1: the person's home, whose files the desktop shows (the session's HOME)")


def configure(home):
    global HOME, TRASH, USER
    if not home:
        return
    HOME = os.path.realpath(home)
    TRASH = os.path.join(HOME, ".local", "share", "Trash")
    try:
        import pwd
        USER = pwd.getpwuid(os.getuid()).pw_name
    except (ImportError, KeyError, AttributeError):
        USER = os.environ.get("USER") or os.environ.get("USERNAME")


# --- Paths ------------------------------------------------------------------------------------
def inside(real):
    """Whether a resolved path is the home or under it (D8: or a stick's, under /media)."""
    if real.startswith(os.path.realpath(MEDIA) + os.sep):
        return True
    return real == HOME or real.startswith(HOME.rstrip(os.sep) + os.sep)


def stick_of(path):
    """D8: for a path of a stick, "/media/<name>[/...]", (its stick's folder, its parts below it);
    None for any other path."""
    if not isinstance(path, str) or not path.startswith(MEDIA + "/") or len(path) > 4096:
        return None
    parts = path[len(MEDIA) + 1:].split("/")
    if not all(valid_name(p) for p in parts):
        raise Refused(400, "bad path")
    stick = os.path.join(MEDIA, parts[0])
    if os.path.realpath(stick) != stick or not os.path.isdir(stick):
        raise Refused(404, "ENOENT")
    return stick, parts[1:]


def below(path):
    """The parts of a path below its root: the home's, or (D8) its stick's."""
    s = stick_of(path)
    return s[1] if s else parts_of(path)


def valid_name(name):
    """One part of a path: a name of something in a folder."""
    return (isinstance(name, str) and name not in ("", ".", "..") and "/" not in name and "\0" not in name
            and len(name.encode("utf-8", "surrogateescape")) <= 255
            and not (os.name == "nt" and any(c in name for c in '\\:')))


def parts_of(path):
    if not isinstance(path, str) or len(path) > 4096:
        raise Refused(400, "bad path")
    if path == "":
        return []
    parts = path.split("/")
    if not all(valid_name(p) for p in parts):
        raise Refused(400, "bad path")
    return parts


def resolve(path, follow=True):
    """The absolute path of `path` in the home. With `follow`, every link resolved (what is read
    or written); without, its last part as it is (what is renamed, moved or trashed), and only
    its folder resolved. Anything that ends outside the home is refused."""
    s = stick_of(path)
    root, parts = s if s else (HOME, parts_of(path))
    within = lambda real: real == root or real.startswith(root.rstrip(os.sep) + os.sep)
    if not parts:
        return root
    if follow:
        real = os.path.realpath(os.path.join(root, *parts))
        if not within(real):
            raise Refused(403, "outside")
        return real
    folder = os.path.realpath(os.path.join(root, *parts[:-1]))
    if not within(folder):
        raise Refused(403, "outside")
    return os.path.join(folder, parts[-1])


def relative(full):
    """A path under the home, as the page names it (D8: a stick's, absolute)."""
    if full.startswith(MEDIA + os.sep):
        return full.replace(os.sep, "/")
    rel = os.path.relpath(full, HOME)
    return "" if rel == "." else rel.replace(os.sep, "/")


def place_paths():
    """[(key, absolute path)] of the usual folders: those of ~/.config/user-dirs.dirs that are in
    the home, and the Spanish names for the rest."""
    said = {}
    try:
        with open(os.path.join(HOME, ".config", "user-dirs.dirs"), encoding="utf-8", errors="surrogateescape") as f:
            for line in f:
                m = re.match(r'^\s*(XDG_[A-Z]+_DIR)="(.*)"\s*$', line)
                if not m:
                    continue
                value = re.sub(r'\\(.)', r'\1', m.group(2))  # shell-escaped
                if value.startswith("$HOME/"):
                    said[m.group(1)] = os.path.join(HOME, *[p for p in value[6:].split("/") if p])
                elif value.startswith("/"):
                    said[m.group(1)] = value
    except OSError:
        pass
    out = []
    for key, var, name in PLACES:
        full = said.get(var)
        if not full or not inside(os.path.realpath(full)) or os.path.realpath(full) == HOME:
            full = os.path.join(HOME, name)
        out.append((key, full))
    return out


def is_place(full):
    real = os.path.realpath(full)
    return real == HOME or any(real == os.path.realpath(p) for _, p in place_paths())


def ensure_places():
    """The usual folders, made if they are missing; and ~/.config/user-dirs.dirs with them if
    there is none, so that Linux programs use the same."""
    places = place_paths()
    for _, full in places:
        os.makedirs(full, exist_ok=True)
    config = os.path.join(HOME, ".config", "user-dirs.dirs")
    if not os.path.lexists(config):
        os.makedirs(os.path.dirname(config), exist_ok=True)
        lines = ["# The usual folders of this home, written by Hélix's desktop (ui/serve_files.py).",
                 '# Each is XDG_<NAME>_DIR="$HOME/<folder>" or "/<absolute path>".']
        for (key, var, _), (_, full) in zip(PLACES, places):
            rel = relative(full)
            lines.append(f'{var}="$HOME/{rel}"')
        write_atomically(config, ("\n".join(lines) + "\n").encode("utf-8", "surrogateescape"))
    return places


def kind_of(name, is_folder):
    if is_folder:
        return "folder"
    ext = os.path.splitext(name)[1].lower()
    return "image" if ext in IMAGES else "text" if ext in TEXTS else "other"


def describe(folder, name):
    """One entry of a folder, as the page lists it."""
    full = os.path.join(folder, name)
    st = os.lstat(full)
    link = stat.S_ISLNK(st.st_mode)
    shown = st
    if link:
        shown = None
        if inside(os.path.realpath(full)):
            try:
                shown = os.stat(full)
            except OSError:
                pass  # a broken link
    if shown is None:
        kind_type = "link"
    elif stat.S_ISDIR(shown.st_mode):
        kind_type = "folder"
    elif stat.S_ISREG(shown.st_mode):
        kind_type = "file"
    else:
        kind_type = "other"
    return {"name": name, "type": kind_type, "kind": kind_of(name, kind_type == "folder") if kind_type in ("folder", "file") else "other",
            "size": (shown or st).st_size, "mtime": int((shown or st).st_mtime * 1000), "mode": stat.S_IMODE(st.st_mode),
            "hidden": name.startswith("."), "link": link}


# --- Writing ----------------------------------------------------------------------------------
def sync_folder(folder):
    """The folder's entries on the disk (on Hélix, a commit of the data volume, V1)."""
    if os.name == "nt":
        return
    try:
        fd = os.open(folder, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
    except OSError:
        return
    try:
        os.fsync(fd)
    except OSError:
        pass
    finally:
        os.close(fd)


def free_name(folder, name):
    """`name`, or "name (2).ext", "name (3).ext"... the first that is not taken in `folder`."""
    if not os.path.lexists(os.path.join(folder, name)):
        return name
    dot = name.rfind(".")
    base, ext = (name[:dot], name[dot:]) if dot > 0 else (name, "")
    for n in range(2, 10000):
        candidate = f"{base} ({n}){ext}"
        if not os.path.lexists(os.path.join(folder, candidate)):
            return candidate
    raise Refused(409, "EEXIST")


def write_atomically(full, data, mode=None):
    """`data` as the content of `full`, in one go: a temporary file in the same folder, written
    and synced, then renamed over `full`, and the folder synced. Never half a file: if anything
    fails, the temporary one goes and `full` is as it was. `mode`: the permissions to keep."""
    folder, name = os.path.split(full)
    for _ in range(100):
        tmp = os.path.join(folder, f".{name[:200]}.{secrets.token_hex(4)}.helix-tmp")
        try:
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | NOFOLLOW | BINARY, 0o666)
            break
        except FileExistsError:
            continue
    else:
        raise Refused(409, "EEXIST")
    try:
        try:
            if mode is not None and hasattr(os, "fchmod"):
                os.fchmod(fd, mode)
            view = memoryview(data)
            while view:
                view = view[os.write(fd, view):]
            os.fsync(fd)
        finally:
            os.close(fd)
        os.replace(tmp, full)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise
    sync_folder(folder)


def write(path, text, mode, expect):
    """Notas' save. mode: "replace" (with `expect`, the change time it read: if the file changed
    since, 409 changed), "new" (409 if it exists) or "free" (another name if it exists)."""
    if not isinstance(text, str) or mode not in ("replace", "new", "free"):
        raise Refused(400, "bad request")
    try:
        data = text.encode("utf-8")
    except UnicodeEncodeError:
        raise Refused(400, "bad text") from None
    if len(data) > MAX_TEXT:
        raise Refused(413, "EFBIG")
    parts = below(path)
    if not parts:
        raise Refused(400, "EISDIR")
    full = resolve(path, follow=(mode == "replace"))
    if mode == "free":
        name = free_name(os.path.dirname(full), parts[-1])
        full = os.path.join(os.path.dirname(full), name)
        parts[-1] = name
    try:
        st = os.stat(full) if mode == "replace" else os.lstat(full)
    except FileNotFoundError:
        st = None
    if st is not None and mode == "new":
        raise Refused(409, "EEXIST")
    if st is not None and not stat.S_ISREG(st.st_mode):
        raise Refused(400, "EISDIR" if stat.S_ISDIR(st.st_mode) else "not a file")
    if mode == "replace" and expect is not None and (st is None or str(st.st_mtime_ns) != str(expect)):
        raise Refused(409, "changed")
    write_atomically(full, data, stat.S_IMODE(st.st_mode) if st is not None else None)
    return {"ok": True, "path": "/".join(parts), "mtime_ns": str(os.stat(full).st_mtime_ns)}


# --- Reading ----------------------------------------------------------------------------------
def open_file(path, most):
    """An open file of the home (fd, stat), a regular one of at most `most` bytes."""
    full = resolve(path)
    if os.path.isdir(full):
        raise Refused(400, "EISDIR")  # (Windows will not even open one)
    fd = os.open(full, os.O_RDONLY | NOFOLLOW | BINARY)
    try:
        st = os.fstat(fd)
        if stat.S_ISDIR(st.st_mode):
            raise Refused(400, "EISDIR")
        if not stat.S_ISREG(st.st_mode):
            raise Refused(415, "not a file")
        if st.st_size > most:
            raise Refused(413, "EFBIG")
        return fd, st
    except BaseException:
        os.close(fd)
        raise


def read_all(fd, most):
    chunks, size = [], 0
    while size <= most:
        chunk = os.read(fd, 1 << 20)
        if not chunk:
            break
        chunks.append(chunk)
        size += len(chunk)
    if size > most:
        raise Refused(413, "EFBIG")
    return b"".join(chunks)


def as_text(data):
    """The text of a file's bytes, or None if they are not text (a NUL, or not UTF-8)."""
    if b"\0" in data:
        return None
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError:
        return None


def read(path):
    fd, st = open_file(path, MAX_TEXT)
    try:
        data = read_all(fd, MAX_TEXT)
    finally:
        os.close(fd)
    text = as_text(data)
    if text is None:
        raise Refused(415, "not text")
    return {"text": text, "mtime_ns": str(st.st_mtime_ns), "size": len(data)}


def image_type(name, head):
    """The content type of an image whose name and first bytes agree, or None."""
    kind = IMAGES.get(os.path.splitext(name)[1].lower())
    signs = {"image/png": head.startswith(b"\x89PNG\r\n\x1a\n"), "image/jpeg": head.startswith(b"\xff\xd8\xff"),
             "image/gif": head[:6] in (b"GIF87a", b"GIF89a"), "image/webp": head[:4] == b"RIFF" and head[8:12] == b"WEBP",
             "image/svg+xml": b"<svg" in head[:4096]}
    return kind if kind and signs[kind] else None


def raw(h, path):
    """An image's bytes, with its type and a CSP of its own: a SVG opened as a page runs nothing."""
    parts = below(path)
    fd, st = open_file(path, MAX_IMAGE)
    try:
        head = os.read(fd, 4096)
        kind = image_type(parts[-1] if parts else "", head)
        if kind is None:
            raise Refused(415, "not an image")
        h.send_response(200)
        h.send_header("Content-Type", kind)
        h.send_header("Content-Length", str(st.st_size))
        h.send_header("Cache-Control", "no-store")
        h.send_header("X-Content-Type-Options", "nosniff")
        h.send_header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox")
        h.end_headers()
        sent = len(head)
        h.wfile.write(head)
        while sent < st.st_size:
            chunk = os.read(fd, min(1 << 20, st.st_size - sent))
            if not chunk:
                break
            h.wfile.write(chunk)
            sent += len(chunk)
    finally:
        os.close(fd)


def listing(path):
    folder = resolve(path)
    names = os.listdir(folder)
    entries = []
    for name in names[:MAX_LIST]:
        try:
            entries.append(describe(folder, name))
        except OSError:
            continue  # gone while listing
    return {"path": relative(folder) if path else "", "entries": entries, "truncated": len(names) > MAX_LIST}


def folders(path, depth=3, most=500):
    """The folders under `path`, for Mover and Copiar: not the hidden ones, nor through links. D8:
    from the home, each stick and its folders too."""
    start = resolve(path)
    out = []
    level = [start]
    if path == "":
        for s in sticks():
            out.append(s["path"])
            level.append(s["path"])
    for _ in range(depth):
        below = []
        for folder in level:
            try:
                found = sorted(e.name for e in os.scandir(folder) if e.is_dir(follow_symlinks=False) and not e.name.startswith("."))
            except OSError:
                continue
            for name in found:
                full = os.path.join(folder, name)
                out.append(relative(full))
                below.append(full)
                if len(out) >= most:
                    return out
        level = below
    return out


def fold(s):
    """Lower case and no accents, to compare as a person would."""
    return "".join(c for c in unicodedata.normalize("NFD", s.lower()) if not unicodedata.combining(c))


def find(query, content):
    """Entries whose name has `query`, and with `content` files whose text has it (the first line
    that does): at most 200, without going into hidden folders (nor so into the trash)."""
    q = fold(query.strip())
    if not q:
        return {"results": [], "truncated": False}
    results, seen, budget = [], 0, 32 * 1024 * 1024
    stack = [HOME]
    while stack:
        folder = stack.pop()
        try:
            entries = sorted(os.scandir(folder), key=lambda e: e.name)
        except OSError:
            continue
        for e in entries:
            seen += 1
            if seen > 20000 or len(results) >= 200:
                return {"results": results, "truncated": True}
            if e.name.startswith("."):
                continue
            is_folder = e.is_dir(follow_symlinks=False)
            rel = relative(e.path)
            if q in fold(e.name):
                results.append({"path": rel, "name": e.name, "folder": is_folder, "kind": kind_of(e.name, is_folder)})
            elif content and not is_folder and e.is_file(follow_symlinks=False) and budget > 0:
                try:
                    size = e.stat(follow_symlinks=False).st_size
                    if size <= 1 << 20:
                        with open(e.path, "rb") as f:
                            text = as_text(f.read())
                        budget -= size
                        line = next((l for l in (text or "").split("\n") if q in fold(l)), None) if text else None
                        if line is not None:
                            results.append({"path": rel, "name": e.name, "folder": False, "kind": "text", "line": line[:200]})
                except OSError:
                    pass
            if is_folder:
                stack.append(e.path)
    return {"results": results, "truncated": False}


# --- Folders: make, rename, move, copy ---------------------------------------------------------------
def make_folder(path, free):
    parts = below(path)
    if not parts:
        raise Refused(409, "EEXIST")
    full = resolve(path, follow=False)
    if free:
        full = os.path.join(os.path.dirname(full), free_name(os.path.dirname(full), parts[-1]))
    os.mkdir(full)
    sync_folder(os.path.dirname(full))
    return {"ok": True, "path": relative(full)}


def check_movable(full):
    if os.path.realpath(full) == HOME or is_place(full):
        raise Refused(409, "place")
    trash = os.path.realpath(TRASH)
    real = os.path.realpath(os.path.dirname(full))
    if real == trash or real.startswith(trash + os.sep) or (trash + os.sep).startswith(os.path.realpath(full) + os.sep):
        raise Refused(400, "trash")


def rename(path, name):
    if not valid_name(name):
        raise Refused(400, "bad name")
    full = resolve(path, follow=False)
    if not below(path):
        raise Refused(409, "place")
    os.lstat(full)
    check_movable(full)
    target = os.path.join(os.path.dirname(full), name)
    if os.path.lexists(target):
        raise Refused(409, "EEXIST")
    os.rename(full, target)
    sync_folder(os.path.dirname(full))
    return {"ok": True, "path": relative(target)}


def into_itself(full, folder):
    """Whether the folder `folder` is `full` or inside it (a folder cannot go into itself)."""
    if os.path.islink(full) or not os.path.isdir(full):
        return False
    real, dest = os.path.realpath(full), os.path.realpath(folder)
    return dest == real or dest.startswith(real + os.sep)


def destination(to):
    folder = resolve(to)
    if not os.path.isdir(folder):
        raise Refused(400, "ENOTDIR")
    trash = os.path.realpath(TRASH)
    if folder == trash or folder.startswith(trash + os.sep):
        raise Refused(400, "trash")
    return folder


def move(path, to, name):
    if not below(path):
        raise Refused(409, "place")
    full = resolve(path, follow=False)
    os.lstat(full)
    check_movable(full)
    folder = destination(to)
    name = name or os.path.basename(full)
    if not valid_name(name):
        raise Refused(400, "bad name")
    if into_itself(full, folder):
        raise Refused(400, "into itself")
    target = os.path.join(folder, name)
    if os.path.lexists(target):
        raise Refused(409, "EEXIST")
    os.rename(full, target)
    sync_folder(os.path.dirname(full))
    sync_folder(folder)
    return {"ok": True, "path": relative(target)}


def copy_entry(src, dst):
    st = os.lstat(src)
    if stat.S_ISLNK(st.st_mode):
        os.symlink(os.readlink(src), dst)
    elif stat.S_ISDIR(st.st_mode):
        os.mkdir(dst, stat.S_IMODE(st.st_mode) | 0o700)
        for e in sorted(os.listdir(src)):
            copy_entry(os.path.join(src, e), os.path.join(dst, e))
    elif stat.S_ISREG(st.st_mode):
        fin = os.open(src, os.O_RDONLY | NOFOLLOW | BINARY)
        try:
            fout = os.open(dst, os.O_WRONLY | os.O_CREAT | os.O_EXCL | NOFOLLOW | BINARY, stat.S_IMODE(st.st_mode))
            try:
                while True:
                    chunk = os.read(fin, 1 << 20)
                    if not chunk:
                        break
                    view = memoryview(chunk)
                    while view:
                        view = view[os.write(fout, view):]
            finally:
                os.close(fout)
        finally:
            os.close(fin)
    else:
        raise Refused(400, "not a file")


def copy(path, to, name):
    if not below(path):
        raise Refused(400, "place")
    full = resolve(path, follow=False)
    os.lstat(full)
    folder = destination(to)
    name = name or os.path.basename(full)
    if not valid_name(name):
        raise Refused(400, "bad name")
    if into_itself(full, folder):
        raise Refused(400, "into itself")
    target = os.path.join(folder, free_name(folder, name))
    copy_entry(full, target)
    if hasattr(os, "sync"):
        os.sync()  # what was copied, on the disk (on Hélix, one commit for all of it)
    return {"ok": True, "path": relative(target)}


def remove_tree(full):
    """Deletes `full` and, if it is a folder, what is in it, never following a link."""
    st = os.lstat(full)
    if stat.S_ISDIR(st.st_mode):
        for e in os.listdir(full):
            remove_tree(os.path.join(full, e))
        os.rmdir(full)
    else:
        os.unlink(full)


# --- The trash (freedesktop.org, Trash 1.0) -----------------------------------------------------------
def trash_dirs():
    files, info = os.path.join(TRASH, "files"), os.path.join(TRASH, "info")
    for folder in (TRASH, files, info):
        if not os.path.isdir(folder):
            os.makedirs(folder, mode=0o700, exist_ok=True)
    return files, info


def trash(path):
    """Into the trash: info/N.trashinfo first, made with O_EXCL (it keeps the name N), then the
    entry renamed to files/N. D8: nothing of a stick (its trash would be another disk's)."""
    if stick_of(path):
        raise Refused(409, "stick trash")
    if not parts_of(path):
        raise Refused(409, "place")
    full = resolve(path, follow=False)
    os.lstat(full)
    check_movable(full)
    files, info = trash_dirs()
    origin = urllib.parse.quote(os.fsencode(full), safe="/")
    when = time.strftime("%Y-%m-%dT%H:%M:%S")
    name = os.path.basename(full)
    dot = name.rfind(".")
    base, ext = (name[:dot], name[dot:]) if dot > 0 else (name, "")
    for n in range(1, 10000):
        candidate = name if n == 1 else f"{base} ({n}){ext}"
        if os.path.lexists(os.path.join(files, candidate)):
            continue
        record = os.path.join(info, candidate + ".trashinfo")
        try:
            fd = os.open(record, os.O_WRONLY | os.O_CREAT | os.O_EXCL | NOFOLLOW | BINARY, 0o600)
        except FileExistsError:
            continue
        break
    else:
        raise Refused(409, "EEXIST")
    try:
        try:
            os.write(fd, f"[Trash Info]\nPath={origin}\nDeletionDate={when}\n".encode("ascii"))
            os.fsync(fd)
        finally:
            os.close(fd)
        os.rename(full, os.path.join(files, candidate))
    except BaseException:
        os.unlink(record)
        raise
    sync_folder(os.path.dirname(full))
    sync_folder(files)
    sync_folder(info)
    return {"ok": True, "name": candidate}


def trash_info(name):
    """(the absolute path it came from, when it was deleted), from its .trashinfo; or (None, None)."""
    try:
        with open(os.path.join(TRASH, "info", name + ".trashinfo"), "rb") as f:
            lines = f.read(65536).decode("utf-8", "replace").splitlines()
    except OSError:
        return None, None
    origin = deleted = None
    group = None
    for line in lines:
        line = line.strip()
        if line.startswith("[") and line.endswith("]"):
            group = line
        elif group == "[Trash Info]" and "=" in line:
            key, _, value = line.partition("=")
            if key.strip() == "Path" and origin is None:
                origin = os.fsdecode(urllib.parse.unquote_to_bytes(value.strip()))
                if not origin.startswith("/") and not os.path.isabs(origin):
                    origin = os.path.join(os.path.dirname(TRASH), origin)  # relative: from where the trash is
                origin = os.path.normpath(origin)
            elif key.strip() == "DeletionDate" and deleted is None:
                deleted = value.strip()
    return origin, deleted


def trash_list():
    files, _ = trash_dirs()
    items = []
    for name in sorted(os.listdir(files)):
        try:
            d = describe(files, name)
        except OSError:
            continue
        origin, deleted = trash_info(name)
        mine = origin is not None and inside(origin)
        d.update(origin=(relative(origin) if mine else origin), inside=mine, deleted=deleted)
        items.append(d)
    return {"items": items}


def trash_name(name):
    if not valid_name(name):
        raise Refused(400, "bad name")
    files, info = trash_dirs()
    full = os.path.join(files, name)
    if not os.path.lexists(full):
        raise Refused(404, "ENOENT")
    return full, os.path.join(info, name + ".trashinfo")


def restore(name):
    """Out of the trash, to where it was: its folders made again if they are gone, and another
    name if its own is taken there. What came from outside the home stays (403)."""
    full, record = trash_name(name)
    origin, _ = trash_info(name)
    if origin is None:
        origin = os.path.join(dict(place_paths())["documents"], name)  # no record: Documentos, as the prototype
    folder = os.path.realpath(os.path.dirname(origin))
    if not inside(folder) or not inside(os.path.normpath(origin)):
        raise Refused(403, "outside")
    os.makedirs(folder, exist_ok=True)
    target = os.path.join(folder, free_name(folder, os.path.basename(origin)))
    os.rename(full, target)
    try:
        os.unlink(record)
    except FileNotFoundError:
        pass
    sync_folder(folder)
    sync_folder(os.path.dirname(record))
    return {"ok": True, "path": relative(target)}


def delete(name):
    full, record = trash_name(name)
    remove_tree(full)
    try:
        os.unlink(record)
    except FileNotFoundError:
        pass
    sync_folder(os.path.dirname(full))
    return {"ok": True}


def empty():
    files, info = trash_dirs()
    removed = 0
    for name in os.listdir(files):
        remove_tree(os.path.join(files, name))
        removed += 1
    for name in os.listdir(info):
        if name.endswith(".trashinfo"):
            os.unlink(os.path.join(info, name))
    try:
        os.unlink(os.path.join(TRASH, "directorysizes"))  # a cache of what was there
    except FileNotFoundError:
        pass
    sync_folder(files)
    return {"ok": True, "removed": removed}


def sticks():
    """D8: the USB sticks there are: their folders in /media that answer (one pulled out does not)."""
    try:
        names = sorted(os.listdir(MEDIA))
    except OSError:
        return []
    return [{"name": n, "path": f"{MEDIA}/{n}"} for n in names if os.path.isdir(os.path.join(MEDIA, n))]


def eject(name):
    """D8: a stick ejected (umount2 of its folder, as `umount` does): what was written is on it, and
    it can be taken out. Only its owner may (the kernel says EPERM to anyone else)."""
    if not valid_name(name) or not os.path.isdir(os.path.join(MEDIA, name)):
        raise Refused(404, "ENOENT")
    try:
        import ctypes
        libc = ctypes.CDLL(None, use_errno=True)
        umount2 = libc.umount2
    except (ImportError, OSError, AttributeError):
        raise Refused(501, "no eject")
    if umount2(os.fsencode(os.path.join(MEDIA, name)), 0) != 0:
        e = ctypes.get_errno()
        raise OSError(e, os.strerror(e))
    return {"ok": True}


def info():
    places = ensure_places()
    trash_dirs()
    return {"real": True, "home": HOME, "user": USER,
            "places": [{"key": key, "name": os.path.basename(full), "path": relative(full)} for key, full in places]}


# --- HTTP ---------------------------------------------------------------------------------------------
def owns(path):
    return path == "/files" or path.startswith("/files/")


def body(h):
    size = int(h.headers.get("Content-Length") or 0)
    if size > MAX_BODY:
        raise Refused(413, "too big")
    data = json.loads(h.rfile.read(size) or b"{}")
    if not isinstance(data, dict):
        raise Refused(400, "bad request")
    return data


def handle(h, method, path, query):
    send = serve_guard.send
    if HOME is None:
        return send(h, 404, {"error": "no real files here"})
    why = serve_guard.refused(h, method)
    if why:
        return send(h, 403, {"error": why})
    q = dict(urllib.parse.parse_qsl(query, keep_blank_values=True))
    try:
        if method == "GET":
            what = {
                "/files/info": lambda: info(),
                "/files/list": lambda: listing(q.get("path", "")),
                "/files/read": lambda: read(q.get("path", "")),
                "/files/trash": lambda: trash_list(),
                "/files/folders": lambda: folders(q.get("path", "")),
                "/files/find": lambda: find(q.get("q", ""), q.get("content") == "1"),
                "/files/media": lambda: {"sticks": sticks()},
            }
            if path == "/files/raw":
                return raw(h, q.get("path", ""))
        elif method == "POST":
            d = body(h)
            what = {
                "/files/write": lambda: write(d.get("path"), d.get("text"), d.get("mode", "replace"), d.get("expect")),
                "/files/mkdir": lambda: make_folder(d.get("path"), bool(d.get("free"))),
                "/files/rename": lambda: rename(d.get("path"), d.get("name")),
                "/files/move": lambda: move(d.get("path"), d.get("to"), d.get("name")),
                "/files/copy": lambda: copy(d.get("path"), d.get("to"), d.get("name")),
                "/files/trash": lambda: trash(d.get("path")),
                "/files/restore": lambda: restore(d.get("name")),
                "/files/delete": lambda: delete(d.get("name")),
                "/files/empty": lambda: empty(),
                "/files/eject": lambda: eject(d.get("name")),
            }
        else:
            what = {}
        if path not in what:
            return send(h, 404, {"error": "no such call"})
        return send(h, 200, what[path]())
    except Refused as r:
        return send(h, r.code, {"error": r.error})
    except OSError as e:
        return send(h, STATUS.get(e.errno, 500), {"error": errno.errorcode.get(e.errno, "EIO")})
    except (ValueError, TypeError, AttributeError):
        return send(h, 400, {"error": "bad request"})

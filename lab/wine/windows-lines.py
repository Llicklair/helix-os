"""The Windows 10 outputs of the cases of kernel/windows-cases.rs (written by
lab/wine/windows-time.ps1), as the lines its `line` writes: kernel/windows10.txt.
    python -I lab/wine/windows-lines.py WORK/out LINES"""
import sys

cases = [
    ["../windows-check.exe", "uno", "dos tres"],
    ["../busybox.exe", "sha256sum", "f.txt"],
    ["../busybox.exe", "sh", "-c", "echo hola | tr a-z A-Z"],
    ["../busybox.exe", "sh", "-c", "seq 1 5 | wc -l"],
    ["../busybox.exe", "ls"],
    ["../busybox.exe", "printf", "%s %d %x\\n", "texto", "42", "255"],
    ["../busybox.exe", "sh", "-c", "mkdir d; echo uno > d/a; cat d/a; rm -r d; echo $?"],
    ["../busybox.exe", "expr", "6", "+", "36"],
    ["../busybox.exe", "sh", "-c", "x=$(echo dentro); echo fuera: $x"],
    ["../busybox.exe", "wc", "-c", "f.txt"],
    ["../busybox.exe", "sh", "-c", "for i in 1 2 3; do echo $i; done | sort -r"],
    ["../busybox.exe", "cat", "nada"],
]


def esc(b):
    return "".join(chr(c) if 0x20 <= c < 0x7F and c not in (0x22, 0x5C) else "\\x%02x" % c for c in b)


out, dest = sys.argv[1], sys.argv[2]
lines = []
for n, argv in enumerate(cases, 1):
    so = open(f"{out}/{n}.txt", "rb").read()
    se = open(f"{out}/{n}.err", "rb").read()
    code = int(open(f"{out}/{n}.code").read().strip())
    args = "".join(' "' + esc(a.encode()) + '"' for a in argv)
    lines.append(f'HELIX-WIN {n}{args}: exit {code}; stdout "{esc(so)}"; stderr "{esc(se)}"')
open(dest, "w", encoding="ascii", newline="\n").write("\n".join(lines) + "\n")
print("\n".join(lines))

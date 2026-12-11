#!/usr/bin/env python3
"""ndiskpi's layouts of NDIS 6 (docs/nucleo.md, hito N17): generated, not written by hand.

    layout.py fetch            # the definitions, from Microsoft's documentation, into ndis6.h
    layout.py generate CLANG INCLUDE   # ndis6.h compiled for x86-64 Windows: src/layout.rs

The structures of NDIS 6 are in no open header (mingw-w64's and ReactOS's ndis.h stop at NDIS 5).
Microsoft's documentation of the WDK shows each one's definition, on a page published under
CC-BY-4.0: `fetch` takes each definition from its page as it is, and keeps them, with where each
came from, in ndis6.h. `generate` compiles ndis6.h, over the NT types it builds on (wdm.h of
mingw-w64, the pinned package of layout.sh), with clang for x86_64-w64-windows-gnu, and writes the
offset of each member and the size of each structure in src/layout.rs: what NetKVM was compiled
with, as Windows lays it out.
"""
import html
import os
import re
import subprocess
import sys
import tempfile
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
DOCS = "https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/"

# Each structure ndiskpi reads or fills: the page that shows its definition, and its tag.
SOURCES = [
    ("objectheader/ns-objectheader-ndis_object_header", "_NDIS_OBJECT_HEADER"),
    ("nbl/ns-nbl-net_buffer_data", "_NET_BUFFER_DATA"),
    ("nbl/ns-nbl-net_buffer_header", "_NET_BUFFER_HEADER"),
    ("nbl/ns-nbl-net_buffer_shared_memory", "_NET_BUFFER_SHARED_MEMORY"),
    ("nbl/ns-nbl-net_buffer", "_NET_BUFFER"),
    ("nbl/ns-nbl-net_buffer_list_data", "_NET_BUFFER_LIST_DATA"),
    ("nbl/ns-nbl-net_buffer_list_header", "_NET_BUFFER_LIST_HEADER"),
    ("nbl/ns-nbl-net_buffer_list_context", "_NET_BUFFER_LIST_CONTEXT"),
    ("nbl/ns-nbl-net_buffer_list", "_NET_BUFFER_LIST"),
    ("nblapi/ns-nblapi-net_buffer_list_pool_parameters", "_NET_BUFFER_LIST_POOL_PARAMETERS"),
    ("ndis/ns-ndis-_ndis_miniport_driver_characteristics", "_NDIS_MINIPORT_DRIVER_CHARACTERISTICS"),
    ("ntddndis/ns-ntddndis-_ndis_port_authentication_parameters", "_NDIS_PORT_AUTHENTICATION_PARAMETERS"),
    ("ntddndis/ns-ntddndis-_ndis_pci_device_custom_properties", "_NDIS_PCI_DEVICE_CUSTOM_PROPERTIES"),
    ("ndis/ns-ndis-_ndis_miniport_init_parameters", "_NDIS_MINIPORT_INIT_PARAMETERS"),
    ("ndis/ns-ndis-_ndis_miniport_adapter_registration_attributes", "_NDIS_MINIPORT_ADAPTER_REGISTRATION_ATTRIBUTES"),
    ("miniportgeneralattributes/ns-miniportgeneralattributes-ndis_miniport_adapter_general_attributes",
     "_NDIS_MINIPORT_ADAPTER_GENERAL_ATTRIBUTES"),
    ("ndis/ns-ndis-_ndis_miniport_interrupt_characteristics", "_NDIS_MINIPORT_INTERRUPT_CHARACTERISTICS"),
    ("ndis/nf-ndis-ndismregisterscattergatherdma", "_NDIS_SG_DMA_DESCRIPTION"),
    ("oidrequest/ns-oidrequest-ndis_oid_request", "_NDIS_OID_REQUEST"),
    ("ndis/ns-ndis-_ndis_restart_general_attributes", "_NDIS_RESTART_GENERAL_ATTRIBUTES"),
    ("ndis/ns-ndis-_ndis_restart_attributes", "_NDIS_RESTART_ATTRIBUTES"),
    ("ndis/ns-ndis-_ndis_miniport_restart_parameters", "_NDIS_MINIPORT_RESTART_PARAMETERS"),
    ("ndis/ns-ndis-_ndis_miniport_pause_parameters", "_NDIS_MINIPORT_PAUSE_PARAMETERS"),
    ("ndis/ns-ndis-_ndis_configuration_object", "_NDIS_CONFIGURATION_OBJECT"),
    ("configurationparameter/ne-configurationparameter-ndis_parameter_type", "_NDIS_PARAMETER_TYPE"),
    ("configurationparameter/ns-configurationparameter-ndis_configuration_parameter", "_NDIS_CONFIGURATION_PARAMETER"),
    ("ndis/ns-ndis-_ndis_status_indication", "_NDIS_STATUS_INDICATION"),
    ("ntddndis/ns-ntddndis-_ndis_link_state", "_NDIS_LINK_STATE"),
    ("ndis/ns-ndis-_ndis_protocol_driver_characteristics", "_NDIS_PROTOCOL_DRIVER_CHARACTERISTICS"),
    ("ndis/ns-ndis-_ndis_device_object_attributes", "_NDIS_DEVICE_OBJECT_ATTRIBUTES"),
]


def definition(page, tag):
    """The definition of `tag` as the page shows it: the code block with `typedef struct TAG {` (or
    `union`, or `enum`)."""
    url = DOCS + page
    request = urllib.request.Request(url, headers={"User-Agent": "ndiskpi-layout"})
    text = urllib.request.urlopen(request, timeout=60).read().decode("utf-8")
    for block in re.findall(r"<code[^>]*>(.*?)</code>", text, re.S):
        code = html.unescape(re.sub(r"<[^>]+>", "", block))
        start = re.search(r"typedef\s+(struct|union|enum)\s+" + re.escape(tag) + r"\s*\{", code)
        if start:
            # To the end of the typedef: the brace that closes the first, and its names.
            depth = 0
            for i in range(start.end() - 1, len(code)):
                depth += {"{": 1, "}": -1}.get(code[i], 0)
                if depth == 0:
                    end = code.index(";", i)
                    return url, code[start.start():end + 1].replace("\r", "")
    raise SystemExit(f"{url}: no definition of {tag}")


def fetch():
    out = [
        "/* The structures of NDIS 6 that ndiskpi reads or fills, each as Microsoft's documentation of",
        " * the WDK shows it (learn.microsoft.com, under CC-BY-4.0: (c) Microsoft Corporation), taken",
        " * as it is by layout.py fetch, with the page each came from. Not used as C: layout.py",
        " * generate compiles it only to know the offsets (src/layout.rs). */",
        "",
    ]
    for page, tag in SOURCES:
        url, code = definition(page, tag)
        out += [f"/* {url} */", code, ""]
        print(f"{tag}: {len(code.splitlines())} lines", file=sys.stderr)
    with open(os.path.join(HERE, "ndis6.h"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out))


# Where a page shows a definition that is not the one in the WDK, and how layout.py mends it: each
# (tag, as the page has it, as the WDK has it, why). If a page changes, `generate` stops.
#
# The pages of NET_BUFFER_LIST, NET_BUFFER and NET_BUFFER_LIST_CONTEXT leave out that the WDK
# aligns their reserved arrays (and the context's data) to MEMORY_ALLOCATION_ALIGNMENT, 16 bytes
# on x86-64 (`DECLSPEC_ALIGN`). In NET_BUFFER_LIST that moves everything after NdisPoolHandle by 8:
# NetKVM writes a list's SourceHandle at 0x78 (netkvm.sys, 0x14001b40a), not at 0x70 where the
# page's definition puts it. src/tests.rs checks the offsets NetKVM uses.
ALIGNED = "the page leaves out its DECLSPEC_ALIGN(MEMORY_ALLOCATION_ALIGNMENT), 16 bytes on x86-64"
FIXES = [
    ("_NET_BUFFER_LIST", "  PVOID                   NdisReserved[2];", "  _Alignas(16) PVOID      NdisReserved[2];", ALIGNED),
    ("_NET_BUFFER_LIST", "  PVOID                   ProtocolReserved[4];", "  _Alignas(16) PVOID      ProtocolReserved[4];",
     ALIGNED),
    ("_NET_BUFFER_LIST", "  PVOID                   MiniportReserved[2];", "  _Alignas(16) PVOID      MiniportReserved[2];",
     ALIGNED),
    ("_NET_BUFFER", "  PVOID            NdisReserved[2];", "  _Alignas(16) PVOID NdisReserved[2];", ALIGNED),
    ("_NET_BUFFER", "  PVOID            ProtocolReserved[6];", "  _Alignas(16) PVOID ProtocolReserved[6];", ALIGNED),
    ("_NET_BUFFER", "  PVOID            MiniportReserved[4];", "  _Alignas(16) PVOID MiniportReserved[4];", ALIGNED),
    ("_NET_BUFFER_LIST_CONTEXT", "  UCHAR                   ContextData[];", "  _Alignas(16) UCHAR      ContextData[];",
     ALIGNED),
    ("_NDIS_OID_REQUEST", "  _REQUEST_DATA            _REQUEST_DATA;\n", "",
     "the page shows the tag of the union DATA (`union _REQUEST_DATA {`) as a member of its own"),
    ("_NDIS_OID_REQUEST", "UCHAR                    *NdisReserved[NDIS_OID_REQUEST_NDIS_RESERVED_SIZE  sizeof(PVOID)];",
     "UCHAR                    NdisReserved[NDIS_OID_REQUEST_NDIS_RESERVED_SIZE * sizeof(PVOID)];",
     "the page moves the `*` of its length (a number of bytes) before its name"),
    ("_NDIS_OID_REQUEST", "UCHAR                    *MiniportReserved[2  sizeof(PVOID)];",
     "UCHAR                    MiniportReserved[2 * sizeof(PVOID)];", "the same"),
    ("_NDIS_OID_REQUEST", "UCHAR                    *SourceReserved[2  sizeof(PVOID)];",
     "UCHAR                    SourceReserved[2 * sizeof(PVOID)];", "the same"),
]

# What the definitions use and neither they nor the NT headers of mingw-w64 define (its ndis.h is
# NDIS 5's, and does not compile with its own ntddndis.h). Handles, a string, an enum (4 bytes in
# Windows's ABI), and two numbers; the handlers (each a pointer to a function) are found by
# `generate` itself.
PRELUDE = """
typedef unsigned int UINT;
typedef PVOID NDIS_HANDLE, *PNDIS_HANDLE;
typedef UNICODE_STRING NDIS_STRING, *PNDIS_STRING;
typedef struct _BINARY_DATA { USHORT Length; PVOID Buffer; } BINARY_DATA;
typedef INTERFACE_TYPE NDIS_INTERFACE_TYPE;
typedef ULONG NDIS_INTERRUPT_TYPE;
typedef PCM_PARTIAL_RESOURCE_LIST PNDIS_RESOURCE_LIST;
/* NDIS 6.30's, in ntddndis.h past 6.20: a pointer, and two numbers of a NIC switch. */
typedef struct _NDIS_PM_CAPABILITIES *PNDIS_PM_CAPABILITIES;
typedef ULONG NDIS_NIC_SWITCH_ID, NDIS_NIC_SWITCH_VPORT_ID;
/* NET_BUFFER's own definition shows this union, as its DataLength and stDataLength. */
typedef union _NET_BUFFER_DATA_LENGTH { ULONG DataLength; SIZE_T stDataLength; } NET_BUFFER_DATA_LENGTH;
/* ndis.h's, documented with NDIS_OID_REQUEST: the pointers of NdisReserved. */
#define NDIS_OID_REQUEST_NDIS_RESERVED_SIZE 16
/* The entries of NetBufferListInfo: the enum of its page names more than 40, some twice, and
 * NetBufferListInfo is the last member, so its length moves nothing else. ndiskpi gives each list
 * room for 64 (each NET_BUFFER_LIST is ndiskpi's own). */
#define MaxNetBufferListInfo 64
"""

# The NT structures (wdm.h of mingw-w64) that ndiskpi reads or fills, with the NDIS ones.
NT = ["MDL", "SCATTER_GATHER_ELEMENT", "SCATTER_GATHER_LIST", "CM_PARTIAL_RESOURCE_DESCRIPTOR",
      "CM_PARTIAL_RESOURCE_LIST", "IO_INTERRUPT_MESSAGE_INFO_ENTRY", "IO_INTERRUPT_MESSAGE_INFO",
      "UNICODE_STRING", "DRIVER_OBJECT", "PROCESSOR_NUMBER", "GROUP_AFFINITY", "LIST_ENTRY",
      "KDPC", "KEVENT", "KMUTEX", "DISPATCHER_HEADER", "RTL_BITMAP"]
# Where the tag is not the name with `_` before it.
TAGS = {"KMUTEX": "_KMUTANT"}

HANDLER = re.compile(r"(HANDLER(_EX)?|_UNLOAD)$")
LINE = re.compile(r"^\s*(\d+)(?::\d+-\d+)? \|( *)(.*)$")


def snake(name):
    return re.sub(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])", "_", name).upper()


def mended(text):
    for tag, old, new, _why in FIXES:
        start = text.index(f"typedef struct {tag} {{")
        end = text.index("}", text.index(f"}} {tag[1:]}", start))
        part = text[start:end]
        if part.count(old) != 1:
            raise SystemExit(f"ndis6.h: {tag} no longer has {old.strip()!r}: look at its page again")
        text = text[:start] + part.replace(old, new) + text[end:]
    return text


def open_mingw(include):
    """The text of mingw-w64's NDIS header for programs, to know which structures it has too."""
    with open(os.path.join(include, "ntddndis.h"), encoding="utf-8", errors="replace") as f:
        return f.read()


def compile_layouts(clang, include, source):
    """clang's dump of every record's layout for `source`, adding a handler type each time clang
    does not know one, until it compiles."""
    handlers = []
    while True:
        code = "#include <ntdef.h>\n#include <wdm.h>\n#include <ntddndis.h>\n#include <ifdef.h>\n"
        code += "".join(f"typedef void *{h};\n" for h in handlers) + PRELUDE + source
        with tempfile.NamedTemporaryFile("w", suffix=".c", delete=False) as f:
            f.write(code)
        # Windows 10's (NetKVM's w10 build), and NDIS 6.20: with 6.30, ntddndis.h needs Winsock's
        # headers, which do not go with the kernel's.
        r = subprocess.run([clang, "-target", "x86_64-w64-windows-gnu", "-D_WIN32_WINNT=0x0A00", "-DNTDDI_VERSION=0x0A000000", "-DUM_NDIS620",
                            "-nostdlibinc", "-isystem", include,
                            "-isystem", os.path.join(include, "ddk"), "-std=c11", "-fsyntax-only", "-Xclang",
                            "-fdump-record-layouts", f.name], capture_output=True, text=True)
        os.unlink(f.name)
        unknown = re.findall(r"unknown type name '([A-Z_0-9]+)'", r.stderr)
        new = sorted({u for u in unknown if HANDLER.search(u)} - set(handlers))
        if r.returncode == 0:
            return r.stdout
        if not new:
            raise SystemExit("clang:\n" + "\n".join(r.stderr.splitlines()[:20]))
        handlers += new


def records(dump):
    """Each record clang laid out: its name, then (path, offset) of its members, and its size. The
    members of a union or structure written inside it are its own (a named one is a step of the
    path, an anonymous one is not); a member of a type of its own is one member."""
    out = {}
    lines = dump.splitlines()
    i = 0
    while i < len(lines):
        m = LINE.match(lines[i])
        if not m or m.group(2) != " " or not re.match(r"(struct|union) \w+$", m.group(3)):
            i += 1
            continue
        name = m.group(3).split()[1]
        members, path, skip_deeper = [], [], None
        i += 1
        while i < len(lines) and "[sizeof=" not in lines[i]:
            m = LINE.match(lines[i])
            i += 1
            if not m:
                continue
            depth = (len(m.group(2)) - 1) // 2  # "| " and two spaces a level
            if skip_deeper is not None and depth > skip_deeper:
                continue
            skip_deeper = None
            del path[depth - 1:]
            text = m.group(3).strip()
            inline = re.match(r"(struct|union) \S+::\((unnamed|anonymous) at [^)]*\)\s*(\w*)$", text)
            if inline:
                path.append(inline.group(3))  # "" if anonymous
                if inline.group(3):
                    members.append(("_".join(snake(p) for p in path if p), int(m.group(1))))
                continue
            if ":" in lines[i - 1].split("|")[0]:
                path.append("")
                continue  # a bit field: not a place of its own
            member = text.split()[-1]
            path.append(member)
            members.append(("_".join(snake(p) for p in path if p), int(m.group(1))))
            if re.match(r"(struct|union) ", text):
                skip_deeper = depth  # a type of its own: its members are its
        size = int(re.search(r"\[sizeof=(\d+)", lines[i]).group(1)) if i < len(lines) else 0
        out.setdefault(name, (members, size))
        i += 1
    return out


# The names ndis6.h defines get this before them while compiling, so that they do not meet
# mingw-w64's own definitions of some (ntddndis.h has NDIS_OBJECT_HEADER, for one): where both
# have one, the two layouts must be the same.
OURS = "H6_"


def generate(clang, include):
    with open(os.path.join(HERE, "ndis6.h"), encoding="utf-8") as f:
        source = mended(f.read())
    kinds = {tag.lstrip("_"): re.search(r"typedef\s+(struct|union|enum)\s+" + tag + r"\b", source).group(1)
             for _page, tag in SOURCES}
    for name in sorted(kinds, key=len, reverse=True):
        source = re.sub(r"\b(_?P?)" + name + r"\b", lambda m: m.group(1) + OURS + name, source)
    # Each is named before any is defined, as the WDK's headers do: they point at one another.
    ahead = "".join(f"typedef {kind} _{OURS}{n} {OURS}{n}, *P{OURS}{n};\n" for n, kind in kinds.items() if kind != "enum")
    names = [n for n, kind in kinds.items() if kind != "enum"]
    used = [OURS + n for n in names] + NT
    used += [n for n in names if re.search(r"\}\s*" + n + r"\s*[,;]", open_mingw(include))]
    source = ahead + source + "\nunsigned long long used[] = {\n" + "".join(f"  sizeof({n}),\n" for n in used) + "};\n"
    laid = records(compile_layouts(clang, include, source))
    for n in names:
        if f"_{n}" in laid and laid[f"_{n}"] != laid[f"_{OURS}{n}"]:
            raise SystemExit(f"{n}: Microsoft's page and mingw-w64 lay it out differently:\n"
                             f"{laid[f'_{OURS}{n}']}\n{laid[f'_{n}']}")
    agree = [n for n in names if f"_{n}" in laid]
    print(f"the same in mingw-w64: {', '.join(agree)}", file=sys.stderr)
    laid = {k.replace(OURS, ""): v for k, v in laid.items() if k.startswith(f"_{OURS}")} | {
        k: v for k, v in laid.items() if k.lstrip("_") in NT or k in TAGS.values()}
    names += NT
    out = [
        "//! The structures of NDIS 6 (and of NT under them) that a Windows driver and ndiskpi share, as",
        "//! Windows lays them out on x86-64: generated by layout.py from ndis6.h, the definitions of",
        "//! Microsoft's documentation (CC-BY-4.0), and mingw-w64's wdm.h (docs/nucleo.md, hito N17). Not",
        "//! to be edited: made again from there.",
        "#![allow(dead_code)]",
    ]
    for n in names:
        tag = next((t for t in (f"_{n}", n, TAGS.get(n)) if t in laid), None)
        if tag is None:
            raise SystemExit(f"clang laid out no {n}")
        members, size = laid[tag]
        out += ["", f"pub mod {n.lower()} {{", f"    pub const SIZE: usize = {size};"]
        seen = set()
        for path, offset in members:
            if path == "SIZE":
                path = "SIZE_FIELD"  # a member called Size (MDL's): SIZE is the structure's
            if path and path not in seen:
                seen.add(path)
                out.append(f"    pub const {path}: usize = {offset};")
        out.append("}")
    with open(os.path.join(HERE, "src", "layout.rs"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out) + "\n")
    print(f"src/layout.rs: {len(names)} structures", file=sys.stderr)


if __name__ == "__main__":
    if sys.argv[1:2] == ["fetch"]:
        fetch()
    elif sys.argv[1:2] == ["generate"] and len(sys.argv) == 4:
        generate(sys.argv[2], sys.argv[3])
    else:
        print(__doc__)
        sys.exit(2)

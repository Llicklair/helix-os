"""Exports DongTing's encoded datasets (npz/*.npz, object arrays) to plain text without
executing arbitrary pickle code: only numpy's own reconstruction classes are allowed,
anything else raises.

    python -I npz_export.py <npz.zip> <member> <out dir>

Writes train.txt, calibration.txt, normal.txt and attack.txt, one trace per line
(space-separated syscall numbers, x86_64). The layout of the four lists, [train normal,
validation normal, test normal, attacks], was checked against ADFA-LD, whose raw traces
are known (docs/fase1.md, gate 1a').
"""

import io
import os
import pickle
import struct
import sys
import zipfile

import numpy as np

ALLOWED = {
    ("numpy", "dtype"),
    ("numpy", "ndarray"),
    ("numpy.core.multiarray", "_reconstruct"),
}
SPLITS = ["train", "calibration", "normal", "attack"]


class Restricted(pickle.Unpickler):
    def find_class(self, module, name):
        if (module, name) not in ALLOWED:
            raise pickle.UnpicklingError(f"refusing {module}.{name}")
        if module == "numpy.core.multiarray":
            return np.core.multiarray._reconstruct
        return getattr(np, name)


def load(zip_path, member):
    outer = zipfile.ZipFile(zip_path)
    inner = zipfile.ZipFile(io.BytesIO(outer.read(member)))
    raw = inner.read("arr_0.npy")
    major = raw[6]
    hlen = struct.unpack("<H", raw[8:10])[0] if major == 1 else struct.unpack("<I", raw[8:12])[0]
    return Restricted(io.BytesIO(raw[(10 if major == 1 else 12) + hlen :])).load()


def main():
    zip_path, member, out = sys.argv[1:4]
    data = load(zip_path, member)
    if len(data) != len(SPLITS):
        raise SystemExit(f"expected {len(SPLITS)} lists, got {len(data)}")
    os.makedirs(out, exist_ok=True)
    for name, part in zip(SPLITS, data):
        with open(os.path.join(out, f"{name}.txt"), "w", newline="\n") as f:
            for seq in part:
                f.write(" ".join(str(int(v)) for v in np.asarray(seq).ravel()) + "\n")
        print(f"{name}: {len(part)} traces")


if __name__ == "__main__":
    main()

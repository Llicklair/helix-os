#!/usr/bin/env bash
# ampliacion.md, A3: the test archive of kernel/a3.sh, made once in a plain Ubuntu 24.04 container
# (Linux as a tool of the development machine) and kept in kernel/out/a3 (kernel/run.sh runs it
# with ONLY=A3 when it is not there):
# - a key of its own, made here with gpg (key.gpg, the public keyring helix-get checks with);
# - Ubuntu's hello (2.10-3build1, its SHA-256 fixed) packaged again with a dependency: libsaludo1,
#   a small library made here with gcc, which patchelf adds to hello (DT_NEEDED), so that hello
#   does not start without it. hello in zstd, as Ubuntu's; libsaludo1 in gzip;
# - three copies of the archive: bueno (good), firma-mala (a byte of InRelease's signed text
#   changed) and deb-malo (a byte of hello's .deb changed, with the good index);
# - linux-hello.txt: what hello says on Linux, with its library; and hashes.txt, the SHA-256 of
#   hello and of the library as they are installed.
#   MSYS_NO_PATHCONV=1 docker run --rm -v "$PWD/kernel/out:/out" -v "$PWD/kernel:/k:ro" ubuntu:24.04 bash /k/a3-archive.sh
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
HELLO=hello_2.10-3build1_amd64.deb
HELLO_SHA256=e68cf4365b7aa9c4e2af4af6eee1710d6f967059b7b4af62786e8870d7366333
apt-get update -q > /dev/null
apt-get install -y -q --no-install-recommends gnupg gpgv gcc libc6-dev patchelf python3-minimal ca-certificates > /dev/null 2>&1
W=/tmp/a3 && rm -rf "$W" && mkdir -p "$W" && cd "$W"
apt-get download hello=2.10-3build1 > /dev/null 2>&1
echo "$HELLO_SHA256  $HELLO" | sha256sum -c --quiet -

# The library, and its package.
mkdir -p lib/DEBIAN lib/usr/lib/x86_64-linux-gnu
cat > saludo.c << 'EOF'
/* A3's test library (docs/ampliacion.md): hello needs it to start. */
int helix_saludo(void) { return 1; }
EOF
gcc -O2 -shared -fPIC -Wl,-soname,libsaludo.so.1 -o lib/usr/lib/x86_64-linux-gnu/libsaludo.so.1.0.0 saludo.c
ln -s libsaludo.so.1.0.0 lib/usr/lib/x86_64-linux-gnu/libsaludo.so.1
cat > lib/DEBIAN/control << 'EOF'
Package: libsaludo1
Source: libsaludo
Version: 1.0-1
Architecture: amd64
Maintainer: Helix A3 test <a3@helix.invalid>
Depends: libc6 (>= 2.34)
Multi-Arch: same
Section: libs
Priority: optional
Description: small library for A3's test of helix-get
 A function that says 1. GNU hello is packaged again to need it.
EOF
dpkg-deb --root-owner-group -Zgzip -b lib libsaludo1_1.0-1_amd64.deb > /dev/null

# hello, again, with the library.
dpkg-deb -R "$HELLO" h
patchelf --add-needed libsaludo.so.1 h/usr/bin/hello
sed -i 's/^Version: .*/Version: 2.10-3build1helix1/; s/^Depends: .*/Depends: libc6 (>= 2.38), libsaludo1 (>= 1.0)/' h/DEBIAN/control
(cd h && find usr -type f -exec md5sum {} + > DEBIAN/md5sums)
dpkg-deb --root-owner-group -Zzstd -b h hello_2.10-3build1helix1_amd64.deb > /dev/null

# What hello says on Linux, with its library and without it.
dpkg-deb -x hello_2.10-3build1helix1_amd64.deb root && dpkg-deb -x libsaludo1_1.0-1_amd64.deb root
LD_LIBRARY_PATH=$W/root/usr/lib/x86_64-linux-gnu root/usr/bin/hello > linux-hello.txt
if root/usr/bin/hello > /dev/null 2>&1; then
  echo "[a3] hello started without its library" >&2
  exit 1
fi
printf 'hello %s\nlibsaludo %s\n' "$(sha256sum < root/usr/bin/hello | cut -d' ' -f1)" \
  "$(sha256sum < root/usr/lib/x86_64-linux-gnu/libsaludo.so.1.0.0 | cut -d' ' -f1)" > hashes.txt

# The key, and the good archive.
export GNUPGHOME=$W/gnupg && mkdir -m 700 "$GNUPGHOME"
gpg --batch -q --passphrase '' --quick-gen-key 'Helix A3 test archive <a3@helix.invalid>' rsa3072 sign never 2> /dev/null
gpg --batch -q --export > key.gpg
A=$W/archive/bueno
mkdir -p "$A/pool/main/h/hello" "$A/pool/main/libs/libsaludo" "$A/dists/noble/main/binary-amd64"
cp hello_2.10-3build1helix1_amd64.deb "$A/pool/main/h/hello/"
cp libsaludo1_1.0-1_amd64.deb "$A/pool/main/libs/libsaludo/"
P=$A/dists/noble/main/binary-amd64/Packages
: > "$P"
for deb in pool/main/h/hello/hello_2.10-3build1helix1_amd64.deb pool/main/libs/libsaludo/libsaludo1_1.0-1_amd64.deb; do
  dpkg-deb -f "$A/$deb" >> "$P"
  printf 'Filename: %s\nSize: %s\nSHA256: %s\n\n' "$deb" "$(stat -c %s "$A/$deb")" "$(sha256sum < "$A/$deb" | cut -d' ' -f1)" >> "$P"
done
gzip -9 -n -k "$P"
{
  printf 'Origin: Helix\nLabel: Helix A3\nSuite: noble\nCodename: noble\nDate: %s\nArchitectures: amd64\nComponents: main\n' "$(date -Ru)"
  printf 'Description: the test archive of A3 (docs/ampliacion.md)\nSHA256:\n'
  for f in main/binary-amd64/Packages main/binary-amd64/Packages.gz; do
    printf ' %s %16s %s\n' "$(sha256sum < "$A/dists/noble/$f" | cut -d' ' -f1)" "$(stat -c %s "$A/dists/noble/$f")" "$f"
  done
} > "$A/dists/noble/Release"
gpg --batch -q --yes --digest-algo SHA256 --clearsign -o "$A/dists/noble/InRelease" "$A/dists/noble/Release"
gpgv --keyring "$W/key.gpg" "$A/dists/noble/InRelease" 2> /dev/null

# A3.2: a byte of InRelease's signed text changed; A3.3: a byte of hello's package changed.
cp -r "$A" "$W/archive/firma-mala"
sed -i 's/^Label: Helix A3$/Label: Helix B3/' "$W/archive/firma-mala/dists/noble/InRelease"
cp -r "$A" "$W/archive/deb-malo"
python3 - "$W/archive/deb-malo/pool/main/h/hello/hello_2.10-3build1helix1_amd64.deb" << 'EOF'
import sys
d = bytearray(open(sys.argv[1], "rb").read())
d[len(d) // 2] ^= 0x20
open(sys.argv[1], "wb").write(d)
EOF
if gpgv --keyring "$W/key.gpg" "$W/archive/firma-mala/dists/noble/InRelease" 2> /dev/null; then
  echo "[a3] the changed InRelease still checks" >&2
  exit 1
fi
cp key.gpg "$W/archive/key.gpg"
rm -rf /out/a3 && mkdir -p /out/a3
cp -r "$W/archive" key.gpg linux-hello.txt hashes.txt /out/a3/
echo "[a3] the test archive: hello says $(cat linux-hello.txt) on Linux; $(tr '\n' ' ' < hashes.txt)"

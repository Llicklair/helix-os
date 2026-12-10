#!/usr/bin/env bash
# ndiskpi's src/layout.rs (docs/nucleo.md, hito N17): the structures of NDIS 6 a Windows driver and
# ndiskpi share, as Windows lays them out on x86-64. ndis6.h holds their definitions, as
# Microsoft's documentation shows them (layout.py fetch, which needs the network); this compiles
# them over mingw-w64's NT headers, from Ubuntu 24.04's package with its SHA-256 fixed here (11.0.1), with
# clang, in a container:
#   bash kernel/ndiskpi/layout.sh
set -euo pipefail
cd "$(dirname "$0")"
HERE=$(pwd -W 2> /dev/null || pwd)
MSYS_NO_PATHCONV=1 docker run --rm --platform linux/amd64 -v "$HERE:/l" ubuntu:24.04 bash -c '
set -euo pipefail
apt-get update -qq > /dev/null
apt-get install -y -qq clang python3 > /dev/null
cd /tmp
# The headers themselves (mingw-w64-x86-64-dev only links to them).
apt-get download -qq mingw-w64-common > /dev/null
echo "4a42fd30fbc3838c58c929d8a4882682fc12408bb7a0e6cafa913c0f0a57c187  mingw-w64-common_11.0.1-3build1_all.deb" > sums
sha256sum -c sums
dpkg-deb -x mingw-w64-common_11.0.1-3build1_all.deb m
python3 /l/layout.py generate clang /tmp/m/usr/share/mingw-w64/include
'
echo "[ndiskpi] src/layout.rs: $(grep -c '^pub mod' src/layout.rs) structures, $(grep -c 'pub const' src/layout.rs) constants"

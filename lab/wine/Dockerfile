FROM ubuntu:24.04
# Hito N9's research and hito N10's prefix: Ubuntu 24.04's Wine, at the version the disk takes.
# W2 (docs/ampliacion.md): and Wine's fonts (fonts-wine, only a recommendation of libwine's:
# without it the title bars' buttons have no Marlett), and Python for its research and its test on
# the host (kernel/w2-host.sh).
RUN apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
  wine64=9.0~repack-4build3 libwine=9.0~repack-4build3 fonts-wine=9.0~repack-4build3 strace ca-certificates python3

FROM ubuntu:24.04
# Hito N9's research and hito N10's prefix: Ubuntu 24.04's Wine, at the version the disk takes.
RUN apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
  wine64=9.0~repack-4build3 libwine=9.0~repack-4build3 strace ca-certificates

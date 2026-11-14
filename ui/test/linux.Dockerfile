# F1 and T1 (docs/ampliacion.md): an Ubuntu 24.04 to run ui/serve.py as on Hélix, as a person
# without privileges: `ana` (1001), whose shell is BusyBox's sh, as Hélix's /bin/sh. Built by
# ui/test/linux.py the first time it is needed (image helix-ui-linux-test).
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends python3 busybox && rm -rf /var/lib/apt/lists/*
RUN ln -s /bin/busybox /usr/local/bin/sh && useradd -m -u 1001 -s /usr/local/bin/sh -c "Ana" ana

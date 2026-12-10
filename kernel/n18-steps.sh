#!/bin/sh
# Hito N18 (docs/nucleo.md): the steps of the test, the same on Hélix (from its boot test, one step
# at a time) and on Linux (N18.7), with BusyBox's sh. Two cards, each on its own QEMU user network:
# the RTL8139 on 10.0.2.0/24 and the virtio-net on 10.0.3.0/24; the machine outside (the builder
# container, kernel/n18.sh) is 10.0.2.2 on one and 10.0.3.2 on the other, with the same HTTP
# server on port 8000. A packet leaves by the card of its destination's subnet, so BusyBox's wget
# (Ubuntu's, a program of Linux) goes by the RTL8139 and curl.exe (curl.se's, a program of
# Windows, on Wine) by the virtio-net. Each line that starts with "N18 " is compared between the
# two systems; "N18-MEASURED" lines are times, "N18-HELIX" lines are about Hélix's law, and
# "N18-STDERR" lines what a program said on its standard error: none of those are.
#   sh n18-steps.sh wine     Wine's session (its server kept up) and curl.exe's version
#   sh n18-steps.sh each [LABEL]   the two downloads, one after the other (LABEL: what its lines
#                                  say, the step's name by default)
#   sh n18-steps.sh both [LABEL]   the two downloads at once
#   sh n18-steps.sh windows        curl.exe's download alone (N18.5: the boot whose other driver
#                                  was changed on the disk)
#   sh n18-steps.sh law      both programs to port 25 outside, and curl.exe reading /etc/shadow
#   sh n18-steps.sh end      Wine's server stops
export PATH=/usr/bin:/bin
export HOME=/wine WINEPREFIX=/wine/pfx WINEDEBUG=-all
WINE=/usr/lib/wine/wine64
CURL=/usr/share/helix/n18/curl.exe
LINUX_URL=http://10.0.2.2:8000/file64
WINDOWS_URL=http://10.0.3.2:8000/file64
cat() { busybox cat "$@"; }
sed() { busybox sed "$@"; }
sleep() { busybox sleep "$@"; }
tr() { busybox tr "$@"; }

# Seconds since boot, to the hundredth.
now() {
  busybox cut -d' ' -f1 /proc/uptime
}

stderr() {
  sed "s/^/N18-STDERR $1: /" "$2"
}

# wget's download by the RTL8139: its SHA-256, and its start and end in /tmp/n18-wget.times. By
# its path: BusyBox's sh runs `busybox wget` as /proc/self/exe, which Hélix names after the shell
# (`sh`, AGENTS.md); /usr/bin/busybox is a program of its own to the immune system (N18.4).
linux_download() {
  start=$(now)
  sum=$( { /usr/bin/busybox wget -q -O - "$LINUX_URL" 2> /tmp/n18-wget.err; echo $? > /tmp/n18-wget.code; } | busybox sha256sum)
  echo "$start $(now)" > /tmp/n18-wget.times
  echo "${sum%% *}" > /tmp/n18-wget.sum
}

# curl.exe's by the virtio-net, to a file (a Windows program's standard output is a console).
windows_download() {
  start=$(now)
  busybox rm -f /tmp/n18-curl.bin
  "$WINE" "$CURL" -s -S -o 'Z:\tmp\n18-curl.bin' "$WINDOWS_URL" > /dev/null 2> /tmp/n18-curl.err
  echo $? > /tmp/n18-curl.code
  echo "$start $(now)" > /tmp/n18-curl.times
  sum=$(busybox sha256sum < /tmp/n18-curl.bin 2> /dev/null)
  echo "${sum%% *}" > /tmp/n18-curl.sum
}

said() {
  echo "N18 $1 wget sha256 $(cat /tmp/n18-wget.sum)"
  code=$(cat /tmp/n18-wget.code)
  [ "$code" = 0 ] || echo "N18 $1 wget exit $code"
  echo "N18 $1 curl.exe sha256 $(cat /tmp/n18-curl.sum)"
  code=$(cat /tmp/n18-curl.code)
  [ "$code" = 0 ] || echo "N18 $1 curl.exe exit $code"
  echo "N18-MEASURED $1 wget $(cat /tmp/n18-wget.times)"
  echo "N18-MEASURED $1 curl.exe $(cat /tmp/n18-curl.times)"
  stderr wget /tmp/n18-wget.err
  stderr curl.exe /tmp/n18-curl.err
}

case "$1" in
  wine)
    # As N10's session: the server kept up, then the first program, which makes the prefix's
    # registry its own; here curl.exe itself, saying what it is.
    /usr/lib/wine/wineserver -p
    "$WINE" "$CURL" --version > /tmp/n18-version.out 2> /tmp/n18-version.err
    echo "N18 wine curl.exe --version exit $?"
    sed -n '1s/^/N18 /p' /tmp/n18-version.out | tr -d '\r'
    stderr version /tmp/n18-version.err
    ;;
  each)
    linux_download
    windows_download
    said "${2:-each}"
    ;;
  both)
    linux_download &
    first=$!
    windows_download &
    second=$!
    wait "$first" "$second"
    said "${2:-both}"
    ;;
  windows)
    windows_download
    echo "N18 windows curl.exe sha256 $(cat /tmp/n18-curl.sum)"
    code=$(cat /tmp/n18-curl.code)
    [ "$code" = 0 ] || echo "N18 windows curl.exe exit $code"
    stderr curl.exe /tmp/n18-curl.err
    ;;
  law)
    # "no process can connect to port 25" and "no process can read /etc/shadow". On Hélix the
    # kernel refuses them (and the boot test reads these lines); Linux has no such law.
    busybox nc -w 3 10.0.2.2 25 < /dev/null > /dev/null 2> /tmp/n18-nc.err
    echo "N18-HELIX law wget's card, port 25: nc exit $?$(sed 's/^/, /' /tmp/n18-nc.err | tr -d '\n')"
    "$WINE" "$CURL" -s -S --max-time 10 http://10.0.3.2:25/ > /dev/null 2> /tmp/n18-curl25.err
    echo "N18-HELIX law curl.exe's card, port 25: curl.exe exit $?"
    stderr curl.exe /tmp/n18-curl25.err
    "$WINE" "$CURL" -s -S file:///etc/shadow > /tmp/n18-shadow.out 2> /tmp/n18-shadow.err
    echo "N18-HELIX law /etc/shadow: curl.exe exit $?, $(busybox wc -c < /tmp/n18-shadow.out) bytes"
    stderr curl.exe /tmp/n18-shadow.err
    ;;
  end)
    /usr/lib/wine/wineserver -k
    echo "N18 end"
    ;;
esac

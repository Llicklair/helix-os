#!/bin/sh
# Hito N15 (docs/nucleo.md): the steps of the test, the same on Hélix (from its boot test, one
# step at a time) and on Linux (the init of kernel/n15.sh's Linux, kernel/n15-init.sh), with
# BusyBox's sh. The machine outside is the builder container, 10.0.2.2 in QEMU's user network:
# its HTTP server on port 8000 and its DNS server (kernel/n15.py serve), which /etc/resolv.conf
# names. Each line it prints that starts with "N15 " is compared between the two; "N15-MEASURED"
# lines are measurements, "N15-HELIX" lines are about Hélix's law (Linux has none), "N15-OUT"
# lines are a program's whole output, and "N15-STDERR" lines what the programs said on their
# standard error: none of those are.
#   sh n15-steps.sh start    nothing yet: 3 s with the network on and no program (R5)
#   sh n15-steps.sh client   BusyBox's wget, nslookup and ping, and Python's urllib, outside (R3)
#   sh n15-steps.sh server   BusyBox's httpd on port 8080, until the machine outside says its
#                            clients (through QEMU's redirection) are done (R4)
#   sh n15-steps.sh refused  BusyBox's nc to port 25 outside, with the law alone (R6, on Hélix)
#   sh n15-steps.sh law      BusyBox's nc to port 25 and to port 8000 outside, with the immune
#                            system watching (R6, on Hélix)
#   sh n15-steps.sh local    BusyBox's httpd on 127.0.0.1:8081 and wget to it, inside (R7)
#   sh n15-steps.sh end      httpd stops
export PATH=/usr/bin:/bin
OUTSIDE=10.0.2.2
URL=http://helix-prueba.lan:8000/file64
# BusyBox's own, the same on both (Hélix's disk has Ubuntu's coreutils too; Linux's tree has not).
cat() { busybox cat "$@"; }
sed() { busybox sed "$@"; }
sleep() { busybox sleep "$@"; }
tr() { busybox tr "$@"; }

# What a program said on its standard error ($2), not compared.
stderr() {
  sed "s/^/N15-STDERR $1: /" "$2"
}

case "$1" in
  start)
    echo "N15 start"
    # The network is on, and no program uses it: nothing but DHCP and ARP may go out (R5). The
    # host looks at the wire in the middle of this.
    sleep 3
    ;;
  client)
    # BusyBox's wget, by name (glibc's resolver, static in BusyBox, asks /etc/resolv.conf's server).
    sum=$( { busybox wget -q -O - "$URL" 2> /tmp/n15-wget.err; echo $? > /tmp/n15-wget.code; } | busybox sha256sum)
    echo "N15 wget sha256 ${sum%% *}"
    code=$(cat /tmp/n15-wget.code)
    [ "$code" = 0 ] || echo "N15 wget exit $code"
    stderr wget /tmp/n15-wget.err
    # Python's urllib (glibc's resolver, from Ubuntu's Python 3.12), timed by Python.
    python3.12 -c '
import hashlib, sys, time, urllib.request
h = hashlib.sha256()
start = time.monotonic()
with urllib.request.urlopen(sys.argv[1], timeout=600) as r:
    while True:
        b = r.read(65536)
        if not b:
            break
        h.update(b)
seconds = time.monotonic() - start
print("N15 urllib sha256", h.hexdigest())
print(f"N15-MEASURED urllib seconds {seconds:.3f}")
' "$URL" 2> /tmp/n15-urllib.err || echo "N15 urllib exit $?"
    stderr urllib /tmp/n15-urllib.err
    # BusyBox's nslookup, to the server outside: the name's address (the line after "Name:").
    busybox nslookup helix-prueba.lan "$OUTSIDE" > /tmp/n15-nslookup.out 2>&1
    code=$?
    sed -n '/^Name:/{n;p;}' /tmp/n15-nslookup.out | sed 's/^/N15 nslookup /'
    [ "$code" = 0 ] || echo "N15 nslookup exit $code"
    sed "s/^/N15-OUT nslookup: /" /tmp/n15-nslookup.out
    # BusyBox's ping (a raw ICMP socket): what it says, without the times; the times apart.
    busybox ping -c 3 "$OUTSIDE" > /tmp/n15-ping.out 2>&1
    code=$?
    sed -n -e 's/^\(PING .*\)/N15 ping \1/p' -e 's/^\(64 bytes from .*\) time=.*/N15 ping \1/p' \
      -e 's/^\(.* packets transmitted.*\)/N15 ping \1/p' -e 's/^round-trip/N15-MEASURED ping round-trip/p' /tmp/n15-ping.out
    [ "$code" = 0 ] || echo "N15 ping exit $code"
    ;;
  restart)
    # R1: on Hélix the kernel stops the driver early in the first download, and the keeper
    # starts it again; the second download must end well. Linux has no such stop: there both
    # are plain downloads, and the second is compared.
    sum=$( { busybox wget -q -O - "$URL" 2> /dev/null; echo $? > /tmp/n15-r1.code; } | busybox sha256sum)
    echo "N15-HELIX restart first: exit $(cat /tmp/n15-r1.code), sha256 ${sum%% *}"
    sum=$( { busybox wget -q -O - "$URL" 2> /tmp/n15-r1.err; echo $? > /tmp/n15-r1.code; } | busybox sha256sum)
    echo "N15 restart sha256 ${sum%% *}"
    code=$(cat /tmp/n15-r1.code)
    [ "$code" = 0 ] || echo "N15 restart exit $code"
    stderr restart /tmp/n15-r1.err
    ;;
  server)
    # In the foreground of a job of its own, for its pid; what it says, to a file.
    busybox httpd -f -p 8080 -h /usr/share/helix/www < /dev/null > /tmp/n15-httpd.log 2>&1 &
    echo $! > /tmp/n15-httpd.pid
    sleep 1
    echo "N15 server ready"
    # The machine outside starts its clients when it sees that, or at the first ask, and says
    # "yes" when they are done.
    n=0
    while [ "$(busybox wget -q -O - "http://$OUTSIDE:8000/served" 2> /dev/null)" != yes ]; do
      n=$((n + 1))
      if [ "$n" -ge 120 ]; then
        echo "N15 server timeout: the machine outside never said its clients were done"
        exit 1
      fi
      sleep 1
    done
    echo "N15 server served"
    ;;
  refused)
    # "no process can connect to port 25", with the law alone (the immune system only learns):
    # on Hélix the kernel refuses the connect and nc is told, EACCES ("Permission denied").
    # Linux has no such law: there the machine outside refuses it.
    busybox nc -w 3 "$OUTSIDE" 25 < /dev/null > /dev/null 2> /tmp/n15-refused.err
    code=$?
    echo "N15-HELIX refused port 25: nc exit $code$(sed 's/^/, /' /tmp/n15-refused.err | tr -d '\n')"
    ;;
  law)
    # "no process can connect to port 25": on Hélix the kernel refuses the connect and the
    # immune system isolates nc (frozen, its evidence kept), so it runs in the background, with
    # nothing of the step's, and its state is read from /proc. Linux has no such law: there nc
    # is refused by the machine outside and is gone.
    busybox nc -w 3 "$OUTSIDE" 25 < /dev/null > /dev/null 2> /tmp/n15-nc25.err &
    pid=$!
    sleep 3
    state=$(sed -n 's/^State:[[:space:]]*\([A-Z]\).*/\1/p' "/proc/$pid/status" 2> /dev/null)
    echo "N15-HELIX law port 25: state ${state:-gone}$(sed 's/^/, /' /tmp/n15-nc25.err | tr -d '\n')"
    busybox nc -w 3 "$OUTSIDE" 8000 < /dev/null > /dev/null 2> /tmp/n15-nc.err
    code=$?
    echo "N15-HELIX law port 8000: nc exit $code$(sed 's/^/, /' /tmp/n15-nc.err | tr -d '\n')"
    ;;
  local)
    # R7: on Hélix 127.0.0.1 is the in-kernel pipe (hito N13), not the stack: BusyBox's httpd on
    # 127.0.0.1:8081 and wget to it, in the same machine. The host finds none of it on the wire.
    busybox httpd -f -p 127.0.0.1:8081 -h /usr/share/helix/www < /dev/null > /tmp/n15-local.log 2>&1 &
    pid=$!
    sleep 1
    sum=$( { busybox wget -q -O - "http://127.0.0.1:8081/file1m" 2> /tmp/n15-local.err; echo $? > /tmp/n15-local.code; } | busybox sha256sum)
    echo "N15 local sha256 ${sum%% *}"
    code=$(cat /tmp/n15-local.code)
    [ "$code" = 0 ] || echo "N15 local exit $code"
    stderr local /tmp/n15-local.err
    kill "$pid"
    sleep 1
    stderr local-httpd /tmp/n15-local.log
    ;;
  end)
    kill "$(cat /tmp/n15-httpd.pid)"
    sleep 1
    stderr httpd /tmp/n15-httpd.log
    echo "N15 end"
    ;;
  *)
    echo "N15 no such step: $1"
    exit 2
    ;;
esac

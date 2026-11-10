#!/usr/bin/env bash
# Mejora 14 (docs/nucleo.md): Hélix on this PC, from a USB stick. Run from Git Bash on Windows, with
# Hélix's Docker (the builder image) up.
#
#   bash kernel/real.sh stick   builds the kernel and the disk (kernel/run.sh), makes the PC's
#                               stick (kernel/real-stick.sh, in the builder) and writes it onto a
#                               USB stick: only onto a disk Windows says is USB, and only after
#                               showing its model and size and the person typing its number again.
#                               The writing itself (kernel/real-write.ps1) asks Windows for
#                               administrator rights, and reads everything back.
#   bash kernel/real.sh judge   back in Windows after the PC booted the stick: reads the results
#                               file (RESULTS.LOG on the stick's third partition, the FAT Windows
#                               mounts as HELIXRES), keeps it in kernel/out/real/, and says what
#                               each criterion of the boot found.
#
# Nothing here writes to a disk that is not USB. The PC's own disks are only read, by Hélix's
# nvme-read and ahci-read (check.sh looks that neither has a command that writes).
set -uo pipefail
cd "$(dirname "$0")" || exit 1
HERE=$(pwd -W 2> /dev/null || pwd)
OUT=out/real
mkdir -p "$OUT"

ps() { powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$1" | tr -d '\r'; }
value() { grep -m1 "^$1=" run.sh | cut -d= -f2; }

stick() {
  echo "[real] the kernel, its loader and the disk (kernel/run.sh, nothing booted)"
  ONLY=BUILD RUNS=0 bash run.sh > "$OUT/build.log" 2>&1
  grep -q "^\[kernel\] kernel .* with the seal" "$OUT/build.log" || {
    echo "[real] the build did not end (see $OUT/build.log)"
    exit 1
  }
  mapfile -t usb < <(ps "Get-Disk | Where-Object BusType -eq 'USB' | ForEach-Object { \"\$(\$_.Number)|\$(\$_.FriendlyName)|\$(\$_.Size)\" }")
  if [ "${#usb[@]}" = 0 ]; then
    echo "[real] Windows sees no USB disk: plug the stick in and run this again"
    exit 1
  fi
  echo "[real] the USB disks Windows sees:"
  for d in "${usb[@]}"; do
    IFS='|' read -r number model size <<< "$d"
    echo "  disk $number: $model, $((size / 1000000)) MB"
  done
  if [ "${#usb[@]}" = 1 ]; then
    disk=${usb[0]%%|*}
  else
    read -r -p "[real] which disk is the stick (its number)? " disk
  fi
  line=$(printf '%s\n' "${usb[@]}" | grep "^$disk|") || {
    echo "[real] $disk is not one of them: nothing written"
    exit 1
  }
  IFS='|' read -r number model size <<< "$line"
  echo "[real] this writes Hélix's stick onto disk $number, $model, $((size / 1000000)) MB."
  echo "[real] Everything on that disk is lost. No other disk is touched."
  read -r -p "[real] type the disk's number again to write it, anything else to stop: " again
  if [ "$again" != "$number" ]; then
    echo "[real] stopped: nothing written"
    exit 1
  fi
  local url="http://archive.ubuntu.com/ubuntu/pool/main/b/busybox/$(value BUSYBOX_DEB)"
  local sha
  sha=$(value BUSYBOX_DEB_SHA256)
  echo "[real] the stick's image (kernel/real-stick.sh); P6 downloads $url"
  rm -f "$OUT/stick.img" "$OUT/stick.img.tail"
  MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out:/out" -v "$HERE:/k:ro" helix-os-builder \
    bash /k/real-stick.sh /out/real/stick.img "fetch $url $sha" "$size" | sed 's/^/  /' || exit 1
  [ -f "$OUT/stick.img" ] && [ -f "$OUT/stick.img.tail" ] || {
    echo "[real] the image was not made"
    exit 1
  }
  local win
  win=$(cd "$OUT" && pwd -W)
  rm -f "$OUT/write.log"
  echo "[real] writing it: Windows asks for administrator rights (kernel/real-write.ps1)"
  ps "\$p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','$(cygpath -w "$(pwd)")\\real-write.ps1','-Disk','$number','-Image','$win\\stick.img','-Tail','$win\\stick.img.tail','-Expect','\"$model|$size\"','-Log','$win\\write.log'; exit \$p.ExitCode"
  local code=$?
  sed 's/^/  /' "$OUT/write.log" 2> /dev/null | tr -d '\r'
  if [ "$code" != 0 ] || ! grep -q "^the same" "$OUT/write.log" 2> /dev/null; then
    echo "[real] the stick was not written well"
    exit 1
  fi
  echo "[real] the stick is ready. To boot it: F12 at the PC's start (Gigabyte's boot menu), then the"
  echo "[real] stick's UEFI entry. Hélix asks for a phrase on the screen, saves what it said on the"
  echo "[real] stick and starts the PC again; then: bash kernel/real.sh judge"
}

judge() {
  local letter
  letter=$(ps "(Get-Volume -FileSystemLabel HELIXRES -ErrorAction SilentlyContinue | Select-Object -First 1).DriveLetter")
  if [ -z "$letter" ]; then
    echo "[real] no HELIXRES volume: plug the stick in (Windows mounts its third partition)"
    exit 1
  fi
  local file
  file=$(cygpath -u "${letter}:\\RESULTS.LOG")
  local head capacity used
  head=$(head -c 512 "$file" | tr -d '\0' | head -1)
  read -r _ _ capacity used <<< "$head"
  if [ -z "${used:-}" ] || [ "$used" = 0 ]; then
    echo "[real] the results file says nothing was saved (\"$head\")"
    exit 1
  fi
  local kept
  kept="$OUT/results-$(date +%Y%m%d-%H%M%S).log"
  tail -c +513 "$file" | head -c "$used" > "$kept"
  echo "[real] the results file: $used of its $capacity bytes, kept in kernel/$kept"
  grep -a "^HELIX-" "$kept" | cut -c1-300 | sed 's/^/  /'
  local fail=0
  check() {
    local what=$1
    shift
    local missing=() failed=()
    for c in "$@"; do
      if ! grep -aq "^HELIX-KERNEL: $c .*: PASS" "$kept"; then
        if grep -aq "^HELIX-KERNEL: $c " "$kept"; then failed+=("$c"); else missing+=("$c"); fi
      fi
    done
    if [ "${#failed[@]}" = 0 ] && [ "${#missing[@]}" = 0 ]; then
      echo "[real] $what: PASS ($*)"
    else
      echo "[real] $what: FAIL (failed: ${failed[*]:-none}; not said: ${missing[*]:-none})"
      fail=1
    fi
  }
  check "P1, the CPUs (mejora 13, S1), N1 to N3" M13.1 N1.1 N1.2 N1.3 N1.4 N1.5 N2.1 N2.2 N2.3 N2.4 N2.5 N2.6 N3.1 N3.2 N3.3 N3.4 N3.5 N3.6
  grep -a "^HELIX-KERNEL: M14.1-dev\|^HELIX-KERNEL: clock:\|^HELIX-KERNEL: M13" "$kept" | cut -c1-300 | sed 's/^/[real] P1: /'
  check "P2, the stick's driver writes only the results" M14.2
  check "P3, N5, N6 and N11 from the stick" N5.1 N5.2 N5.3 N5.4 N5.5 N5.6 N6.1 N6.2 N6.3 N6.4 N6.5 N6.6 N11.1 N11.4 N11.5 N11.6
  check "P4, the keyboard" M14.4
  check "P5, the internal disks, only read" M14.5
  echo "[real] P5: Linux's hashes before and after (Hélix Live) are compared with these by hand for now:"
  grep -a "^HELIX-KERNEL: M14.5 " "$kept" | grep -ao "disk [0-9]*, its first MiB SHA-256 [0-9a-f]*" | sed 's/^/  /'
  check "P6, the network" M14.6
  grep -aq "^HELIX-KERNEL: PASS$" "$kept" && echo "[real] the boot's verdict: PASS" || echo "[real] the boot's verdict: FAIL"
  [ "$fail" = 0 ]
}

case "${1:-}" in
  stick) stick ;;
  judge) judge ;;
  *)
    sed -n '2,16p' "$0"
    exit 2
    ;;
esac

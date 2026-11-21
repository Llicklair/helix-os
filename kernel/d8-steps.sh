#!/bin/sh
# ampliacion.md, D8: the steps of kernel/d8.sh, the same BusyBox commands on Hélix (tests_d8.rs runs
# this file from its disk, /usr/share/helix/d8-steps.sh) and on Linux (kernel/d8-init.sh). Every line
# kernel/d8.py compares starts with "D8 "; those that start with "D8 root " (the stick's root's ..
# and total, and on exFAT its ., as the design's note says) or with "D8 helix " or "D8 linux " (what
# only one system can say: times) are not compared.
#   sh d8-steps.sh list <folder> <fat32|exfat>   D8.1: ls -laR, and the SHA-256 of every file
#   sh d8-steps.sh read64 <folder> <system>      D8.5: 64 MiB read by linux-check lee, in MiB/s (its
#                                                line is the system's; BusyBox's dd says no time)
#   sh d8-steps.sh write <folder>                D8.2: a folder, a copy of 5 MiB, a rename, a move,
#                                                two removals, and the eject (umount)
step=$1
dir=$2
kind=$3
# BusyBox's ls writes names in UTF-8 only with a locale that says so (else '?' for each byte).
export LC_ALL=C.UTF-8
said() {
  if [ "$2" = 0 ]; then echo "D8 write $1: ok"; else echo "D8 write $1: failed ($2)"; fi
}
# ls -la(R) lines: those of the root's .. and total (and on exFAT its ., which is also the .. of
# the folders right under it) apart; with "nodates", without the dates and the folders' sizes
# (what is made now has the time of each system).
show() {
  awk -v k="$1" -v w="$2" '
    /^\.:$/ || /^\.\/?:$/ { root = 1; top = 0; print "D8 " k " ls " $0; next }
    /:$/ { root = 0; top = (k == "exfat" && split($0, parts, "/") == 2); print "D8 " k " ls " $0; next }
    /^$/ { next }
    {
      if (w == "nodates" && NF >= 9) { if ($1 ~ /^d/) $5 = "-"; $6 = $7 = $8 = "-" }
      if (root && ($1 == "total" || $NF == ".." || (k == "exfat" && $NF == "."))) print "D8 root " k " " $0
      else if (top && $NF == "..") print "D8 root " k " " $0
      else print "D8 " k " ls " $0
    }'
}
case $step in
  list)
    cd "$dir" || { echo "D8 $kind: no $dir"; exit 1; }
    ls -laR . | show "$kind"
    find . -type f -exec sha256sum {} \; | sort | sed "s/^/D8 $kind sha /"
    ;;
  read64)
    cd "$dir" || { echo "D8 $kind dd: no $dir"; exit 1; }
    /usr/bin/linux-check lee datos64.bin | sed "s/^/D8 $kind /"
    ;;
  write)
    cd "$dir" || { echo "D8 write: no $dir"; exit 1; }
    mkdir "Carpeta nueva"
    said mkdir $?
    cp grande.bin "Carpeta nueva/copia de grande.bin"
    said cp $?
    mv notas.txt "Notas renombradas.txt"
    said "mv notas.txt" $?
    mv Carpeta/otra.txt "Carpeta nueva/otra (movida).txt"
    said "mv otra.txt" $?
    rm LEEME.TXT
    said "rm LEEME.TXT" $?
    rm -r "Fotos del verano"
    said "rm -r" $?
    sha256sum "Carpeta nueva/copia de grande.bin" | sed "s/^/D8 write sha /"
    ls -la . "Carpeta nueva" | show write nodates
    cd /
    umount "$dir"
    said umount $?
    ;;
  *)
    echo "D8 steps: what is $step?"
    exit 2
    ;;
esac

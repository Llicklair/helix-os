#!/usr/bin/env bash
# Hito K (docs/sistema.md): the person's keys, made once on the machine that builds Hélix Live
# and kept there, never in the image nor in the repository (in the test, in the build volume):
#   PK, KEK, db   Secure Boot's: the platform's owner, who may change db, and what may boot
#   update        signs the updates' SHA256SUMS (helix-update checks it with update.pem)
# Only db.crt and update.pem go into the image. Also the test firmware's variables with only
# these keys in PK, KEK and db and Secure Boot on (ovmf-vars.fd, none of Microsoft's), and, for
# the tests that have to refuse, keys of someone else (other-db, other-update).
#   keys.sh <dir>
set -euo pipefail
K=${1:?usage: keys.sh <dir>}
mkdir -p "$K"
chmod 700 "$K"
made=()

cert() { # name common-name
  [ -s "$K/$1.key" ] && return
  openssl req -quiet -new -x509 -newkey rsa:3072 -nodes -sha256 -days 3650 -subj "/CN=$2/" \
    -keyout "$K/$1.key" -out "$K/$1.crt" 2> /dev/null
  made+=("$1")
}
signing() { # name
  [ -s "$K/$1.key" ] && return
  openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:3072 -out "$K/$1.key" 2> /dev/null
  openssl pkey -in "$K/$1.key" -pubout -out "$K/$1.pem"
  made+=("$1")
}
cert PK "Helix: the person's platform key"
cert KEK "Helix: the person's key exchange key"
cert db "Helix: the person's signature database key"
signing update
cert other-db "Someone else's signature database key"
signing other-update
chmod 600 "$K"/*.key

if [ ! -s "$K/ovmf-vars.fd" ] || [ ${#made[@]} -gt 0 ]; then
  owner=$(uuidgen)
  virt-fw-vars --input /usr/share/OVMF/OVMF_VARS_4M.fd --output "$K/ovmf-vars.fd" \
    --set-pk "$owner" "$K/PK.crt" --add-kek "$owner" "$K/KEK.crt" --add-db "$owner" "$K/db.crt" \
    --secure-boot > /dev/null 2>&1
  made+=(ovmf-vars)
fi
echo "[keys] $K: ${made[*]:-nothing new}; db $(openssl x509 -in "$K/db.crt" -noout -fingerprint -sha256 | cut -d= -f2 | cut -c1-23)…"

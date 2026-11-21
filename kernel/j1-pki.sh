#!/usr/bin/env bash
# ampliacion.md, J1: the test's authority and certificates, made once with OpenSSL in a container
# (Linux as a tool of the development machine), kept in DEST (kernel/run.sh: out/j1/pki). All of
# ECDSA P-256 (quick to check under emulation), signed by the test's authority:
#   ca.pem / ca.key            "Hélix J1 test authority", 2026-01-01 to 2046-01-01
#   good.pem / good.key        helix-prueba.lan, 2026-01-01 to 2036-01-01          (port 443)
#   other.pem / other.key      otro-nombre.lan, the same dates: a name not asked   (port 8443)
#   expired.pem / expired.key  helix-prueba.lan, 2024-01-01 to 2025-01-01          (port 9443)
# Only ca.pem goes on the disk (/usr/share/helix/j1/ca.pem): nothing of the system trusts it; the
# test's person puts it in her own anchors (~/.config/helix-web/anchors.pem).
#   bash j1-pki.sh DEST
set -euo pipefail
DEST=$1
[ -s "$DEST/expired.pem" ] && exit 0
rm -rf "$DEST" && mkdir -p "$DEST"
T=$(mktemp -d)
cd "$T"
mkdir -p db && : > db/index && echo 1000 > db/serial
cat > ca.cnf << 'EOF'
[ ca ]
default_ca = test
[ test ]
dir = .
database = db/index
serial = db/serial
new_certs_dir = .
default_md = sha256
policy = anything
copy_extensions = copy
unique_subject = no
[ anything ]
commonName = supplied
[ req ]
distinguished_name = name
prompt = no
[ name ]
CN = unused
[ authority ]
basicConstraints = critical, CA:true
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
[ server ]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = serverAuth
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
EOF
key() { openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$1" 2> /dev/null; }
key ca.key
openssl req -new -key ca.key -subj "/CN=Helix J1 test authority" -out ca.csr
openssl ca -batch -config ca.cnf -selfsign -keyfile ca.key -in ca.csr -out ca.pem -notext \
  -startdate 20260101000000Z -enddate 20460101000000Z -extensions authority 2> /dev/null
# Each server's: name, SAN, dates.
leaf() {
  key "$1.key"
  openssl req -new -key "$1.key" -subj "/CN=$2" -addext "subjectAltName=DNS:$2" -out "$1.csr"
  openssl ca -batch -config ca.cnf -cert ca.pem -keyfile ca.key -in "$1.csr" -out "$1.pem" -notext \
    -startdate "$3" -enddate "$4" -extensions server 2> /dev/null
}
leaf good helix-prueba.lan 20260101000000Z 20360101000000Z
leaf other otro-nombre.lan 20260101000000Z 20360101000000Z
leaf expired helix-prueba.lan 20240101000000Z 20250101000000Z
cp ca.pem ca.key good.pem good.key other.pem other.key expired.pem expired.key "$DEST/"
cd / && rm -rf "$T"
for c in ca good other expired; do
  echo "[j1] $c: $(openssl x509 -in "$DEST/$c.pem" -noout -subject -enddate | tr '\n' ' ')"
done

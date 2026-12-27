#!/usr/bin/env bash
# Runs a Linux archive of tether-fleet on clean machines, against a real hub. It needs Docker,
# openssl, curl and jq, and takes the folder that holds the archive and its .sha256 file:
#
#   Tools/tether-distribution/linux-proof.sh build/fleet-release tether-hub:proof
#
# The hub is the given image, set up with its own `init` command and served over HTTPS by a proxy
# with a certificate authority made for this run. The clean machines are containers without Rust or
# a C compiler, where an ordinary user checks, unpacks and runs the program. Everything it starts
# is removed again.
set -euo pipefail
umask 077

[[ $# == 2 ]] || { echo 'usage: linux-proof.sh <folder with the archive> <hub image>' >&2; exit 64; }
dist=$(cd "$1" && pwd)
image=$2
version=$("$(dirname "$0")/version.sh")
case $(uname -m) in
  x86_64) target=x86_64-unknown-linux-musl ;;
  aarch64|arm64) target=aarch64-unknown-linux-musl ;;
  *) echo "error: no archive for $(uname -m)" >&2; exit 1 ;;
esac
name="tether-fleet-$version-$target.tar.gz"
[[ -f $dist/$name && -f $dist/$name.sha256 ]] || { echo "error: $dist has no $name" >&2; exit 1; }

work=$(mktemp -d)
net="fleet-proof-$$"
hub="$net-hub"
proxy="$net-proxy"
cleanup() {
  status=$?
  if ((status)); then
    docker logs "$hub" 2>&1 | tail -n 40 >&2 || true
    docker logs "$proxy" 2>&1 | tail -n 20 >&2 || true
  fi
  docker rm -fv "$hub" "$proxy" > /dev/null 2>&1 || true
  docker network rm "$net" > /dev/null 2>&1 || true
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT

step() { printf '\n==> %s\n' "$1"; }

step "A certificate authority and the hub's certificate"
cat > "$work/openssl.cnf" <<'EOF'
[req]
distinguished_name = name
[name]
[authority]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign,cRLSign
[leaf]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:hub.fleet.test
EOF
mkdir "$work/certs"
curve=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes)
openssl req -x509 "${curve[@]}" -config "$work/openssl.cnf" -extensions authority -days 2 \
  -subj '/CN=Fleet proof authority' -keyout "$work/ca.key" -out "$work/ca.pem"
openssl req "${curve[@]}" -config "$work/openssl.cnf" -subj '/CN=hub.fleet.test' \
  -keyout "$work/certs/leaf.key" -out "$work/leaf.csr"
openssl x509 -req -in "$work/leaf.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" -CAcreateserial \
  -days 2 -extfile "$work/openssl.cnf" -extensions leaf -out "$work/certs/leaf.pem"
chmod 644 "$work/ca.pem"

step "A hub of the image, set up with its own init command"
mkdir "$work/state"
openssl rand -hex 24 > "$work/password"
as_user=(--user "$(id -u):$(id -g)" -v "$work/state:/var/lib/tether-hub")
docker network create "$net" > /dev/null
docker run --rm "${as_user[@]}" -v "$work/password:/run/admin-password:ro" "$image" init \
  --admin-email ci@example.com --admin-password-file /run/admin-password \
  --public-origin https://hub.fleet.test --yes > /dev/null
docker run -d --name "$hub" --network "$net" --network-alias hub "${as_user[@]}" "$image" > /dev/null
cat > "$work/Caddyfile" <<'EOF'
hub.fleet.test {
	tls /certs/leaf.pem /certs/leaf.key
	reverse_proxy hub:48640
}
EOF
docker run -d --name "$proxy" --network "$net" --network-alias hub.fleet.test -p 127.0.0.1:443:443 \
  -v "$work/Caddyfile:/etc/caddy/Caddyfile:ro" -v "$work/certs:/certs:ro" caddy:2 > /dev/null
web=(curl -fsS --max-time 20 --cacert "$work/ca.pem" --resolve hub.fleet.test:443:127.0.0.1)
"${web[@]}" --retry 30 --retry-all-errors --retry-delay 1 https://hub.fleet.test/healthz | grep -qx ok

step "A device control token from the hub's account page"
account=("${web[@]}" -H 'Origin: https://hub.fleet.test' -H 'Content-Type: application/json'
  -b "$work/cookies" -c "$work/cookies" https://hub.fleet.test/api/account)
jq -n --rawfile password "$work/password" \
  '{action: "sign_in", email: "ci@example.com", password: ($password | rtrimstr("\n"))}' |
  "${account[@]}" --data @- -o /dev/null
token=$("${account[@]}" \
  --data '{"action":"token","name":"proof","days":1,"host":false,"write":false,"devices":true}' |
  jq -er .token)

# Runs in the clean machine, as an ordinary user.
cat > "$work/check.sh" <<'EOF'
set -eu
for tool in cc gcc clang rustc cargo; do
  if command -v "$tool" > /dev/null 2>&1; then echo "not a clean machine: it has $tool"; exit 1; fi
done
[ "$(id -u)" != 0 ]
mkdir /tmp/fleet /tmp/changed
cd /tmp/fleet
cp "/dist/$NAME" "/dist/$NAME.sha256" .
sha256sum -c "$NAME.sha256"

# One changed byte.
cp "$NAME" "$NAME.sha256" /tmp/changed/
byte=$(dd if="$NAME" bs=1 skip=100 count=1 2> /dev/null | od -An -tu1 | tr -d ' ')
printf "\\$(printf '%03o' $(((byte + 1) % 256)))" |
  dd of="/tmp/changed/$NAME" bs=1 seek=100 conv=notrunc 2> /dev/null
if (cd /tmp/changed && sha256sum -c "$NAME.sha256" > /dev/null 2>&1); then
  echo 'a changed archive passed its check'; exit 1
fi

tar -xzf "$NAME"
test -s LICENSE
grep -q 'musl libc' RUST-NOTICES.txt
grep -q 'This software is based in part on the work of the Independent JPEG Group.' RUST-NOTICES.txt
[ "$(./bin/tether-fleet --version)" = "tether-fleet $VERSION" ]

hub=https://hub.fleet.test
devices=$(./bin/tether-fleet devices list --hub "$hub" --json)
[ "$devices" = '{"items":[]}' ] || { echo "unexpected list: $devices"; exit 1; }

status=0
TETHER_HUB_API_TOKEN="$WRONG_TOKEN" ./bin/tether-fleet devices list --hub "$hub" --json \
  > /tmp/out 2> /tmp/err || status=$?
cat /tmp/err
[ "$status" = 10 ] || { echo "a wrong token ended with $status"; exit 1; }
grep -q '"code":"not_signed_in"' /tmp/err
[ ! -s /tmp/out ]
EOF
# Without the authority's certificate, the same hub is refused.
cat > "$work/untrusted.sh" <<'EOF'
set -eu
cp "/dist/$NAME" /tmp/
tar -xzf "/tmp/$NAME" -C /tmp
if /tmp/bin/tether-fleet devices list --hub https://hub.fleet.test --json > /tmp/out 2> /tmp/err; then
  echo 'a hub with an unknown certificate was trusted'; exit 1
fi
cat /tmp/err
[ ! -s /tmp/out ]
EOF
chmod 644 "$work/check.sh" "$work/untrusted.sh"
chmod 755 "$work" "$dist"
chmod 644 "$dist/$name" "$dist/$name.sha256"

export TETHER_HUB_API_TOKEN="$token"
WRONG_TOKEN="thub_api_$(openssl rand -hex 32)"
export WRONG_TOKEN
clean=(docker run --rm --network "$net" --user 1000:1000 -e HOME=/tmp -e TETHER_HUB_API_TOKEN
  -e WRONG_TOKEN -e "NAME=$name" -e "VERSION=$version" -v "$dist:/dist:ro")
for machine in debian:12-slim alpine:3; do
  step "$name on $machine"
  # The distribution's own certificate store, holding only this run's authority.
  "${clean[@]}" -v "$work/ca.pem:/etc/ssl/certs/ca-certificates.crt:ro" \
    -v "$work/check.sh:/check.sh:ro" "$machine" sh /check.sh
  "${clean[@]}" -v "$work/untrusted.sh:/untrusted.sh:ro" "$machine" sh /untrusted.sh
done
step "Both machines ran $name"

#!/bin/sh
# Tests for ops/operator-manifest.py with throwaway keys (ssh-keygen) — no network, no real key.
#   sh ops/operator-manifest.test.sh
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
tool="$here/operator-manifest.py"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fails=0

# run <expected exit: 0|fail> <text expected in output> <name> -- command
run() {
  want="$1"; text="$2"; name="$3"; shift 4
  set +e
  out="$("$@" 2>&1)"
  code=$?
  set -e
  ok=1
  if [ "$want" = 0 ] && [ "$code" -ne 0 ]; then ok=0; fi
  if [ "$want" = fail ] && [ "$code" -eq 0 ]; then ok=0; fi
  case "$out" in *"$text"*) ;; *) ok=0 ;; esac
  case "$out" in *Traceback*) ok=0 ;; esac
  if [ "$ok" -eq 1 ]; then printf 'ok   %s\n' "$name"; else
    printf 'FAIL %s (exit %s)\n%s\n' "$name" "$code" "$out"; fails=$((fails + 1)); fi
}

# The raw 32-byte public key (base64) out of an OpenSSH `.pub` line: the last 32 bytes of its blob.
raw_pub() { cut -d' ' -f2 "$1" | base64 -d | tail -c 32 | base64; }

ssh-keygen -q -t ed25519 -N '' -C test -f "$work/key"
ssh-keygen -q -t ed25519 -N '' -C test -f "$work/other"
ssh-keygen -q -t ed25519 -N 'passphrase' -C test -f "$work/locked"
ssh-keygen -q -t rsa -b 2048 -N '' -C test -f "$work/rsa"
raw_pub "$work/key.pub" > "$work/pub"
raw_pub "$work/other.pub" > "$work/other-pub"

mkdir "$work/out"
printf 'x86 binary' > "$work/out/harkroom-operator-rs-linux-x86_64"
printf 'arm binary' > "$work/out/harkroom-operator-rs-linux-aarch64"
printf 'x86 runner' > "$work/out/harkroom-runner-rs-linux-x86_64"
printf 'arm runner' > "$work/out/harkroom-runner-rs-linux-aarch64"
ops="$work/out/harkroom-operator-rs-linux-x86_64 $work/out/harkroom-operator-rs-linux-aarch64"
runners="$work/out/harkroom-runner-rs-linux-x86_64 $work/out/harkroom-runner-rs-linux-aarch64"
m="$work/out/operator-manifest.json"

# $ops / $runners are word lists of plain temp paths — split on purpose.
# shellcheck disable=SC2086
{
run fail "version must be" "build refuses a non-release version" -- \
  python3 "$tool" build --version 1.2.3-rc1 --out "$m" $ops $runners
run fail "no file for linux-aarch64 (operator)" "build refuses a missing platform" -- \
  python3 "$tool" build --version 1.2.3 --out "$m" "$work/out/harkroom-operator-rs-linux-x86_64" $runners
run fail "no file for linux-x86_64 (runner), linux-aarch64 (runner)" "build refuses a manifest without runners" -- \
  python3 "$tool" build --version 1.2.3 --out "$m" $ops
run fail "two runner files for linux-x86_64" "build refuses the same file twice" -- \
  python3 "$tool" build --version 1.2.3 --out "$m" $ops $runners "$work/out/harkroom-runner-rs-linux-x86_64"
cp "$work/out/harkroom-operator-rs-linux-x86_64" "$work/evil"
run fail "unexpected file name" "build refuses an unknown file name" -- \
  python3 "$tool" build --version 1.2.3 --out "$m" "$work/evil" $ops $runners
run 0 "wrote operator-manifest.json for 1.2.3" "build writes the manifest" -- \
  python3 "$tool" build --version 1.2.3 --out "$m" $ops $runners
}
run 0 '"platform": "linux-x86_64"' "the manifest names the platform" -- cat "$m"
run 0 '"role": "runner"' "the manifest names the runner" -- cat "$m"

sign() { key="$1"; pub="$2"; HARKROOM_UPDATE_SIGNING_KEY="$(cat "$key")" python3 "$tool" sign --pubkey-file "$pub" --manifest "$m" --out "$m.sig"; }
run fail "is not set" "sign refuses without a key" -- \
  env -u HARKROOM_UPDATE_SIGNING_KEY python3 "$tool" sign --pubkey-file "$work/pub" --manifest "$m" --out "$m.sig"
run fail "does not match the public key" "sign refuses a key that is not the baked one" -- sign "$work/other" "$work/pub"
run fail "passphrase-protected" "sign refuses an encrypted key" -- sign "$work/locked" "$work/pub"
run fail "not ed25519" "sign refuses an rsa key" -- sign "$work/rsa" "$work/pub"
run fail "not an OpenSSH private key" "sign refuses junk" -- sign "$work/pub" "$work/pub"
test ! -e "$m.sig" || { echo "FAIL a refused sign left a signature behind"; fails=$((fails + 1)); }
run 0 "signed operator-manifest.json" "sign signs" -- sign "$work/key" "$work/pub"
test "$(base64 -d < "$m.sig" | wc -c | tr -d ' ')" = 64 || { echo "FAIL the signature is not 64 raw bytes"; fails=$((fails + 1)); }
# Nothing of the key reaches the output of a sign run.
out="$(sign "$work/key" "$work/pub" 2>&1)"
grep -v -e '-----' "$work/key" > "$work/key-lines"
while IFS= read -r line; do
  case "$out" in *"$line"*) echo "FAIL sign printed key material"; fails=$((fails + 1)) ;; esac
done < "$work/key-lines"

run 0 "file ok: harkroom-operator-rs-linux-aarch64" "verify accepts the signed manifest and its files" -- \
  python3 "$tool" verify --pubkey-file "$work/pub" --manifest "$m" --sig "$m.sig" --dir "$work/out"
run fail "does not verify" "verify refuses another public key" -- \
  python3 "$tool" verify --pubkey-file "$work/other-pub" --manifest "$m" --sig "$m.sig"
cp "$m" "$work/tampered.json"; printf ' ' >> "$work/tampered.json"
run fail "does not verify" "verify refuses a changed manifest" -- \
  python3 "$tool" verify --pubkey-file "$work/pub" --manifest "$work/tampered.json" --sig "$m.sig"
run 0 "file ok: harkroom-runner-rs-linux-x86_64" "verify checks the runners too" -- \
  python3 "$tool" verify --pubkey-file "$work/pub" --manifest "$m" --sig "$m.sig" --dir "$work/out"
printf 'X' >> "$work/out/harkroom-runner-rs-linux-aarch64"
run fail "harkroom-runner-rs-linux-aarch64 does not match the manifest" "verify refuses a changed binary" -- \
  python3 "$tool" verify --pubkey-file "$work/pub" --manifest "$m" --sig "$m.sig" --dir "$work/out"

# The committed public key is what the release bakes: 32 bytes, one line.
test "$(base64 -d < "$here/update-pubkey" | wc -c | tr -d ' ')" = 32 || { echo "FAIL ops/update-pubkey is not 32 bytes"; fails=$((fails + 1)); }
test "$(wc -l < "$here/update-pubkey" | tr -d ' ')" = 1 || { echo "FAIL ops/update-pubkey is not one line"; fails=$((fails + 1)); }

[ "$fails" -eq 0 ] || { echo "$fails test(s) failed"; exit 1; }
echo "all operator-manifest tests passed"

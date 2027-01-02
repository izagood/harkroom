#!/usr/bin/env bash
# updater 서명에 쓰는 Tauri CLI 만 받아 둔다 — `pnpm-lock.yaml` 이 적은 판·sha512 그대로(Linux x86_64).
#
#   updater-signer.sh <둘 폴더>      → node <둘 폴더>/node_modules/@tauri-apps/cli/tauri.js signer sign <파일>
#
# 서명 잡에는 `pnpm install` 을 하지 않는다. 서명에 필요한 것은 이 두 꾸러미뿐이고, 그 밖의 의존은 키가 있는 잡에
# 들어오지 않는다.
set -euo pipefail

dest="$1"
lock="$(cd "$(dirname "$0")/../../.." && pwd)/pnpm-lock.yaml"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

for name in cli cli-linux-x64-gnu; do
  # `packages:` 절의 `'@tauri-apps/<이름>@<판>':` 줄과 바로 다음 줄의 integrity.
  read -r version want < <(awk -v key="'@tauri-apps/$name@" '
    index($1, key) == 1 { v = substr($1, length(key) + 1); sub(/\x27:$/, "", v); getline
      if (match($0, /sha512-[A-Za-z0-9+\/=]+/)) { print v, substr($0, RSTART + 7, RLENGTH - 7); exit } }' "$lock") || true
  if [ -z "${version:-}" ] || [ -z "${want:-}" ]; then
    echo "::error::pnpm-lock.yaml 에서 @tauri-apps/$name 을 찾지 못했다"
    exit 1
  fi
  curl -fsSL --proto '=https' --retry 4 --retry-all-errors --connect-timeout 20 --max-time 300 -o "$tmp/$name.tgz" \
    "https://registry.npmjs.org/@tauri-apps/$name/-/$name-$version.tgz"
  got="$(openssl dgst -sha512 -binary "$tmp/$name.tgz" | openssl base64 -A)"
  if [ "$got" != "$want" ]; then
    echo "::error::@tauri-apps/$name@$version 의 sha512 가 pnpm-lock.yaml 과 다르다: $got"
    exit 1
  fi
  mkdir -p "$dest/node_modules/@tauri-apps/$name"
  tar -xzf "$tmp/$name.tgz" -C "$dest/node_modules/@tauri-apps/$name" --strip-components=1
  echo "ok  @tauri-apps/$name@$version"
done

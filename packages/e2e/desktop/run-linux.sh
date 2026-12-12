#!/usr/bin/env bash
# Ubuntu 데스크톱 E2E(s8) 한 회차 — `xvfb-run -a dbus-run-session -- run-linux.sh` 로 부른다(ci.yml linux-desktop-e2e).
#
#   E2E_SERVER  새로 띄운 시험 서버(예: http://127.0.0.1:3400)
#   E2E_APP     설치된 앱 실행 파일(예: /usr/bin/harkroom-desktop)
#   E2E_OUT     캡처·로그를 남길 폴더(CI 아티팩트)
#
# 하는 일: ① 이 D-Bus 세션에 Secret Service(gnome-keyring)를 열어 둔다 — 앱은 토큰을 keyring 에 넣는다.
# ② tauri-driver 를 띄운다. ③ run-linux.mjs 가 시드 → 로그인 → 턴 → 캡처를 한다. 끝나면 띄운 것을 거둔다.
# 비밀은 없다: keyring 잠금 암호는 이 회차 난수이고 세션이 끝나면 함께 사라진다.
set -euo pipefail
: "${E2E_SERVER:?}" "${E2E_APP:?}" "${E2E_OUT:?}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
mkdir -p "$E2E_OUT"

# ① Secret Service — 기본 컬렉션(login)을 회차 난수 암호로 만들고 연다.
keyring_pw="$(head -c 18 /dev/urandom | base64 | tr -d '/+=')"
eval "$(printf '%s' "$keyring_pw" | gnome-keyring-daemon --unlock --components=secrets)"
eval "$(gnome-keyring-daemon --start --components=secrets)"
export GNOME_KEYRING_CONTROL
unset keyring_pw

# ② tauri-driver(WebKitWebDriver 를 뒤에서 부른다).
driver_log="$E2E_OUT/tauri-driver.log"
tauri-driver --port 4444 >"$driver_log" 2>&1 &
driver_pid=$!
cleanup() { kill "$driver_pid" 2>/dev/null || true; pkill -f harkroom-operator 2>/dev/null || true; }
trap cleanup EXIT
for _ in $(seq 1 30); do
  curl -sf http://127.0.0.1:4444/status >/dev/null && break
  sleep 1
done
curl -sf http://127.0.0.1:4444/status >/dev/null || { echo "::error::tauri-driver 가 뜨지 않았다"; cat "$driver_log"; exit 1; }

# ③ 시나리오.
node "$here/run-linux.mjs"

#!/usr/bin/env bash
# 이미 컴파일한 Linux 앱을 묶는다(deb·AppImage). 묶기 도구를 **내려받다** 실패했을 때만 다시 한다.
#
#   linux-bundle.sh <실행 파일> <묶는 명령…>
#
# Tauri 는 AppImage 를 묶을 때 스크립트를 raw.githubusercontent.com 등에서 받고, 받기에 실패해도 다시 하지 않는다.
# 그 서버가 잠깐 503 을 주면 상관없는 PR 이 빨개진다.
#
# 다시 하는 조건은 둘 다다: 묶기 오류 바로 앞 줄이 `Downloading …` 이고, 오류가 잠깐의 것(HTTP 408·429·5xx, 연결
# 문제)이다. 그 밖의 실패(404, linuxdeploy 실패, 설정 오류 …)는 처음 종료 코드 그대로 바로 끝난다. 컴파일은 이
# 스크립트 앞 단계라 여기서 다시 돌지 않는다. 다시 한 때는 `::warning::` 을 남긴다.
#
# 그보다 앞서 `linux-bundle-tools.sh` 가 플러그인 스크립트 둘을 정해 둔 판으로 받아 둔다. Tauri 가 그것을 두고 새로
# 받았으면 묶기에 성공했어도 실패로 끝낸다. `tauri … --verbose` 로 부르지 않는다 — 두 판정이 읽는 `Downloading …` 줄과
# 오류 줄 사이에 다른 기록이 끼어 다시 하지 않게 된다.
#
# 실행 파일은 시도마다 처음 것으로 되돌린다. Tauri 는 묶는 형식을 실행 파일에 새겨 두는데(updater 가 읽는다)
# 실패하면 지우지 않는다 — 그대로 다시 묶으면 deb 안의 앱이 자기를 AppImage 로 안다.
set -euo pipefail

app="$1"
shift
# 다시 하기 전에 쉬는 초. 개수가 곧 다시 하는 횟수다.
read -r -a waits <<<"${LINUX_BUNDLE_WAITS:-10 30 60}"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cp "$app" "$tmp/app"

download_failed() {
  sed $'s/\x1b\\[[0-9;]*m//g' "$tmp/log" | awk '
    /failed to bundle project/ {
      if (prev ~ /^ *Downloading https?:\/\// &&
          tolower($0) ~ /http status: (408|429|5[0-9][0-9])|timeout|timed out|connection|host not found|failed to lookup address|unexpected end of file|stalled|peer disconnected|tls close_notify/) ok = 1
      exit
    }
    NF { prev = $0 }
    END { exit !ok }'
}

for ((n = 0; ; n++)); do
  cat "$tmp/app" >"$app"
  rc=0
  "$@" 2>&1 | tee "$tmp/log" || rc=$?
  if [ "$rc" -eq 0 ]; then
    if grep -qE 'Downloading .*linuxdeploy-plugin-(gtk|gstreamer)\.sh' "$tmp/log"; then
      echo "::error::미리 받아 둔 linuxdeploy 플러그인을 쓰지 않고 새로 받았다 — linux-bundle-tools.sh 의 폴더·이름을 고친다"
      exit 1
    fi
    exit 0
  fi
  if ! download_failed; then exit "$rc"; fi
  if [ "$n" -ge "${#waits[@]}" ]; then
    echo "::error::묶기 도구를 $((n + 1))번 모두 내려받지 못했다"
    exit "$rc"
  fi
  echo "::warning::묶기 도구를 내려받지 못했다 — ${waits[$n]}초 뒤 다시 묶는다($((n + 1))/${#waits[@]})"
  sleep "${waits[$n]}"
done

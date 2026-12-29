#!/usr/bin/env bash
# Tauri 가 AppImage 를 묶을 때 쓰는 linuxdeploy 플러그인 스크립트 둘을 정해 둔 커밋으로 미리 받아 둔다.
#
#   linux-bundle-tools.sh
#
# Tauri 는 이 둘을 묶을 때마다 raw.githubusercontent.com 의 `master` 에서 받는데, 그 서버가 가끔 503 을 준다. 도구
# 폴더에 파일이 이미 있으면 받지 않으므로 여기서 github.com 의 git 으로 받아 둔다. Tauri 가 이 파일들을 쓰지 않게
# 되면 `linux-bundle.sh` 가 실패로 알린다.
#
# 판 올리기: 새 커밋의 스크립트를 읽어 보고, 커밋과 sha256 을 함께 바꾼다.
set -euo pipefail

# Tauri 의 도구 폴더(`dirs::cache_dir()` 아래 `tauri`).
tools="${XDG_CACHE_HOME:-$HOME/.cache}/tauri"
# 다시 받기 전에 쉬는 초. 개수가 곧 다시 하는 횟수다.
read -r -a waits <<<"${LINUX_BUNDLE_WAITS:-10 30 60}"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tools"

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

# put <이름> <커밋> <sha256> — 저장소 이름과 스크립트 이름이 같다.
put() {
  local name="$1" commit="$2" want="$3" n got
  git init -q "$tmp/$name"
  for ((n = 0; ; n++)); do
    if git -C "$tmp/$name" fetch -q --depth 1 "https://github.com/tauri-apps/$name" "$commit"; then break; fi
    if [ "$n" -ge "${#waits[@]}" ]; then
      echo "::error::$name 을 $((n + 1))번 모두 받지 못했다"
      exit 1
    fi
    echo "::warning::$name 을 받지 못했다 — ${waits[$n]}초 뒤 다시 받는다($((n + 1))/${#waits[@]})"
    sleep "${waits[$n]}"
  done
  git -C "$tmp/$name" show "$commit:$name.sh" >"$tmp/$name.sh"
  got="$(sha256 "$tmp/$name.sh")"
  if [ "$got" != "$want" ]; then
    echo "::error::$name.sh 의 sha256 이 다르다: $got"
    exit 1
  fi
  install -m 755 "$tmp/$name.sh" "$tools/$name.sh"
  echo "ok  $tools/$name.sh ($commit)"
}

put linuxdeploy-plugin-gtk \
  dda522bce37387f1b853d9095713bfaa924c8423 \
  7804c9eef13e59bf2783aad9882ef9db8f3f3f9e8d631874b1d348d550a3693f
put linuxdeploy-plugin-gstreamer \
  2a2e67491c32995a3f279ad0ecbe77abd512b42a \
  c107b49d84edbffc6ab226ed1007e0626a4f7aa2c3a36b7782bef62351d49e94

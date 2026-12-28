#!/usr/bin/env bash
# Tauri 가 AppImage 를 묶을 때 쓰는 외부 도구 여섯을 정해 둔 판으로 미리 받아 둔다.
#
#   linux-bundle-tools.sh
#
# Tauri 는 도구 폴더에 파일이 이미 있으면 받지 않는다. 그래서 여기서 받아 sha256 을 확인하고 그 이름으로 둔다.
# AppImage runtime(만든 AppImage 의 앞머리 실행 파일)만은 Tauri 가 아니라 appimagetool 이 묶을 때 받는데,
# `linux-bundle.sh` 가 여기 둔 파일을 `LDAI_RUNTIME_FILE` 로 넘긴다. 둘 다 정말 쓰였는지도 그 스크립트가 본다.
#
# 판 올리기: 새 판을 살펴보고 주소(커밋)와 sha256 을 함께 바꾼다. `continuous` 처럼 내용이 바뀌는 주소를 쓰지
# 않는다 — 그쪽이 새로 올릴 때마다 여기 sha256 과 어긋나 릴리즈가 멈춘다.
set -euo pipefail

# Tauri 의 도구 폴더(`dirs::cache_dir()` 아래 `tauri`).
tools="${XDG_CACHE_HOME:-$HOME/.cache}/tauri"
# 다시 받기 전에 쉬는 초. 개수가 곧 다시 하는 횟수다.
read -r -a waits <<<"${LINUX_BUNDLE_WAITS:-10 30 60}"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tools"

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

# retry <이름> <받는 명령…>
retry() {
  local name="$1" n
  shift
  for ((n = 0; ; n++)); do
    if "$@"; then return; fi
    if [ "$n" -ge "${#waits[@]}" ]; then
      echo "::error::$name 을 $((n + 1))번 모두 받지 못했다"
      exit 1
    fi
    echo "::warning::$name 을 받지 못했다 — ${waits[$n]}초 뒤 다시 받는다($((n + 1))/${#waits[@]})"
    sleep "${waits[$n]}"
  done
}

# put <도구 폴더에 둘 이름> <sha256> — `$tmp/<이름>` 의 내용이 맞을 때만 둔다.
put() {
  local name="$1" want="$2" got
  got="$(sha256 "$tmp/$name")"
  if [ "$got" != "$want" ]; then
    echo "::error::$name 의 sha256 이 다르다: $got"
    exit 1
  fi
  install -m 755 "$tmp/$name" "$tools/$name"
  echo "ok  $tools/$name ($want)"
}

# script <이름> <커밋> <sha256> — 저장소 이름과 스크립트 이름이 같다. raw 주소는 가끔 503 을 줘 git 으로 받는다.
script() {
  local name="$1" commit="$2"
  git init -q "$tmp/$name"
  retry "$name" git -C "$tmp/$name" fetch -q --depth 1 "https://github.com/tauri-apps/$name" "$commit"
  git -C "$tmp/$name" show "$commit:$name.sh" >"$tmp/$name.sh"
  put "$name.sh" "$3"
}

# binary <이름> <github.com 아래 주소> <sha256>
binary() {
  retry "$1" curl -fsSL --proto '=https' --connect-timeout 20 --max-time 300 -o "$tmp/$1" "https://github.com/$2"
  put "$1" "$3"
}

script linuxdeploy-plugin-gtk \
  dda522bce37387f1b853d9095713bfaa924c8423 \
  7804c9eef13e59bf2783aad9882ef9db8f3f3f9e8d631874b1d348d550a3693f
script linuxdeploy-plugin-gstreamer \
  2a2e67491c32995a3f279ad0ecbe77abd512b42a \
  c107b49d84edbffc6ab226ed1007e0626a4f7aa2c3a36b7782bef62351d49e94
binary linuxdeploy-x86_64.AppImage \
  tauri-apps/binary-releases/releases/download/linuxdeploy/linuxdeploy-x86_64.AppImage \
  e762bea85c8eb0d4b3508d46e5c1f037f717d0f9303ae3b4aafc8b04991fa1ef
binary AppRun-x86_64 \
  tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64 \
  f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f
binary linuxdeploy-plugin-appimage.AppImage \
  linuxdeploy/linuxdeploy-plugin-appimage/releases/download/1-alpha-20250213-1/linuxdeploy-plugin-appimage-x86_64.AppImage \
  992d502a248e14ab185448ddf6f6e7d25558cb84d4623c354c3af350c25fccb3
binary runtime-x86_64 \
  AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
  2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

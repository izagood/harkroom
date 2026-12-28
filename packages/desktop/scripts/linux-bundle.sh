#!/usr/bin/env bash
# 이미 컴파일한 Linux 앱을 묶고(deb·AppImage), `linux-bundle-tools.sh` 가 받아 둔 도구만 쓰였는지 본다.
#
#   linux-bundle.sh <bundle 폴더> <묶는 명령…>
#
# 묶는 동안에는 아무것도 새로 받지 않아야 한다. Tauri 를 올려 도구의 이름이나 자리가 바뀌면 Tauri 는 말없이 새로
# 받아 묶기에 성공하므로, 그때 여기서 실패로 알린다. 받기에 실패했을 때 다시 하는 것은 `linux-bundle-tools.sh` 의 몫이다.
set -euo pipefail

bundle="$1"
shift
runtime="${XDG_CACHE_HOME:-$HOME/.cache}/tauri/runtime-x86_64"
if [ ! -s "$runtime" ]; then
  echo "::error::AppImage runtime 이 없다: $runtime — linux-bundle-tools.sh 를 먼저 돌린다"
  exit 1
fi

log="$(mktemp)"
trap 'rm -f "$log"' EXIT
LDAI_RUNTIME_FILE="$runtime" "$@" 2>&1 | tee "$log"

if grep -qE 'Downloading .*https?://' "$log"; then
  echo "::error::미리 받아 둔 묶기 도구를 쓰지 않고 새로 받았다 — linux-bundle-tools.sh 의 폴더·이름을 고친다"
  exit 1
fi

# appimagetool 이 runtime 을 받은 기록은 Tauri 가 보여 주지 않아 산출물에서 본다. AppImage 의 앞머리는 runtime
# 그대로이고, appimagetool 이 채우는 `.digest_md5` 16바이트만 다르다.
size=$(($(wc -c <"$runtime")))
for appimage in "$bundle"/appimage/*.AppImage; do
  if [ ! -f "$appimage" ] || [ "$(wc -c <"$appimage")" -le "$size" ]; then
    echo "::error::AppImage 가 없거나 너무 작다: $appimage"
    exit 1
  fi
  differ=$({ cmp -l "$runtime" <(head -c "$size" "$appimage") 2>&1 || true; } | wc -l)
  if [ "$differ" -gt 16 ]; then
    echo "::error::AppImage 의 runtime 이 받아 둔 것과 다르다: $appimage"
    exit 1
  fi
  echo "ok  $(basename "$appimage") 의 runtime 이 받아 둔 것이다"
done

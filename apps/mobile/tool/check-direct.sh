#!/bin/sh
# 직접 연결 라이브러리가 있고, 애플 비공개 함수 이름이 없는지 본다. 파일이나 `.app` 을 준다.
# 이 함수들은 `dlsym` 으로 찾아서 `nm` 에는 안 보이고 문자열로만 남는다.
set -eu
at="$1"
if [ -d "$at" ]; then
  lib=$(find "$at/Frameworks" -type f -name '*harkroom_phone*' | head -1)
  [ -n "$lib" ] || { echo "앱에 직접 연결 라이브러리가 없다: $at" >&2; exit 1; }
  files=$(find "$at" -type f \( -perm -u+x -o -name '*.dylib' \))
else
  [ -f "$at" ] || { echo "파일이 없다: $at" >&2; exit 1; }
  lib="$at" files="$at"
fi
nm -gU "$lib" | grep -q ' _hk_open$' || { echo "_hk_open 이 없다: $lib" >&2; exit 1; }
echo "$files" | while IFS= read -r f; do
  if strings - "$f" | grep -E 'sendmsg_x|recvmsg_x'; then
    echo "비공개 함수 이름이 들어 있다: $f" >&2
    exit 1
  fi
done
echo "직접 연결 라이브러리 확인: $lib"

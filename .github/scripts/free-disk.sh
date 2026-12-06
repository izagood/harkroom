#!/usr/bin/env bash
# GitHub 기본 우분투 러너의 디스크를 비운다(rust-crates.yml 의 crates·db-tests 잡 맨 앞).
#
# 왜: Rust 서버 시험 바이너리가 늘어 `cargo test --no-run` 단계에서 러너 디스크가 가득 찼다
# (`No space left on device`, 링크 중 `ld ... signal 7 [Bus error]`). 이 잡들이 쓰지 않는 미리 깔린
# SDK·도구를 지워 자리를 낸다. Rust(~/.cargo·~/.rustup)·docker(서비스 컨테이너 postgres)는 건드리지 않는다.
#
# 사용: free-disk.sh        — 전후 `df -h /` 를 잡 로그에 찍는다.
#       free-disk.sh report — 지우지 않고 지금 남은 자리만 찍는다(빌드 뒤 확인용).
set -euo pipefail

if [ "${1:-}" = "report" ]; then
  echo "::group::df -h / (${2:-지금})"
  df -h /
  echo "::endgroup::"
  exit 0
fi

echo "::group::df -h / (비우기 전)"
df -h /
echo "::endgroup::"

# 이 잡들이 쓰지 않는 것만 — 없는 경로는 그냥 넘어간다.
for p in \
  /usr/share/dotnet \
  /usr/local/lib/android \
  /opt/ghc \
  /usr/local/.ghcup \
  /usr/share/swift \
  /usr/local/share/powershell \
  /opt/hostedtoolcache/CodeQL \
  /opt/hostedtoolcache/PyPy \
  /opt/hostedtoolcache/go \
  /opt/microsoft \
  /opt/google
do
  if [ -e "$p" ]; then
    sudo rm -rf "$p"
    echo "지움: $p"
  fi
done

echo "::group::df -h / (비운 뒤)"
df -h /
echo "::endgroup::"

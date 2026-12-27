#!/bin/sh
# 앱 안 직접 연결 라이브러리를 빌드해 `native/` 에 둔다(`hook/build.dart` 가 앱에 넣는다).
#   tool/build-direct.sh          실기기용
#   tool/build-direct.sh sim      시뮬레이터용(Apple Silicon)
# **서명 재료나 비밀값이 있는 자리에서 돌리지 않는다** — 외부 크레이트의 빌드 스크립트가 돈다.
set -eu
cd "$(dirname "$0")/.."
case "${1:-ios}" in
  ios) target=aarch64-apple-ios out=native/ios-arm64 ;;
  sim) target=aarch64-apple-ios-sim out=native/sim-arm64 ;;
  *) echo "알 수 없는 대상: $1" >&2; exit 2 ;;
esac
# Flutter 가 넣는 자리에 맞춰 install name 을 다시 쓴다 — 머리에 자리를 남긴다.
RUSTFLAGS="-C link-arg=-Wl,-headerpad_max_install_names" IPHONEOS_DEPLOYMENT_TARGET=13.0 \
  cargo build --release --locked --target "$target" --manifest-path ../../crates/harkroom-phone/Cargo.toml
mkdir -p "$out"
cp "${CARGO_TARGET_DIR:-../../crates/harkroom-phone/target}/$target/release/libharkroom_phone.dylib" "$out/"
tool/check-direct.sh "$out/libharkroom_phone.dylib"

#!/usr/bin/env bash
# 만든 deb·AppImage 를 **빈 Ubuntu 24.04 컨테이너**에 설치해 띄운다(L1b).
#
#   linux-install-smoke.sh <bundle 폴더> <launch-smoke.sh>
#
# `linux-desktop-build` 의 앞 단계는 deb 을 **풀어서** 띄운다 — 빌드 러너에는 webkit·gtk 개발 패키지가 이미 깔려
# 있어서, deb 의 Depends 가 모자라도 그 단계는 초록이다. 여기서는 아무것도 없는 공식 이미지에서
#   deb      : `apt-get install ./…deb` 가 Depends 를 스스로 끌어오는가 → 세 실행 파일의 공유 라이브러리가 다 찾아지는가
#              → bwrap·socat 이 깔렸는가 → 일반 사용자로 띄워 setup 을 지나 10초를 버티는가
#   AppImage : webkit 을 깔지 않은 다른 빈 컨테이너에서 일반 사용자로 띄워 같은 기동 판정을 지나는가
# 를 본다. 컨테이너에는 FUSE 가 없어 AppImage 는 풀어서 돈다(`APPIMAGE_EXTRACT_AND_RUN=1`).
#
# 이것도 **실물 확인이 아니다** — 데스크톱 세션(GNOME)·로그인·러너 턴은 L3 의 몫이다.
set -euo pipefail
bundle="$(cd "$1" && pwd)"
smoke="$(cd "$(dirname "$2")" && pwd)/$(basename "$2")"
# 공식 ubuntu:24.04(amd64) — 태그가 옮겨 가도 같은 이미지로 돌게 다이제스트로 고정한다.
image="ubuntu:24.04@sha256:b7521181b30c566b297c6b60a0a59124213353c05552c67c76285ffef2866486"

deb="$(cd "$bundle" && ls deb/*.deb)"
appimage="$(cd "$bundle" && ls appimage/*.AppImage)"

echo "=== deb 컨트롤 ==="
dpkg-deb -f "$bundle/$deb" Package Version Architecture Depends Recommends

run() { # run <이름> <컨테이너 안 스크립트>
  echo "=== $1 ==="
  docker run --rm --platform linux/amd64 \
    -v "$bundle:/b:ro" -v "$smoke:/smoke.sh:ro" \
    -e DEB="/b/$deb" -e APPIMAGE_PATH="/b/$appimage" \
    "$image" bash -euo pipefail -c "$2"
}

# 시험 도구(xvfb·openssl·ps)는 앱 의존을 확인한 **뒤에** 깐다 — 먼저 깔면 그 의존이 모자란 라이브러리를 메운다.
harness='apt-get install -y -qq --no-install-recommends xvfb xauth openssl procps >/dev/null
useradd -m alice'

run "deb: 빈 24.04 에 apt 설치 → 기동" '
export DEBIAN_FRONTEND=noninteractive
grep PRETTY_NAME /etc/os-release; uname -m
apt-get update -qq
apt-get install -y -qq "$DEB" >/dev/null
pkg="$(dpkg-deb -f "$DEB" Package)"
dpkg-query -W -f "설치됨 \${Package} \${Version} \${Status}\n" "$pkg"
for b in bwrap socat; do printf "의존 %-6s %s\n" "$b" "$(command -v "$b" || echo 없음)"; command -v "$b" >/dev/null; done
missing=0
for f in harkroom-desktop harkroom-operator harkroom-runner; do
  p="/usr/bin/$f"
  test -x "$p" || { echo "::error::설치본에 실행 파일이 없다: $p"; missing=1; continue; }
  nf="$(ldd "$p" | grep "not found" || true)"
  if [ -n "$nf" ]; then echo "::error::$p 의 공유 라이브러리가 없다:"; echo "$nf"; missing=1
  else echo "ok  $p 공유 라이브러리 $(ldd "$p" | wc -l)개 모두 찾음"; fi
done
[ "$missing" -eq 0 ]
'"$harness"'
runuser -u alice -- env LAUNCH_SMOKE_MATCH=/usr/bin/harkroom- xvfb-run -a /smoke.sh /usr/bin/harkroom-desktop 10
'

# AppImage 는 gtk·pango·fribidi 같은 데스크톱 기본 라이브러리를 **동봉하지 않는다**(첫 실측: 아무것도 없는
# 컨테이너에서 libfribidi.so.0 을 못 찾아 127 로 끝났다). Ubuntu 데스크톱에는 늘 있는 것이라 gtk3 만 깔아
# 데스크톱 바닥을 흉내 내고(두 번째 실측: libEGL.so.1 도 호스트 몫이라 mesa EGL·GLES·gbm 을 같이 깐다), webkit 은 깔지 않아 AppImage 가 그것을 스스로 싣는지를 본다.
run "AppImage: gtk3 만 있고 webkit 없는 24.04 → 기동" '
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends libgtk-3-0t64 libegl1 libgles2 libgbm1 >/dev/null
'"$harness"'
if dpkg-query -W libwebkit2gtk-4.1-0 >/dev/null 2>&1; then echo "::error::시험 도구가 webkit 을 끌어왔다 — AppImage 동봉 확인이 무의미하다"; exit 1; fi
cp "$APPIMAGE_PATH" /home/alice/app.AppImage && chown alice /home/alice/app.AppImage && chmod +x /home/alice/app.AppImage
runuser -u alice -- env APPIMAGE_EXTRACT_AND_RUN=1 LAUNCH_SMOKE_MATCH=/tmp/appimage_extracted_ xvfb-run -a /smoke.sh /home/alice/app.AppImage 10
'
echo "ok  deb·AppImage 모두 빈 Ubuntu 24.04 에서 설치·기동"

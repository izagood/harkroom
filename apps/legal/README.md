# apps/legal — harkroom.com 처리방침·약관·지원

App Store 에 거는 정책 쪽을 harkroom.com 맨 주소에서 정적으로 낸다.

| 주소 | 쪽 |
|---|---|
| `/privacy` · `/ko/privacy` | 개인정보 처리방침 |
| `/terms` · `/ko/terms` | 이용약관 |
| `/support` · `/ko/support` | 지원(문의) |

- 본문: `src/<en|ko>/<쪽>.html` 조각(첫 줄 `<!-- title: … -->`). 시행일·문의 주소는 `build.mjs` 맨 위 상수다.
- 굽기: `node build.mjs` → `dist/`. 의존성 없다.
- 이미지: `ghcr.io/izagood/harkroom-legal` — nginx-unprivileged, 8080, `/healthz`, 스크립트 없음(CSP `script-src 'none'`).
  워크플로 `.github/workflows/legal-image.yml` 이 PR 에서는 굽고 띄워 보기만, main 에서는 `:sha-<7>`·`:main` 을 민다.
- 배포는 homelab gitops 가 한다. 이 폴더만 바뀐 머지는 서버 이미지를 다시 굽지 않는다.
- 문구를 바꾸면 ko·en 을 같이 고치고 그 쪽의 시행일을 올린다(처리방침과 약관은 따로다). 수집 항목은 `apps/mobile/ios/Runner/PrivacyInfo.xcprivacy` 와 맞춘다.

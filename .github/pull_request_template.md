<!--
PR 제목·본문은 한국어나 영어로 쓴다(CONTRIBUTING.md 「Language Convention」).
You can write the PR title and description in English or Korean.
제목 형식: type(scope): 설명 (#이슈번호)   예) fix(desktop): 스레드 패널이 닫히지 않는다 (#123)
-->

## 무엇을 · 왜

<!-- 바꾼 것과 그 이유. 관련 이슈가 있으면 `Closes #번호` 로 잇는다 -->

## 어떻게

<!-- 접근 방식. 고르지 않은 대안이 있었다면 왜 버렸는지 -->

## 검증

<!-- 실제로 돌린 것만 적는다. 화면이 바뀌면 무엇이 달라졌는지 글로 적는다.
본문에 이미지·첨부를 넣으면 `pr-guard` 체크가 실패한다 -->

- [ ] 바꾼 패키지의 타입체크: `cd packages/<p> && npx tsc -p .`
- [ ] 바꾼 패키지의 테스트 전체: `pnpm --filter @harkroom/<p> test`
- [ ] 버그 수정이면 회귀 테스트가 **수정 전에 빨갛고** 수정 후 초록인 것을 확인했다
- [ ] 공용 타입(`packages/shared`)을 건드렸다면 모든 패키지 타입체크를 돌렸다

## 데이터 마이그 (해당 없으면 이 절을 지운다)

<!--
새 마이그레이션이 큰 표(message·thread_stat·audit_log 등)를 고치거나 잠그면 채운다.
`migration-risk` 체크가 실패한 PR 은 이 칸을 보고 사람이 OK 해야 머지된다. 규칙과 안전한 꼴은 docs/migrations.md.
어림이 아니라 잰 값을 적는다. 못 쟀으면 「못 잼」이라고 쓴다.
-->

| 항목 | 값 |
|---|---|
| 대상 표 · 고치는 줄 수(운영 최대 테넌트) | |
| 같은 크기 DB 에서 잰 실제 시간 | |
| tx 크기(나눠 쓰기 단위) · 마이그 밖 배치인가 | |
| 잠금 범위(어떤 잠금 · 무엇이 얼마나 기다리나) | |
| timeout(lock · statement) | |
| 진행 시각(한가한 때 · 미리 알림) | |
| 되돌리기 | |

## 체크

- [ ] 새 화면 문구는 i18n 키로 넣고 `en.ts`·`ko.ts` 를 둘 다 채웠다
- [ ] 앱이 서버의 새 기능에 기대면 `MIN_SERVER_VERSION` 을 올렸다(`packages/shared/src/compat.ts`) — 해당 없으면 지운다
- [ ] 본문과 로그에 토큰·비밀번호가 없다
- [ ] `.gitleaks.toml`·`.gitleaksignore` 를 바꿨다면 security 검토를 받았다(비밀 검사는 base 의 설정으로 돈다) — 해당 없으면 지운다

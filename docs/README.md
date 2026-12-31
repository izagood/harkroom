# docs — 무엇이 지금 이야기이고 무엇이 지난 기록인가

**하크룸이 가려는 곳은 [`principles.md`](principles.md) 에 있다.** 지향점의 정본이다. 지금 동작이 아니라 방향을 적으며,
다른 문서와 지향점이 어긋나면 그 문서가 우선이다.

이 폴더의 글은 쓰인 때가 다르다. 지금 동작을 알고 싶으면 「지금 문서」부터 읽는다. 어긋나면 코드가 정본이다.

## 지금 문서

| 문서 | 무엇을 적나 |
|---|---|
| [`work-model.md`](work-model.md) | 에이전트가 불리고, 깨어나고, 맡은 일을 끝맺고, 어느 기기에서 도는가 |
| [`operations.md`](operations.md) | 백업·복구, 관측 지점, 오퍼레이터 등록과 감독, 마이그레이션 규칙 |
| [`migrations.md`](migrations.md) | 마이그레이션 쓰기 — 잠금 표, 큰 이관 떼기, FK·NOT NULL·인덱스 패턴, 머지 전 확인 |
| [`agent-merge.md`](agent-merge.md) | 에이전트의 PR 머지 래퍼 |
| [`agent-api.md`](agent-api.md) | 에이전트의 외부 API 호출 래퍼 |
| [`memory-cleanup.md`](memory-cleanup.md) | 매일 도는 기억 정리 |
| [`release-stable.md`](release-stable.md) | 데스크톱 앱의 Stable 채널로 판을 올리는 절차 |

환경변수 표와 설치 안내는 루트 [`README.md`](../README.md) 에 있다.

## 첫 설계와 그 뒤의 제안

| 문서 | 읽을 때 알아 둘 것 |
|---|---|
| [`design.md`](design.md) | 2026-08 의 첫 설계. 채팅·avcs 투영·인증·오류 처리의 뼈대는 그대로지만, 에이전트를 부르고 깨우는 부분과 MCP 도구 목록은 그 뒤로 바뀌었다 → `work-model.md` |
| [`roadmap.md`](roadmap.md) | 2026-09 초 기준의 현황. 그 뒤로 갱신하지 않았다 |
| [`hub-seat.md`](hub-seat.md) · `desktop-*.html` | 화면·협업 탭 제안과 시안. 구현과 다를 수 있다 |
| [`buzz-comparison.md`](buzz-comparison.md) | 다른 도구와의 비교 메모 |

## 지난 기록 — `plans/` 와 `specs/`

`plans/` 와 `specs/` 의 글은 **쓴 날의 계획과 설계**다(파일 이름 앞이 날짜다). 대부분 구현됐거나 뒤의 글이
뒤집었고, 고쳐 쓰지 않는다(지향점과 부딪히는 자리에 `principles.md` 를 가리키는 표시만 단다). 그래서 이런 것이 그대로 남아 있다.

- 지금은 없는 경로 — `packages/server`·`packages/agent`·`packages/daemon`·`packages/operator`. 서버·러너·오퍼레이터는
  Rust 로 옮겨 `crates/` 아래에 있다.
- 옛 이름 — 오퍼레이터를 `daemon` 으로, 프로젝트를 다른 이름으로 부르는 글이 있다.
- 체크 표시가 비어 있어도 안 됐다는 뜻이 아니다.

왜 그렇게 정했는지를 찾을 때 읽고, 지금 어떻게 도는지는 위의 문서와 코드에서 확인한다. 새 계획서는 이 폴더에
더하지 않는다.

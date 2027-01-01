# docs — 문서 목차

이 폴더에는 하크룸을 설치하고, 운영하고, 기여하는 데 필요한 글을 둔다. 문서와 코드가 어긋나면 코드가 정본이다.
설치 안내와 환경변수 표는 루트 [`README.md`](../README.md), 기여 방법은 [`CONTRIBUTING.md`](../CONTRIBUTING.md) 에 있다.

## 운영

| 문서 | 무엇을 적나 |
|---|---|
| [`operations.md`](operations.md) | 백업·복구, 관측 지점, 오퍼레이터 등록과 감독, 마이그레이션 규칙 |
| [`agent-merge.md`](agent-merge.md) | 에이전트의 PR 머지 래퍼 |
| [`agent-api.md`](agent-api.md) | 에이전트의 외부 API 호출 래퍼 |
| [`memory-cleanup.md`](memory-cleanup.md) | 매일 도는 기억 정리 |

## 구조와 개발

| 문서 | 무엇을 적나 |
|---|---|
| [`work-model.md`](work-model.md) | 에이전트가 불리고, 깨어나고, 맡은 일을 끝맺고, 어느 기기에서 도는가 |
| [`migrations.md`](migrations.md) | 마이그레이션 쓰기 — 잠금 표, 큰 이관 떼기, FK·NOT NULL·인덱스 패턴, 머지 전 확인 |
| [`design.md`](design.md) | 2026-08 의 첫 설계. 채팅·avcs 투영·인증·오류 처리의 뼈대는 그대로지만, 에이전트를 부르고 깨우는 부분과 MCP 도구 목록은 그 뒤로 바뀌었다 → `work-model.md` |

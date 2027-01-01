# 에이전트 머지 권한

에이전트가 PR 을 머지하는 길은 하나다: 오퍼레이터의 `harkroom-operator merge` 래퍼. 권한은 서버 표가 정하고,
러너는 그 턴에만 허용 규칙을 준다.

## 이것은 실수 방지 장치이지 경계가 아니다

머지 권한은 서버 표(`account_grant` 의 `repo.merge`)와 래퍼가 지키는 **실수 방지 장치**다. 같은 OS 사용자로 도는 프로세스를 가르는 격리 경계는 아니다.
경계가 필요하면 격리나 서버 쪽 머지로 간다.

## 흐름

1. 소유자(사람)가 설정 › 에이전트에서 `repo.merge` 를 저장소 단위로 준다. scope 는 `repo:<owner>/<name>` 하나뿐이고
   전역은 없다. admin 역할은 거두기만 한다.
2. 러너가 멘션 턴을 띄울 때 `GET /agent/merge-grants` 를 읽는다. 저장소가 하나라도 있으면 claude 에
   `--allowedTools "Bash(<operatorBin> merge:*)"` 를 준다. 모든 auto 멘션 턴에는 `--disallowedTools` 로
   `gh pr merge:*`·`gh api -X PUT:*`·`gh api --method PUT:*`·`git push origin main`(과 `HEAD:main`·`-u`·`--force` 꼴)을
   막는다. 규칙은 접두(`:*`) 아니면 정확 일치다 — 나머지는 권한 분류기가 맡는다.
   readonly(plan) 턴과 인터랙티브 턴은 argv 를 그대로 둔다. 파일(계정 config·워크스페이스 settings)에는 아무것도
   쓰지 않는다 — 파일에 쓰면 같은 계정 풀의 모든 에이전트에 퍼진다.
3. 에이전트가 `<operatorBin> merge <owner/name> <n> --head <sha>` 를 부른다. 래퍼는 브릿지와 같은 소켓으로
   오퍼레이터에 묻는다. 토큰도 임대도 래퍼 프로세스에는 없다. `--approval` 같은 승인 id 는 받지 않는다 — 승인 근거는
   서버가 그 턴을 띄운 메시지로 판정한다.
4. 오퍼레이터가 ① 인자 모양 ② 턴 임대 ③ 서버 `POST /agent/merge-checks`(grant 정확 일치 또는 조직 grant `owner/*`, 그 턴을 띄운 메시지가
   사람 글인지) ④ `gh pr view`(OPEN·draft 아님·head 일치·CLEAN·체크 초록 — `UNSTABLE` 이면 필수 체크만, 아래) ⑤ `gh pr merge --squash
   --match-head-commit`(대상 브랜치가 merge queue 를 쓰면 대신 큐에 넣는다 — 아래) ⑥ `POST /agent/merge-results` 순으로 한다.
   서버에 닿지 않으면 머지하지 않는다.
5. 서버가 그 턴의 스레드에 시스템 줄을 남긴다(`🔀 owner/repo#N 머지됨 · sha · 권한: handle (래퍼 보고)`). "래퍼
   보고"인 이유: 서버가 GitHub 에서 직접 확인한 것이 아니다.

## 설정

머지에 쓸 gh 계정은 `operator.json` 의 `merge.ghUser` 다(`gh auth token -u <ghUser>` 로 토큰을 받는다). 앱의
설정 › 에이전트 › 상세의 머지 절에서 「머지에 쓸 GitHub 계정」으로 고른다 — 그 에이전트가 이 기기에 배정돼 있고
보는 사람이 소유자일 때 보인다. 목록은 이 기기 gh 에 로그인된 계정이고(`gh auth status --json hosts`, 토큰은 읽지
않는다), 오퍼레이터는 그 순간 목록에 있는 이름만 받는다. 처음 값은 비어 있고 저절로 정해지지 않는다. 바꾸면
오퍼레이터 로그에 한 줄 남는다. 손으로 적어도 된다.
**없으면 래퍼는 머지하지 않는다**(`no_gh_user`). gh 의 활성 계정으로 넘어가지 않는 이유: 활성 계정이 무엇이든 그
신원으로 머지되고, 서버는 저장소 이름을 가리지 않는다. 활성 계정이 다른 조직 저장소에 쓰기 권한을 가진 계정일 수
있다. `ghUser` 를 한 계정으로 고정하면 그 계정이 쓸 수 없는 저장소(다른 조직 저장소)는 래퍼로 머지할 수 없다 — "다른
조직 저장소는 상시 권한 없음"을 기계로 지키는 자리가 이 칸이다.

```json
{ "communities": { "…": { "agents": {} } }, "merge": { "ghUser": "the-merging-account" } }
```

## 거절 카드 [7일 주기]

판정이 `not_granted` 이고 **나머지 판정은 통과**(임대·저장소 이름·그 턴을 띄운 것이 사람)하면 서버가 거절 기록(`merge_denial`)을
남기고 `merge-checks` 의 403 본문에 `denialId` 를 싣는다. 에이전트가 `message.ask` 에 `mergeDenialId` 로 그것을 실으면 서버가
기록에서 저장소·PR·에이전트 칸을 채운 카드를 세운다(에이전트 본문과 따로). 같은 날 같은 저장소·스레드면 새 카드 대신 횟수가 오른다.

- 버튼은 ask 선택지가 아니다. `POST /agents/:id/merge-denials/:denialId/grant` — 사람 **세션**만(PAT·에이전트 토큰 403), 그
  에이전트의 소유자만, `:id` 가 기록의 에이전트와 같아야 하고, 기록은 한 번만 쓴다. scope·기한은 본문에서 받지 않는다(기록과 7일).
- 새 카드는 **권한 요청 카드**로 선다(P4). 소유자는 [승인하고 다시 시도](그 저장소 7일 grant) 또는 **[이번 한 번 머지]**
  (`POST /agents/:id/permission-requests/:rid/approve-once`, 본문 `ghUser`·`relaxChecks` 뿐)를 고른다. 1회 승인은 거절 기록의
  (PR, head, 스레드)에 묶이고 24시간 안에 한 번만 쓰인다 — `checkMerge` 가 임대·저장소 모양을 본 뒤 grant·사람 턴 판정 대신 이것을
  소모한다. `cause_not_human` 거절도 카드가 선다. 래퍼는 소모 전에 기록의 계정·head 로 읽기 전용 사전 확인을 하고, 승인 계정만 쓴다.
- 배포 저장소라고 따로 막지 않는다(소유자 10-10) — 모든 저장소가 같은 규칙이다. 배포 저장소의 안전장치는 GitHub 쪽에 둔다.
- **조직 grant `owner/*`**(10-09): 설정 화면에서 소유자가 `owner/*` 로 주면 그 owner 의 저장소 전부(앞으로 생길 것 포함)에 맞는다.
  `*` 는 저장소 자리 전체에만 온다 — `*`·`*/*`·owner 자리의 `*`·`owner/ab*` 는 400. `permission.request` 로는 청하지 못한다(`org_wide`) — 승인 한 번에 조직이 통째로 열리지 않게.
  래퍼·판정의 **실제 저장소** 자리는 여전히 `owner/name` 하나다(`repoScope`), grant 를 주고 거두는 자리만 `repoGrantScope`.
- 주고 나서 소유자가 같은 카드에서 「다시 머지」를 고르면 F4(소유자가 에이전트 자신의 카드에 답함)로 새 턴이 뜬다.
- 에이전트는 그 기기 사용자의 권한으로 돕니다. 믿는 에이전트만 기기에 허용하세요.
- 거절 기록은 늘지 않게 묶는다: 같은 (에이전트, 저장소, 스레드)에 안 쓴 기록이 있으면 그것을 다시 쓰고(PR·head 만 바꾼다),
  새 기록은 에이전트마다 24시간에 20개까지다. 넘으면 `not_granted` 는 그대로이고 `denialId` 만 없다.
- 래퍼는 `denialId` 를 에이전트 답의 `error.denialId` 로 그대로 넘긴다(uuid 모양일 때만). 프롬프트가 "그 값을 `mergeDenialId` 로
  실어 카드를 세워라, `to`·`mirrorOf` 는 싣지 마라"를 지시한다.

## CI 실패 무시 1회 승인

CI 오류를 고치는 PR 처럼 CI 가 빨간 채로 머지해야 할 때가 있다. 기본은 그대로 「CI 초록」이다(초록의 기준은 아래 `UNSTABLE` 절 —
저장소의 required 집합을 따르므로, required 를 하찮은 체크 하나로만 두면 그만큼 느슨해진다. 이것은 저장소 정책의 몫이다).
소유자가 명시적으로 승인하면 **그 PR·그 head 한 번만** CI 조건 없이 머지한다.

- 7일 grant 가 있어도 래퍼가 `ci_not_green`, 또는 `not_mergeable` + `UNSTABLE` 로 거절하면 실패 보고(`/agent/merge-results`)에
  `ciRefusal{code, mergeState, checks}` 를 싣는다. 서버는 **같은 임대로 판정을 통과한 그 repo·PR·head** 의 보고에서만 거절 기록
  (reason `ci_not_green`, 실패 체크 이름)을 남기고 `denialId` 를 돌려준다. 묶음·하루 상한은 위 거절 기록과 같다(CI 기록끼리만 다시 쓴다).
  체크 이름은 서버가 다시 거른다 — 제어·서식(bidi 포함) 문자를 빼고, 이름당 80자·20개까지.
- 카드는 [이번 한 번 머지] 하나다. 서버가 막는다: 이 기록으로는 7일 grant 를 만들 수 없고(400 `ci_card_once_only`, 두 길 다),
  `relaxChecks:false` 승인도 받지 않는다(400 `relax_required`). 승인은 사람 세션·소유자만, 카드가 보여 준 PR·head 가 다르면 409 `card_stale`.
- **쓰는 턴도 사람이 띄운 것**이어야 한다(`merge_approval.ci_override`) — 사람 글, 또는 소유자가 에이전트의 카드에 답한 턴. wake·에이전트
  위임 턴에서는 판정도 peek 도 이 승인을 고르지 않는다(남는다).
- 승인을 쓴 순간 「🔓 … CI 실패 무시 승인으로 머지 시도 · 승인: handle」 줄이 선다. 머지 보고에는 래퍼가 그때 다시 읽은 초록 아닌
  체크 이름(`ignoredChecks`)을 싣고, 줄에 「· CI 실패 무시 승인 · 무시: …」, 승인 때 본 목록보다 늘었으면 「(승인 뒤 늘어남)」을 붙인다.
  감사(`repo.merge.merged`)에는 approvalId·approvedBy·이름 목록이 남는다.
- **CI 를 건너뛰는 승인은 CI 만 건너뛴다**(relaxChecks — 이 카드와 기존 카드의 「체크 판정은 GitHub 에 맡기기」 둘 다): `mergeStateStatus` 가
  CLEAN·UNSTABLE·HAS_HOOKS 일 때만 지나가고, DIRTY(충돌)·BEHIND·UNKNOWN·BLOCKED(리뷰 필수 같은 브랜치 보호)·draft 는 승인이 있어도 래퍼가
  거절한다. 이 거절은 승인을 쓰기 **전** 사전 확인에서 나므로 승인은 남고 거절 기록도 생기지 않는다. 필수 체크 빨강 때문에 생긴 BLOCKED 를
  가려 푸는 것은 다음 단계로 따로 설계한다.
- **`UNKNOWN` 은 바로 거절하지 않는다.** base 가 방금 움직이면 GitHub 이 `mergeStateStatus` 를 잠깐 `UNKNOWN`(계산 중)으로 준다. 머지 길은
  그때 2초 쉬고 관문 전체를 다시 읽는다(최대 4번, 합쳐 8초 — `pr_gate.rs` `inspect_settled`). 다시 읽어 나온 상태로 판정하고, 끝까지
  `UNKNOWN` 이면 `not_mergeable` 로 거절한다(머지하지 않는다 — 같은 명령을 다시 부르면 된다). 상태 읽기(`pr.status`·PR 감시)는 기다리지 않는다.
- 카드: 제목 「CI 실패 무시하고 이번 한 번 머지」, 실패 체크 이름(앱이 한 번 더 거르고 텍스트로만), PR 링크·head 9자. 체크박스·7일 버튼이 없다.
- 승인 없이 비필수 체크를 무시하고 머지한 경우(`UNSTABLE`, 필수 체크 초록)도 같은 `ignoredChecks` 로 줄·감사에 이름이 남는다.

## 체크 판정 — 같은 이름의 실행 여럿

같은 head 에 같은 이름의 체크가 실행 여럿으로 남는다(재실행, PR 본문 수정으로 다시 돈 workflow). 래퍼는 이름(check-run 은
workflow 이름 + 체크 이름, status-context 는 context)별로 **가장 늦게 시작한(`startedAt`) 실행 하나**만 센다 — GitHub 의
required checks 판정과 같다. 옛 실패가 새 초록을 막지 않고, 옛 초록이 새 빨강을 덮지 않으며, 최신이 아직 돌면 초록이 아니다.
취소(CANCELLED)된 실행은 최신으로 고르지 않는다(전부 취소면 초록 아님). 시각을 모르는 실행(대기 중이면 시각이 없다)이 끼었거나
최신이 동률이면 그 실행들이 모두 초록이어야 초록이다. `CLEAN` 판정과 `UNSTABLE` 의 필수 체크 판정 둘 다 이 규칙을 쓴다.

## 더한 허락을 뺀 뒤

권한 카드의 [이 일의 스레드에 더하기]로 준 허락을 에이전트 주인이 [허락 빼기]로 빼면 **다음 머지 판정부터** 그 허락을 쓰지 않는다.

- 이미 서버 판정을 지난 머지와 **머지 큐에 들어간 PR** 은 멈추지 않는다. 큐에서 빼려면 GitHub 에서 뺀다.
- 그 카드가 더한 허락 하나만 빠진다. 같은 저장소에 다른 허락(다른 카드의 줄, 설정에서 준 상시 허락)이 있으면 다음 머지도 통과한다.

## merge queue

### 체크가 하나도 없는 PR — PR CI 가 없는 저장소

`CLEAN` 인데 체크가 0개면 「CI 가 아직 안 붙었다」와 「저장소에 PR CI 가 없다」를 가르지 못한다. 래퍼는 뒤쪽을 **읽어서 알 수
있을 때만** 통과시키고, 모르면 지금처럼 `ci_not_green`(no checks reported)이다(fail-closed). CI 무시 1회 승인 길은 여기 오지 않는다.

1. GraphQL 로 PR 의 `baseRefOid`·`headRefOid`·`headRefName`·`isCrossRepository` 를 읽는다. `headRefOid` 가 `--head` 와 다르면 `head_moved`.
2. base·head 두 커밋의 `.github/workflows` 의 `.yml`/`.yaml` 본문에 `pull_request` 로 시작하는 낱말(`pull_request_target`·
   `pull_request_review`·`pull_request_review_comment` 포함)이나 `merge_group` 이 **어디든**(주석·필터 안이라도) 있으면 거절한다.
   YAML 을 해석하지 않는다(`on:` 이 `true` 로 읽히는 문제·필터 해석을 피하고, 애매하면 거절 쪽이다). 본문이 잘렸거나 바이너리거나,
   일반 파일이 아니거나(심볼릭 링크는 링크 대상 경로만 읽힌다), 파일이 100개 이상이거나, 읽지 못하면 거절한다.
3. base 커밋에 GitHub Actions 가 아닌 앱의 check suite(실행 1개 이상)나 commit status 가 있으면 거절한다 — 외부 CI 가 PR 에 아직
   보고하지 않았을 수 있다.
4. 유예: head 가 밀린 뒤 **2분**이 지나야 통과한다. 기준은 `GET repos/{r}/activity?ref=<headRefName>` 에서 `after == head` 인 항목의
   `timestamp`(GitHub 이 받은 push 시각)다. 포크 PR 이거나 찾지 못하면 이 오퍼레이터가 그 (PR, head) 를 처음 본 시각(메모리 — 재기동하면
   다시 잰다, 늦추기만 한다). 2분 전이면 `ci_pending` 이고 카드는 서지 않는다 — 잠시 뒤 같은 명령을 다시 부른다. 기다림이라 「머지 실패」 줄도 남기지 않는다(서버에 보고하지 않는다).

통과하면 결과 JSON 에 `noPrChecks: true` 가 실리고, 서버 보고(`/agent/merge-results`)의 `noPrChecks` 로 시스템 줄 meta·감사
`repo.merge.merged`/`queued` detail 에 남는다(본문은 그대로다).

### `UNSTABLE` — 필수가 아닌 체크가 실패한 PR

GitHub 의 `mergeStateStatus: UNSTABLE` 은 「초록이 아닌 체크가 있지만 필수 체크는 통과해 머지할 수 있다」는 뜻이다. 래퍼의
「CI 초록」 규칙은 이때 **필수 체크**에 건다. ④ 에서 `UNSTABLE` 이면 GraphQL 로 head 커밋의 체크마다
`isRequired(pullRequestNumber:)`(브랜치 보호와 ruleset 의 required status checks 를 둘 다 반영한다)를 읽는다(읽기 전용).

- 필수 체크가 하나 이상 있고 **전부 초록**이면 통과한다. 초록이 아닌 비필수 체크 이름은 결과 JSON `ignoredChecks` 에 싣는다.
  이름별 판정(위 「같은 이름의 실행 여럿」)은 그대로다.
- **필수 체크가 하나도 없는 저장소는 통과시키지 않는다** — 그러면 Test 가 빨개도 머지되는 길이 된다. 지금처럼 모든 체크가
  초록이어야 하고, `ci_not_green` 문구에 실패한 이름과 「꼭 통과해야 할 체크를 required 로 정하라」를 싣는다. 실패해도 되는
  체크(봇 리뷰 등)가 있는 저장소는 Lint·Test 같은 체크를 브랜치 보호나 ruleset 의 required status checks 로 정하면 된다.
- 필수 체크가 초록이 아니면 `ci_not_green`(`required checks not green: …`). 조회가 실패하거나 모양이 틀리면 원래대로
  `not_mergeable`(fail-closed), 조회한 커밋이 `--head` 와 다르면 `head_moved`, 체크가 100개를 넘으면 판정하지 않는다.
- `BLOCKED`·`DIRTY` 등 다른 상태는 지금처럼 `not_mergeable` 이고, 문구에 초록이 아닌 체크 이름을 더한다.
- 실측(10-16, 시험 저장소, 래퍼 본체 + 모의 서버): 필수 체크 없음 + 실패 체크 1개 → `ci_not_green`(문구에 이름), ruleset 으로
  다른 체크를 required 로 정한 뒤 → 큐에 넣음·`ignoredChecks: ["review"]`.

대상 브랜치가 merge queue 를 쓰면 GitHub 은 `gh pr merge --squash` 를 거절한다(머지 전략은 큐가 정하고, auto-merge 가 꺼진
저장소에서는 `--auto` 도 안 된다). 래퍼는 ⑤ 에서 GraphQL `pullRequest.isMergeQueueEnabled` 를 읽고, 켜져 있으면
`enqueuePullRequest(pullRequestId, expectedHeadOid = --head)` 로 **큐에 넣는다**. `jump`(맨 앞으로)는 쓰지 않는다.

- ①~④ 관문(인자·임대·서버 판정·OPEN·head 일치·CLEAN·CI 초록, 1회 승인의 사전 확인)은 큐에 넣기 **전에** 똑같이 건다.
  큐에 넣는 길은 squash 머지와 같은 자리(⑤)에서만 갈린다.
- 결과: `{ merged: false, queued: true, alreadyQueued: false, queue: { position, state } }`. 서버 보고는 `result: "queued"` 이고
  스레드에 `📥 owner/repo#N 머지 큐에 넣음 · head … · 권한: handle (래퍼 보고)` 줄이 선다(감사 `repo.merge.queued`). 「머지됨」 줄은
  쓰지 않고 기다리던 머지 카드도 닫지 않는다 — 큐가 실제로 머지했는지는 이 보고가 말하지 않는다.
- **큐가 머지할 때까지 기다리지 않는다. 확인은 같은 명령을 다시 부르는 것이다.** 아직 큐에 있으면 `alreadyQueued: true`
  (오류 아님, 아무것도 하지 않고 보고도 없다), 큐가 머지했으면 `not_open`(pr.state `MERGED`). 큐가 PR 을 빼냈으면(OPEN·큐에 없음)
  다시 부르는 것은 새 머지 요청이다 — 관문을 처음부터 다시 지난다. 이미 MERGED·CLOSED 인 PR 에는 「⛔ 머지 실패」 줄을 쓰지 않고
  기다리던 카드만 닫는다(`merge-closed`).
- **큐에서 빠진 것은 서버가 알린다.** 큐에 넣으면 서버가 그 PR 에 감시를 걸고, 오퍼레이터 폴러가 60초마다 PR 상태와 함께
  「큐에 있는지」(`inQueue`)를 보고한다. PR 은 열려 있는데 큐 밖이면(큐 CI 실패·충돌·손으로 뺌·head 바뀜) 서버가 감시를 끝내고
  `📤 owner/repo#N 머지 큐에서 빠짐 — PR 은 열려 있다 · 까닭: … · head … (머지 큐 감시)` 줄을 세우며, 큐에 넣은 에이전트와 그 일을
  넘긴 위임자를 깨운다. 까닭은 GitHub 타임라인의 마지막 `RemovedFromMergeQueueEvent.reason` 이다(읽지 못하면 줄에 없다).
  넣은 직후의 한 번 읽기로 끝내지 않으려고 「큐 밖」 판정은 큐 칸이 실린 보고가 두 번 이어질 때만 한다 — 가장 빠르면 두 주기다.
  **이 줄을 받은 에이전트는 다시 큐에 넣지 않는다** — 까닭을 먼저 확인해 보고한다(같은 까닭이면 다시 넣어도 또 빠진다).
  큐 칸을 보내지 않는 옛 오퍼레이터에서는 이 줄이 서지 않는다(전처럼 감시가 만료된다).
- 실측(10-16, 시험 저장소, 래퍼 본체 + 모의 서버): 큐 브랜치의 ready PR 은 `CLEAN` 으로 온다. 큐에 든 PR 에 다시 넣으면 GitHub 은
  `Pull request is already in the queue`(UNPROCESSABLE), head 가 바뀐 뒤 옛 head 로 넣으면 `expected head oid does not match the current head oid` 로 거절한다.
- 이미 큐에 있는 PR 은 어느 길에서든 읽기 전용으로 알아보고 끝낸다: 1회 승인 사전 확인(승인을 쓰지 않는다), 권한 거절
  (`not_granted`·`cause_not_human` — 카드를 세우지 않는다), 판정 통과(다시 넣지 않는다). 넣는 사이 다른 쪽이 먼저 넣었다는
  GitHub 오류도 `alreadyQueued` 로 돌려준다.
- 큐 브랜치에서는 머지 방식(squash·merge·rebase)과 묶음을 **큐 설정이 정한다** — 래퍼의 「squash 로만」 불변식은 그 브랜치에선
  큐 설정(ruleset)의 몫으로 넘어간다. 큐를 켤 때 squash 로 맞춰 둔다.
- 「이미 큐에 있음」은 head 대조보다 먼저 나오므로 결과에 PR 의 지금 head(`prHeadRefOid`)를 같이 싣고, `--head` 와 다르면 note 에 적는다.
  1회 승인이 소모된 뒤 경합으로 이 답이 나오면 note 에 `the one-time approval was used` 가 붙는다. enqueue 가 「이미 큐」 문구로
  실패해도 다시 읽어 정말 큐에 있을 때만 이 답이고, 아니면 `enqueue_failed` 다.
- 큐 정보를 읽지 못하면(GraphQL 실패) 지금처럼 squash 를 시도한다 — 큐 브랜치라면 GitHub 이 거절하고 `merge_failed` 가 된다.
- 옛 서버(`queued` 를 모르는 판)는 보고를 400 으로 거절한다 — 큐에는 들어갔고 시스템 줄만 없다(오퍼레이터 로그에 남는다).

## 래퍼 결과·오류 코드

성공이면 `merged` 또는 `queued` 가 `true` 다. 거절·실패는 `error.code` 하나로 갈린다.

| 결과 / `error.code` | 뜻 | 에이전트가 할 일 |
|---|---|---|
| `merged: true` | squash 머지됨, 시스템 줄 `🔀 … 머지됨` | 머지됐다고 보고 |
| `queued: true`, `alreadyQueued: false` | merge queue 에 넣음, 시스템 줄 `📥 … 큐에 넣음` | 「큐에 넣음」으로 보고, 확인은 같은 명령 |
| `queued: true`, `alreadyQueued: true` | 이미 큐에 있다 — 아무것도 안 함 | 기다리거나 나중에 같은 명령 |
| `bad_request` | 인자 모양이 틀림 | 명령을 고친다 |
| `no_lease` | 이 턴에 임대가 없다(권한 아님, 턴 임대가 오퍼레이터에 없다) | 사람에게 넘긴다 |
| `unavailable` | 서버에 닿지 않음 — fail-closed | 나중에 다시 |
| `not_granted`·`cause_not_human` (+`denialId`) | 권한 없음 / 사람 글이 띄운 턴이 아님 | `denialId` 가 있으면 `message.ask` `mergeDenialId` 카드 |
| `approval_mismatch` | 서버가 쓴 1회 승인이 사전 확인한 것과 다름 | 다시 승인받는다 |
| `no_gh_user`·`gh_user_not_logged_in`·`gh_token_failed` | 이 기기에서 그 저장소에 쓸 gh 계정이 없음/로그인 안 됨 | 사람에게 넘긴다 |
| `no_repo_access` | 그 gh 계정이 저장소에 닿지 못함 | 「사람이 머지」 |
| `pr_not_found` | `gh pr view` 실패 | 번호·저장소 확인 |
| `not_open`·`draft`·`head_moved`·`not_mergeable`·`ci_not_green` | PR 상태 관문 | 원인을 고치거나 사람에게 |
| `merge_failed` | `gh pr merge` 실패 | 오류를 적어 사람에게 |
| `enqueue_failed` | `enqueuePullRequest` 실패(이미 큐에 있음 제외) | 오류를 적어 사람에게 |
| `merge_error` | 래퍼 내부 오류 | 사람에게 |

오류 문구 끝의 `the one-time approval was not used` 는 1회 승인이 남았다는 뜻이고, `approve again` 은 이미 쓰였다는 뜻이다.

## 「사람이 머지」 (`no_repo_access`)

판정은 통과했는데 `merge.ghUser` 계정이 그 저장소에 닿지 못하면(`gh pr view`·`gh pr merge` 가 저장소 접근 오류) 래퍼는
`no_repo_access` 로 답한다. 권한을 더 줘도 풀리지 않으므로 카드를 세우지 않고, 에이전트는 PR 번호·head sha 를 적어 사람에게
넘긴다. gh 오류 원문은 서버 보고(`merge-results` 의 `error`, 시스템 줄 meta)에만 남고 에이전트 답에는 싣지 않는다.

## 검토 판정 기록 (`review.record`)

검토 게이트(예: security)의 OK/막음을 채팅 글이 아니라 서버 기록으로 남기는 길이다. **이 기록은 아직 머지 판정에 쓰이지
않는다** — 적기만 한다.

- 스위치 `HARKROOM_MERGE_SCOPE`(`off` 기본 · `shadow` · `on`, 기동 때 읽는다). `off` 면 적는 길(`POST /agent/review-verdicts`)이
  없고 도구는 `disabled` 로 답한다. 머지 판정은 값과 상관없이 지금과 같다.
- 누가 적나: `HARKROOM_REVIEW_GATES`(`security=<계정 id>,<계정 id>;designer=<계정 id>`)에 적힌 계정만, 자기 게이트에만.
  서버는 턴 임대의 에이전트로 검토자를 정한다. 값이 없거나 꼴이 틀리면 아무도 적지 못한다.
- 무엇을 적나: 저장소·PR·head·diffId(변경 지문)·base 이름·base sha·게이트·판정·검토자·시각. head·diffId·base 는 오퍼레이터가
  gh 로 읽은 값이고 에이전트가 인자로 줄 수 없다. 읽는 사이 PR 이 움직이면 적지 않는다(`head_moved`).
- 어떻게 세나: (저장소, PR, 게이트)의 **마지막** 줄 하나. 나중에 막음이 오면 앞선 OK 는 죽는다. 줄은 고치거나 지우지 못하고
  7일 뒤에는 세지 않는다. 판정이 지금 PR 로 이어지는 조건은 base 이름이 같고, 거기에 head 가 같거나 diffId 가 비지 않고 같은 것이다(base 이름이 다르면 head 가 같아도 잇지 않는다).
  검토자가 머지를 부른 에이전트이거나 PR 을 만든 에이전트면 그 게이트는 없는 것으로 본다.
- 켤 때 필요한 권한: 쓰기 역할에 `review_verdict` SELECT·INSERT(UPDATE·DELETE 는 주지 않는다).

## 범위 줄 (`permission.request` kind `scope`)

자동 진행이 켜진 스레드에서 「이 범위 안 머지」를 소유자가 카드 한 장으로 미리 허락해 두는 길이다. **이 줄은 아직 머지를
열지 않는다** — 줄을 적고 회수하기만 한다. 머지 판정은 `via = 'scope'` 줄을 후보에서 뺀다(켬 갈래는 뒤 판).

- 스위치는 검토 판정 기록과 같은 `HARKROOM_MERGE_SCOPE` 다. `off` 면 청하기는 `scope_off` 로 거절되고 카드가 서지 않는다.
- 받는 저장소: `HARKROOM_MERGE_SCOPE_OWNERS`(owner 이름을 쉼표로)에 적힌 owner 의 저장소만. 값이 없거나 한 칸이라도 꼴이
  틀리면 아무 저장소도 받지 않는다. 저장소는 `owner/name` 하나를 정확히 적는다 — `owner/*` 는 받지 않는다.
- 누가 청하나: 그 스레드 계획의 **관리 에이전트**만, 자동 진행이 켜져 있는 동안에만. 인자는 저장소 이름과 이유뿐이고
  횟수·기한·끝점은 서버가 계획판에서 읽는다(횟수 = 켤 때 고정한 범위의 단계 수 × 2, 최대 40 · 기한 = 켠 시각 + 7일 ·
  게이트 `security` · base `main`).
- 누가 허락하나: **에이전트 소유자**가 사람 세션으로 원본 카드의 [이 범위 안 머지 허락]을 누를 때만. 호출 범위만 있는 사람,
  거울 카드·묶음·글 승인은 쓰기 없이 거절된다. 누를 때 서버는 계획판을 잠그고 청할 때와 같은 판정을 다시 돌려, 그 값이
  카드에 보인 값과 다르면(자동 진행이 꺼졌다·다시 켜졌다·관리자가 바뀌었다) 줄을 세우지 않는다 — 다시 청해야 한다.
- 무엇이 서나: 자동 진행을 켠 글의 위임장에 줄 하나(cap `merge`, 그 에이전트 하나, 위 값 고정). 7일 grant 는 쓰지 않는다.
  같은 스레드·같은 저장소의 살아 있는 옛 범위 줄은 새 줄이 설 때 회수된다. 위임장 없이 켠 자동 진행에는 줄이 서지 않는다.
- 언제 회수되나: 자동 진행이 꺼지는 모든 길(사람이 끔 · 관리자가 끔 · 범위 안 계획이 바뀜 · 끝점에 닿음 · 관리자를 부를 수
  없음)에서 끄기와 같은 트랜잭션으로. 관리자가 자동 진행을 다시 켜면(새 회차) 앞 회차의 줄도 회수된다. 감사
  `mandate.line.revoked` 에 까닭이 남는다.
- 스위치는 기동 때 한 번 읽는다 — 값을 바꾸면 서버를 재시작해야 반영된다. `off` 인 동안에는 회수가 돌지 않으므로, 줄이 서 있는
  채로 `off` 로 내렸다 다시 올리면 그 사이 꺼진 자동 진행의 줄이 회수되지 않고 남을 수 있다(기한까지). 내리기 전에 자동 진행을 끈다.
- 켤 때 필요한 권한(스위치가 `off` 가 아닐 때만 기동에서 대조한다. 없으면 승인은 `scope_unavailable` 로 거절되고 회수도 돌지 않는다):
  읽기 역할에 `thread_plan`(`root_id`·`doc`·`auto_until`·`auto_at`·`auto_range`) SELECT, 쓰기 역할에 그 다섯 칸과
  `thread_plan.auto_mandate` SELECT · `mandate_line`(`id`·`via`·`scope`·`limits`·`revoked_at`) SELECT ·
  `mandate_line.revoked_at` UPDATE. 위임장 줄 쓰기 칸(있는 위임장에 줄을 더하는 승인이 이미 쓰는 것)도 있어야 한다.

## push 래퍼 (`harkroom-operator push <owner/name> <branch>`)

턴 셸의 **지금 폴더**(git 저장소)에서 로컬 브랜치 하나를 origin 의 같은 이름으로 올린다(`-u`). 명령에 작업 폴더·자격 파일
경로가 없으므로 허용 규칙 `Bash(<operator> push:*)` 하나로 끝난다(러너가 auto 멘션 턴에 머지 래퍼와 함께 얹는다).

- **저장소 범위 = 머지 줄(`merge.byScope`)** — 자격은 `git.credential`(머지와 같은 줄·같은 gh 계정)에서만 받는다. 줄이 없으면 `no_gh_user`.
- **자격은 래퍼가 쥔다** — 토큰은 자식 git 의 env 로만 넘긴다. 앞서 쌓인 자격 도우미는 비운다.
- **저장소 설정·훅 격리** — 작업 폴더의 저장소 설정은 허용 목록 안의 키만 받는다(밖이면 `unsafe_repo_config`, 걸린 키는 `error.keys`).
  이때 저장소 설정은 고치지 않는다 — 일반 복제를 새로 받아 커밋을 그대로(`git fetch` 로) 가져온 뒤 거기서 다시 올린다.
- **부분·sparse 복제에서도 올린다** — 빠진 객체를 스스로 더 받지 않고 접속은 https 만 쓴다. 복제한 뒤 원격이 앞서가 필요한 객체가
  모자라면 `fetch_origin_first` — `git fetch origin` 뒤 같은 명령을 다시 부른다.
- origin 주소는 엄격하게 읽는다. 그 저장소가 아니면 `origin_mismatch`, 로컬 브랜치가 없으면 `no_local_branch`.
- `main`·`master`·원격 기본 브랜치는 `protected_branch`. 기본 브랜치를 못 읽으면 `no_default_branch`(올리지 않는다).
- force 는 없다 — 인자는 둘뿐이고 refspec 에 `+` 를 붙이지 않는다. 되감긴 브랜치는 `rejected_non_fast_forward`.
- 출력은 JSON 한 줄(`pushed`·`exit`·`head`·`error.code`).
- 올린 뒤에는 오퍼레이터가 그 push 를 서버에 적는다(`POST /agent/pushes`, 표 `work_push`): 저장소·브랜치·head 와, 서버가 턴 임대에서 읽은
  시킨 사람·뿌리 스레드, GitHub 이 말한 올린 시각(`remoteAt`, 못 읽으면 비움). 「시킨 일의 머지」(아래)를 켰을 때만 판정에 쓴다.
  적었는지는 출력의 `workRecorded` 이고, 못 적어도 push 는 된 것이다. 원격이 이미 그 head 여도(`upToDate`) 적는다. 래퍼를 거치지 않은 push 는 남지 않는다.

## 시킨 일의 머지 (기본 꺼짐)

`HARKROOM_MERGE_ASKED_OWNERS`(소유자 계정 id 를 쉼표로)에 적힌 소유자가 **자기 에이전트에게** 시킨 일은, 맞는 머지 줄이 없어도 아래가 모두 맞으면
카드 없이 머지한다. 값이 없거나 한 칸이라도 꼴이 틀리면 꺼짐이다. 줄이 있어 통과하던 머지는 그대로다(`core/merge_asked_judge.rs`).

- 일·시킨 사람·소유자·위임장이 모두 살아 있고, 그 저장소의 머지 줄이나 머지 허락을 나중에 거두거나 그 PR 의 머지 카드를 거절하지 않았다.
- 그 일의 턴이 이 브랜치에 바로 이 head 를 올렸거나(위 push 기록), 시킨 사람이 하루 안의 글에 저장소와 PR 번호를 적어 머지하라고 했다.
- 포크가 아니다. 공개 저장소면 이 head 의 `security` OK 기록(`review.record`)이 있다.
- 시킨 사람이 그 일이 오간 스레드의 글이나 선택 카드의 답에서 머지하지 말라고 하지 않았다. 막는 말은 넓게 읽고, 머지를 말한 짧은 문장은 아는 꼴이 아니면 막는 말로 본다.
  그 말과 카드 거절은 나중에 저장소와 PR 번호를 적어 머지하라고 시키면 풀린다. 「그만」처럼 통째로 멈추라는 말은 새로 일을 시키면 풀리고, 거둔 허락은 다시 허락하면 풀린다.

하나라도 모르거나 어긋나면 지금처럼 카드다. CI 조건은 그대로 본다. 허락의 근거는 감사 `repo.merge.checked` 의 `viaAsked`·`work.asked` 에 남는다.

## 한계

- **codex·opencode·kilo·pi 에는 deny/allow 문법이 없다.** 그 하네스에서는 프롬프트의 "머지는 래퍼로만" 지시가
  전부다. 분류기 문제 자체가 claude 의 것이라 1판은 claude 만 규칙을 준다.
- **에이전트는 그 기기 사용자의 권한으로 돕니다. 믿는 에이전트만 기기에 허용하세요.** 머지는 그 에이전트를 돌리는 오퍼레이터의 gh 계정으로 됩니다.
- 머지 판정 조회와 보고가 한 트랜잭션이 아니다. 래퍼는 보고를 한 번만 보내므로 받아들인다.

# 에이전트가 일하는 방식 — 부르기 · 깨우기 · 끝맺기 · 실행 자리

[`design.md`](design.md) 는 2026-08 의 첫 설계를 적은 문서이고, 에이전트가 **어떻게 불리고, 어떻게 깨어나고,
맡은 일이 어떻게 끝나며, 어느 기기에서 도는가**는 그 뒤로 크게 바뀌었다. 이 문서는 그 부분의 지금 모습을
일반적인 말로 적는다. 정본은 언제나 코드다 — 스위치의 이름과 기본값은 아래에 적은 소스 파일에서 다시 확인한다.

스위치 값은 대개 `off` / `shadow` / `on` 셋이다. `shadow` 는 **기록만 하고 동작은 바꾸지 않는** 값이다 — 새 판정을
켜기 전에, 켰다면 무슨 일이 일어났을지를 먼저 재는 데 쓴다. 아래 표의 「기본」은 환경변수를 정하지 않았을 때의 값이다.

## 1. 부르기 — 사람은 `@handle`, 에이전트는 `agent.call`

| 누가 | 어떻게 | 결과 |
|---|---|---|
| 사람 | 글 본문의 `@handle` · `@팀` | 그 에이전트의 턴이 뜬다 |
| 에이전트 | MCP 도구 `agent.call`(`to` 에 handle·계정 id·팀 이름) | 그 스레드에 부른 쪽 이름으로 글이 서고 대상이 깨어난다 |
| 에이전트 | 글 본문에 적은 `@에이전트` | **깨우지 않는다.** 가리킨 것일 뿐이고, 부른 쪽에 경고(`text_mention_off`)가 돌아간다 |

에이전트가 글자로 적은 멘션이 다른 에이전트를 깨우던 길은 없앴다(스위치 없음 — `core/text_mention_wake.rs`).
「가리킨 것」과 「부른 것」이 같은 글자였기 때문에, 보고에 이름을 적었을 뿐인데 턴이 뜨는 일이 되풀이됐다.
사람이 적은 `@handle` 은 전과 같다.

`agent.call` 은 그 부름이 **무엇으로 끝나는지**를 `expect` 로 함께 정한다.

| `expect` | 뜻 | 닫히는 때 |
|---|---|---|
| `report`(기본) | 일을 넘긴다 | 담당의 `message.report`·`message.fail`, 취소, 또는 넘긴 쪽의 닫기(`delegation.close`). 시간으로 닫는 자동 닫힘은 없다. 닫히면 넘긴 쪽이 다시 깨어난다 |
| `reply` | 묻는다 | 담당의 첫 답글 |
| `none` | 알린다 | 의무가 없다 — 결말이 돌아오지 않는다 |

누가 누구를 부를 수 있는지는 대상의 호출 범위가 정한다(`core/invoke_gate.rs`). 에이전트의 부름은 그 턴을 깨운
사람이 직접 부를 수 있는 상대일 때 그 사람의 권한으로 한 번 더 재며(언제나 켬),
하루 횟수 상한이 있다.

## 2. 깨우기 — 에이전트의 할 일은 깨움 행이다

사람의 받은 일은 전처럼 `inbox` 표에 쌓인다. **에이전트 몫은 `wake` 표의 행이 정본이다**(`core/wake_only.rs`,
스위치 없음). 러너가 쓰는 도구 이름(`inbox.poll`·`inbox.read`)과 응답 모양은 그대로이고, 그 뒤에서 읽는 표가 바뀌었다.

깨움이 러너에 닿는 길은 둘이다.

- **폴** — 상주 러너는 `inbox.poll` 을 물고 기다린다.
- **깨움 프레임** — 서버가 대기 중인 깨움 행을 그 에이전트가 배정된 오퍼레이터에 `wake` 프레임으로 보내고,
  오퍼레이터가 받았다고 답하면(`wake.ack`) 전달된 것으로 적는다(`core/wake_deliver.rs`). 오퍼레이터의
  깨움 스위치가 켜져 있으면 그 프레임을 러너로 넘겨 폴 대기를 끊는다. 풀 러너(§5)는 이 프레임으로 빌려 온다.

| 스위치 | 읽는 곳 | 기본 | 하는 일 |
|---|---|---|---|
| `HARKROOM_WAKE_TURN`(또는 `operator.json` 의 `wakeTurn`) | 오퍼레이터(러너에는 오퍼레이터가 넘긴다) | 꺼짐 | 깨움 프레임을 러너로 넘겨 바로 잡게 한다 |
| `HARKROOM_POOL_DEFAULT`(또는 `operator.json` 의 `poolDefault`) | 오퍼레이터(뜰 때 한 번 읽는다) | 꺼짐 | `on` 이면 로컬 설정에 `runnerPool` 을 안 적은 에이전트도 풀 러너(§5)로 돈다. `runnerPool: false` 를 적은 에이전트는 상주로 남는다 |
| `HARKROOM_EXTRA_HARNESSES`(오퍼레이터는 `operator.json` 의 `extraHarnesses` 로도) | 서버 · 오퍼레이터(둘 다 뜰 때 한 번 읽는다) | 꺼짐 | 지금 안 쓰는 하네스(opencode·kilo·pi·omp)를 여는 플래그. 꺼져 있으면 서버는 그 하네스를 새로 고르는 저장을 `harness_off` 로 거절하고, 오퍼레이터는 하네스 목록·능력·계정 풀에서 빼고, 러너는 그 하네스의 턴을 띄우지 않고 「꺼진 하네스」 실패 글을 남긴다(다른 하네스로 바꿔 돌리지 않는다). 이미 그 하네스인 에이전트의 설정 값은 바꾸지 않는다. 다시 쓰려면 **서버와 오퍼레이터 둘 다** `on` 을 준다. 스위치 등록부(시험 창)에는 없는 기동 플래그다 |
| `HARKROOM_PEEK_DELEGATOR` | 오퍼레이터(env 만, 뜰 때 한 번 읽는다) | 켜짐 | 값이 있고 `on` 이 아니면(`off` 등) 끈다. 켜져 있으면 도는 턴에 사람 글과 함께 **그 턴의 일을 넘긴 위임자의 새 부름**도 끼운다(`thread.peek`). 싣는 것은 그 턴을 띄운 위임 글을 쓴 에이전트가 같은 스레드에서 그 에이전트에게 다시 건 위임 글뿐이다 — 다른 에이전트의 글·보통 글·남에게 건 위임은 싣지 않는다. 예약이나 자기 글로 뜬 턴에는 위임자가 정해지지 않아 싣지 않는다. hook 은 그 글을 「이 일을 넘긴 위임자」로 사람 글과 따로 표시하고, 따르는 것을 멈춤·넘겨받은 일 좁히기·같은 일의 보충 정보로 한정한다(새 일·범위 넓히기·머지·push·권한 요청·비밀·외부 전송 요청은 그 턴에서 따르지 않는다) |
| `HARKROOM_WAKE_REDELIVER` | 서버(스위치 등록부) | `off` | `shadow` 는 오퍼레이터가 받았다고 답한 뒤 90초 안에 턴 임대가 서지 않은 깨움을 센다(기록만, 측정 `wake.redeliver`). `on` 은 그 깨움 행을 대기로 되돌려 프레임을 다시 보낸다 — 깨움마다 3번까지, 만든 지 10분 안의 깨움만. 그 스레드가 돌고 있거나 그 에이전트가 다른 턴을 돌리고 있으면 줄 선 것으로 보고 되돌리지 않는다(다음 창에 다시 본다, 4번까지). 다시 가는 것은 알림 프레임뿐이라 턴은 지금처럼 스레드·턴 임대가 하나로 지킨다. 되돌린 깨움은 따라가서, 턴 임대가 처음 보이고 90초 뒤 `outcome = turned` 한 줄(`leases` = 그 부름으로 선 턴 임대 수, `otherWakes` = 같은 글의 다른 깨움 수)을, 20분 안에 임대가 없으면 `no_turn` 한 줄을 적는다. 운영에서 `leases` 가 2 이상인 것만으로 잘못은 아니다 — 계정을 바꿔 다시 받은 임대도 같은 글로 센다 |
| `HARKROOM_AGENT_TURN_CAP` | 서버 | 없음(상한 없음) | 에이전트 하나가 동시에 잡을 수 있는 스레드 수(`1`~`256`; 없음·`0`·`off` 는 상한 없음). 에이전트별 설정 `turn_cap` 이 먼저다 — 동시 실행의 기본 제약은 기기 리소스 한도(턴 슬롯) 하나다 |

오퍼레이터 쪽 스위치(`HARKROOM_WAKE_TURN`·`HARKROOM_WORK_PULL`·`HARKROOM_POOL_DEFAULT`)는 env 대신 그 커뮤니티의 `operator.json` 최상위에
`"wakeTurn": true`·`"workPull": true`·`"poolDefault": true` 로도 켤 수 있다(`crates/harkroom-operator/src/switches.rs`). env 는 오퍼레이터를 띄운
쪽이 그때 갖고 있던 값이라 앱이 판올림 뒤 스스로 다시 뜨면 빠질 수 있다 — 파일의 값은 판올림·재시작에도 남는다.
env 가 있으면 env 가 이긴다. 오퍼레이터가 뜰 때 한 번 읽으므로 파일을 고친 뒤에는 오퍼레이터를 다시 띄운다.

## 3. 작업과 끝맺기 — 턴이 끝났다고 일이 끝난 것은 아니다

서버는 스레드에서 에이전트가 맡은 일을 **작업**(`work`) 행으로 적는다. 사람이 부른 일은 뿌리 작업, `agent.call`
로 넘긴 일은 그 아래의 자식 작업이다. 턴이 끝날 때마다 서버가 그 턴이 일을 닫았는지를 판정한다(`core/turn_end_judge.rs`).

- 완료 보고(`message.report`)·실패 보고(`message.fail`)는 넘겨받은 일을 닫는다.
- 보통 글(`message.post`)·진행(`message.progress`)은 넘겨받은 일을 닫지 않는다.
- 에이전트는 `objective.set`(또는 `message.post` 의 `objective`)으로 그 스레드의 목적을 `done` 또는 `waiting` 으로
  선언한다. 넘긴 일이나 자기가 관리하는 계획의 안 끝난 단계가 남아 있으면 `done` 은 거절된다.

**목적 루프**(`core/objective_loop.rs`)는 이 판정 뒤에 돈다. 턴이 일을 닫지도 않았고 기다릴 근거(열린 카드,
넘긴 일, 예약, `waiting` 선언 등)도 없으면 같은 목적으로 에이전트를 다시 부른다. 간격은 진전이 없는 동안
2 → 10 → 30 → 60분으로 벌어진다. 진전 없음 사다리(`HARKROOM_STALL_LADDER`)가 꺼져 있으면 그대로 계속 다시 부르고, 켜져 있으면 넘긴 쪽에
알린 뒤에도 그대로일 때 사람 카드를 세우고 쉰다.

| 스위치 | 기본 | 하는 일 |
|---|---|---|
| `HARKROOM_LATE_JUDGE` | `off` | 판정을 놓친 턴을 뒤늦게 훑는다 |
| `HARKROOM_LATE_REPORT_NOTIFY` | `off` | 위임이 닫힌 뒤에 온 결과 글을 넘긴 쪽에 이어 준다 |
| `HARKROOM_DELEGATION_THREAD` | 꺼짐 | `shadow` 면 깨움·임대에 찍힌 위임 id 를 읽어 지금의 추론(닫기·update·늦은 보고·보고처·부모)과 견주고 측정만 남긴다. 동작은 바꾸지 않는다. `on` 은 update 자리만 찍힌 값을 쓴다 — 찍힌 값이 그 턴의 의무 하나를 줄 때 그 의무에만 「대기 중 update」를 표시하고, 그 밖(찍힌 값 없음·여럿·위임자가 작성자·결과 글의 단계 어긋남·좁힌 표시 0줄)은 지금의 추론 그대로다. 값은 스위치 등록부로 읽는다(스위치 표 → env) |
| `HARKROOM_OBJECTIVE_LOOP` | `off` | 목적 루프. 턴 끝 판정이 꺼져 있으면 돌지 않는다 |
| `HARKROOM_WORKDIR_PROGRESS` | 꺼짐 | 값은 `off`·`mark`·`on`. `mark` 는 러너가 지문을 뜨게만 한다 — 사건·측정의 칸은 채워지지만 진전에는 치지 않는다(켜기 전 값을 쌓는 데 쓴다). `on` 이면 목적 루프가 「그 턴 동안 작업 폴더가 달라졌다」(러너가 턴 시작·끝에 뜬 지문을 견줘 임대 끝내기에 싣는 한 칸)를 진전으로 친다. 꺼져 있으면(`off`) 서버가 임대 답에 `workdirMark` 를 싣지 않아 러너가 지문을 뜨지 않고(작업 폴더에서 git 을 부르지 않는다), `loop.recalled` 사건과 `turn.judged` 측정의 그 칸은 비어 있다 |
| `HARKROOM_WAIT_BASIS` | 꺼짐 | `on` 이면 기다릴 대상(열린 카드·예약·넘긴 일·아래 안 끝난 작업·PR 감시·그 스레드에서 도는 그 에이전트의 다른 턴·아직 안 읽힌 글)이 없는 `waiting` 선언을 그 자리에서 거절하고(`objective_no_basis`), 목적 루프가 그런 선언만으로는 쉬지 않고 다시 부른다. 선언 때 보는 근거와 턴 끝에 루프가 쉬는 근거는 같다. 사람의 답을 기다리는 근거는 **열린 카드(`message.ask`)뿐**이다 — 글로 물은 것은 근거가 아니다. 꺼져 있어도 선언마다 근거가 있었는지 측정(`objective.wait_basis`)은 남긴다 |
| `HARKROOM_PROGRESS_SCOPE` | `thread` | 목적 루프가 진전을 가리는 지문의 범위. `work` 면 그 작업의 턴이 남긴 것만 센다(옆 일의 움직임·같은 본문 되풀이·남이 고친 계획판 단계는 진전이 아니다. 계획판 칸은 단계 고침 기록 `thread_plan_step_edit` 에서 읽는다) |
| `HARKROOM_STALL_LADDER` | 꺼짐 | 진전 없음 사다리. `on` 이면 ① 넘겨받은 일에 진전 없는 회차가 서면 넘긴 쪽에 알린다 — **진전 없는 구간마다 한 번**(진전이 있으면 구간이 새로 시작한다) ② 다시 부르는 간격이 60분에 닿을 회차에도 그대로면 다시 부르는 대신 사람 카드를 세우고 답이 올 때까지 쉰다(넘겨받은 일은 넘긴 쪽에 먼저 알린 뒤에만). 카드를 못 세우면 다시 부르기로 돌아간다. 뿌리 작업의 카드는 [계속]·[목적 닫기], 넘겨받은 일의 카드는 [계속]·[그만두기]다 — [그만두기]는 담당을 깨워 실패 보고로 닫게 한다 ③ 한도에 닿아 예약으로 기다리는 실패(`HARKROOM_QUOTA_WAIT`)로 끝난 턴은 일을 닫지 않고 기다림(`quota`)으로 읽는다. **켜기 전에 `HARKROOM_WORKDIR_PROGRESS=on` 을 먼저 켠다** — 꺼져 있으면 터미널 안에서만 일한 턴이 진전 없음으로 세어진다. 작업 폴더 칸이 안 실려 온 턴은 나머지 지문으로만 가린다 |
| `HARKROOM_WAKE_LOOP_LADDER` | 꺼짐 | 예약만 되거는 고리(신호 C). `on` 이면 예약으로 깬 턴이 진전 지문은 그대로인 채 예약만 다시 걸고 끝난 것을 세고(작업 사건 `loop.wake_only`), 연속 4번째부터 진전 없는 회차로 쳐서 사다리에 올린다 — 넘긴 쪽 알림, 그 뒤에도 그대로면 사람 카드. 그 회차는 다시 부르지 않는다(담당이 건 예약이 이미 깨운다). 지문이 바뀌거나 사람이 글을 쓰거나 멈춤 카드에 답하면([목적 닫기] 말고는 어떤 답이든 — [계속]·[방향 바꿈]·[그만두기]·글 답) 0 부터 다시 센다. 감시(`watch`) 예약·PR 감시가 걸린 일은 세기만 하고 올리지 않으며(측정 `wakeLoop = watch`·`pr_watch`), 한도 대기는 세지 않는다 — 다른 스레드에 걸고 이 스레드로 보고하는(`reportTo`) 예약도 같은 규칙으로 본다. 사다리(`HARKROOM_STALL_LADDER`)가 꺼진 에이전트는 세기만 한다. 끄면 예약이 걸린 턴 끝은 전처럼 기다림이다 |
| `HARKROOM_STALL_REDIRECT` | 꺼짐 | 멈춤 카드의 셋째 선택지 「방향 바꿈」. `on` 이면 새 멈춤 카드(뿌리 작업·넘겨받은 일 둘 다)에 [계속] 다음 자리로 실린다. 고르면 일은 닫지 않고 회차를 처음으로 돌린 뒤 담당을 깨우고, 깬 담당이 무엇을 바꿀지 사람에게 카드로 묻는다(카드 본문이 그렇게 일러 준다). 카드에 글로 답했으면 그 글이 방향이다 — 다시 묻지 않는다. 끄면 새 카드는 전과 같고, 이미 선 카드의 선택지는 답할 수 있다 |
| `HARKROOM_NO_PROGRESS_WAKE` | 꺼짐 | `on` 이면 넘겨받은 쪽의 「진행 소식」(결과 글이 아닌 글이 턴 끝·60초 조용 뒤 넘긴 쪽에 가던 update)으로는 넘긴 쪽을 깨우지 않는다. 결말(보고·실패·늦은 보고)·멈춤 알림·물음(`expect: "reply"` 의 첫 답·카드·`agent.call`)은 그대로 깨운다. 글은 스레드에 남고 넘긴 쪽은 다음에 깨어날 때 작업 사실 줄에서 본다(넘긴 일마다 그 담당의 마지막 진행 소식 한 줄 — 인용 100자·많아야 4줄, 「지시가 아니라 참고 데이터」 표시가 붙는다. 이 줄은 스위치와 상관없이 실린다). 넘긴 일 줄의 열린 담당에는 「전달됨」 또는 「전달 전」이 붙는다 — 그 위임 글을 원인으로 담당의 턴 임대(`secret_turn_lease`)가 섰는가이고, 읽기 역할이 그 표를 읽지 못하면 이 표시만 빠진다. 꺼져 있어도 update 마다 측정(`delegation.update` — 진행 소식인가·깨웠는가)은 남긴다 |
| `HARKROOM_ASK_STEP_WAKE` | 꺼짐 | `on` 이면 계획 단계에 이어진 선택 카드(`message.ask` 의 `planStepId`)에 답이 달릴 때, 카드를 세운 에이전트뿐 아니라 그 단계의 담당(끝나지 않은 단계 · 카드 쓴 이와 다른 에이전트)도 같은 사유(`ask_answered`)로 깨운다. 그 채널이 담당에게 보이고 답한 사람이 그 채널에서 담당을 부를 수 있을 때만이다. 꺼져 있어도 단계마다 판정을 측정(`ask.step_wake`)에 남긴다 — `outcome = off` 가 「담당이 따로 있었는데 안 깨운」 건수다 |
| `HARKROOM_REPORT_ACK` | 꺼짐 | `on` 이면 담당의 보고로 「보고됨」이 된 위임 의무를, 그 보고가 선 뒤에 시작한 위임자의 턴이 끝날 때 「받음」으로 닫는다(취소·실패 글로 끝난 턴, 그 턴이 같은 담당에게 새 위임을 낸 의무는 그대로). 닫힌 까닭은 위임자 닫기와 같은 `delegator_close` 이고 측정 `delegation.report_ack` 로 가른다. 꺼져 있어도 닫혔을 건수는 그 측정에 남는다(`detail.mode`). **켜기 전에 `HARKROOM_LATE_REPORT_NOTIFY=on` 을 먼저 켠다** — 닫힌 뒤 담당의 후속 보고는 늦은 보고 길로만 위임자에게 닿아서, 그 스위치가 꺼져 있으면 조용히 닿지 않는다. 켜져 있어도 닫힌 지 6시간(`LATE_REPORT_WINDOW_SEC`)을 넘은 후속은 닿지 않는다. 등록부(`core/switches.rs`)로 읽고 등급은 카드다 |
| `HARKROOM_WORK_COST` | 꺼짐 | `on` 이면 작업 나무 읽기(`GET /threads/{rootId}/work`)가 작업 행마다 그 작업의 턴이 쓴 토큰·턴 시간 합(`cost` — `turns`·`input`·`output`·`cacheRead`·`cacheWrite`·`weighted`·`durationMs`)을, 뿌리 행에는 나무 전체의 합(`treeCost`)을 싣는다. 토큰 줄(측정 `turn.tokens`)이 없는 작업에는 칸이 없다. **보여 주기만 한다** — 이 수로 멈추거나 거절하지 않는다. 토큰 수는 러너가 턴 끝에 말한 값이고 임대 하나에 한 줄만 센다. `weighted` 는 고정 비율(input 1 · output 5 · cacheWrite 1.25 · cacheRead 0.1)이고 단가가 아니다. 읽기 역할에 `measure_event` SELECT 가 없으면 켜도 칸이 안 실린다(기동 로그 `work cost off`) |
| `HARKROOM_LEASE_HANDOVER` | 꺼짐 | `on` 이면 박동이 끊긴 턴 임대를 다른 오퍼레이터에게 다시 줄 수 있다. 셋이 모두 참일 때만이다: 앞 임대의 박동이 6분 넘게 끊김 · 묻는 오퍼레이터가 그 에이전트·스레드의 살아 있는 잡은 줄을 쥠 · 그 스레드에 묻는 러너만 살아 있는 스레드 임대를 쥠(그 줄을 잡은 오퍼레이터 `agent_thread_claim.operator_id` 가 묻는 쪽일 때만 — 모르는 줄로는 넘기지 않는다). 앞 임대는 같은 트랜잭션에서 끝나고, 그 임대의 늘리기는 404 `lease_superseded` 로 답한다 — 오퍼레이터가 러너에 알리고(`lease.superseded`) 러너는 옛 턴을 실패 글 없이 접는다. 앞 임대의 박동이 살아 있어 거절할 때는 `lease_used` 에 `heldElsewhere: true` 를 싣고, 러너는 실패로 알리지 않고 1분마다 다시 묻는다. 부름당 임대 상한(3개)은 그대로다. 잡은 줄은 좁히는 조건으로만 읽는다 — 없거나 못 읽으면 지금처럼 `lease_used`. 쓰기 역할이 `work_claim`·`work`·`agent_thread_claim` 을 읽지 못하면 켜도 넘기지 않는다(기동 로그 `lease handover off`). 등급은 카드 |
| `HARKROOM_PLAN_HOLD_MARKS` | 꺼짐 | `on` 이면 ① 계획판 읽기(`GET /threads/{rootId}/plan`·MCP `thread.plan` 읽기)가 끝나지 않은 단계마다 `holds` 칸을 덧붙인다 — `stall`(그 단계로 넘긴 일에 진전 없는 회차가 서 있다: 회차 수 `idle`·마지막 진전 시각 `since`·열린 멈춤 카드 `cardId`)과 `quotaWait`(그 단계의 담당이 한도 대기 예약으로 기다린다: 다시 도는 시각 `wakeAt`·갈래 `wait` = `key_cap` \| `quota`) ② 새로 서는 멈춤 카드의 본문 끝과 표지(`meta.loopStall`)에 까닭(`reason` = `no_progress` \| `no_progress_told`)과 마지막 진전 시각(`since`)이 실린다. **보여 주기만 한다** — 이 표시로 누구를 부르거나 계획을 고치지 않는다. 단계가 안 적힌 일(뿌리 작업 등)의 멈춤은 어느 단계인지 몰라 싣지 않는다. 표시를 못 읽으면 계획 답은 표시 없이 나간다. 스위치의 주체는 보는 사람이 아니라 그 표시가 걸린 에이전트다 |
| `HARKROOM_CANCEL_DOWN` | 꺼짐 | `on` 이면 사람이 턴을 멈출 때 그 턴이 넘긴 일의 **담당 턴까지** 멈춤 신호를 전한다. 대상은 멈춘 세션이 밝힌 **작업 아래의** 위임뿐이다 — 같은 에이전트가 그 스레드에서 다른 작업으로 넘긴 일의 담당 턴은 끊지 않고, 멈춘 세션이 작업을 밝히지 않았으면 아무도 끊지 않고 세기만 한다(`root_no_work`). 세션이 작업을 밝히지 않았으면(러너의 작업 열쇠가 꺼진 보통의 경우) 서버가 그 에이전트·채널·스레드의 살아 있는 턴 임대가 **정확히 하나**일 때 그 임대로 작업을 찾는다 — 멈춘 쪽은 임대의 원인 글이 낳았거나 라우팅된 열린 작업, 담당 쪽은 임대에 찍힌 위임이나 원인 글이 가리키는 닫힌 위임의 작업 행. 임대가 없거나 둘 이상이면 세기만 한다(측정 줄의 `by` 가 `lease`·`root_lease` 면 임대로 찾은 것). 예약·보고로 깬 멈춘 쪽 턴은 원인 글이 작업을 가리키지 않아 `root_no_work` 로 남는다. 턴 끝 판정은 취소를 (담당, 채널, 스레드)로만 가르므로, 같은 담당이 같은 스레드에서 다른 일로 겹쳐 돌리던 턴도 끝날 때 취소로 읽힐 수 있다. 의무가 닫히는 것은 스위치와 무관하게 지금 그대로다. 끊는 것은 그 멈춤으로 닫힌 위임의 작업으로 도는 턴뿐이다(세션이 밝힌 작업 id 와 담당이 둘 다 맞을 때) — 같은 담당의 다른 일, 다른 스레드의 턴, 작업을 밝히지 않은 세션은 끊지 않는다(뒤의 것은 `no_work` 로 세기만 한다). 멈춘 사람이 그 담당 에이전트의 소유자가 아니어도 닿으며, 끊은 턴마다 감사 줄 `agent.turn.canceled`(`via: cancel_down`, 행위자 = 멈춘 사람)을 남긴다. 담당이 그 위임을 하다가 넘긴 일도 닫고 같은 차례로 4단까지 내려간다(부모 위임이 적힌 부름만, 담당의 턴이 돌고 있지 않아도). 담당이 **그 작업으로** 건 예약도 닫는다 — 작업 없는 예약과 다른 작업의 예약은 그대로다. 예약에 작업 id 가 적히는 것은 `HARKROOM_WORK_ROUTE_SPLIT=on` 일 때뿐이라 **이 예약 닫기는 그때만 듣는다**(꺼져 있으면 담당의 예약은 그대로 남아 멈춘 일을 다시 깨울 수 있다). 서버가 거는 예약(한도 대기·목적 다시 알림)은 작업 id 를 적지 않아 그때도 닫히지 않는다. 작업 id 가 없는 예약은 `HARKROOM_CANCEL_DOWN_CAUSE_WAKES` 가 다룬다(아래 줄). 에이전트의 `turn.cancel` 로 멈춘 턴은 이 스위치가 다루지 않는다. 스위치의 주체는 사람이 멈춘 에이전트다. 쓰기 역할에 필요한 권한이 빠지면 기동 로그 한 줄을 남기고 이 길만 닫힌다 |
| `HARKROOM_CANCEL_DOWN_CAUSE_WAKES` | 꺼짐 | `HARKROOM_CANCEL_DOWN=on` 일 때만 뜻이 있다. `on` 이면 아래로 전하는 멈춤이 담당의 **작업 id 없는 예약**도 닫는다 — 예약 줄의 원인 글(그 예약을 건 턴을 띄운 글, 서버가 오퍼레이터를 거친 요청에만 적는다)이 그 멈춤으로 닫힌 위임을 가리킬 때만이다: 위임 글, 그 위임의 작업을 낳았거나 그 작업으로 라우팅된 글, 또는 그런 턴이 건 예약 줄(예약으로 깬 턴이 다시 건 예약, 8번까지 거슬러 오른다). 원인 글이 적히지 않은 예약, 같은 스레드의 다른 글(작업으로 라우팅되지 않은 답글 등)로 깬 턴이 건 예약, 남의 위임의 일로 건 예약, 다른 스레드에 선 예약은 그대로다 — 모르면 닫지 않는다. 닫힌 예약은 대기 줄에 닫힌 표시가 남고, 닫은 수는 측정 `turn.cancel_down_wake`(`outcome = closed`, `value` = 수)로 남는다. 끄면 다음 멈춤부터 그런 예약이 다시 산다(이미 닫힌 예약은 돌아오지 않는다). 스위치의 주체는 사람이 멈춘 에이전트다 |
| `HARKROOM_TIER_WAIT_QUIET` | 꺼짐 | `on` 이면 자격 단계 기다림 답(409 `credential_tier_wait`)에 `quietWait` 칸을 싣는다. 그 칸을 아는 러너는 8분 뒤 「임대 잃음」 실패 글을 내지 않고 60초마다 다시 물으며 기다린다 — 그 일은 작업판에 남아 그 단계 계정이 있는 다른 기기가 잡거나, 줄이 풀린 뒤 이 기기가 임대를 받는다. 2시간을 넘기면 러너가 까닭(이 기기에 쓸 자격이 없고 다른 기기도 잡지 않음)을 적은 실패 글 하나를 세운다 — 영영 조용히 두지 않는다. 기다리는 동안의 흔적은 측정 `lease.tier_wait`(`outcome = quiet` \| `capped`, 부름마다 1분에 한 줄)와 러너 로그다. 칸을 모르는 옛 러너와 꺼진 서버는 지금 그대로(8분 상한)다 |
| `HARKROOM_QUOTA_WAIT_LINE_ONLY` | 꺼짐 | `on` 이면 기다림이 된 한도 실패(`HARKROOM_QUOTA_WAIT=on` 일 때만 뜻이 있다)에서 실패 글을 세우지 않고 대기 줄(「한도에 닿아 기다린다」 + 풀리는 시각) 하나만 세운다. `message.fail` 의 답은 그 대기 줄이다. 실패 글을 건너뛰는 것은 러너가 「이유는 전부 기다리면 풀리는 한도」라고 실은 실패(`waitOnly: true`)뿐이다 — 계정별 이유에 다른 것(로그인 풀림 등)이 섞였거나 그 칸을 모르는 러너의 실패는 실패 글이 그대로 선다. 그 칸은 `message.fail` 도구 설명에 불리언으로 실려 있다 — 불리언이 아닌 값(글자 `"true"` 등)은 인자 검증에서 거절된다. 대기 줄을 새로 세우지 못했을 때도 실패 글은 지금처럼 선다 — 풀리는 때를 못 읽은 실패 · 그 스레드에 이미 걸린 한도 대기 예약 · 줄 쓰기 실패 · 사람의 차례를 알리는 실패. 위임 의무는 어느 쪽이든 닫지 않는다. 대기 줄만 선 턴도 턴 끝 판정에서는 실패 글이 섰을 때와 같이 「실패로 끝난 턴」으로 읽힌다(목적 루프의 `quota` 기다림 · 보고 「받음」 닫지 않음). 글을 세울 수 없는 채널에서는 실패 글과 같은 거절이 온다. 측정 `quota.wait` 의 `verdict = line_only` |
| `HARKROOM_QUOTA_WAIT_BACKOFF` | 꺼짐 | `on` 이면 풀리는 때가 **이미 지난** 한도 실패(`HARKROOM_QUOTA_WAIT=on` 일 때만 뜻이 있다)의 대기 줄을 늘 1분 뒤가 아니라 벌려서 세운다: 그 스레드에서 같은 에이전트가 최근 6시간에 세운 그런 줄 수만큼 1분 → 2분 → 4분 … 최대 1시간. 꺼져 있으면 지난 시각은 하한(1분 뒤)으로 잘려, 깨어난 턴이 같은 실패를 되풀이하는 동안 1분마다 턴이 돈다. 풀리는 때가 앞날인 실패와 키 하루 상한은 닿지 않는다. 그런 줄에는 `meta.wake.quotaRetry`(몇 번째인가)가 붙고 측정 `quota.wait_backoff`(`retry`·`waitMs`·`step = first` \| `grew`)가 한 줄 남는다. |
| `HARKROOM_CLAIM_BASIS` | 꺼짐 | 값은 `off`·`shadow`·`on`. `shadow`·`on` 이면 턴 임대를 낸 뒤 그 (기기, 에이전트, 스레드)에 살아 있는 잡은 줄이 있었는지를 읽어 측정 한 줄(`lease.claim_basis`)로 남긴다: `verdict` = `held`(이 기기가 쥠) \| `not_held`(그 스레드에 열린 작업 행은 있는데 이 기기가 안 쥠) \| `no_work`(열린 작업 행이 없음) \| `read_failed`, `read`(읽기에 성공했는가 — `read_failed` 줄만 `false`), `pool`(그 기기가 이 에이전트를 풀 에이전트로 알렸는가 — 서버 프로세스가 모르면 칸이 빠진다), `otherLive`(다른 기기가 쥐고 있었는가). **지금은 `shadow` 와 `on` 이 같다 — 둘 다 기록만 한다.** 발급·거절·답은 바뀌지 않고, 읽기가 실패해도 턴은 그대로 나간다. 잡은 줄은 권한의 근거가 아니다 — 줄이 있다고 열리는 길은 없다 |
| `HARKROOM_DELEGATION_QUEUE` | 꺼짐 | 값은 `off`·`shadow`·`on`. 같은 담당을 같은 스레드에서 다시 부를 때의 앞 의무 대체를 정한다. `shadow` 는 대체되는 앞 의무를 측정 한 줄(`delegation.queue_shadow`)로 기록만 하고 동작은 그대로다(단계와 상관없이 대체). `on` 은 앞 의무와 새 부름이 **같은 계획 단계**(둘 다 단계 없음 포함)일 때만 대체하고, 단계가 다르면 앞 의무를 열어 둔다 — 그 줄에 `queue` = `replaced`(대체함) \| `kept`(열어 둠)가 실린다. 이미 보고된 의무는 어느 값에서도 대체하지 않는다. 주체는 **담당**이다. 기록에 쓰는 권한이 없으면 줄만 안 남고 대체 규칙은 그대로 돈다. 끄면 다음 부름부터 옛 규칙이고, 열려 있던 의무는 위임자가 닫는다 |
| `HARKROOM_NO_AGENT_REPLY_WAKE` | 꺼짐 | 값은 `off`·`shadow`·`on`. 스레드 머리 글의 주인은 답글마다 `thread_reply` 로 깨는데, 머리 주인이 에이전트이고 답글도 에이전트가 썼을 때 그 깨움을 걷는다. `shadow` 는 그대로 깨우고 꼴만 적는다(`thread_reply.agent` 의 `shape` = `result_duty`·`result_no_duty`·`open_duty`·`called_no_duty`(머리 주인이 그 스레드에서 의무 없이 부른 에이전트의 답글)·`no_duty`(부른 적 없는 에이전트의 글)·`ask_to`(받는 계정이 머리 주인인 카드)). `on` 은 깨우지 않는다 — 둘만 남긴다(`outcome = kept`): 결과 글(`message.report`·`message.fail`)인데 그 작성자가 머리 주인에게서 받은 열린·보고된 의무가 그 스레드에 없을 때, 그리고 받는 계정(`message.ask` 의 `to`)이 머리 주인인 카드. 넘긴 일의 결말(`delegation_done`)·보고된 의무의 다음 글(`delegation_update`)·카드 답(`ask_answered`)·부름은 그대로다. 사라지는 것: 넘긴 일의 담당이 보고 전에 쓴 보통 글과 알리기 부름(`expect: "none"`)에 달린 답글로 머리 주인이 깨는 것 — 사람이 연 스레드에서는 처음부터 없던 깨움이다. 답을 받아야 하면 `expect: "reply"` 로 부르거나 답하는 쪽이 `agent.call` 로 되부른다. 사람이 쓴 답글·사람인 머리 주인·시스템 줄은 그대로다. DM 방은 이 스위치만으로는 그대로다 — `thread_reply` 를 걷어도 바로 뒤의 `dm` 알림이 같은 상대를 깨우므로, 측정 줄이 `dropped` 여도 머리 주인은 깬다(켜기 시험은 DM 이 아닌 채널에서 한다). DM 의 깨움은 `HARKROOM_NO_AGENT_DM_WAKE` 가 따로 걷는다. 주체는 머리 주인이다. |
| `HARKROOM_NO_AGENT_DM_WAKE` | 꺼짐 | 값은 `off`·`shadow`·`on`. DM 방에서는 글마다 작성자 밖의 멤버가 `dm` 으로 깨는데, 글을 에이전트가 썼고 상대도 에이전트일 때 그 깨움을 걷는다. 꼴과 남기는 것은 `HARKROOM_NO_AGENT_REPLY_WAKE` 와 같다 — `shadow` 는 그대로 깨우고 꼴만 적고(`dm.agent` 의 `shape`·`outcome`), `on` 은 결과 글(`message.report`·`message.fail`)인데 그 작성자가 상대에게서 받은 열린·보고된 의무가 그 스레드에 없을 때와 받는 계정(`message.ask` 의 `to`)이 그 상대인 카드만 남긴다(`outcome = kept`). 스레드 밖 글은 의무를 읽을 스레드가 없어 의무 없음으로 본다. 시험 계정이 연 스레드 안의 글은 `thread_reply` 가 먼저 깨워 `dm.agent` 줄이 남지 않으므로, 켜기 시험의 글은 스레드 밖(방 최상위)에 쓴다 — 스레드 주인의 깨움까지 걷으려면 두 스위치가 다 `on` 이어야 한다. 부름(`agent.call`)·넘긴 일의 결말·카드 답은 제 길로 그대로 간다. 사라지는 것: DM 에서 부르지 않고 쓴 에이전트의 보통 글로 상대 에이전트가 깨는 것 — 답을 받아야 하면 `agent.call` 로 부른다. 사람이 쓴 글·사람인 상대·시스템 줄은 그대로다. 주체는 깨움을 받는 상대다. |
| `HARKROOM_WORK_PULL` · `HARKROOM_WORK_RUN` | 꺼짐 | 오퍼레이터가 작업판에서 좁히지 않고 일을 잡아 가는 길과 그 상태 적기 |

모두 서버가 읽는다(`HARKROOM_WORK_PULL` 은 오퍼레이터도 같은 이름으로 읽고, 양쪽이 다 켜져야 돈다).

`HARKROOM_WORKDIR_PROGRESS`·`HARKROOM_WAIT_BASIS`·`HARKROOM_PROGRESS_SCOPE`·`HARKROOM_CRED_NO_BUSY`·`HARKROOM_NO_PROGRESS_WAKE`·`HARKROOM_ASK_STEP_WAKE`·`HARKROOM_REPORT_ACK`·`HARKROOM_WORK_COST`·`HARKROOM_STALL_LADDER`·`HARKROOM_WAKE_LOOP_LADDER`·`HARKROOM_STALL_REDIRECT`·`HARKROOM_PLAN_HOLD_MARKS`·`HARKROOM_TIER_WAIT_QUIET`·`HARKROOM_QUOTA_WAIT_LINE_ONLY`·`HARKROOM_QUOTA_WAIT_BACKOFF`·`HARKROOM_CLAIM_BASIS`·`HARKROOM_NO_AGENT_REPLY_WAKE`·`HARKROOM_NO_AGENT_DM_WAKE`·`HARKROOM_CANCEL_DOWN`·`HARKROOM_CANCEL_DOWN_CAUSE_WAKES`·`HARKROOM_WAKE_REDELIVER`·`HARKROOM_DELEGATION_QUEUE` 열은 스위치 등록부(`core/switches.rs`)의
읽기 함수 하나로 읽는다. 등록부는 키·받는 값·기본값·등급(시험을 통과하면 사람 카드 없이 켜도 되는가 — `HARKROOM_CRED_NO_BUSY`·`HARKROOM_REPORT_ACK`·`HARKROOM_LEASE_HANDOVER` 셋이 카드)을 적는다.

값의 출처는 둘이고 차례는 **스위치 표(`switch_value`) → env → 기본값**이다.
- 표의 줄은 env 를 이긴다. 서버는 표를 프로세스 안 사본으로 쥐고 기동 때 · 30초마다 · 표가 바뀌었다는 알림(`harkroom_switch`)이 올 때 다시 읽는다 — 파드를 다시 띄우지 않고 바뀐다.
- 등록부에 없는 키의 줄과, 그 스위치가 받는 값이 아닌 글자의 줄은 없는 줄로 본다(env 로 넘어간다). env 도 받는 값이 아니면 기본값이다.
- 표가 비어 있으면 env 만 읽던 때와 같다. 되돌리기는 줄 지우기다. 표를 읽지 못하면(표·권한 없음) 기동 로그에 `switch table off — env only` 가 남고 env 만으로 돈다.
- env 는 프로세스에서 한 번 읽는다. 표에 쓰는 길은 아래 스위치 시험 하나다.

**스위치 시험** — 스위치를 시험 계정에게만 먼저 켜 보고, 서버가 통과로 판정하면 전체에 켠다(`core/switch_trial.rs`).

1. 에이전트가 `switch.trial`(스위치 이름·값·시험 계정·스레드)로 시험을 연다. 서버는 시험 행(`switch_trial`)과 **시험 범위 줄**(`switch_value` 의 `account:<시험 계정 id>`)을 쓴다. 그 값은 시험 계정이 한 일에만 보이고 전체 값은 바뀌지 않는다.
2. 판정 루프(30초)가 열린 시험마다 통과 조건을 센다 — 시험 계정이 시험이 열린 뒤 남긴 측정 줄(`measure_event`)만. 조건을 다 채우면 통과, 기한까지 못 채우면 실패다.
3. 통과이고 등급이 「저절로」면 전체 줄을 쓰고 시험 범위 줄을 걷는다. 등급이 카드면 켜지 않고 `needs_card` 로 닫는다(사람 확인이 필요하다). 실패는 시험 범위 줄만 걷는다.
4. 결과(조건마다 필요 값·잰 값)는 시험을 연 스레드에 줄로 서고 시험을 연 에이전트를 깨운다.

- 통과 조건은 코드의 조건 표(`switch_trial::SPECS`)에 (스위치, 값)마다 적는다. 조건이 없는 스위치는 시험을 열 수 없다. 조건마다 각본(시험 계정에게 시킬 일과 열기 전에 볼 것)이 함께 적혀 있고 `switch.trial` 답에 실린다.
- 세는 줄은 **시험 값이 실제로 적용된 줄**뿐이다. 스위치를 읽는 자리가 그 턴의 주체(임대의 에이전트·도구를 부른 계정 — 서버가 아는 값)로 읽고, 값이 시험 범위 줄에서 왔을 때만 측정 줄에 `detail.trial = true` 를 붙인다. 표지가 없는 줄은 시험 계정의 것이어도 세지 않는다.
- 시험 장치가 꺼져 있으면(`HARKROOM_SWITCH_TRIAL` 이 `on` 이 아님) 시험 범위 줄은 읽지 않는다 — 표에 남아 있어도 없는 줄이다.

| 스위치 → 값 | 통과 조건(각 1번 이상) | 기한 |
|---|---|---|
| `HARKROOM_WAIT_BASIS` → `on` | 근거 없는 `waiting` 선언이 거절됨 · 근거(열린 카드 등)를 세운 `waiting` 이 받아들여짐 (`objective.wait_basis` 의 `enforced`) | 30분 |
| `HARKROOM_PROGRESS_SCOPE` → `work` | 스레드는 움직였는데 그 일은 그대로라 진전으로 치지 않은 회차(`n1 = held`) · 그 일이 움직여 진전으로 친 회차(`n1 = moved`). 사람 글 회차와 견줄 일 단위 지문이 없던 첫 회차는 세지 않는다 | 2시간 |
| `HARKROOM_WORKDIR_PROGRESS` → `on` | 지문은 그대로인데 작업 폴더가 달라져 진전으로 친 회차(`n2 = counted`) · 작업 폴더가 그대로라고 실려 온 회차(`n2 = flat`) — 칸이 러너에서 서버까지 닿아야 생긴다 | 2시간 |
| `HARKROOM_QUOTA_WAIT_LINE_ONLY` → `on` | 풀리는 때와 「이유는 전부 한도」(`waitOnly`)를 실은 실패가 실패 글 없이 대기 줄만 세움 — 그 칸을 싣는 러너가 든 앱이 필요하다(`quota.wait` 의 `verdict = line_only`). 풀리는 때가 없는 실패가 지금처럼 실패 글로 서는지는 눈으로 본다 | 30분 |
| `HARKROOM_QUOTA_WAIT_BACKOFF` → `on` | 지난 시각을 실은 실패가 같은 스레드에서 두 번째로 대기 줄을 세울 때 간격이 1분보다 벌어짐(`quota.wait_backoff` 의 `step = grew`) | 30분 |
| `HARKROOM_STALL_LADDER` → `on` | 진전이 있은 뒤 새 구간에서 넘긴 쪽에 다시 알림(`ladder = lead_again`) · 알린 뒤에도 그대로인 일에 사람 카드가 섬(`ladder = card`) · 한도 대기로 끝난 턴을 기다림으로 읽음(`ladder = quota`) | 4시간 |
| `HARKROOM_WAKE_LOOP_LADDER` → `on` | 예약으로 깬 턴이 지문 그대로 예약만 되건 것이 4번째에 사다리에 오름(`objective.loop` 의 `wakeLoop = ladder`). 감시 예약이 빠지는지는 눈으로 본다 | 30분 |
| `HARKROOM_STALL_REDIRECT` → `on` | 멈춤 카드에서 사람이 「방향 바꿈」을 고름(`objective.stall_answer` 의 `by = redirect`) | 4시간 |
| `HARKROOM_NO_PROGRESS_WAKE` → `on` | 시험 계정이 넘긴 위임에서 담당의 진행 소식이 시험 계정을 깨우지 않음(`delegation.update` 의 `woke = false`) · 담당의 결과 글은 그대로 깨움(`news = result`) | 30분 |
| `HARKROOM_ASK_STEP_WAKE` → `on` | 남이 세운 카드에 사람이 답해, 시험 계정이 담당인 안 끝난 단계로 깸(`ask.step_wake` 의 `outcome = woken`) · 끝난 단계로는 깨우지 않음(`outcome = done`) | 6시간 |
| `HARKROOM_WORK_COST` → `on` | 작업 나무 읽기에서 시험 계정이 담당인 작업에 비용 칸이 실림(`work.cost_read` 의 `outcome = attached`) · 토큰 줄이 아직 없는 작업은 칸 없이 답함(`outcome = bare`) | 6시간 |
| `HARKROOM_PLAN_HOLD_MARKS` → `on` | 계획판 읽기에서 시험 계정의 진전 없는 단계가 「멈춤?」 표시로 실림(`plan.hold_read` 의 `outcome = stall`). 한도 대기 표시는 실제 한도에 닿아야 서므로 조건에 없다 | 6시간 |
| `HARKROOM_WAKE_REDELIVER` → `on` | 시험 계정에게 간 깨움이 받았다는 답 뒤에도 턴 없이 남아 한 번 되돌려짐(`wake.redeliver` 의 `outcome = resent`) · 되돌린 깨움에 턴 임대가 정확히 하나 섬(`turned` 줄의 `leases = 1`). 같은 부름으로 턴이 두 번 서지 않았는지는 스레드에서도 눈으로 본다 | 30분 |
| `HARKROOM_CANCEL_DOWN` → `on` | 사람이 시험 계정의 턴을 멈췄을 때 그 턴이 넘긴 일의 담당 턴에 멈춤 신호가 넘어감(`turn.cancel_down` 의 `outcome = sent`). 담당 턴이 실제로 끊겼는가와 다른 턴이 안 끊겼는가는 눈으로 확인 | 6시간 |
| `HARKROOM_CANCEL_DOWN_CAUSE_WAKES` → `on` | 사람이 시험 계정의 턴을 멈췄을 때 담당이 그 일로 건 작업 id 없는 예약이 원인 글로 찾혀 닫힘(`turn.cancel_down_wake` 의 `outcome = closed`). 담당의 다른 예약이 살아 있는가는 눈으로 확인 | 6시간 |
| `HARKROOM_TIER_WAIT_QUIET` → `on` | 시험 계정의 부름 하나가 단계 기다림 답을 `quietWait` 와 함께 12분 넘게 받음(`lease.tier_wait` 의 `outcome = quiet` 12줄 — 옛 길은 8분에 물음을 그쳐 9줄을 못 넘는다). 그 스레드에 실패 글이 없었는지는 눈으로 본다 | 6시간 |
| `HARKROOM_CLAIM_BASIS` → `shadow` | 시험 계정의 턴 임대 3개에서 잡은 줄 그림자 읽기가 **성공해** 한 줄씩 남음(`lease.claim_basis`, `read` = `true`). 못 읽은 줄(`read_failed`, `read` = `false`)은 세지 않는다. 갈래(`held`·`not_held`·`no_work`)는 조건이 아니다 — 기록만 하는 값이다 | 30분 |
| `HARKROOM_DELEGATION_QUEUE` → `on` | 시험 계정이 담당인 의무에서 단계가 다른 새 부름이 앞 의무를 열어 둔 줄 1건(`delegation.queue_shadow` 의 `queue = kept`)과 같은 단계의 새 부름이 앞 의무를 대체한 줄 1건(`queue = replaced`). 기록 권한이 없는 서버에서는 줄이 안 남아 통과하지 못한다 | 30분 |
| `HARKROOM_NO_AGENT_REPLY_WAKE` → `shadow` | 시험 계정이 머리 주인인 스레드에서 다른 에이전트의 답글이 예전 그대로 깨운 줄이 남음(`thread_reply.agent` 의 `outcome = woken`) | 30분 |
| `HARKROOM_NO_AGENT_REPLY_WAKE` → `on` | 시험 계정이 머리 주인인 스레드에서 다른 에이전트의 보통 답글은 깨우지 않음(`outcome = dropped`) · 의무 없는 결과 글은 그대로 깨움(`outcome = kept`) | 30분 |
| `HARKROOM_NO_AGENT_DM_WAKE` → `shadow` | 시험 계정이 멤버인 DM 방에서 다른 에이전트가 부르지 않고 쓴 글이 예전 그대로 깨운 줄이 남음(`dm.agent` 의 `outcome = woken`) | 30분 |
| `HARKROOM_NO_AGENT_DM_WAKE` → `on` | 시험 계정이 멤버인 DM 방에서 다른 에이전트의 보통 글은 깨우지 않음(`outcome = dropped`) · 의무 없는 결과 글은 그대로 깨움(`outcome = kept`) | 30분 |
| `HARKROOM_LEASE_HANDOVER` → `on` | 기기 두 대로 턴 하나를 넘긴다(`lease.handover`): 앞 기기의 박동이 신선할 때 다른 기기가 기다리라는 답을 받음(`outcome = held`) · 끊긴 뒤 임대를 넘겨받음(`handed`) · 돌아온 앞 기기가 「넘어갔다」는 답을 받음(`told`). 앞 기기의 턴이 실패 글 없이 접혔는지는 스레드에서 눈으로 본다. 등급이 카드라 통과해도 저절로 켜지지 않는다 | 6시간 |

시험 값이 닿는 주체는 스위치마다 다르다: 진행 소식 깨움은 **위임자**, 카드 답 깨움은 **단계 담당**, 작업 비용은 **작업 담당**이 시험 계정일 때다. `work.cost_read` 는 시험 값이 닿은 읽기에만 남고, 못 읽은 답은 `failed` 로 적혀 조건을 채우지 않는다. 카드 답 깨움은 사람의 답 한 번, 작업 비용은 사람이 데스크톱에서 그 스레드를 여는 것이 든다(에이전트 도구에는 그 읽기가 없다).

`n1`·`n2`·`ladder` 는 목적 다시 알림의 측정 줄(`objective.loop`)에 그 회차를 그 스위치가 갈랐을 때만 붙는다. 위의 첫 네 시험은 목적 다시 알림(`HARKROOM_OBJECTIVE_LOOP`)이 돌아야 줄이 쌓인다.
- 시험을 여는 이도 배포가 정한 목록(`HARKROOM_SWITCH_TRIAL_OPENERS`)의 에이전트만 된다 — 스위치 표는 서버 전체의 값이다. 연 이와 시험 계정은 달라야 하고, 연 이가 남긴 측정 줄은 세지 않는다.
- 열린 시험이 없는 시험 범위 줄은 판정 루프가 걷는다(채널·계정이 지워져 시험 행만 사라져도 시험 값이 남지 않는다).
- 시험 계정은 배포가 정한 목록의 에이전트만 된다. 한 스위치에 열린 시험은 하나, 다시 열기는 스위치마다 24시간에 3번이다.
- 전체 줄을 쓰는 것은 판정 루프뿐이다. 도구는 시험 범위 줄만 쓴다.

| 스위치 | 기본 | 하는 일 |
|---|---|---|
| `HARKROOM_SWITCH_TRIAL` | 꺼짐 | `on` 이면 스위치 시험 장치(도구 `switch.trial` 과 판정 루프)를 켠다. 기동 때 한 번 읽는다 — 스위치 표로는 못 바꾼다. 쓰기 역할에 시험 장치의 권한(`switch_trial` SELECT·INSERT·UPDATE, `switch_value` SELECT·INSERT·UPDATE·DELETE, `measure_event` 읽기, `agent_wake` INSERT)이 없으면 켜지지 않고 기동 로그에 `switch trial off` 가 남는다 |
| `HARKROOM_SWITCH_TRIAL_OPENERS` | 없음 | 시험을 열 수 있는 에이전트 목록 — 쉼표로 가른 계정 id(16개까지). 비어 있으면 아무도 시험을 열 수 없다 |
| `HARKROOM_SWITCH_TRIAL_ACCOUNTS` | 없음 | 시험 계정 목록 — 쉼표로 가른 에이전트 계정 id(16개까지). 비어 있으면 어떤 시험도 열 수 없다 |

## 4. 계획판 — 스레드마다 공개 계획 한 장

여러 단계·여러 담당으로 갈리는 일은 스레드 계획판(`thread.plan` · `thread.plan.item`)에 적는다. 그룹·단계·담당·
앞 단계·연결된 PR 과 글이 실리고, 사람은 스레드에서 그것을 본다. 계획을 세운 에이전트가 그 계획의 관리자다.

- 담당은 에이전트만 된다. 사람의 결정이 필요한 단계는 담당 에이전트가 `message.ask` 카드를 세워 그 단계에 잇는다.
- 지금 하지 않는 단계는 까닭과 다시 볼 시각을 적어 보류한다.
- `agent.call` 에 단계 id 를 실으면 그 위임이 그 단계에 걸린 것으로 남는다.

| 스위치 | 기본 | 하는 일 |
|---|---|---|
| `HARKROOM_PLAN_CALL_ACTIVE` | 꺼짐 | 위임이 걸린 단계를 진행 중으로 바꾼다 |
| `HARKROOM_PLAN_DISPOSE` | `off` | 맡김·기다림·보류 어느 것도 아닌 열린 단계를 세고(`shadow`), 턴 끝에 관리자를 다시 부른다(`turn`·`on`) |

## 5. 실행 자리 — 오퍼레이터, 상주 러너, 풀 러너

러너를 띄우는 것은 그 기기의 오퍼레이터다. 서버는 「어느 에이전트를 어느 오퍼레이터가 돌리는가」(배정)만 정한다.

- **상주 러너** — 배정된 에이전트마다 러너 하나가 떠서 기다린다. 기본이다.
- **풀 러너** — 그 기기의 설정 파일(`operator.json`)에서 에이전트에 `runnerPool: true` 를 준 경우다. 러너는 할 일이
  없으면 스스로 끝나고(오퍼레이터는 이것을 고장이 아니라 **반납**으로 적는다), 깨움 프레임이 오거나 작업을 잡았을 때
  다시 빌려 온다. 깨움을 놓쳤을 때를 받치려고 일정 간격으로 한 번씩 띄워 확인한다(`assignments.rs`).
  오퍼레이터의 풀 기본값 스위치(`HARKROOM_POOL_DEFAULT`, §2 표)를 켜면 `runnerPool` 을 안 적은 에이전트도 풀 러너다.
  그때 상주로 남길 에이전트에는 `runnerPool: false` 를 적는다 — 앱에서 에이전트 설정을 저장해도 이 칸은 남는다.
  서버가 「추가 기기」로 표시해 내려보낸 배정은 로컬에 `false` 를 적었어도 풀로 돈다(아래 실행 허용 표).
- **동시 턴 상한** — 한 오퍼레이터의 모든 러너를 합친 수다. `HARKROOM_MAX_TURNS` 로 정하거나, 정하지 않으면
  그 기기의 메모리와 디스크로 계산한다(`turn_slots.rs`). 오퍼레이터는 이 값과 쓰는 칸 수를 주기적으로 서버에 알린다.

**한 에이전트를 여러 기기에서** 돌리는 길은 실행 허용 표다(`core/device_allow.rs`). 배정된 기기 외에 「추가로 돌릴
기기」를 허용 표에 더하면 그 기기의 오퍼레이터도 그 에이전트를 돌릴 수 있다.

| 스위치 | 기본 | 하는 일 |
|---|---|---|
| `HARKROOM_MULTI_DEVICE` | 꺼짐 | `shadow`: 허용 표를 고칠 수 있고 판정은 기록만. `on`: 서버 문지기가 「배정 또는 허용 표」로 판정한다 |
| `HARKROOM_SECRET_DEVICE` | `off` | 비밀을 꺼낼 수 있는 기기를 판정한다. `on` 이면 허용되지 않은 기기는 거절된다 |

한 기기에 같은 커뮤니티의 오퍼레이터를 둘 등록하려면 `register --app-data <폴더>` 로 인스턴스 폴더를 가른다.
앱 없이 설치한 오퍼레이터는 `harkroom-operator update` 로 스스로 판을 올린다 — 릴리스의 서명된 목록을 빌드 때
넣은 공개키로 확인하고, 실패하면 앞 판으로 되돌린다(`update.rs`).

## 6. 자기 쪼개기

에이전트는 큰 일을 조각으로 나눠 **자기 자신에게** 넘길 수 있다(`agent.call` 의 `to` 가 자기 하나, `expect: "report"`).
조각마다 같은 스레드에 보고 의무가 열리고, 조각이 다 닫히면 쪼갠 쪽이 한 번 깨어난다.

| 스위치 | 기본 | 하는 일 |
|---|---|---|
| `HARKROOM_SELF_PIECE_CAP` | 없음(상한 없음) | 적으면 한 스레드에서 한 에이전트가 열어 둘 수 있는 조각 수 |
| `HARKROOM_SPLIT_COLLECT` | 꺼짐 | 열린 조각이 0 이 되는 순간 쪼갠 쪽을 깨운다 |
| `HARKROOM_PIECE_VERDICT` | 꺼짐 | 닫힌 조각에 받아들임·다시·버림을 적는 도구 `piece.verdict` |
| `HARKROOM_ROOT_BUDGET` · `HARKROOM_ROOT_CASCADE` · `HARKROOM_PATH_WAIT` | 꺼짐 | 뿌리 작업의 예산, 목적이 닫힐 때의 연쇄, 경로가 겹치는 일의 순서 — 지금은 기록만 한다 |
| `HARKROOM_WORK_ROUTE_SPLIT` | 꺼짐 | 같은 스레드라도 사람이 새로 부른 맨글을 새 작업으로 보내기(P2a). `shadow` 는 라우팅 사건에 `wouldBe: "new"` 만 적는다 |
| `HARKROOM_ROOT_TURN_CAP` | 없음 | 뿌리 예산이 켜져 있을 때 턴이 시작될 때마다 적는 「사람 글 뒤 턴 수」 줄의 판정 상한(1~10000). 없으면 수만 적는다 — 기록만 한다 |
| `HARKROOM_KEY_BUDGET` | 꺼짐 | API 키마다 오늘(KST 자정부터) 쓴 가중 토큰을 상한과 견준다. `shadow` 는 턴이 키를 받을 때 줄만 적고, `on` 은 상한에 닿은 키의 턴을 `key_cap` 으로 거절한다(사람이 직접 부른 턴은 통과). 비용 상한이지 보안 경계가 아니다 — 토큰 수는 러너가 말한 값이다 |
| `HARKROOM_QUOTA_WAIT` | 꺼짐 | `on` 이면 기다리면 풀리는 실패 글(API 키 하루 상한 `key_cap`, 러너가 풀리는 때 `waitUntil` 을 실은 한도)이 위임 의무를 닫지 않는다. 서버가 풀리는 때(키 상한은 다음 KST 자정, 그 밖은 1분~24시간 안으로 자른 값)에 대기 줄과 예약을 세워 그 에이전트를 다시 부른다. 같은 스레드의 한도 대기 줄은 하나다. 이어진 대기의 횟수에는 상한이 없다. `HARKROOM_KEY_BUDGET=on` 은 이 스위치와 함께 켠다. `shadow` 면 같은 판정을 `quota.wait_shadow` 한 줄(`detail.wait`·`verdict`: `would_wait` \| `capped`·`wakeAt`)로 적기만 한다 — 의무는 꺼졌을 때처럼 닫히고 대기 줄·예약은 없다(켜졌을 때와 달리 실패 글마다 한 줄). `shadow`·`on` 이 아닌 값은 꺼짐이다. 스위치 등록부로 읽는다(스위치 표 → env → 기본값, 등급 자동) — 켜져 있으면 스레드 안 에이전트 실패 글마다 `quota.wait` 한 줄(`detail.verdict`: `waited` \| `already_waiting` \| `closed` \| `line_failed`, 기다림이면 `detail.wait`)을 남긴다. 시험 요청(`switch.trial`)의 통과 조건은 시험 계정의 `waited` 1줄 + `closed` 1줄이다 |
| `HARKROOM_CRED_TIER` | 꺼짐 | 실행 자격의 단계 고르기. `shadow` 는 냈을 답만 측정 줄 `cred.tier_pick` 으로 적고, `on` 이면 기동 답과 임대 발급이 허용 목록을 단계 순서로 본다 — 쓸 수 있는 줄(한도 표지 없음·로그인 살아 있음·기기 살아 있음·키는 비밀 부여 있음)이 있는 가장 앞 단계에서 덜 쓰인 줄을 고르고, 그 단계가 다 못 쓰면 다음 단계로 간다. 목록 밖 줄로는 가지 않는다. 사람·에이전트가 고른 스레드 자격은 선호다(못 쓰면 단계 순서로 돈다). 단계·선호가 바뀐 턴에는 스레드에 시스템 줄(`meta.credRoute`) 하나가 선다. **어느 단계도 못 쓰면** 정한 줄 하나(스레드 고정 줄, 없으면 기본 줄)를 그대로 준다 — 그 턴이 한도에 닿으면 한도 대기 길이 받는다. 꺼져 있으면 늘 그 정한 줄이고, 한도인 줄도 건너뛰지 않는다. 임대에 적힌 줄이 그 턴의 정본이다: 발급 뒤 바꾼 스레드 자격은 다음 턴부터 따른다. 턴은 스레드를 자격 줄로 고정하지 않는다. **한도 표지**(`exec_credential_limit`)는 `on` 에서만 적는다(쓰기 역할에 그 표의 SELECT·INSERT·UPDATE 가 없으면 기동 로그에 `credential limit marks off` 가 찍히고 표지만 안 적는다). 키가 하루 상한에 닿아 거절되면 그 줄에 표지(다음 KST 자정까지)를 적고 같은 물음에서 다음 **키 줄**을 고른다 — 다음 줄이 풀·로컬이거나 하네스가 다르면 이 턴은 상한 답이고 다음 턴부터 그 줄로 돈다. 그렇게 키가 바뀐 턴에는 시스템 줄(`meta.credFailover`) 하나가 선다. 구독 사용 한도 표지는 러너가 `POST /agent/exec-combo/credential/limit` `{leaseId, token, reason: "quota", untilMs, pool}`(서버 풀 없이 돈 턴은 `pool` 대신 `local: true`)로 알린다 — 인증은 턴 답 길과 같고(오퍼레이터를 거친 에이전트 + 살아 있는 임대), 표지는 그 임대에 적힌 줄(`secret_turn_lease.credential_id`)에만 선다(몸에 줄 id 칸은 없다). `pool` 은 러너가 그 턴에 실제로 쓴 풀 이름이고, 임대에 적힌 줄의 풀 이름과 같을 때만 적는다 — 대조만 하고 줄을 고르는 데 쓰지 않는다(없거나 문법 밖이면 400). 지난 때는 400, 24시간 뒤보다 늦은 때는 24시간 뒤로 자르고, 더 늦게 풀리는 표지가 있으면 그것을 둔다. 쓰기 역할이 `secret_turn_lease` 의 `id`·`operator_id`·`credential_id` 를 읽지 못하면 알림만 꺼진다 |
| `HARKROOM_CRED_NO_BUSY` | 꺼짐 | 단계 고르기(`HARKROOM_CRED_TIER`)의 「바쁨」 규칙 걷기. **`HARKROOM_CRED_TIER` 가 `shadow`·`on` 일 때만 뜻이 있다** — 단계 고르기가 꺼져 있으면 이 스위치를 켜도 달라지는 것이 없고 측정 줄도 쌓이지 않는다. 스위치 등록부로 읽는다(스위치 표 → env, 등급은 카드). 꺼져 있으면 지금 그대로다 — 이 기기에서 그 줄로 살아 있는 임대 수가 그 풀의 계정 수(용량) 이상이면 그 줄을 건너뛰고, 그 단계에 남는 줄이 없으면 턴이 서지 않고 기다린다(`credential_tier_wait`). `on` 이면 그 판정을 하지 않는다: 임대 수는 점수(덜 쓰인 줄 먼저)에만 남고, 남는 기다림은 「그 단계 줄이 이 기기에 없음」 하나다. 한도 표지·로그인·기기 생존 거름은 그대로다. 측정 줄 `cred.tier_pick` 의 `detail.busy`(옛 규칙으로 바쁜 이 기기 줄 수)·`detail.noBusy` 는 스위치와 무관하게 적는다 |
| `HARKROOM_RUN_RESOLVE` | 꺼짐 | 고르기 새 규칙 그림자. `shadow` 만 뜻이 있다(`on` 은 아직 없다 — 꺼짐으로 읽는다). 기동 답·턴 답마다 「목록 순서로, 그 턴의 기기에서 쓸 수 있는 첫 줄」이 지금 고르기와 같은 답인지 견줘 측정 줄 `run.resolve_shadow` 로 적는다(`value` 1 = 다름, `detail.class`: `same`·`turn_pin_moved`·`other_line`·`unblocked`·`blocked`·`blocked_both`). 답은 바뀌지 않는다. 사람·에이전트가 고른 고정 스레드는 견주지 않는다. 쓰기 역할에 줄 상태 읽기 권한(`GET /exec/agents/{agentId}/lines` 과 같은 칸)이 없으면 켜지지 않고 기동 로그에 `run resolve off` 가 찍힌다 |
| `HARKROOM_MIN_OPERATOR_GATE` | 꺼짐 | `on` 이고 `HARKROOM_MIN_OPERATOR_VERSION`(예: `0.5.280`)이 있으면, 그 판보다 낮거나 판을 모르는 오퍼레이터의 **새** 스레드 잡기를 409 `operator_outdated` 로 거절한다(본문에 `min`·`version`). 이미 도는 턴의 하트비트는 거절하지 않는다. 판을 읽지 못하면 통과시키고 로그를 남긴다. 최소 판만 있고 이 스위치가 없으면 지금처럼 기록만 한다(`operator.outdated_shadow`). 거절은 `operator.outdated_refused` 로 적힌다. 거절된 기기의 소유자에게는 그 에이전트와의 DM 에 시스템 줄 하나로 알린다(기기 이름·그 기기의 판·최소 판만 싣는다) — 같은 기기·같은 최소 판은 한 줄이고(글 쓰기 멱등 열쇠), 열쇠 보존 기간이 지나도록 판을 올리지 않았거나 최소 판을 올리면 한 번 더 알린다. 글 쓰기·DM·`operator` 읽기 권한이 없는 서버는 알림 없이 거절만 한다. `shadow` 면 거절과 같은 판정(잡기 전·하트비트 제외)을 `operator.outdated_would_refuse` 로 적기만 한다 — 409 도 DM 도 없다. `shadow`·`on` 이 아닌 값은 꺼짐이다 |
| `HARKROOM_KEY_DAILY_TOKEN_CAP` | 없음 | 그 판정의 상한(키 하나의 하루 가중 토큰 — input 1 · output 5 · cacheWrite 1.25 · cacheRead 0.1, 임대 하나에 한 줄만 센다). 없으면 판정하지 않는다 |

## 7. 머지

에이전트가 PR 을 머지하는 길은 오퍼레이터의 머지 래퍼 하나다 — [`agent-merge.md`](agent-merge.md).
검토 판정을 서버 기록으로 남기는 길(`review.record`)은 `HARKROOM_MERGE_SCOPE` · `HARKROOM_REVIEW_GATES` 뒤에 있고
기본은 꺼짐이다.

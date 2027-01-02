import { isAskOpen, isServerLine, isStoppedStatus, readAskBundleMeta, readAskMeta, readFailureMeta, readReportMeta, type MessageRow } from '@harkroom/shared';
import type { MessageKey, Translate } from '../i18n';

/**
 * 스레드가 지금 어떤 상태인가 — 화면 전체가 같은 어휘를 쓰기 위한 6단(규칙 03).
 *
 * - `my-turn`  내 차례. **화면에서 유일하게 강조를 받는 상태다**
 * - `stuck`    실패했거나 교착이다. 사람만이 풀 수 있으므로 실패와 같은 대접
 * - `waiting`  남을 기다린다. 진행을 막지만 나를 막지는 않는다
 * - `running`  도는 중. 답이 필요 없는 구간
 * - `done`     끝났다
 * - `stopped`  사람이 멈췄다. 끝까지 한 것이 아니므로 `done` 과 가른다. 사람을 부르지는 않는다
 */
export type ThreadState = 'my-turn' | 'stuck' | 'waiting' | 'running' | 'done' | 'stopped';

/**
 * 러너 생존을 **모를 수도 있다**는 것을 타입으로 강제한다.
 *
 * `null` 은 '아무도 안 살아 있다'가 아니라 **'모른다'** 다 — 소켓이 끊겼을 때가 그렇다.
 * 이 구별이 없으면 앱이 잠깐 재연결하는 동안 돌고 있는 스레드가 전부 `stuck` 으로 붉게
 * 물든다. `controller.ts::startRunners` 가 `liveAccountIds` 에 같은 규약을 쓴다
 * (`connected` 가 false 면 `null`) — 여기서 다른 규약을 쓰면 두 곳이 갈라진다.
 */
export type Liveness = Set<string> | null;

export interface ThreadStateInput {
  /** 스레드의 메시지들. 시간순이어야 한다(`seq` 오름차순). */
  messages: MessageRow[];
  myAccountId: string | null;
  /** 이 계정이 에이전트인가. 모르는 계정은 에이전트로 치지 않는다. */
  isAgent: (accountId: string) => boolean;
  /** 지금 살아 있는 에이전트들. `null` 은 '모른다'(소켓이 끊겼다). */
  live: Liveness;
}

/**
 * 스레드 상태를 판정한다. **순수 함수다** — 이 판정이 채널 요약 · 사이드바 · 스레드 목록
 * 세 곳에서 같아야 하고, 컴포넌트 안에 두면 세 곳이 조용히 갈라진다.
 *
 * ## 우선순위 — 위에서부터 이긴다
 *
 * 하나의 스레드는 한 상태만 받는다. 겹칠 때 무엇이 이기는지가 이 함수의 실질이다.
 *
 * 1. **`my-turn`** — 나에게 온 미답 선택이 있다. 강조를 받는 유일한 상태이므로 가장 세다
 * 2. **`stuck`** — 실패가 있거나, 도는 줄 알았던 에이전트가 죽었다
 * 3. **`waiting`** — 남에게 간 미답 선택이 있다
 * 4. **`running`** — 마지막 말이 진행이고 그 에이전트가 살아 있다
 * 5. **`stopped`** — 마지막 턴을 사람이 멈췄고 그 뒤 에이전트가 움직이지 않았다
 * 6. **`done`** — 그 외
 *
 * ## 빈 목록은 `done` 이 **아니다**
 *
 * `null` 을 준다 — '모른다'다. 예전에는 `done` 이었고, 그 값이 실제로 거짓말을 했다
 * (소유자 보고, 2026-09-09): 스레드 패널이 **못 불러온** 스레드를 열어 두었을 때 배지가
 * `끝남` 이라고 적혀 있었다. 아무 말도 못 본 것과 할 말이 없는 것은 사람이 다음에 할 일이
 * 다르다(`design.md` §4) — 화면은 이때 배지를 **그리지 않는다**.
 *
 * `my-turn` 이 `stuck` 을 이기는 이유: 둘 다 사람을 부르지만 **`my-turn` 은 답하면 풀리고**
 * `stuck` 은 손을 대야 한다. 답 한 번으로 풀리는 것을 먼저 보여 주는 것이 개입 비용이 낮다.
 *
 * ## 죽은 러너를 "도는 중"으로 그리지 않는다
 *
 * 이 안의 **유일한 치명적 실패 모드**다 — 죽었는데 도는 중이면 사람은 영원히 기다린다.
 * 그래서 `running` 은 러너가 **살아 있다고 아는** 경우에만이고, 죽었다고 아는 경우
 * `stuck` 으로 떨어진다. **모르는 경우(`live === null`)는 둘 다 아니다** — 모른다는 이유로
 * 붉게 칠하는 것도 같은 종류의 거짓말이므로, 마지막으로 알던 사실인 `running` 을 유지한다.
 */
export function threadState(input: ThreadStateInput): ThreadState | null {
  const { messages, myAccountId, isAgent, live } = input;
  // 재료가 없으면 판정하지 않는다 — 위 「빈 목록은 `done` 이 아니다」 참고.
  if (messages.length === 0) return null;

  let myTurn = false;
  let othersTurn = false;
  // **안 풀린** 실패가 있는가. 실패를 만나면 켜고, 그 뒤에 에이전트가 다시 말하면 끈다 —
  // 누적으로 세면 한 번 실패한 스레드가 영원히 붉다(`resolvesFailure` 의 주석 참고).
  let failed = false;
  let failedBy: string | null = null;
  let gateMine = false;
  // 늦은 시작(`slow_start`)은 알림일 뿐이다 — 실패처럼 켜고 끄되 막힘이 아니라 기다림으로 센다.
  let quiet = false;
  let stoppedBy: string | null = null;

  for (const m of messages) {
    const fm = readFailureMeta(m.meta);
    // 사람이 멈춘 것(`canceled`)은 막힘이 아니라 「멈춤」이다 — 같은 규칙으로 켜고 끈다(서버 `thread_status_facts` 와 같다).
    if (stoppedBy && resolvesFailure(m, stoppedBy)) stoppedBy = null;
    if (fm?.code === 'canceled') stoppedBy = m.authorId;
    if (fm != null && fm.code !== 'canceled') {
      failed = true;
      failedBy = m.authorId;
      // 계정 관문(서버 #1039): 그 차례 주인에게는 내 차례다 — 실패가 풀리면 함께 풀린다(아래).
      // 폴더 신뢰(`folder_trust`)도 같은 결의 관문이다.
      gateMine = (fm.code === 'account_gate' || fm.code === 'folder_trust') && myAccountId != null && fm.awaitingAccountId === myAccountId;
      quiet = fm.code === 'slow_start';
    } else if (failed && resolvesFailure(m, failedBy)) {
      failed = false;
      failedBy = null;
      gateMine = false;
      quiet = false;
    }
    const ask = readAskMeta(m.meta);
    if (!ask || !isAskOpen(ask)) continue;
    // `human` 은 '사람 아무나'이므로 내가 사람이면 내 차례다(`AskCard::isForMe` 와 같은 판정).
    if (ask.to.kind === 'human' ? myAccountId != null : ask.to.accountId === myAccountId) {
      myTurn = true;
    } else {
      othersTurn = true;
    }
  }

  if (openBundleCard(messages)) myTurn = myTurn || myAccountId != null;

  // 「마지막 말」은 시스템 줄과 서버가 세운 알림 줄을 건너뛴다(서버 `thread_last` 와 같은 기준). 다 그런 줄이면 마지막 줄.
  const last = [...messages].reverse().find((m) => m.kind !== 'system' && !isServerLine(m)) ?? messages[messages.length - 1]!;
  return decide({
    myTurn: myTurn || gateMine,
    othersTurn: othersTurn || (failed && quiet),
    failed: failed && !quiet,
    stopped: stoppedBy !== null,
    lastIsProgress: last.kind === 'progress' && isAgent(last.authorId),
    lastAuthorId: last.authorId,
    live,
  });
}

/**
 * 아직 고를 줄이 남은 묶음 카드. 없으면 `null`.
 *
 * 묶음 글에는 줄의 상태가 없다(정본은 다른 스레드의 원본이다). 그래서 서버가 머리 글에 실어 주는 상태를 읽는다 — 서버는 열린 줄이
 * 남은 묶음을 「내 차례」로 세고, 그 상태의 주인은 물은 에이전트다. 그 에이전트의 열린 물음이나 관문이 이 스레드에 있으면 상태는 그것의
 * 것일 수 있으니 묶음으로 세지 않는다(두 번 세지 않는다).
 */
export function openBundleCard(messages: readonly MessageRow[]): MessageRow | null {
  const status = messages.find((m) => m.threadRootId === null)?.statusReaction;
  if (status?.status !== 'my-turn' || !status.accountId) return null;
  const byAsker = messages.filter((m) => m.authorId === status.accountId);
  const explained = byAsker.some((m) => {
    const ask = readAskMeta(m.meta);
    if (ask) return isAskOpen(ask);
    const code = readFailureMeta(m.meta)?.code;
    return code === 'account_gate' || code === 'folder_trust';
  });
  return explained ? null : byAsker.findLast((m) => readAskBundleMeta(m.meta) !== null) ?? null;
}

/**
 * 이 말이 앞선 실패를 **푸는가**.
 *
 * 실패는 사람이 손으로 지우는 것이 아니라 **에이전트가 다시 움직이면 풀린다.** 그 신호는
 * 셋이다: 진행 설명·대기 줄(`kind` 가 그 둘이면 MCP 로만 낼 수 있으므로 에이전트다),
 * 완료 보고, 그리고 **실패를 낸 계정 자신의 아무 말**(마지막 답을 평범한 글로 내는 러너가
 * 있다 — 그 계정이 에이전트라는 것은 실패를 낸 자가 그 계정이라는 사실이 말해 준다).
 *
 * 사람이 "왜 안 돼?"라고 되묻는 것은 **풀지 않는다.** 그때는 정말로 막혀 있는 것이고,
 * 그것을 '끝남'으로 칠하는 것이 반대쪽 거짓말이다.
 *
 * **서버가 에이전트 이름으로 세운 알림 줄(`isServerLine`)도 풀지 않는다.** 종류는 `progress` 이고 글쓴이도 그 에이전트지만
 * 에이전트가 움직인 것이 아니다 — 두 조건에 다 걸리므로 맨 앞에서 뺀다.
 *
 * 서버의 `unresolved_failure_count` 와 **같은 규칙이어야 한다**(services/messages.ts) —
 * 두 입구가 같은 답을 내는 것이 이 파일 전체의 요점이므로, 한쪽만 고치면 채널에서 본
 * 상태와 스레드를 열어 본 상태가 갈라진다.
 */
export function resolvesFailure(m: MessageRow, failedBy: string | null): boolean {
  if (isServerLine(m)) return false;
  if (m.kind === 'progress' || m.kind === 'wake') return true;
  if (readReportMeta(m.meta) != null) return true;
  return failedBy != null && m.authorId === failedBy;
}

/**
 * 서버가 실어 준 집계로 같은 판정을 낸다(#484 · Task 6 Step 2).
 *
 * **채널 목록에는 루트만 있다** — 답글은 스레드를 열 때만 로드되므로 위 `threadState()` 에
 * 그 배열을 넘기면 열어 보지 않은 스레드가 전부 '끝남'이 된다. 서버가 그 구멍을 메우는
 * 재료를 싣고(`openAskHumanCount`·`openAskAccountIds`·`unresolvedFailureCount`·`lastKind`·`lastAuthorId`),
 * 여기서 **같은 `decide()`** 를 지난다.
 *
 * 두 입구가 같은 함수를 지나는 것이 요점이다: 판정이 두 벌이면 채널에서 본 상태와 스레드를
 * 열어 본 상태가 갈라지고, 사람은 어느 쪽을 믿어야 하는지 알 수 없다.
 *
 * 재료가 없으면(`null` — 답글 행이거나 옛 서버) `null` 을 준다. **'끝남'으로 떨어뜨리지
 * 않는다**: 모르는 것을 안다고 말하는 것이 이 Task 가 고치려던 바로 그 거짓말이다.
 */
export function threadStateFromFacts(input: {
  row: Pick<MessageRow,
    'openAskHumanCount' | 'openAskAccountIds' | 'failureCount' | 'lastKind' | 'lastAuthorId'>
    & Partial<Pick<MessageRow, 'unresolvedFailureCount' | 'openGateAccountIds' | 'planProgress' | 'statusReaction'>>;
  myAccountId: string | null;
  isAgent: (accountId: string) => boolean;
  live: Liveness;
}): ThreadState | null {
  const { row, myAccountId, isAgent, live } = input;
  // 다섯이 함께 오거나 함께 없다 — 하나라도 없으면 요약할 자리가 아니다.
  if (row.openAskHumanCount === null || row.openAskAccountIds === null || row.failureCount === null) {
    return null;
  }

  // 계정 관문 실패의 차례 주인(서버 #1039) — 지목된 물음과 같은 대접이다. 옛 서버는 칸이 없다.
  const toMe = row.openAskAccountIds.some((id) => id === myAccountId)
    || (row.openGateAccountIds ?? []).some((id) => id === myAccountId);
  // '사람 아무나'는 내가 사람이면 내 차례다(위와 같은 판정).
  const humanTurn = row.openAskHumanCount > 0 && myAccountId != null;

  return decide({
    myTurn: toMe || humanTurn,
    othersTurn: row.openAskAccountIds.some((id) => id !== myAccountId),
    // 해소를 아는 서버면 그것을 보고, 모르는 **옛 서버**면 누적으로 물러난다 — 해소를
    // 모를 때는 실패를 숨기는 쪽보다 남기는 쪽이 안전하다.
    // 계획의 막힌 단계도 막힘이다(R2-d) — 스레드 머리의 진행 띠가 그렇게 세므로, 목록의 배지가 「끝남」이라 하면
    // 같은 스레드가 자리마다 다른 말을 한다. 계획 칸이 없는 행(옛 서버·계획 없는 스레드)은 앞과 같다.
    failed: (row.unresolvedFailureCount ?? row.failureCount) > 0 || (row.planProgress?.blocked ?? 0) > 0,
    // 「멈춤」은 서버 판정을 읽는다 — 집계 칸에는 멈춤이 없고, 막힘 수에서는 이미 빠져 온다.
    stopped: isStoppedStatus(row.statusReaction),
    lastIsProgress: row.lastKind === 'progress' && row.lastAuthorId != null && isAgent(row.lastAuthorId),
    lastAuthorId: row.lastAuthorId,
    live,
  });
}

/**
 * **우선순위를 한 자리에서 낸다.** 두 입구(메시지 배열 / 서버 집계)가 반드시 같은 답을
 * 내야 하므로, 그 규칙을 함수 하나에 둔다 — 복사하면 언젠가 한쪽만 바뀐다.
 */
function decide(f: {
  myTurn: boolean;
  othersTurn: boolean;
  failed: boolean;
  stopped: boolean;
  lastIsProgress: boolean;
  lastAuthorId: string | null;
  live: Liveness;
}): ThreadState {
  if (f.myTurn) return 'my-turn';
  if (f.failed) return 'stuck';
  if (f.othersTurn) return 'waiting';

  // 마지막 말이 진행이면 그 에이전트가 지금도 도는지가 상태를 정한다.
  if (f.lastIsProgress && f.lastAuthorId) {
    if (f.live === null) return 'running';      // 모른다 — 마지막으로 알던 사실을 유지한다
    return f.live.has(f.lastAuthorId) ? 'running' : 'stuck';
  }
  return f.stopped ? 'stopped' : 'done';
}

/**
 * 상태 → 사전 키. **표는 남기되 값이 글자가 아니라 키다** — 화면 여러 곳이 같은 말을
 * 쓴다는 원래 목적은 그대로이고, 언어만 여기서 안 정한다.
 */
const LABEL_KEY: Record<ThreadState, MessageKey> = {
  'my-turn': 'thread.state.myTurn',
  stuck: 'thread.state.stuck',
  waiting: 'thread.state.waiting',
  running: 'thread.state.running',
  done: 'thread.state.done',
  stopped: 'thread.state.stopped',
};

/**
 * 사람이 읽는 이름.
 *
 * **원래 `THREAD_STATE_LABEL` 이라는 모듈 상수였다** — `Record<ThreadState, string>` 에
 * 한국어를 박아 둔 표라 **로드 시점 언어로 굳어 있었다.** 사전을 갈라 놓아도 이 다섯은
 * 영원히 한국어였을 것이다(`SkillsSettings` 의 세 칸 이름과 `runnerLauncher` 의
 * `STRANGER_ATTACHED` 가 같은 모양이었고 같은 방식으로 풀렸다).
 *
 * **번역기가 필수 인자이고 맨 뒤에 온다.** 기본값을 주면 안 넘긴 화면이 조용히 한
 * 언어로 굳고, 앞에 끼우면 이 함수를 부르는 자리들의 인자 자리가 어긋난 채 컴파일이
 * 통과할 수 있다(`lastTurnAgo`·`daemonFactRows` 가 같은 자리를 쓴다).
 */
export function threadStateLabel(state: ThreadState, t: Translate): string {
  return t(LABEL_KEY[state]);
}

/**
 * 이 상태가 **강조를 받는가**. 규칙 03·04 의 실행이다 — 강조가 여러 상태에 뿌려지는 순간
 * "내 차례"라는 신호가 죽는다.
 *
 * `stuck` 도 강조를 받는다: 실패는 사람만이 풀 수 있으므로 막는 말이다. 다만 **색이 다르다**
 * (`state-stuck` = danger 축) — "네 차례다"와 "망가졌다"는 사람이 할 일이 다르다.
 */
export function isBlocking(state: ThreadState): boolean {
  return state === 'my-turn' || state === 'stuck';
}

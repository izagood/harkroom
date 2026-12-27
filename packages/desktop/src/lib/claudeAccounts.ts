/**
 * claude 계정 풀의 **웹뷰 쪽 얇은 표면**. `invoke` 를 감싸고 로그인 이벤트를 듣는다.
 *
 * ## 왜 이렇게 얇은가
 *
 * 실제 일은 전부 데몬이 한다 — 디렉터리를 읽고, `claude auth login` 을 띄우고, `pools.json`
 * 을 쓴다. 웹뷰에는 로컬 파일을 읽거나 프로그램을 띄울 표면이 **의도적으로** 없고
 * (`capabilities/default.json` 에 `shell:allow-execute` 가 0개, `#513` 이 지웠다), 이 기능은
 * 그 문을 열지 않는다. 그래서 이 파일이 넘기는 것은 **이름·코드·id 뿐**이다.
 *
 * ## `@tauri-apps/api` 를 쓰지 않는다
 *
 * 이 저장소는 `globalThis.__TAURI_INTERNALS__.invoke` 를 직접 쓴다(`runnerLauncher.ts`,
 * `session.ts`, `notify.ts` 가 모두 그렇다). 그 관례를 따른다 — 여기만 다른 경로를 쓰면
 * 표면 부재 판정(`hasTauri`)도 두 가지가 된다.
 */
import type { ClaudePoolsConfig } from '@harkroom/shared/claudePools';
import { runnerExitReason, type RunnerExitReason } from '@harkroom/shared';
import { withCommunity } from './operatorCommunity';
// **사용량 타입은 베끼지 않는다.** 아래 `ClaudeAccountsSnapshot` 은 데몬의 선언을 손으로
// 베낀 것인데(이 파일이 생긴 순서 때문이다) 그 결과 필드가 늘면 두 곳을 고쳐야 한다.
// 새 말은 프로토콜의 한 벌을 그대로 쓴다.

/** `claude auth status --json` 에서 UI 가 쓰는 것만. **비밀값은 이 출력에 없다.** */
export interface ClaudeAuthStatus {
  loggedIn: boolean;
  email?: string;
  orgName?: string;
  /** `oauthAccount.organizationUuid`·`accountUuid` — "같은 로그인인가"의 비교 키(`sameSignInAs`). */
  orgId?: string;
  accountId?: string;
  subscriptionType?: string;
  authMethod?: string;
  /**
   * 로그인 흔적을 파일로 볼 수 없는 하네스(omp, H11c). `loggedIn` 은 폴더 있음만 본 값이라 화면은
   * 「로그인됨」 대신 「로그인 확인 못 함」으로 보인다. 옛 데몬·다른 하네스는 싣지 않는다.
   */
  marker?: 'unknown';
}

export interface ClaudeAccountView {
  name: string;
  status: ClaudeAuthStatus;
  /**
   * 러너가 이 계정을 **사람이 지나야 하는 관문**(조직 관리 설정 승인·첫 실행 등) 때문에 넘겼다
   * (2026-10-01). 있으면 화면이 "승인 필요"와 [터미널 열기]를 보인다. 옛 데몬은 싣지 않는다.
   */
  attention?: { atMs: number };
  /**
   * 러너가 이 계정의 턴을 **하네스 로그인 실패**로 넘겼다(2026-10-15, operator #1386). `status.loggedIn` 은
   * Keychain 항목의 존재만 봐서 만료 계정도 참이다 — 이것이 그 빈틈을 메운다. 그 계정으로 턴이 성공하거나
   * 다시 로그인하면 사라진다. 옛 데몬은 싣지 않는다.
   */
  authFailure?: { atMs: number };
}

export interface ClaudePoolView {
  name: string;
  accounts: ClaudeAccountView[];
}

export interface ClaudeAccountsSnapshot {
  root: string;
  /** `flat` = `pools.json` 이 없다. 그때 `pools` 는 이름이 빈 풀 하나다. */
  mode: 'flat' | 'pools';
  defaultPool: string | null;
  /**
   * 에이전트 id → 풀 순서(2026-10-15 풀 n개). 옛 데몬은 풀 이름 하나(문자열)를 싣는다 — 읽을 때는
   * `agentPoolsOf` 를 거친다.
   */
  agents: Record<string, string[]>;
  /** 풀별 배정 기준(`pools.json` 의 `assign`). 옛 데몬은 싣지 않는다 — 없으면 기본값이다. */
  assign?: NonNullable<ClaudePoolsConfig['assign']>;
  /**
   * 풀별 계정 순서(`pools.json` 의 `order`). `pools[].accounts` 는 이름순이다. 칩 ②(2026-11-12) 전 오퍼레이터는
   * 싣지 않는다 — 없으면 이름순으로 본다.
   */
  order?: Record<string, string[]>;
  pools: ClaudePoolView[];
  /** 풀 모드인데 뿌리에 남은 평평한 계정. UI 가 이전을 안내하는 근거다. */
  strays: string[];
}

/** 로그인 진행 통지. 필드가 상황마다 다르다 — url 만, 또는 done+status. */
export interface ClaudeLoginEvent {
  loginId: string;
  url?: string;
  done?: boolean;
  status?: ClaudeAuthStatus;
  error?: string;
  /** 실패로 끝났을 때 하네스의 종료 코드(신호로 죽었으면 null). 옛 오퍼레이터는 싣지 않는다 — 그때는 `error` 를 그대로 보인다. */
  exitCode?: number | null;
}

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

interface TauriInternals {
  invoke?: Invoke;
  transformCallback?: (cb: (payload: unknown) => void) => number;
}

function internals(): TauriInternals | null {
  const g = globalThis as unknown as { __TAURI_INTERNALS__?: TauriInternals };
  return g.__TAURI_INTERNALS__ ?? null;
}

/**
 * 이 빌드에 Tauri 표면이 있는가. **웹·테스트에서는 없다.**
 *
 * 판정을 노출하는 이유: 없을 때 화면이 "이 빌드에서는 쓸 수 없다"를 말해야 한다. 그러지
 * 않으면 버튼이 눌리는데 아무 일도 안 나고, 사람은 자기 계정 설정이 깨진 줄 안다.
 * `NotificationSettings`·`useUpdateCheck` 가 같은 판정을 쓴다.
 */
export function hasClaudeAccountsSurface(): boolean {
  return typeof internals()?.invoke === 'function';
}

function call(cmd: string, args?: Record<string, unknown>): Promise<unknown> {
  const invoke = internals()?.invoke;
  if (!invoke) {
    // 던지는 이유: 조용히 성공하면 화면이 "했다"를 그린다. 표면이 없다는 것은 화면이
    // `hasClaudeAccountsSurface` 로 **먼저** 알아야 하는 사실이고, 여기까지 왔다면 배선 결함이다.
    return Promise.reject(new Error('이 빌드에는 Tauri 표면이 없다 — 계정 풀을 다룰 수 없다'));
  }
  return invoke(cmd, withCommunity(args));
}

export function listClaudeAccounts(): Promise<ClaudeAccountsSnapshot> {
  return call('claude_accounts_list') as Promise<ClaudeAccountsSnapshot>;
}


/**
 * 기본 풀·순서·배정을 한 번에 쓴다. **부분 갱신이 아니다** — 세 값이 서로를 참조하므로
 * (배정이 가리키는 풀이 사라지는 등) 한 번에 쓰는 편이 그 어긋남을 만들지 않는다.
 *
 * 없는 풀 이름이 나타나면 데몬이 그 디렉터리를 만든다 — **그것이 풀 생성 경로다.**
 */
export function configureClaudeAccounts(config: ClaudePoolsConfig): Promise<void> {
  return call('claude_accounts_configure', { config }) as Promise<void>;
}

/**
 * 새 계정 디렉터리 이름. **사람에게 묻지 않는다** — 사람이 붙인 이름(`lime`)은 재인증하면
 * 실제 로그인(Lychee 팀)과 어긋나고, 그 뒤로 화면은 틀린 말을 한다. 계정을 가리키는 것은
 * 로그인 정체(이메일·팀)이고, 이 이름은 디렉터리를 가리키는 id 일 뿐이다.
 *
 * 그렇다고 기존 이름을 이 모양으로 **옮기지 않는다**: 디렉터리 경로가 Keychain 서비스 이름의
 * 원료라(`agent/src/claudeAccounts.ts` 머리말) 옮기면 로그아웃되고 스레드 세션도 끊긴다.
 * `CLAUDE_POOL_NAME_PATTERN` 에 맞으므로 러너·`pools.json`·데몬은 이 이름을 옛 이름과 똑같이 다룬다.
 */
export function newClaudeAccountId(taken: readonly string[]): string {
  for (;;) {
    const bytes = crypto.getRandomValues(new Uint8Array(4));
    const id = `acct-${Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')}`;
    if (!taken.includes(id)) return id;
  }
}

/**
 * 같은 풀 안에서 이 계정과 **같은 로그인**인 다른 계정. 없으면 `null`.
 *
 * 비교 키는 uuid 둘이다 — 이메일·팀명은 표시용이고 재인증 직후 팀명이 빠지기도 한다(실측).
 * 같은 로그인이 둘이면 페일오버가 같은 한도로 옮겨 탈 뿐이라, 사람이 알아야 한다.
 */
export function sameSignInAs(accounts: readonly ClaudeAccountView[], name: string): ClaudeAccountView | null {
  const me = accounts.find((a) => a.name === name);
  if (!me?.status.loggedIn || !me.status.orgId || !me.status.accountId) return null;
  return accounts.find((a) => a.name !== name && a.status.loggedIn
    && a.status.orgId === me.status.orgId && a.status.accountId === me.status.accountId) ?? null;
}

/**
 * `reauth` = 이미 있는 계정에 다시 로그인한다 — 이름·풀·순서·세션은 그대로, 인증만 바뀐다.
 * 데몬은 그 계정이 없으면 거절한다(지운 계정을 되살리지 않게).
 */
export function startClaudeLogin(
  pool: string, account: string, opts: { reauth?: boolean } = {},
): Promise<{ loginId: string }> {
  return call('claude_account_login_start', {
    pool, account, ...(opts.reauth ? { reauth: true } : {}),
  }) as Promise<{ loginId: string }>;
}

export function submitClaudeLoginCode(loginId: string, code: string): Promise<void> {
  return call('claude_account_login_submit', { loginId, code }) as Promise<void>;
}

export function cancelClaudeLogin(loginId: string): Promise<void> {
  return call('claude_account_login_cancel', { loginId }) as Promise<void>;
}

export function removeClaudeAccount(pool: string, account: string): Promise<void> {
  return call('claude_account_remove', { pool, account }) as Promise<void>;
}

/** 그 계정의 Claude Code 를 Terminal.app 에서 연다 — 관문은 사람이 직접 고른다(2026-10-01). */
export function openClaudeAccountTerminal(pool: string, account: string): Promise<void> {
  return call('claude_account_open_terminal', { pool, account }) as Promise<void>;
}

export function removeClaudePool(pool: string): Promise<void> {
  return call('claude_pool_remove', { pool }) as Promise<void>;
}

/** 평평한 계정을 풀 안으로 옮긴다. **로그인이 유지됐는지를 돌려준다**(장담하지 않는다). */
export function moveClaudeAccount(account: string, toPool: string): Promise<{ loggedIn: boolean }> {
  return call('claude_account_move', { account, toPool }) as Promise<{ loggedIn: boolean }>;
}

/** Rust 가 쓰는 이벤트 이름. `main.rs::CLAUDE_LOGIN_EVENT` 와 **같은 값**이어야 한다. */
export const CLAUDE_LOGIN_EVENT = 'harkroom://claude-login';

/**
 * 로그인 진행을 듣는다. 반환값은 해제 함수다.
 *
 * **`@tauri-apps/api` 를 의존으로 들이지 않고** 이벤트 플러그인의 invoke 표면을 직접 쓴다 —
 * `runnerLauncher.ts::listenRunnerExit` 와 **같은 경로**다. 그 파일 주석의 근거가 그대로
 * 적용된다: 이 저장소는 `__TAURI_INTERNALS__.invoke` 하나로 표면을 다루고, 이벤트 하나
 * 때문에 그 규칙을 깨면 표면이 둘로 갈린다.
 *
 * 표면이 없으면 **아무것도 하지 않는 해제 함수**를 준다 — 던지지 않는다. 이벤트를 못 듣는
 * 것은 화면이 이미 `hasClaudeAccountsSurface` 로 아는 사실이고, 여기서 던지면 그 화면의
 * 마운트가 깨진다(관찰 하나가 화면을 죽이지 않는다는 규율).
 */
export async function listenClaudeLogin(
  cb: (e: ClaudeLoginEvent) => void,
): Promise<() => void> {
  const api = internals();
  if (typeof api?.invoke !== 'function' || typeof api.transformCallback !== 'function') {
    return () => undefined;
  }
  const invoke = api.invoke;
  const handlerId = api.transformCallback((payload) => {
    const message = payload as { payload?: unknown };
    const body = message?.payload as ClaudeLoginEvent | undefined;
    // **`loginId` 가 없는 것은 버린다.** 화면은 그 값으로 어느 로그인의 통지인지 가른다 —
    // 없으면 쓸 수 없고, 올려 보내면 화면이 그것을 다시 버릴 뿐이다.
    if (body && typeof body.loginId === 'string') cb(body);
  });
  const eventId = await invoke('plugin:event|listen', {
    event: CLAUDE_LOGIN_EVENT,
    target: { kind: 'Any' },
    handler: handlerId,
  });
  return () => {
    void invoke('plugin:event|unlisten', { event: CLAUDE_LOGIN_EVENT, eventId });
  };
}

/**
 * 에이전트 하나의 **풀 배정**만 바꾼다. `''` 이면 배정을 지운다(= 기본 풀 사용).
 *
 * 왜 여기 있나: 쓰기가 `configureClaudeAccounts` 하나뿐이고 그것은 **부분 갱신이 아니다** —
 * 기본 풀·순서를 같이 실어 보내지 않으면 그 둘이 지워진다. 그 병합을 부르는 쪽마다 적으면
 * 한 곳이 순서를 안 싣는 날 순서가 조용히 날아가고, 그 사실은 러너를 띄워 봐야 드러난다.
 * 지금 부르는 곳이 둘이다 — 상세 화면의 선택(`useAgentPool`)과 **만들기 흐름**
 * (`controller.createAgent`, 러너가 뜨기 전에 써야 한다).
 *
 * 스냅샷을 **매번 다시 읽는다.** 부르는 쪽의 캐시를 받지 않는 이유: 만들기 흐름에는 그런
 * 캐시가 없고, 있는 쪽(훅)도 그 사이 다른 화면이 풀을 만들거나 지웠을 수 있다 — 낡은
 * 스냅샷을 그대로 실어 보내는 것이 바로 위 문단이 말한 '조용히 날아가는' 경로다.
 */
export async function assignAgentPool(agentId: string, pool: string): Promise<void> {
  await assignAgentPools(agentId, pool === '' ? [] : [pool]);
}

/**
 * 에이전트의 **풀 순서**를 통째로 바꾼다(2026-10-15 풀 n개). 빈 목록이면 배정을 지운다(= 기본 풀).
 * 병합 규율은 위 `assignAgentPool` 과 같다 — 스냅샷을 매번 다시 읽어 기본 풀·순서를 같이 싣는다.
 */
export function assignAgentPools(agentId: string, pools: readonly string[]): Promise<void> {
  const next = [...pools];
  // **한 번에 하나씩, 부른 순서대로**(풀 n개 후속 f4). 이 쓰기는 읽고-고치고-쓰기다 — ↑↓ 를 빠르게
  // 누르면 두 쓰기가 같은 스냅샷을 읽고 엇갈려 끝나, 늦게 끝난 **앞** 쓰기가 마지막 순서를 덮는다.
  // 줄을 세우면 각 쓰기는 앞 쓰기가 끝난 뒤의 스냅샷을 읽고, 마지막에 부른 순서가 남는다.
  // 앞 쓰기가 실패해도 줄은 이어진다(그 실패는 그 호출자에게만 간다).
  const run = assignQueue.then(() => writeAgentPools(agentId, next));
  assignQueue = run.catch(() => {});
  return run;
}

/** `assignAgentPools` 의 줄. 모듈 하나에 하나 — 웹뷰 안의 모든 배정 쓰기가 이 줄을 지난다. */
let assignQueue: Promise<void> = Promise.resolve();

async function writeAgentPools(agentId: string, pools: readonly string[]): Promise<void> {
  const snap = await listClaudeAccounts();
  const order: Record<string, string[]> = {};
  for (const p of snap.pools) if (p.name) order[p.name] = p.accounts.map((a) => a.name);
  const agents: Record<string, string[]> = {};
  for (const id of Object.keys(snap.agents)) agents[id] = agentPoolsOf(snap, id);
  // 빈 목록은 데몬이 "이름이 떨어져 나갔다"로 거절한다 — **키를 지우는 것**이 "기본 풀 사용"의
  // 유일한 표현이다.
  if (!pools.length) delete agents[agentId];
  else agents[agentId] = [...pools];
  await configureClaudeAccounts({ defaultPool: snap.defaultPool, order, agents });
}

/** 이 에이전트의 풀 순서. 옛 데몬의 문자열 하나는 길이 1 목록이다. 배정이 없으면 빈 목록. */
export function agentPoolsOf(snap: Pick<ClaudeAccountsSnapshot, 'agents'>, agentId: string): string[] {
  const v: unknown = snap.agents[agentId];
  if (Array.isArray(v)) return v.filter((p): p is string => typeof p === 'string');
  return typeof v === 'string' && v ? [v] : [];
}


/** Rust 가 쓰는 러너 종료 이벤트 이름. `main.rs::RUNNER_EXIT_EVENT` 와 **같은 값**이어야 한다. */
export const RUNNER_EXIT_EVENT = 'harkroom://runner-exit';

/** 러너 종료 — 화면이 쓰는 것만. **로그 꼬리 원문은 싣지 않는다**(사유 이름만, security ③ 조건). */
export interface RunnerExitNotice {
  agentId: string;
  code: number | null;
  reason: RunnerExitReason | null;
}

/**
 * 이 맥 오퍼레이터가 띄운 러너의 종료를 듣는다(2026-10-15, 로그인 끊김 경고 S2). 반환값은 해제 함수다.
 *
 * 이벤트는 오퍼레이터 `broadcastRunnerExit` → Rust `runner_exit_emitter` 로 이미 올라오고 있었다 — 옛
 * `listenRunnerExit` 이 지워진 뒤 아무도 안 들었다. 사유는 shared `runnerExitReason` 한 곳에서 가리고
 * **꼬리 줄은 여기서 버린다** — 화면 어디에도 원문이 닿지 않게. 이 맥 오퍼레이터의 러너뿐이라 다른 기기·
 * 다른 오퍼레이터의 에이전트는 섞이지 않는다. 표면이 없으면 아무것도 안 하는 해제 함수(`listenClaudeLogin` 과 같다).
 */
export async function listenRunnerExit(cb: (e: RunnerExitNotice) => void): Promise<() => void> {
  const api = internals();
  if (typeof api?.invoke !== 'function' || typeof api.transformCallback !== 'function') {
    return () => undefined;
  }
  const invoke = api.invoke;
  const handlerId = api.transformCallback((payload) => {
    const body = (payload as { payload?: unknown })?.payload as
      { agentId?: unknown; code?: unknown; tailLines?: unknown } | undefined;
    if (!body || typeof body.agentId !== 'string') return;
    const tail = Array.isArray(body.tailLines) ? body.tailLines.filter((l): l is string => typeof l === 'string') : [];
    cb({ agentId: body.agentId, code: typeof body.code === 'number' ? body.code : null, reason: runnerExitReason(tail) });
  });
  const eventId = await invoke('plugin:event|listen', {
    event: RUNNER_EXIT_EVENT,
    target: { kind: 'Any' },
    handler: handlerId,
  });
  return () => {
    void invoke('plugin:event|unlisten', { event: RUNNER_EXIT_EVENT, eventId });
  };
}

/**
 * 전역 경고 카드의 [다시 로그인] 이 설정 › Claude 계정에 넘기는 부탁(2026-10-15). 설정 화면이 목록을 읽은 뒤
 * 한 번 꺼내 그 계정의 다시 로그인 확인창을 연다. 화면 사이 한 번 건네는 값이라 스토어에 두지 않는다.
 */
let reauthRequest: { pool: string; account: string } | null = null;
export function requestClaudeReauth(pool: string, account: string): void { reauthRequest = { pool, account }; }
export function takeClaudeReauthRequest(): { pool: string; account: string } | null {
  const r = reauthRequest;
  reauthRequest = null;
  return r;
}

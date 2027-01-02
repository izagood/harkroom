/**
 * 하네스 공통 계정 표면(H11b). 데몬의 하네스 등록부(`accountsHarnesses`)를 읽고, 하네스마다 같은 풀 요청
 * (`accounts<동사>` + `harness`)을 보낸다. 화면(`HarnessAccountsSection`)은 하네스 이름으로 갈리지 않고 등록부의
 * 꽂음 칸(로그인 방식·사용량)으로만 갈린다.
 *
 * claude 는 옛 오퍼레이터와도 맞게 지금의 `claude_*` 명령을 그대로 쓴다(같은 몸통 — H11a 가 공통 요청을 그리로
 * 옮긴다). 나머지 하네스는 `harness_accounts_request` 하나로 간다. 웹뷰가 넘기는 것은 이름·코드·id 뿐이다.
 */
import type { ClaudePoolsConfig } from '@harkroom/shared/claudePools';

import {
  cancelClaudeLogin,
  configureClaudeAccounts,
  hasClaudeAccountsSurface,
  listClaudeAccounts,
  listenClaudeLogin,
  moveClaudeAccount,
  openClaudeAccountTerminal,
  removeClaudeAccount,
  removeClaudePool,
  startClaudeLogin,
  submitClaudeLoginCode,
  type ClaudeAccountsSnapshot,
  type ClaudeLoginEvent,
} from './claudeAccounts';
import { listenCodexLogin } from './codexAccounts';
import { withCommunity } from './operatorCommunity';

/** 데몬 등록부 줄 하나(`HarnessSpec::to_json`). 고정 글자뿐이다. */
export interface HarnessSpec {
  /** 계정 저장 이름 — `claude`·`codex`. */
  harness: string;
  /** 러너·서버 하네스 id — `claude-code`·`codex`. */
  runnerHarness: string;
  login: 'codePaste' | 'localhost' | 'terminal' | string;
  usage: 'claudeOauth' | 'codexRateLimit' | 'grokPlan' | 'unknown' | string;
}

/** 옛 오퍼레이터(등록부 요청을 모름)일 때 — H11a 전 화면과 같은 두 칸. */
export const FALLBACK_HARNESSES: readonly HarnessSpec[] = [
  { harness: 'claude', runnerHarness: 'claude-code', login: 'codePaste', usage: 'claudeOauth' },
  { harness: 'codex', runnerHarness: 'codex', login: 'localhost', usage: 'codexRateLimit' },
];

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
function invoke(): Invoke | null {
  const g = globalThis as unknown as { __TAURI_INTERNALS__?: { invoke?: Invoke } };
  return g.__TAURI_INTERNALS__?.invoke ?? null;
}

export const hasHarnessAccountsSurface = hasClaudeAccountsSurface;

function request(verb: string, harness: string, payload?: Record<string, unknown>): Promise<unknown> {
  const call = invoke();
  if (!call) return Promise.reject(new Error('이 빌드에는 Tauri 표면이 없다 — 계정을 다룰 수 없다'));
  return call('harness_accounts_request', withCommunity({ verb, harness, payload: payload ?? null }));
}

/** 등록부. 옛 오퍼레이터면 [`FALLBACK_HARNESSES`]. */
export async function listHarnesses(): Promise<HarnessSpec[]> {
  try {
    const res = await request('Harnesses', '') as { harnesses?: unknown };
    const rows = Array.isArray(res?.harnesses) ? res.harnesses as HarnessSpec[] : [];
    const ok = rows.filter((r) => typeof r?.harness === 'string' && r.harness.length > 0);
    return ok.length > 0 ? ok : [...FALLBACK_HARNESSES];
  } catch {
    return [...FALLBACK_HARNESSES];
  }
}

/** 하네스 실행 파일의 설치 상태(지금은 grok 만). */
export interface HarnessInstallStatus {
  state: 'missing' | 'old' | 'ready' | 'installing' | 'failed';
  /** 지금 있는 판. 읽지 못했으면 없다. */
  version?: string;
  targetVersion?: string;
  /** 받을 주소. */
  source?: string | null;
  /** 받을 파일의 크기 — 누르기 전에 적는다. */
  downloadBytes?: number | null;
  /** 판과 상관없이 `grok` 이 있는가. */
  present?: boolean;
  /** 하크룸이 이 기기에 설치할 수 있는가. */
  supported: boolean;
  /** 이 기기에서 로그인 창을 열 수 있는가. 옛 오퍼레이터는 싣지 않는다 — 그때는 막지 않는다. */
  canLogin?: boolean;
  receivedBytes?: number;
  totalBytes?: number | null;
  error?: 'unsupported' | 'network' | 'checksum' | 'disk' | 'run' | string;
}

export async function harnessInstallStatus(harness: string): Promise<HarnessInstallStatus> {
  const res = await request('InstallStatus', harness) as HarnessInstallStatus | null;
  if (typeof res?.state !== 'string') throw new Error('install status');
  return res;
}

/** 받기를 시작한다 — 끝은 [`harnessInstallStatus`] 가 말한다. */
export async function harnessInstall(harness: string): Promise<void> {
  await request('Install', harness);
}

/** 연결 하나에 계정 하나만 넣고 한도가 차도 옮기지 않는 하네스인가 — 계정을 더하거나 나눠 쓰는 자리를 세우지 않는다. */
export const oneAccountHarness = (spec: HarnessSpec): boolean => spec.harness === 'grok';

/** 로그인 터미널을 열지 못한 거절인가 — 오퍼레이터가 거절 글에 붙이는 표지(`LOGIN_TERMINAL_FAILED`)로 안다. */
export const loginTerminalFailed = (err: unknown): boolean =>
  (err instanceof Error ? err.message : String(err)).includes('login-terminal-failed');

/** 로그인 진행 통지 — claude·codex 통지의 공통 칸만. */
export interface AccountLoginEvent {
  loginId: string;
  url?: string;
  done?: boolean;
  error?: string;
  /** 실패로 끝났을 때 하네스의 종료 코드(신호로 죽었으면 null). 옛 오퍼레이터는 싣지 않는다 — 그때는 `error` 를 그대로 보인다. */
  exitCode?: number | null;
}

/** 한 하네스의 계정 풀 요청 묶음. 없는 칸 = 그 하네스에 없는 꽂음(화면이 그 단추를 그리지 않는다). */
export interface HarnessAccountsApi {
  list(): Promise<ClaudeAccountsSnapshot>;
  configure(config: ClaudePoolsConfig): Promise<void>;
  loginStart(pool: string, account: string, opts?: { reauth?: boolean }): Promise<{ loginId: string }>;
  /** 코드 붙여넣기 로그인(`login: codePaste`)만. */
  loginSubmit?: (loginId: string, code: string) => Promise<void>;
  loginCancel(loginId: string): Promise<void>;
  remove(pool: string, account: string): Promise<void>;
  removePool(pool: string): Promise<void>;
  move(account: string, toPool: string): Promise<{ loggedIn: boolean }>;
  listenLogin(cb: (e: AccountLoginEvent) => void): Promise<() => void>;
  /** 관문을 사람이 터미널에서 지나는 하네스(claude)만. */
  openTerminal?: (pool: string, account: string) => Promise<void>;
  /** 있는 계정에 다시 로그인할 수 있는가. */
  reauth: boolean;
}

const CLAUDE_API: HarnessAccountsApi = {
  list: listClaudeAccounts,
  configure: configureClaudeAccounts,
  loginStart: startClaudeLogin,
  loginSubmit: submitClaudeLoginCode,
  loginCancel: cancelClaudeLogin,
  remove: removeClaudeAccount,
  removePool: removeClaudePool,
  move: moveClaudeAccount,
  listenLogin: (cb) => listenClaudeLogin((e: ClaudeLoginEvent) => cb(e)),
  openTerminal: openClaudeAccountTerminal,
  reauth: true,
};

function genericApi(spec: HarnessSpec): HarnessAccountsApi {
  const h = spec.harness;
  return {
    list: () => request('List', h) as Promise<ClaudeAccountsSnapshot>,
    configure: async (config) => { await request('Configure', h, { ...config }); },
    loginStart: (pool, account) => request('LoginStart', h, { pool, account }) as Promise<{ loginId: string }>,
    ...(spec.login === 'codePaste'
      ? { loginSubmit: async (loginId: string, code: string) => { await request('LoginSubmit', h, { loginId, code }); } }
      : {}),
    loginCancel: async (loginId) => { await request('LoginCancel', h, { loginId }); },
    remove: async (pool, account) => { await request('Remove', h, { pool, account }); },
    removePool: async (pool) => { await request('PoolRemove', h, { pool }); },
    move: (account, toPool) => request('Move', h, { account, toPool }) as Promise<{ loggedIn: boolean }>,
    // 로그인 통지는 하네스별 이벤트 길이다(데몬이 하네스마다 따로 흘린다). 지금은 codex 만 있다.
    listenLogin: (cb) => (h === 'codex' ? listenCodexLogin((e) => cb(e)) : Promise.resolve(() => undefined)),
    reauth: false,
  };
}

/** 하네스 줄 하나의 요청 묶음. claude 는 옛 명령 길(옛 오퍼레이터와도 맞음), 나머지는 공통 길. */
export function harnessAccountsApi(spec: HarnessSpec): HarnessAccountsApi {
  return spec.harness === 'claude' ? CLAUDE_API : genericApi(spec);
}

/**
 * 서버가 맡는 MCP 로그인(slack·jira) — 도구마다 한 번 로그인하면 내 모든 기기에서 쓴다.
 *
 * 순서가 중요하다: 서버 로그인을 **먼저 켜서** 기기들이 옛 로그인을 지우게 하고, 지운 것을 확인한 뒤 브라우저를 연다.
 * 새 로그인 뒤에 옛 것을 취소하면 공급자가 새 것까지 끊을 수 있다.
 * 브라우저를 열기 전에 끝나면 **이번에 켠 것만** 다시 끈다 — 그대로 두면 새 로그인도 없이 기기들이 옛 로그인을 지운다.
 *
 * 코드는 앱 안의 수신기(`mcp_login_callback.rs`)가 state 를 견준 뒤에만 준다. 받은 코드는 흐름을 시작한 서버로만 보내고 적어 두지 않는다.
 */
import type { OperatorView } from '@harkroom/shared';
import { ApiError, type ApiClient } from './api';
import { getExternalOpener } from './openExternal';

export const SERVER_LOGIN_TOOLS = ['slack', 'jira'] as const;
export type ServerLoginTool = (typeof SERVER_LOGIN_TOOLS)[number];

/** 지운 기기가 받았던 호출용 토큰의 취소. `tries` 는 취소를 기다리는 동안만 있다. `loginEnded` = 그 로그인의 연결도 끊었다. */
export interface RemovedToken { provider: string; state: 'wait' | 'done' | 'expired'; until: string; tries: number | null; loginEnded: boolean }

/** 만료는 서버가 적었을 때만 말한다 — 이 컴퓨터의 시계가 빠르면 아직 통하는 토큰을 통하지 않는다고 하게 된다. */
export function tokenRevokeState(x: RemovedToken): 'waiting' | 'done' | 'expired' | 'failing' {
  if (x.state !== 'wait') return x.state;
  return (x.tries ?? 0) > 0 ? 'failing' : 'waiting';
}

/** 지운 기기에서 아직 취소하지 못한 토큰 수. */
export const unrevokedCount = (view: McpLoginsView | null): number =>
  (view?.removed ?? []).flatMap((d) => d.tools).filter((x) => tokenRevokeState(x) === 'failing').length;

export interface McpLoginsView {
  logins: { provider: string; state: 'ok' | 'relogin'; connectedAt: string; refreshedAt: string | null; refreshExpiresAt: string | null; until?: string | null }[];
  /** 서버 로그인으로 쓰기로 한 도구. */
  uses: string[];
  /** 옛 로그인을 지웠다고 알린 내 기기. */
  cleared: { provider: string; operatorId: string; accepted: boolean | null; at: string }[];
  /** 이 도구를 껐다가 다시 켜야 서버 로그인으로 쓸 수 있는 내 에이전트. */
  reenable?: { provider: string; agentId: string }[];
  /** 토큰을 받은 적이 있는, 내가 지운 기기. 옛 서버는 주지 않는다. */
  removed?: { operatorId: string; name: string; at: string; tools: RemovedToken[] }[];
  revokes: { provider: string; what: 'access' | 'refresh'; reason: string; operatorId: string | null; state: 'wait' | 'done' | 'refused' | 'expired'; until: string; tries: number }[];
}

export const isServerLoginTool = (name: string): name is ServerLoginTool => (SERVER_LOGIN_TOOLS as readonly string[]).includes(name);

const AUTH_HOST: Record<ServerLoginTool, string> = { slack: 'slack.com', jira: 'auth.atlassian.com' };

/** 서버가 준 로그인 주소가 정말 그 도구의 것인가 — 앱도 따로 본다. */
export function authUrlAllowed(tool: ServerLoginTool, url: string): boolean {
  try {
    const u = new URL(url);
    return u.protocol === 'https:' && u.host === AUTH_HOST[tool] && !u.username && !u.password;
  } catch { return false; }
}

/** 옛 로그인을 아직 지우지 않은 내 기기. 꺼진 기기는 다시 붙을 때 지운다. */
export function devicesLeft(view: McpLoginsView, tool: string, devices: OperatorView[]): { online: OperatorView[]; offline: OperatorView[] } {
  const left = devices.filter((d) => !view.cleared.some((c) => c.provider === tool && c.operatorId === d.id));
  return { online: left.filter((d) => d.online), offline: left.filter((d) => !d.online) };
}

type Internals = { invoke(cmd: string, args?: Record<string, unknown>): Promise<unknown> };
const invoke = (cmd: string, args: Record<string, unknown>): Promise<unknown> =>
  (globalThis as unknown as { __TAURI_INTERNALS__: Internals }).__TAURI_INTERNALS__.invoke(cmd, args);

/** 흐름이 끝난 까닭 — 화면이 글로 옮긴다. */
export class McpLoginError extends Error {
  constructor(readonly code: 'port_in_use' | 'timeout' | 'cancelled' | 'denied' | 'bad_address' | 'still_stopping' | 'failed') { super(code); }
}
const LISTEN_CODES = ['port_in_use', 'timeout', 'cancelled', 'denied'] as const;
function listenError(e: unknown): McpLoginError {
  const s = e instanceof Error ? e.message : String(e);
  return new McpLoginError(LISTEN_CODES.find((c) => c === s) ?? 'failed');
}

export type LoginPhase =
  | { kind: 'clearing'; devices: OperatorView[] }
  /** 켜진 기기가 제때 답하지 않는다 — 사람이 정한다. */
  | { kind: 'stuck'; devices: OperatorView[] }
  | { kind: 'browser' };

const CLEAR_WAIT_MS = 60_000;
const CLEAR_POLL_MS = 2_000;
const UNDO_TRIES = 3;
/** 앞 흐름이 되돌리기를 끝내기까지 기다리는 상한. */
const PREVIOUS_WAIT_MS = 20_000;
const sleep = (ms: number) => new Promise((r) => { setTimeout(r, ms); });

export interface LoginRun {
  done: Promise<void>;
  /** 브라우저를 열기 전이면 그만두고, 연 뒤면 기다리기를 끝낸다. */
  cancel(): void;
  /** `stuck` 에서 그래도 로그인한다. */
  goOn(): void;
  /** 브라우저를 열기 전에 끝나, 이번에 켠 「서버 로그인 사용」을 다시 껐는가. `done` 이 끝난 뒤에 읽는다. */
  undone(): 'no' | 'off' | 'failed';
}

/**
 * 끝나는 중인 앞 흐름 — 화면을 떠나 그만둔 흐름은 뒤에서 「사용」을 되돌린다. 그것을 기다리지 않고 새로 시작하면 늦은 되돌리기가
 * 새로 켠 것을 끈다. `end` 는 되돌리지 못했으면 참이다.
 */
const running = new WeakMap<ApiClient, Map<ServerLoginTool, { ending(): boolean; end: Promise<boolean> }>>();

/** 로그인 한 번. 도중에 커뮤니티를 옮겨도 시작한 서버(`api`)로 끝난다. */
export function startServerLogin(api: ApiClient, tool: ServerLoginTool, devices: OperatorView[], onPhase: (p: LoginPhase) => void): LoginRun {
  let port: number | null = null;
  let stopped = false;
  let ending = false;
  let undone: 'no' | 'off' | 'failed' = 'no';
  let goOn = () => {};
  const forced = new Promise<void>((r) => { goOn = r; });
  let force = false;
  void forced.then(() => { force = true; });
  const alive = () => { if (stopped) throw new McpLoginError('cancelled'); };
  // 한 번만 놓는다 — 나중에 또 놓으면 같은 포트로 새로 시작한 흐름을 끊는다.
  const close = () => {
    if (port === null) return;
    void invoke('mcp_login_cancel', { port }).catch(() => undefined);
    port = null;
  };
  const begin = async (at: number) => {
    const s = await api.startMcpLogin(tool, at);
    if (!authUrlAllowed(tool, s.authUrl)) throw new McpLoginError('bad_address');
    return s;
  };

  const turnOn = async (): Promise<boolean> => {
    const before = (await api.mcpLogins()).uses.includes(tool);
    alive();
    try { return (await api.useMcpLogin(tool, true)).changed; }
    catch (e) {
      // 답을 못 들었으면 켜졌을 수 있다.
      if (!before) await turnOff();
      throw e;
    }
  };
  const turnOff = async () => {
    for (let i = 1; ; i += 1) {
      try { await api.useMcpLogin(tool, false); undone = 'off'; return; }
      catch { if (i >= UNDO_TRIES) { undone = 'failed'; return; } }
      await sleep(1_000);
    }
  };

  const flows = running.get(api) ?? new Map<ServerLoginTool, { ending(): boolean; end: Promise<boolean> }>();
  running.set(api, flows);
  const before = flows.get(tool);
  /** 앞 흐름이 끝나기 전에 이 흐름이 물러났다 — 다음 흐름이 앞 흐름의 끝까지 이어서 기다린다. */
  let unfinished: Promise<boolean> | null = null;

  const run = async () => {
    let turnedOn = false;
    try {
      if (before?.ending()) {
        unfinished = before.end;
        // 그만두면 `forced` 도 풀린다.
        const left = await Promise.race([before.end, forced, sleep(PREVIOUS_WAIT_MS)]);
        // 앞 흐름이 되돌리지 못한 「사용」은 이 흐름이 이어받아, 브라우저를 열기 전에 끝나면 끈다.
        if (typeof left === 'boolean') { unfinished = null; turnedOn = left; }
        alive();
        if (unfinished) throw new McpLoginError('still_stopping');
      }
      let at: number;
      try {
        port = at = await invoke('mcp_login_listen', { provider: tool }) as number;
      } catch (e) { throw listenError(e); }
      alive();
      // 먼저 시작해 본다 — 서버가 이 도구를 시작할 수 없으면 옛 로그인을 건드리지 않는다.
      let flow = await begin(at);
      alive();
      turnedOn = await turnOn() || turnedOn;
      const until = Date.now() + CLEAR_WAIT_MS;
      for (;;) {
        alive();
        const view = await api.mcpLogins();
        // 다른 창에서 껐다 — 켜진 척 로그인하지 않는다.
        if (!view.uses.includes(tool)) throw new McpLoginError('cancelled');
        const left = devicesLeft(view, tool, devices).online;
        if (left.length === 0 || force) break;
        onPhase({ kind: Date.now() < until ? 'clearing' : 'stuck', devices: left });
        await Promise.race([sleep(CLEAR_POLL_MS), forced]);
      }
      // 오래 기다렸으면 서버의 로그인 시작 기록이 끝나 가거나 끝났다 — 새로 시작한다.
      if (Date.now() >= until) flow = await begin(at);
      alive();
      turnedOn = false; // 여기부터는 되돌리지 않는다 — 켜진 기기의 옛 로그인은 이미 없다.
      onPhase({ kind: 'browser' });
      const { authUrl, state } = flow;
      // 기다리기가 끝나면 포트는 이미 놓였다.
      const waiting = invoke('mcp_login_wait', { port: at, state }).finally(() => { port = null; }).catch((e: unknown) => { throw listenError(e); });
      waiting.catch(() => undefined);
      await getExternalOpener().open(authUrl);
      await api.finishMcpLogin(tool, state, await waiting as string);
    } finally {
      ending = true;
      close();
      if (turnedOn) await turnOff();
    }
  };
  const done = run();
  const flow = { ending: () => ending, end: done.then(() => false, () => unfinished ?? undone === 'failed') };
  flows.set(tool, flow);
  void flow.end.then(() => { if (flows.get(tool) === flow) flows.delete(tool); });
  return { done, cancel: () => { stopped = true; ending = true; goOn(); close(); }, goOn: () => goOn(), undone: () => undone };
}

/** 이 서버가 서버 로그인을 하지 않으면(길이 없다) `null`. */
export async function readMcpLogins(api: ApiClient): Promise<McpLoginsView | null> {
  try { return await api.mcpLogins(); }
  catch (e) { if (e instanceof ApiError && e.status === 404) return null; throw e; }
}

/**
 * 맥이 아닌 OS 의 트레이 상주(L1a-2, D2 시안) — 웹뷰 쪽 절반. Rust 쪽은 `src-tauri/src/tray.rs`.
 *
 * 웹뷰가 맡는 것: 메뉴·알림 문구(i18n ko/en), 상태 한 줄·주의 점(러너 상태에서), 「창을 닫으면」 설정, 종료 요청을 받아
 * 진행 중인 턴이 있을 때만 확인창을 띄우는 일. Tauri 가 없는 환경(브라우저 dev·시험)에서는 아무것도 하지 않는다.
 */
import type { RunnerState } from './runnerLauncher';
import type { MessageKey, Translate } from '../i18n';

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

function tauriInvoke(): Invoke | null {
  const fn = (window as unknown as { __TAURI_INTERNALS__?: { invoke?: Invoke } }).__TAURI_INTERNALS__?.invoke;
  return typeof fn === 'function' ? fn : null;
}

export const TRAY_QUIT_EVENT = 'tray://quit-requested';
export const TRAY_OPEN_RUNNERS_EVENT = 'tray://open-runners';
export const TRAY_AUTOSTART_EVENT = 'tray://autostart-changed';

/** `tray.rs::TrayLabels` 와 같은 꼴. */
export interface TrayLabels {
  open: string;
  status: string;
  autostart: string;
  quit: string;
  tooltip: string;
  attention: boolean;
  noticeTitle: string;
  noticeBody: string;
  stayOnClose: boolean;
}

const CLOSE_KEY = 'harkroom.closeAction';
export type CloseAction = 'tray' | 'quit';

export function readCloseAction(): CloseAction {
  try {
    return localStorage.getItem(CLOSE_KEY) === 'quit' ? 'quit' : 'tray';
  } catch {
    return 'tray';
  }
}

export function writeCloseAction(v: CloseAction): void {
  try { localStorage.setItem(CLOSE_KEY, v); } catch { /* 저장 못 해도 이번 실행은 그대로 */ }
}

/** 러너가 멈춘 까닭(주의 점) — 시안 1절: 기동 실패·종료(78). 꺼짐은 사람이 끈 것이라 주의가 아니다. */
const ATTENTION: ReadonlySet<RunnerState['status']> = new Set(['failed', 'needs_harness', 'needs_login', 'needs_reissue']);
const LIVE: ReadonlySet<RunnerState['status']> = new Set(['running', 'adopted', 'restarting']);

export interface RunnerSummary { running: number; stopped: number; firstStoppedStatus: RunnerState['status'] | null }

export function summarizeRunners(states: Record<string, RunnerState>): RunnerSummary {
  let running = 0;
  let stopped = 0;
  let firstStoppedStatus: RunnerState['status'] | null = null;
  for (const s of Object.values(states)) {
    if (LIVE.has(s.status)) running += 1;
    else if (ATTENTION.has(s.status)) {
      stopped += 1;
      firstStoppedStatus ??= s.status;
    }
  }
  return { running, stopped, firstStoppedStatus };
}

/**
 * 트레이 상태 한 줄(메뉴·Windows 툴팁)과 주의 점. 수는 0·1·N 으로 문구를 가른다(en 단수형).
 * 멈춘 러너가 2개 이상이면 까닭을 붙이지 않는다 — 첫 까닭만 붙이면 다른 러너도 같은 까닭으로 읽힌다(#3049 designer).
 */
export function runnerStatusLine(states: Record<string, RunnerState>, t: Translate): { text: string; attention: boolean } {
  const k = (key: string, vars?: Record<string, string | number>) => t(key as MessageKey, vars);
  const sum = summarizeRunners(states);
  if (sum.stopped === 1) {
    const reason = sum.firstStoppedStatus ? k(`tray.reason.${sum.firstStoppedStatus}`) : '';
    return { text: k('tray.status.stoppedOne', { reason }), attention: true };
  }
  if (sum.stopped > 1) return { text: k('tray.status.stoppedMany', { n: sum.stopped }), attention: true };
  if (sum.running === 0) return { text: k('tray.status.none'), attention: false };
  if (sum.running === 1) return { text: k('tray.status.runningOne'), attention: false };
  return { text: k('tray.status.running', { n: sum.running }), attention: false };
}

/** 살아 있는 러너의 에이전트 id — 종료하면 끊길 턴을 고를 때 쓴다. */
export function liveRunnerAgentIds(states: Record<string, RunnerState>): Set<string> {
  return new Set(Object.values(states).filter((s) => LIVE.has(s.status)).map((s) => s.agentId));
}

export async function trayAttach(): Promise<boolean | null> {
  const invoke = tauriInvoke();
  if (!invoke) return null;
  try { return (await invoke('tray_attach')) === true; } catch { return null; }
}

export async function trayUpdate(labels: TrayLabels): Promise<void> {
  const invoke = tauriInvoke();
  if (!invoke) return;
  await invoke('tray_update', { labels }).catch(() => {});
}

export async function trayDetach(): Promise<void> {
  const invoke = tauriInvoke();
  if (!invoke) return;
  await invoke('tray_detach').catch(() => {});
}

export async function trayQuitAck(): Promise<void> {
  const invoke = tauriInvoke();
  if (!invoke) return;
  await invoke('tray_quit_ack').catch(() => {});
}

export async function appQuit(): Promise<void> {
  const invoke = tauriInvoke();
  if (!invoke) return;
  await invoke('app_quit');
}

/** Tauri 이벤트 하나를 듣는다. 끊는 함수를 돌려준다(Tauri 가 없으면 아무것도 안 하는 함수). */
export async function listenTray(event: string, handler: (payload: unknown) => void): Promise<() => void> {
  const invoke = tauriInvoke();
  const internals = (globalThis as {
    __TAURI_INTERNALS__?: { transformCallback?: (cb: (payload: unknown) => void) => number };
  }).__TAURI_INTERNALS__;
  if (!invoke || typeof internals?.transformCallback !== 'function') return () => {};
  // Tauri 이벤트는 `{ event, id, payload }` 로 온다.
  const handlerId = internals.transformCallback((e) => handler((e as { payload?: unknown } | null)?.payload));
  const eventId = await invoke('plugin:event|listen', { event, target: { kind: 'Any' }, handler: handlerId });
  return () => { void invoke('plugin:event|unlisten', { event, eventId }).catch(() => {}); };
}

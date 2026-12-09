/**
 * 맥이 아닌 OS 의 트레이 상주(L1a-2, D2 시안) — 웹뷰 쪽 절반. Rust 쪽은 `src-tauri/src/tray.rs`.
 *
 * 웹뷰가 맡는 것: 메뉴·알림 문구(i18n ko/en), 상태 한 줄·주의 점(러너 상태에서), 「창을 닫으면」 설정, 종료 요청을 받아
 * 진행 중인 턴이 있을 때만 확인창을 띄우는 일. Tauri 가 없는 환경(브라우저 dev·시험)에서는 아무것도 하지 않는다.
 */
import type { RunnerState } from './runnerLauncher';

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

function tauriInvoke(): Invoke | null {
  const fn = (window as unknown as { __TAURI_INTERNALS__?: { invoke?: Invoke } }).__TAURI_INTERNALS__?.invoke;
  return typeof fn === 'function' ? fn : null;
}

export const TRAY_QUIT_EVENT = 'tray://quit-requested';
export const TRAY_OPEN_RUNNERS_EVENT = 'tray://open-runners';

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

export async function appQuit(): Promise<void> {
  const invoke = tauriInvoke();
  if (!invoke) return;
  await invoke('app_quit');
}

/** Tauri 이벤트 하나를 듣는다. 끊는 함수를 돌려준다(Tauri 가 없으면 아무것도 안 하는 함수). */
export async function listenTray(event: string, handler: () => void): Promise<() => void> {
  const invoke = tauriInvoke();
  const internals = (globalThis as {
    __TAURI_INTERNALS__?: { transformCallback?: (cb: (payload: unknown) => void) => number };
  }).__TAURI_INTERNALS__;
  if (!invoke || typeof internals?.transformCallback !== 'function') return () => {};
  const handlerId = internals.transformCallback(() => handler());
  const eventId = await invoke('plugin:event|listen', { event, target: { kind: 'Any' }, handler: handlerId });
  return () => { void invoke('plugin:event|unlisten', { event, eventId }).catch(() => {}); };
}

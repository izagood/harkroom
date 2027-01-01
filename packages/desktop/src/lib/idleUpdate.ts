/**
 * 쓰지 않을 때 자동 업데이트 — 웹뷰 쪽 절반(판정). 설치와 에이전트 턴 읽기는 `src-tauri/src/idle_update.rs`.
 *
 * Rust 가 1분마다 깨운다(숨은 웹뷰는 타이머가 멎는다). 깨면 아래가 **모두** 맞을 때만 내려받고, 내려받은 뒤 한 번 더 보고 바꾼다.
 *
 * - 하크룸에 마지막으로 손을 댄 지 `IDLE_AFTER_MS` 가 지났다. 맥 전체의 유휴가 아니라 **하크룸을 쓰지 않는 시간**이다 — 다른 앱에서
 *   일하는 동안 뒤에서 끝내는 것이 이 기능의 뜻이다.
 * - 잃을 것이 없다(`unsafeToRestart`). 작성창의 글은 기기에 저장되므로 막지 않는다.
 * - 이 기기에서 도는 에이전트 턴이 없다. 모르면 도는 것으로 본다.
 *
 * 같은 판을 `MAX_TRIES` 번까지만 해 본다. 그 뒤로는 사람이 누르는 [다시 시작해 설치]만 남는다.
 */
import { useSyncExternalStore } from 'react';
import { useAppWindows } from './appWindows';
import { getActiveEntry, useCommunityRegistry } from '../state/communities';
import { lastChannelScope } from './prefs';
import { listenTray } from './tray';
import { updateChannelStorage, type UpdateChannel } from './updateChannel';
import { availableVersion, checkForUpdate, runIdleInstall } from './useUpdateCheck';
import type { RailPanel } from '../components/Rail';

export const IDLE_UPDATE_TICK = 'idle-update://tick';
export const IDLE_AFTER_MS = 10 * 60_000;
export const MAX_TRIES = 3;
/** 실패한 뒤 다시 해 보기까지. 한 번 실패할 때마다 한 칸씩 간다. */
export const RETRY_AFTER_MS = [60 * 60_000, 6 * 60 * 60_000] as const;
/** 깨울 때마다 새 판을 묻지는 않는다 — 앱을 안 보는 동안은 `useUpdateCheck` 의 주기 타이머가 멎어 있을 수 있어 여기서도 묻는다. */
export const CHECK_EVERY_MS = 6 * 60 * 60_000;
/** 바닥에서 이만큼 올라가 있으면 지난 글을 읽던 중이다. */
const SCROLLED_UP_PX = 80;

const ENABLED_KEY = 'harkroom.idleUpdate';
const TRIES_KEY = 'harkroom.idleUpdateTries';
const PLACE_KEY = 'harkroom.idleUpdatePlace';
const PLACE_FRESH_MS = 10 * 60_000;

function read(key: string): unknown {
  try { return JSON.parse(localStorage.getItem(key) ?? 'null') as unknown; } catch { return null; }
}
/** 적혔으면 true. */
function write(key: string, value: unknown): boolean {
  try { localStorage.setItem(key, JSON.stringify(value)); return true; } catch { return false; }
}

// ── 스위치(기기 로컬, 기본 켬) ──────────────────────────────────────────────
const enabledListeners = new Set<() => void>();
export function idleUpdateEnabled(): boolean { return read(ENABLED_KEY) !== false; }
export function setIdleUpdateEnabled(on: boolean): void {
  write(ENABLED_KEY, on);
  for (const l of enabledListeners) l();
}
export function useIdleUpdateEnabled(): boolean {
  return useSyncExternalStore((l) => { enabledListeners.add(l); return () => { enabledListeners.delete(l); }; }, idleUpdateEnabled);
}

// ── 시도 횟수 — 판마다. 재시작을 넘어 남아야 「설치했는데 판이 그대로」인 되풀이도 멈춘다 ─────────
interface Tries { version: string; count: number; at: number }
function loadTries(version: string): Tries {
  const t = read(TRIES_KEY) as Partial<Tries> | null;
  return t?.version === version && typeof t.count === 'number' && typeof t.at === 'number'
    ? { version, count: t.count, at: t.at }
    : { version, count: 0, at: 0 };
}
export function mayTry(version: string, now: number): boolean {
  const t = loadTries(version);
  if (t.count === 0) return true;
  if (t.count >= MAX_TRIES) return false;
  return now - t.at >= RETRY_AFTER_MS[t.count - 1]!;
}
/** 적지 못하면 해 보지 않는다 — 세지 못하는 시도는 끝없이 되풀이된다. */
function noteTry(version: string, now: number): boolean {
  return write(TRIES_KEY, { version, count: loadTries(version).count + 1, at: now });
}

// ── 사람이 쓰고 있나 ─────────────────────────────────────────────────────────
let lastInputAt = Date.now();
const INPUT_EVENTS = ['pointerdown', 'pointermove', 'wheel', 'keydown', 'compositionupdate', 'focus'] as const;
let pointerAt = '';
function noteInput(e?: Event): void {
  // 커서를 창 위에 두고 자리를 비워도 내용이 움직이면 WebKit 이 제자리 `pointermove` 를 낸다 — 손이 아니다.
  if (e?.type === 'pointermove') {
    const at = `${(e as PointerEvent).screenX},${(e as PointerEvent).screenY}`;
    if (at === pointerAt) return;
    pointerAt = at;
  }
  lastInputAt = Date.now();
}

/** 본문 자리를 빌린 레일 칸(`Workspace` 가 알린다). */
let railPanel: RailPanel = 'home';
export function noteRailPanel(panel: RailPanel): void { railPanel = panel; }

function scrolledUp(testId: string): boolean {
  const el = document.querySelector<HTMLElement>(`[data-testid="${testId}"]`);
  return !!el && el.scrollHeight - el.clientHeight - el.scrollTop > SCROLLED_UP_PX;
}

const TEXT_FIELDS = 'textarea, [contenteditable="true"], input:not([type]), input[type="text"], input[type="search"], input[type="url"], input[type="email"], input[type="number"], input[type="password"]';
/** 작성창 말고 글이 들어 있는 칸 — 메시지 고치기·카드 답·채널 문서·설정. 저장되지 않으므로 재시작하면 사라진다. */
function hasUnsavedText(): boolean {
  return [...document.querySelectorAll<HTMLElement>(TEXT_FIELDS)].some((el) => {
    if (el.closest('[data-testid="composer"]')) return false;
    const text = 'value' in el ? String((el as HTMLInputElement).value) : el.textContent ?? '';
    return text.trim() !== '';
  });
}

/** 지금 재시작하면 잃거나 되살리지 못하는 것. 없으면 null. */
export function unsafeToRestart(): string | null {
  // 작업 화면이 아니다 — 설정·로그인·부팅. 어디까지 했는지 되살리지 못한다.
  if (!document.querySelector('[data-testid="workspace"]')) return 'not-in-workspace';
  if (useAppWindows.getState().entries.length > 0) return 'extra-window';
  for (const { store } of useCommunityRegistry.getState().entries) {
    const s = store.getState();
    // 다 올린 첨부도 작성창에 붙어 있을 뿐 저장되지 않는다 — 상태를 가리지 않는다.
    if (Object.keys(s.uploads).length > 0) return 'attachment';
    if (s.terminalTarget) return 'terminal';
    if (s.artifactPreview || s.channelSheetId) return 'side-panel';
  }
  if (railPanel === 'saved') return 'saved-panel';
  if (document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], dialog[open]')) return 'dialog';
  if (hasUnsavedText()) return 'unsaved-text';
  if (scrolledUp('channel-scroll') || scrolledUp('thread-scroll')) return 'reading';
  return null;
}

// ── 보던 자리 ────────────────────────────────────────────────────────────────
/** 채널은 `lastChannelStorage` 가 되살린다. 여기는 그것이 모르는 나머지다. */
export interface Place { threadRootId: string | null; channelId: string | null; railPanel: RailPanel; myTurnOpen: boolean; proposalsOpen: boolean }

function activeScope(): string | null {
  const e = getActiveEntry();
  return e.accountId ? lastChannelScope(e.baseUrl, e.accountId) : null;
}
function savePlace(): void {
  const s = getActiveEntry().store.getState();
  const place: Place = {
    threadRootId: s.threadRootId, channelId: s.activeChannelId, railPanel, myTurnOpen: s.myTurnOpen, proposalsOpen: s.proposalsOpen,
  };
  write(PLACE_KEY, { scope: activeScope(), at: Date.now(), place });
}
/** 자동 업데이트로 다시 뜬 첫 화면이 한 번 읽는다. 다른 계정·오래된 자리는 버린다. */
export function takePlace(): Place | null {
  const kept = read(PLACE_KEY) as { scope?: unknown; at?: unknown; place?: Place } | null;
  if (!kept) return null;
  try { localStorage.removeItem(PLACE_KEY); } catch { return null; }
  const age = typeof kept.at === 'number' ? Date.now() - kept.at : Infinity;
  const scope = activeScope();
  return scope && kept.scope === scope && age >= 0 && age <= PLACE_FRESH_MS && kept.place ? kept.place : null;
}

// ── 깨우면 도는 한 바퀴 ──────────────────────────────────────────────────────
export interface IdleUpdateSurface {
  state(): Promise<{ supported: boolean; agents: 'idle' | 'busy' | 'unknown' }>;
  download(channel: UpdateChannel, version: string): Promise<void>;
  /** 바꿨으면 true. 그 사이 턴이 시작됐으면 바꾸지 않고 false. */
  apply(): Promise<boolean>;
  discard(): Promise<void>;
  relaunch(): Promise<void>;
}

async function invoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
  const fn = (window as unknown as { __TAURI_INTERNALS__?: { invoke?: (c: string, a: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__?.invoke;
  if (typeof fn !== 'function') throw new Error('this build has no update surface');
  return fn(cmd, args);
}
const tauriSurface: IdleUpdateSurface = {
  state: async () => (await invoke('idle_update_state')) as Awaited<ReturnType<IdleUpdateSurface['state']>>,
  download: async (channel, version) => { await invoke('idle_update_download', { channel, version }); },
  apply: async () => (await invoke('idle_update_apply')) === true,
  discard: async () => { await invoke('idle_update_discard'); },
  relaunch: async () => {
    const process = (await import('@tauri-apps/plugin-process')) as unknown as { relaunch(): Promise<void> };
    await process.relaunch();
  },
};
let surface: IdleUpdateSurface = tauriSurface;
export function setIdleUpdateSurface(s: IdleUpdateSurface | null): void { surface = s ?? tauriSurface; }

export type TickResult = 'off' | 'in-use' | 'agents' | 'no-update' | 'tried' | 'came-back' | 'failed' | 'restarting' | string;
const log = (line: string): void => { console.info(`[idle-update] ${line}`); };

const personAway = (): boolean => Date.now() - lastInputAt >= IDLE_AFTER_MS;
let running = false;
let lastCheckAt = 0;

export async function idleUpdateTick(): Promise<TickResult> {
  if (running) return 'running';
  running = true;
  try { return await once(); } finally { running = false; }
}

async function once(): Promise<TickResult> {
  if (!idleUpdateEnabled()) return 'off';
  if (!personAway()) return 'in-use';
  const unsafe = unsafeToRestart();
  if (unsafe) return unsafe;
  const { supported, agents } = await surface.state();
  if (!supported) return 'off';
  if (agents !== 'idle') return 'agents';
  // 설치하려는 참이면 다시 묻는다 — 몇 시간 전에 찾은 판은 그 사이 거둬들였거나 더 새 판이 나왔을 수 있다.
  const known = availableVersion();
  if (Date.now() - lastCheckAt >= CHECK_EVERY_MS || (known !== null && mayTry(known, Date.now()))) {
    lastCheckAt = Date.now();
    await checkForUpdate();
  }
  return runIdleInstall(async (channel, version) => {
    if (!mayTry(version, Date.now())) return 'tried';
    try {
      await surface.download(channel, version);
    } catch (e) {
      noteTry(version, Date.now());
      log(`download failed: ${String(e)}`);
      return 'failed';
    }
    // 내려받는 동안 사람이 돌아왔을 수 있다. 에이전트 턴은 `apply` 가 바꾸기 직전에 다시 본다.
    if (!idleUpdateEnabled() || !personAway() || unsafeToRestart()) {
      await surface.discard();
      return 'came-back';
    }
    if (!noteTry(version, Date.now())) {
      await surface.discard();
      return 'failed';
    }
    try {
      if (!(await surface.apply())) {
        // 턴 때문에 미룬 것은 실패가 아니다.
        const t = loadTries(version);
        write(TRIES_KEY, { ...t, count: t.count - 1 });
        return 'agents';
      }
    } catch (e) {
      log(`install failed: ${String(e)}`);
      return 'failed';
    }
    updateChannelStorage.saveInstalled(channel);
    savePlace();
    log(`restarting into ${version}`);
    await surface.relaunch();
    return 'restarting';
  });
}

/** 앱에 한 번 세운다. 끊는 함수를 돌려준다. */
export function startIdleUpdate(): () => void {
  noteInput();
  for (const e of INPUT_EVENTS) window.addEventListener(e, noteInput, { capture: true, passive: true });
  let stop = (): void => {};
  let stopped = false;
  let last = '';
  void listenTray(IDLE_UPDATE_TICK, () => {
    idleUpdateTick().catch((e: unknown) => `error: ${String(e)}`).then((r) => {
      // 1분마다 오므로 바뀌었을 때만 남긴다.
      if (r !== last) log(r);
      last = r;
    }).catch(() => undefined);
  }).then((off) => { if (stopped) off(); else stop = off; }).catch(() => undefined);
  return () => {
    stopped = true;
    stop();
    for (const e of INPUT_EVENTS) window.removeEventListener(e, noteInput, { capture: true });
  };
}

export function resetIdleUpdateForTest(at = Date.now()): void {
  lastInputAt = at; lastCheckAt = 0; running = false; railPanel = 'home'; surface = tauriSurface;
}

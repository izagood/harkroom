/**
 * 쓰지 않을 때 자동 업데이트 — 웹뷰 쪽 절반(판정). 설치와 에이전트 턴 읽기는 `src-tauri/src/idle_update.rs`.
 *
 * Rust 가 1분마다 깨운다(숨은 웹뷰는 타이머가 멎는다). 깨면 아래가 **모두** 맞을 때만 내려받고, 내려받은 뒤 한 번 더 보고 바꾼다.
 *
 * - 하크룸에(메인이든 따로 띄운 창이든) 마지막으로 손을 댄 지 `IDLE_AFTER_MS` 가 지났다. 맥 전체의 유휴가 아니라 **하크룸을 쓰지 않는 시간**이다 — 다른 앱에서
 *   일하는 동안 뒤에서 끝내는 것이 이 기능의 뜻이다.
 * - 잃을 것이 없다(`unsafeToRestart`). 창마다 본다. 작성창의 글은 기기에 저장되고 스레드·채널 창은 다시 열리므로 막지 않는다.
 * - 이 기기에서 도는 에이전트 턴이 없다. 모르면 도는 것으로 본다.
 *
 * 판정이 바뀔 때마다 걸린 것을 전부 앱 데이터 폴더의 `idle-update.log` 에 남긴다.
 *
 * 같은 판을 `MAX_TRIES` 번까지만 해 본다. 그 뒤로는 사람이 누르는 [다시 시작해 설치]만 남는다.
 */
import { useSyncExternalStore } from 'react';
import { appWindowLabel, reopensAfterRestart, useAppWindows, type AppWindowEntry } from './appWindows';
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
/** 창 하나의 입력을 듣는다 — 메인과 따로 띄운 창마다. 끊는 함수를 돌려준다. */
export function watchIdleInput(win: Window): () => void {
  let pointerAt = '';
  const note = (e: Event): void => {
    // 커서를 창 위에 두고 자리를 비워도 내용이 움직이면 WebKit 이 제자리 `pointermove` 를 낸다 — 손이 아니다.
    if (e.type === 'pointermove') {
      const at = `${(e as PointerEvent).screenX},${(e as PointerEvent).screenY}`;
      if (at === pointerAt) return;
      pointerAt = at;
    }
    lastInputAt = Date.now();
  };
  for (const e of INPUT_EVENTS) win.addEventListener(e, note, { capture: true, passive: true });
  return () => { for (const e of INPUT_EVENTS) win.removeEventListener(e, note, { capture: true }); };
}

/** 본문 자리를 빌린 레일 칸(`Workspace` 가 알린다). */
let railPanel: RailPanel = 'home';
export function noteRailPanel(panel: RailPanel): void { railPanel = panel; }

function scrolledUp(doc: Document): boolean {
  return [...doc.querySelectorAll<HTMLElement>('[data-testid="channel-scroll"], [data-testid="thread-scroll"]')]
    .some((el) => el.scrollHeight - el.clientHeight - el.scrollTop > SCROLLED_UP_PX);
}

const TEXT_FIELDS = 'textarea, [contenteditable="true"], input:not([type]), input[type="text"], input[type="search"], input[type="url"], input[type="email"], input[type="number"], input[type="password"]';
/** 작성창 말고 글이 들어 있는 칸 — 메시지 고치기·카드 답·채널 문서·설정. 저장되지 않으므로 재시작하면 사라진다. */
function hasUnsavedText(doc: Document): boolean {
  return [...doc.querySelectorAll<HTMLElement>(TEXT_FIELDS)].some((el) => {
    if (el.closest('[data-testid="composer"]')) return false;
    const text = 'value' in el ? String((el as HTMLInputElement).value) : el.textContent ?? '';
    return text.trim() !== '';
  });
}

/** 문서 하나(창 하나)에서 재시작하면 잃는 것. */
function unsafeInDocument(doc: Document): string[] {
  return [
    ...(doc.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], dialog[open]') ? ['dialog'] : []),
    ...(hasUnsavedText(doc) ? ['unsaved-text'] : []),
    ...(scrolledUp(doc) ? ['reading'] : []),
  ];
}

/** 따로 띄운 창 하나. 다시 열리지 않거나 상태를 모르면 그것만으로 막는다. */
function unsafeInWindow(entry: AppWindowEntry): string[] {
  const why: string[] = [];
  try {
    if (!reopensAfterRestart(entry)) why.push('not-reopened');
    // 계획판·미리보기 창은 `inside` 를 적지 않는다. 그 창은 위에서 이미 막혔다.
    else if (!entry.inside) why.push('unknown');
    why.push(...(entry.inside ?? []));
    if (!entry.win.document.getElementById('hk-window-root')) why.push('unknown');
    why.push(...unsafeInDocument(entry.win.document));
  } catch {
    why.push('unknown');
  }
  return [...new Set(why)];
}

/** 기록에 적을 창 이름 — 종류와 id 앞 8자. 어느 창인지 가릴 만큼만 적는다. */
const windowName = (key: string): string => key.split('-').slice(0, 2).join('-').slice(0, 24);

/**
 * 지금 재시작하면 잃거나 되살리지 못하는 것 **전부**(`창:까닭`). 없으면 빈 배열. 하나만 적으면 그것을 치운 뒤에야
 * 다음 것이 보인다 — 2027-01 에 창 조건이 나머지를 가렸다.
 *
 * `labels` 는 Rust 가 본 창 라벨이다. 장부에 없는 창은 상태를 볼 길이 없으므로 막는다.
 */
export function unsafeToRestart(labels: readonly string[] = []): string[] {
  const why: string[] = [];
  const main = (...items: string[]): void => { why.push(...items.map((i) => `main:${i}`)); };
  // 작업 화면이 아니다 — 설정·로그인·부팅. 어디까지 했는지 되살리지 못한다.
  if (!document.querySelector('[data-testid="workspace"]')) main('not-in-workspace');
  for (const { store } of useCommunityRegistry.getState().entries) {
    const s = store.getState();
    // 다 올린 첨부도 작성창에 붙어 있을 뿐 저장되지 않는다 — 상태를 가리지 않는다.
    if (Object.keys(s.uploads).length > 0) main('attachment');
    if (s.terminalTarget) main('terminal');
    if (s.artifactPreview || s.channelSheetId) main('side-panel');
  }
  if (railPanel === 'saved') main('saved-panel');
  main(...unsafeInDocument(document));
  const windows = useAppWindows.getState().entries.filter((e) => !e.win.closed);
  for (const e of windows) why.push(...unsafeInWindow(e).map((i) => `${windowName(e.key)}:${i}`));
  const known = new Set(windows.map((e) => appWindowLabel(e.key)));
  for (const l of labels) {
    if (l !== 'main' && !known.has(l)) why.push(`${windowName(l.replace(/^win-/, ''))}:unknown`);
  }
  return [...new Set(why)];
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
  /** `windows` 는 지금 떠 있는 창의 라벨 전부. */
  state(): Promise<{ supported: boolean; agents: 'idle' | 'busy' | 'unknown'; windows: string[] }>;
  /** 판정 한 줄을 기기의 파일에 남긴다(`idle_update.rs` 의 `idle_update_note`). 시각과 지금 판은 Rust 가 적는다. */
  note(line: Verdict): Promise<void>;
  download(channel: UpdateChannel, version: string): Promise<void>;
  /** 바꿨으면 true. 그 사이 턴이 시작됐으면 바꾸지 않고 false. */
  apply(): Promise<boolean>;
  discard(): Promise<void>;
  relaunch(): Promise<void>;
}

/** 판정 한 줄. 글 내용은 담지 않는다 — 정해진 낱말과 창 이름뿐이다. */
export interface Verdict { result: string; found: string | null; blockers: string[] }

async function invoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
  const fn = (window as unknown as { __TAURI_INTERNALS__?: { invoke?: (c: string, a: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__?.invoke;
  if (typeof fn !== 'function') throw new Error('this build has no update surface');
  return fn(cmd, args);
}
const tauriSurface: IdleUpdateSurface = {
  state: async () => (await invoke('idle_update_state')) as Awaited<ReturnType<IdleUpdateSurface['state']>>,
  note: async (line) => { await invoke('idle_update_note', { ...line }); },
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

export type TickResult = 'off' | 'in-use' | 'unsafe' | 'agents' | 'no-update' | 'tried' | 'came-back' | 'download-failed' | 'install-failed' | 'failed' | 'restarting' | string;
const log = (line: string): void => { console.info(`[idle-update] ${line}`); };

const personAway = (): boolean => Date.now() - lastInputAt >= IDLE_AFTER_MS;
let running = false;
let lastCheckAt = 0;

export async function idleUpdateTick(): Promise<TickResult> {
  if (running) return 'running';
  running = true;
  try {
    return await once();
  } catch (e) {
    await record('error', []);
    throw e;
  } finally { running = false; }
}

let lastNoted = '';
/** 1분마다 오므로 바뀌었을 때만 남긴다. 적지 못해도 판정은 그대로 간다. */
async function record<R extends string>(result: R, blockers: string[], found = availableVersion()): Promise<R> {
  const line: Verdict = { result, found, blockers };
  const key = JSON.stringify(line);
  if (key === lastNoted) return result;
  try {
    await surface.note(line);
    lastNoted = key;
  } catch (e) { log(`could not record: ${String(e)}`); }
  return result;
}

async function once(): Promise<TickResult> {
  if (!idleUpdateEnabled()) return record('off', []);
  const { supported, agents, windows } = await surface.state();
  if (!supported) return record('off', []);
  // 하나에서 멈추지 않고 다 본다 — 무엇 무엇이 막는지가 기록에 남아야 한다.
  const inUse = !personAway();
  const unsafe = unsafeToRestart(windows);
  const blockers = [...(inUse ? ['in-use'] : []), ...unsafe, ...(agents === 'idle' ? [] : [`agents-${agents}`])];
  if (blockers.length > 0) return record(inUse ? 'in-use' : unsafe.length > 0 ? 'unsafe' : 'agents', blockers);
  // 설치하려는 참이면 다시 묻는다 — 몇 시간 전에 찾은 판은 그 사이 거둬들였거나 더 새 판이 나왔을 수 있다.
  const known = availableVersion();
  if (Date.now() - lastCheckAt >= CHECK_EVERY_MS || (known !== null && mayTry(known, Date.now()))) {
    lastCheckAt = Date.now();
    await checkForUpdate();
  }
  const result = await runIdleInstall(install);
  // `restarting` 은 다시 뜨기 전에 `install` 이 이미 적었다.
  return result === 'restarting' || result === 'came-back' ? result : record(result, result === 'agents' ? ['agents-busy'] : []);
}

async function install(channel: UpdateChannel, version: string): Promise<TickResult> {
  if (!mayTry(version, Date.now())) return 'tried';
  try {
    await surface.download(channel, version);
  } catch (e) {
    noteTry(version, Date.now());
    log(`download failed: ${String(e)}`);
    return 'download-failed';
  }
  // 내려받는 동안 사람이 돌아왔을 수 있다. 에이전트 턴은 `apply` 가 바꾸기 직전에 다시 본다.
  const back = [...(personAway() ? [] : ['in-use']), ...unsafeToRestart((await surface.state()).windows)];
  if (!idleUpdateEnabled() || back.length > 0) {
    await surface.discard();
    return record('came-back', back, version);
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
    return 'install-failed';
  }
  updateChannelStorage.saveInstalled(channel);
  savePlace();
  await record('restarting', [], version);
  await surface.relaunch();
  return 'restarting';
}

/** 앱에 한 번 세운다. 끊는 함수를 돌려준다. */
export function startIdleUpdate(): () => void {
  lastInputAt = Date.now();
  const unwatch = watchIdleInput(window);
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
    unwatch();
  };
}

export function resetIdleUpdateForTest(at = Date.now()): void {
  lastInputAt = at; lastCheckAt = 0; running = false; lastNoted = ''; railPanel = 'home'; surface = tauriSurface;
}

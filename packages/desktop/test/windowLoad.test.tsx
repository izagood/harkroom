import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, cleanup, act } from '@testing-library/react';
import { resetCommunityRegistry, useActiveStore as useAppStore, useCommunityRegistry } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { AppWindowsHost } from '../src/components/AppWindowsHost';
import { ApiClient, ApiError, RequestFailure, parseRetryAfter } from '../src/lib/api';
import { loadSavedAppWindows, openAppWindow, resetAppWindowsForTest, setWindowOpener } from '../src/lib/appWindows';
import { WINDOW_READ_CONCURRENCY, WINDOW_RETRY_DELAYS_MS, classifyWindowFailure } from '../src/lib/windowLoad';
import { acc, msg, scheduledApiStub } from './helpers/fakeApi';

/** 새 창이 글을 못 받았을 때(2026-12-30: 앱이 다시 뜨며 500 을 받은 창이 「없음」에 멈췄다). */
function fakeWin() {
  const doc = document.implementation.createHTMLDocument('popup');
  const listeners: Record<string, (() => void)[]> = {};
  const win = {
    closed: false, document: doc, focus: vi.fn(), innerWidth: 820,
    close: () => { win.closed = true; (listeners.pagehide ?? []).forEach((f) => f()); },
    addEventListener: (type: string, fn: () => void) => { (listeners[type] ??= []).push(fn); },
    removeEventListener: () => undefined,
  };
  return win;
}
let wins: ReturnType<typeof fakeWin>[] = [];

const progress = { done: 0, total: 1, active: 0, blocked: 0, waiting: 0 };
const plan = {
  rootId: 'm1', channelId: 'c1', rev: 1, updatedAt: '2026-01-01T00:00:00.000Z', updatedBy: 'u2', flagged: null, linked: [], progress,
  doc: { goal: '가짜 목표', groups: [], steps: [{ id: 's1', title: '하나', state: 'pending', assigneeId: 'u2', links: [], dependsOn: [] }] },
  derived: { s1: { derived: 'ready', waitingOn: [] } },
};
const planProgress = { ...progress, rev: 1 };

function controller(loadThreadForWindow: (c: string, r: string) => Promise<boolean>) {
  const c = {
    loadThreadForWindow: vi.fn(loadThreadForWindow),
    loadThreadPlan: vi.fn(async (rootId: string) => {
      useAppStore.getState().set({ threadPlans: { ...useAppStore.getState().threadPlans, [rootId]: plan as never } });
      return plan;
    }),
    loadChannelDoc: vi.fn(async () => null), markWindowRead: vi.fn(), loadOlder: vi.fn(async () => undefined),
    api: scheduledApiStub(),
  };
  setController(c as unknown as Controller);
  return c;
}

beforeEach(() => {
  vi.useFakeTimers();
  resetCommunityRegistry();
  vi.spyOn(Math, 'random').mockReturnValue(0);
  usePrefsStore.getState().setLocale('ko');
  resetAppWindowsForTest();
  wins = [];
  setWindowOpener({ open: () => { const w = fakeWin(); wins.push(w); return w as unknown as Window; } });
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'), connected: true,
    accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent') },
    channels: [{ id: 'c1', name: 'room', kind: 'standard' } as never],
    messages: { c1: [msg('m1', 'c1', 1, 'root', 'u1', { replyCount: 1, planProgress } as never), msg('m2', 'c1', 2, 'a reply', 'u2', { threadRootId: 'm1' })] },
  });
});
afterEach(() => { cleanup(); vi.useRealTimers(); vi.restoreAllMocks(); usePrefsStore.getState().setLocale('system'); });

const tick = (ms = 0) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const q = (id: string, i = 0) => wins[i]!.document.querySelector<HTMLElement>(`[data-testid="${id}"]`);

const kinds = [{ kind: 'thread', body: 'thread-window-body' }, { kind: 'plan', body: 'plan-window' }] as const;
describe.each(kinds)('$kind 창이 글을 못 받을 때', ({ kind, body }) => {
  const open = async () => {
    render(<AppWindowsHost />);
    act(() => { openAppWindow({ kind, channelId: 'c1', rootId: 'm1' }, { communityId: useCommunityRegistry.getState().activeId }); });
    await tick();
  };
  const saved = () => loadSavedAppWindows().length;
  const keeps = kind === 'thread' ? 1 : 0; // 계획판 창은 원래 복원하지 않는다

  it.each([
    ['서버가 404 로 답함', async () => { throw new ApiError(404, 'not_found', 'x'); }],
    ['글이 한 줄도 없음', async () => false],
  ])('%s → 「없음」이고 다시 부르지 않으며 복원 목록에서 뺀다', async (_n, load) => {
    const c = controller(load);
    await open();
    expect(q('window-empty')!.textContent).toContain('이 스레드는 없습니다');
    expect(q('window-retry')).toBeNull();
    await tick(600_000);
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(1);
    expect(saved()).toBe(0);
  });

  it('403 → 권한 안내. 스스로 다시 부르지 않고, 복원 목록에 남고, 누르면 다시 받는다', async () => {
    const c = controller(async () => { throw new ApiError(403, 'forbidden', 'x'); });
    await open();
    expect(q('window-forbidden')!.textContent).toContain('볼 권한이 없습니다');
    expect(q('window-empty')!.textContent).not.toContain('없습니다 —');
    await tick(600_000);
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(1);
    expect(saved()).toBe(keeps);
    c.loadThreadForWindow.mockResolvedValue(true);
    act(() => { q('window-retry')!.click(); });
    await tick();
    expect(q(body)).toBeTruthy();
  });

  it.each([
    ['500', () => new ApiError(500, 'internal', 'x')],
    ['503', () => new ApiError(503, 'busy', 'x')],
    ['연결 끊김', () => new RequestFailure('unreachable', 'x')],
    ['시간 초과', () => new RequestFailure('timeout', 'x')],
    ['앞단 프록시의 404', () => new ApiError(404, 'unknown', 'HTTP 404')],
  ])('%s → 「불러오지 못했습니다」, 다음 시도가 성공하면 저절로 글이 보인다', async (_n, err) => {
    const c = controller(async () => { throw err(); });
    await open();
    expect(q('window-load-failed')!.textContent).toContain('불러오지 못했습니다');
    expect(q('window-load-failed')!.textContent).toContain('자동으로 다시 시도합니다');
    expect(q('window-empty')!.textContent).not.toContain('이 스레드는 없습니다');
    expect(saved()).toBe(keeps);
    c.loadThreadForWindow.mockResolvedValue(true);
    await tick(WINDOW_RETRY_DELAYS_MS[0]! - 1);
    expect(q(body)).toBeNull();
    await tick(1);
    expect(q(body)).toBeTruthy();
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(2);
  });

  it('[다시 시도]는 기다리지 않고 바로 받고, 걸려 있던 예약은 걷는다', async () => {
    const c = controller(async () => { throw new ApiError(500, 'internal', 'x'); });
    await open();
    let done!: (v: boolean) => void;
    c.loadThreadForWindow.mockImplementation(() => new Promise((r) => { done = r; }));
    act(() => { q('window-retry')!.click(); });
    expect(q('window-retry')!.getAttribute('aria-busy')).toBe('true');
    act(() => { q('window-retry')!.click(); }); // 도는 중에는 또 나가지 않는다
    await act(async () => { done(true); });
    expect(q(body)).toBeTruthy();
    await tick(600_000);
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(2);
  });

  it('자동 재시도는 정한 횟수에서 멈춘다. 누르거나 다시 이어지면 새로 센다', async () => {
    const c = controller(async () => { throw new ApiError(500, 'internal', 'x'); });
    await open();
    await tick(3_600_000);
    const round = 1 + WINDOW_RETRY_DELAYS_MS.length;
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(round);
    expect(q('window-load-failed')!.textContent).toContain('자동으로 다시 시도하지 않습니다');
    expect(saved()).toBe(keeps);
    act(() => { useAppStore.getState().set({ connected: false }); });
    act(() => { useAppStore.getState().set({ connected: true }); });
    await tick();
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(round + 1);
    c.loadThreadForWindow.mockResolvedValue(true);
    await tick(WINDOW_RETRY_DELAYS_MS[0]);
    expect(q(body)).toBeTruthy();
  });

  it('retry-after 가 간격보다 길면 그만큼 기다린다 — 다시 이어져도 그 전에는 가지 않는다', async () => {
    const c = controller(async () => { throw new ApiError(503, 'busy', 'x', null, 7_000); });
    await open();
    act(() => { useAppStore.getState().set({ connected: false }); });
    act(() => { useAppStore.getState().set({ connected: true }); });
    await tick(6_999);
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(1);
    await tick(1);
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(2);
  });

  it('창을 닫으면 더 부르지 않는다', async () => {
    const c = controller(async () => { throw new ApiError(500, 'internal', 'x'); });
    await open();
    act(() => { wins[0]!.close(); });
    await tick(600_000);
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(1);
  });
});

/** 창 닫기가 늦게 끝나는 사이(실물은 네이티브 창 닫기를 거친다) 옛 창의 읽기가 옮겨 간 서버로 가면 안 된다. */
describe.each(kinds)('$kind 창 — 다른 커뮤니티로 옮길 때', ({ kind }) => {
  const setup = (load: () => Promise<boolean>) => {
    setWindowOpener({ open: () => {
      const w = fakeWin();
      const close = w.close;
      w.close = () => { setTimeout(close, 50); };
      wins.push(w);
      return w as unknown as Window;
    } });
    const homeId = useCommunityRegistry.getState().activeId;
    const home = controller(load);
    const other = { ...home, loadThreadForWindow: vi.fn(async () => true), loadThreadPlan: vi.fn(async () => null) };
    const otherEntry = useCommunityRegistry.getState().register({ baseUrl: 'https://other.example.com', controller: other as unknown as Controller });
    otherEntry.store.getState().set({ me: acc('u9', 'admin'), connected: true });
    render(<AppWindowsHost />);
    const open = (rootId: string, communityId: string | null = homeId) => act(() => { openAppWindow({ kind, channelId: 'c1', rootId }, { communityId, restored: true }); });
    const move = () => act(() => { useCommunityRegistry.getState().setActive(otherEntry.id); });
    const untouched = () => { expect(other.loadThreadForWindow).not.toHaveBeenCalled(); expect(other.loadThreadPlan).not.toHaveBeenCalled(); };
    return { home, open, move, untouched };
  };
  const fail = async () => { throw new ApiError(500, 'internal', 'x'); };

  it.each([['커뮤니티를 아는 창', undefined], ['커뮤니티를 모르는 창(뜰 때의 활성 것)', null]])('재시도 시각이 와도 읽지 않는다 — %s', async (_n, communityId) => {
    const { home, open, move, untouched } = setup(fail);
    open('m1', communityId);
    await tick(WINDOW_RETRY_DELAYS_MS[0]! - 10);
    move();
    await tick(600_000);
    untouched();
    expect(home.loadThreadForWindow).toHaveBeenCalledTimes(1);
  });

  it('끊긴 커뮤니티에서 이어진 커뮤니티로 옮긴 것을 「다시 이어짐」으로 읽지 않는다', async () => {
    const { home, open, move, untouched } = setup(fail);
    open('m1');
    await tick();
    act(() => { useAppStore.getState().set({ connected: false }); });
    move();
    await tick(600_000);
    untouched();
    expect(home.loadThreadForWindow).toHaveBeenCalledTimes(1);
  });

  it('줄에 서 있던 읽기는 걷고, 이미 나간 읽기의 뒷일도 제 커뮤니티로 간다', async () => {
    const { home, open, move, untouched } = setup(() => new Promise((r) => { setTimeout(() => r(true), 20); }));
    for (const id of ['m1', 'r1', 'r2', 'r3']) open(id);
    await tick(10);
    expect(home.loadThreadForWindow).toHaveBeenCalledTimes(2);
    move();
    await tick(600_000);
    untouched();
    expect(home.loadThreadForWindow).toHaveBeenCalledTimes(2);
    if (kind === 'plan') expect(home.loadThreadPlan).toHaveBeenCalledWith('m1');
  });
});

it('계획판 창: 글은 받고 판만 실패해도 「불러오는 중」에 멈추지 않는다', async () => {
  const c = controller(async () => true);
  c.loadThreadPlan.mockRejectedValueOnce(new ApiError(500, 'internal', 'x'));
  render(<AppWindowsHost />);
  act(() => { openAppWindow({ kind: 'plan', channelId: 'c1', rootId: 'm1' }); });
  await tick();
  expect(q('window-load-failed')).toBeTruthy();
  await tick(WINDOW_RETRY_DELAYS_MS[0]);
  expect(q('plan-window')).toBeTruthy();
});

describe('창 8개를 복원할 때', () => {
  const READ_MS = 3_500; // 신고 때 스레드 읽기 하나가 3.6~4.7초 걸렸다
  const save = () => localStorage.setItem('harkroom.appWindows', JSON.stringify(Array.from({ length: 8 }, (_, i) => ({
    target: { kind: 'thread', channelId: 'c1', rootId: `r${i}` }, communityId: useCommunityRegistry.getState().activeId, pinned: false,
  }))));

  /** 자리 둘·8초 시한인 서버(#3727 의 읽기 자리). */
  function gatedServer() {
    const seen = { inFlight: 0, peak: 0, busy: 0, calls: 0 };
    let seats = 2;
    const waiting: (() => void)[] = [];
    const seat = () => new Promise<void>((resolve, reject) => {
      if (seats > 0) { seats--; resolve(); return; }
      const go = () => { clearTimeout(t); resolve(); };
      const t = setTimeout(() => { waiting.splice(waiting.indexOf(go), 1); seen.busy++; reject(new ApiError(503, 'busy', 'x', null, 2_000)); }, 8_000);
      waiting.push(go);
    });
    const load = async () => {
      seen.calls++; seen.inFlight++; seen.peak = Math.max(seen.peak, seen.inFlight);
      try {
        await seat();
        await new Promise((r) => setTimeout(r, READ_MS));
        const next = waiting.shift();
        if (next) next(); else seats++;
        return true;
      } finally { seen.inFlight--; }
    };
    return { seen, load };
  }

  it('읽기가 한꺼번에 나가지 않고, 자리가 둘인 서버에서 503 없이 모두 받는다', async () => {
    save();
    const { seen, load } = gatedServer();
    controller(load);
    render(<AppWindowsHost />);
    await tick();
    expect(wins).toHaveLength(8);
    await tick(60_000);
    expect(seen).toEqual({ inFlight: 0, peak: WINDOW_READ_CONCURRENCY, busy: 0, calls: 8 });
    expect(wins.every((_, i) => q('window-empty', i) === null)).toBe(true);
  });

  it('줄을 서는 동안 사람이 연 창은 바로 받고, 닫은 창은 줄에서 빠진다', async () => {
    save();
    const c = controller(() => new Promise((r) => { setTimeout(() => r(true), READ_MS); }));
    render(<AppWindowsHost />);
    await tick();
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(2);
    act(() => { openAppWindow({ kind: 'thread', channelId: 'c1', rootId: 'm1' }, { communityId: useCommunityRegistry.getState().activeId }); });
    expect(c.loadThreadForWindow).toHaveBeenLastCalledWith('c1', 'm1');
    act(() => { wins[7]!.close(); });
    await tick(60_000);
    expect(c.loadThreadForWindow.mock.calls.map((x) => x[1])).not.toContain('r7');
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(8);
  });

  it('모두 500 이어도 자동 재시도가 한꺼번에 나가지 않는다', async () => {
    save();
    let inFlight = 0; let peak = 0;
    const c = controller(async () => {
      peak = Math.max(peak, ++inFlight);
      await new Promise((r) => setTimeout(r, 300));
      inFlight--;
      throw new ApiError(500, 'internal', 'x');
    });
    render(<AppWindowsHost />);
    await tick(3_600_000);
    expect(peak).toBe(WINDOW_READ_CONCURRENCY);
    expect(c.loadThreadForWindow).toHaveBeenCalledTimes(8 * (1 + WINDOW_RETRY_DELAYS_MS.length));
  });
});

describe('retry-after', () => {
  it('초와 날짜를 읽고, 못 읽는 값은 버린다', () => {
    expect(parseRetryAfter('2')).toBe(2_000);
    expect(parseRetryAfter('Thu, 01 Jan 2026 00:00:05 GMT', Date.parse('2026-01-01T00:00:00Z'))).toBe(5_000);
    expect(parseRetryAfter('soon')).toBeNull();
    expect(parseRetryAfter(null)).toBeNull();
  });
  it('서버의 503 이 그 값을 오류에 싣는다', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('{"error":{"code":"busy","message":"x"}}', { status: 503, headers: { 'retry-after': '3' } })));
    try {
      const e = await new ApiClient('https://hk.example.com', 't').messages('c1', { thread: 'm1' }).catch((x: unknown) => x);
      expect(classifyWindowFailure(e)).toEqual({ kind: 'failed', retryable: true, retryAfterMs: 3_000 });
    } finally { vi.unstubAllGlobals(); }
  });
});

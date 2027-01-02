// 쓰지 않을 때 자동 업데이트의 판정. 무엇이 막는지, 실패가 되풀이되지 않는지, 수동 설치가 그대로 남는지를 잰다.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import {
  CHECK_EVERY_MS, IDLE_AFTER_MS, MAX_TRIES, RETRY_AFTER_MS, idleUpdateTick, noteRailPanel, resetIdleUpdateForTest, setIdleUpdateEnabled,
  setIdleUpdateSurface, startIdleUpdate, takePlace, type IdleUpdateSurface, type Verdict, watchIdleInput,
} from '../src/lib/idleUpdate';
import { setAppUpdater, type AppUpdater } from '../src/lib/appUpdater';
import { useUpdateCheck } from '../src/lib/useUpdateCheck';
import { getActiveEntry, getActiveStore, useCommunityRegistry } from '../src/state/communities';
import type { PendingUpload } from '../src/state/appStore';
import { noteAppWindowInside, openAppWindow, resetAppWindowsForTest, setWindowOpener, useAppWindows, type AppWindowTarget } from '../src/lib/appWindows';

const T0 = new Date('2026-12-01T00:00:00Z').getTime();
let stop: () => void = () => {};
let latest: Awaited<ReturnType<AppUpdater['check']>>;
let calls: string[];
let windows: string[];
let notes: Verdict[];
let agents: 'idle' | 'busy' | 'unknown';
let manual: ReturnType<typeof vi.fn<AppUpdater['downloadAndInstall']>>;

function surface(over: Partial<IdleUpdateSurface> = {}): IdleUpdateSurface {
  return {
    state: async () => ({ supported: true, agents, windows }),
    note: async (line) => { notes.push(line); },
    download: async (c, v) => { calls.push(`download ${c} ${v}`); },
    apply: async () => { calls.push('apply'); return true; },
    discard: async () => { calls.push('discard'); },
    relaunch: async () => { calls.push('relaunch'); },
    ...over,
  };
}
/** 마지막으로 손댄 뒤 지난 시간. */
function away(ms: number): void { vi.setSystemTime(Date.now() + ms); }

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] });
  vi.setSystemTime(T0);
  localStorage.clear();
  calls = [];
  windows = ['main'];
  notes = [];
  agents = 'idle';
  manual = vi.fn<AppUpdater['downloadAndInstall']>(async () => undefined);
  latest = { version: '9.9.9' };
  setAppUpdater({ check: async () => latest, downloadAndInstall: manual });
  resetIdleUpdateForTest();
  setIdleUpdateSurface(surface());
  document.body.innerHTML = '<div data-testid="workspace"></div>';
  stop = startIdleUpdate();
});
afterEach(() => {
  stop();
  cleanup();
  document.body.innerHTML = '';
  setAppUpdater(null);
  setIdleUpdateSurface(null);
  resetAppWindowsForTest();
  getActiveStore().getState().set({ uploads: {}, terminalTarget: null, threadRootId: null, activeChannelId: null, myTurnOpen: false });
  vi.useRealTimers();
});

describe('언제 설치하나', () => {
  it('10분 손대지 않았고 도는 턴이 없으면 내려받아 바꾸고 다시 시작한다', async () => {
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('restarting');
    expect(calls).toEqual(['download stable 9.9.9', 'apply', 'relaunch']);
  });

  it('손댄 지 10분이 안 됐으면 묻지도 않는다', async () => {
    away(IDLE_AFTER_MS - 1);
    expect(await idleUpdateTick()).toBe('in-use');
    away(1);
    fireEvent.keyDown(window, { key: 'a' });
    expect(await idleUpdateTick()).toBe('in-use');
    expect(calls).toEqual([]);
  });

  it('제자리 pointermove 는 손이 아니고, 움직인 것은 손이다', async () => {
    const move = (x: number) => window.dispatchEvent(Object.assign(new Event('pointermove'), { screenX: x, screenY: 5 }));
    move(1);
    away(IDLE_AFTER_MS);
    move(1);
    expect(await idleUpdateTick()).toBe('restarting');
    move(2);
    expect(await idleUpdateTick()).toBe('in-use');
  });

  it.each(['busy', 'unknown'] as const)('에이전트 턴이 %s 면 내려받지 않는다', async (a) => {
    agents = a;
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('agents');
    expect(calls).toEqual([]);
  });

  it('내려받는 동안 턴이 시작되면 다시 시작하지 않고, 그것은 실패로 세지 않는다', async () => {
    setIdleUpdateSurface(surface({ apply: async () => { calls.push('apply'); return false; } }));
    for (let i = 0; i < MAX_TRIES + 2; i++) {
      away(IDLE_AFTER_MS);
      expect(await idleUpdateTick()).toBe('agents');
    }
    expect(calls).not.toContain('relaunch');
  });

  it('설치하기 직전에 다시 물어, 그 사이 거둬들인 판은 깔지 않는다', async () => {
    setIdleUpdateSurface(surface({ download: async () => { throw new Error('offline'); } }));
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('download-failed');
    setIdleUpdateSurface(surface());
    latest = null;
    away(RETRY_AFTER_MS[0]);
    expect(await idleUpdateTick()).toBe('no-update');
    expect(calls).toEqual([]);
  });

  it('내려받는 동안 사람이 돌아오면 버린다', async () => {
    setIdleUpdateSurface(surface({ download: async () => { fireEvent.pointerDown(window); } }));
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('came-back');
    expect(calls).toEqual(['discard']);
  });

  it('스위치를 끄면 아무것도 하지 않는다', async () => {
    setIdleUpdateEnabled(false);
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('off');
    expect(calls).toEqual([]);
  });
});

describe('잃을 것이 있으면 기다린다', () => {
  const upload = (status: PendingUpload['status']): PendingUpload =>
    ({ localId: 'u', scope: 's', file: new File([], 'a.png'), status, fraction: null, row: null });
  const body = (html: string) => () => { document.body.innerHTML = `<div data-testid="workspace">${html}</div>`; };
  it.each<[string, () => void]>([
    ['attachment', () => getActiveStore().getState().set({ uploads: { u: upload('uploading') } })],
    ['attachment', () => getActiveStore().getState().set({ uploads: { u: upload('done') } })],
    ['terminal', () => getActiveStore().getState().set({ terminalTarget: { agentAccountId: 'a', channelId: 'c', threadRootId: 't' } })],
    ['dialog', body('<div role="dialog"></div>')],
    ['unsaved-text', body('<textarea>고치던 글</textarea>')],
    ['plan-start', body('<div data-testid="plan-start-box"><input type="checkbox"></div>')],
    ['not-in-workspace', () => { document.body.innerHTML = ''; }],
  ])('%s', async (why, arrange) => {
    arrange();
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('unsafe');
    expect(notes.at(-1)?.blockers).toEqual([`main:${why}`]);
    expect(calls).toEqual([]);
  });

  it('작성창의 글은 기기에 저장되므로 막지 않는다', async () => {
    body('<div data-testid="composer"><textarea>쓰던 글</textarea></div>')();
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('restarting');
  });
});

describe('새 판 확인', () => {
  const tickEveryMinute = async (minutes: number) => { for (let i = 0; i < minutes; i++) { away(60_000); await idleUpdateTick(); } };
  it('자리를 비운 사이에 나온 판을 10분 안에 찾아 깐다', async () => {
    latest = null;
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('no-update');
    latest = { version: '9.9.9' };
    away(CHECK_EVERY_MS - 1);
    expect(await idleUpdateTick()).toBe('no-update');
    away(1);
    expect(await idleUpdateTick()).toBe('restarting');
  });
  it('물음이 실패해도 10분에 한 번을 넘지 않는다', async () => {
    const check = vi.fn(async () => { throw new Error('offline'); });
    setAppUpdater({ check, downloadAndInstall: manual });
    away(IDLE_AFTER_MS);
    await tickEveryMinute(60);
    expect(check).toHaveBeenCalledTimes(6);
  });
  it('쓰는 중이거나 막는 것이 있으면 묻지 않는다', async () => {
    const check = vi.fn(async () => null);
    setAppUpdater({ check, downloadAndInstall: manual });
    await idleUpdateTick();
    agents = 'busy';
    away(IDLE_AFTER_MS);
    await tickEveryMinute(30);
    expect(check).not.toHaveBeenCalled();
  });
});

/** 바닥에서 한참 올라가 있는 대화. */
function scrollUp(doc: Document): void {
  for (const el of doc.querySelectorAll('[data-testid$="-scroll"]')) {
    Object.defineProperties(el, { scrollHeight: { value: 1000 }, clientHeight: { value: 300 }, scrollTop: { value: 100 } });
  }
}

describe('따로 띄운 창', () => {
  const T1 = '0b7e2c1a-1111-4a4a-9c9c-123456789abc';
  const thread: AppWindowTarget = { kind: 'thread', channelId: 'c1', rootId: T1 };
  /** 창 하나를 띄우고, 화면이 하는 일(뿌리를 달고 안의 것을 적는다)까지 한다. */
  function openWindow(target: AppWindowTarget, html = '', drawn = true): Document {
    const doc = document.implementation.createHTMLDocument('');
    const win = Object.assign(new EventTarget(), { document: doc, closed: false, focus() {} }) as unknown as Window;
    setWindowOpener({ open: () => win });
    const r = openAppWindow(target, { attachment: { id: 'a1' } as never });
    if (r.kind !== 'opened') throw new Error(r.kind);
    windows.push(`win-${r.entry.key}`);
    if (drawn) {
      doc.body.innerHTML = `<div id="hk-window-root">${html}</div>`;
      noteAppWindowInside(r.entry.key, []);
    }
    return doc;
  }
  const blockers = async () => { away(IDLE_AFTER_MS); await idleUpdateTick(); return notes.at(-1)?.blockers; };

  it('다시 열리는 스레드·채널 창은 막지 않는다', async () => {
    openWindow(thread, '<div data-testid="composer"><textarea>쓰던 글</textarea></div>');
    openWindow({ kind: 'channel', channelId: 'c2' });
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('restarting');
  });
  it('어느 창이든 스크롤을 올려 둔 것은 막지 않는다', async () => {
    document.body.innerHTML = '<div data-testid="workspace"><div data-testid="channel-scroll"></div><div data-testid="thread-scroll"></div></div>';
    for (const doc of [
      document,
      openWindow(thread, '<div data-testid="thread-scroll"></div>'),
      openWindow({ kind: 'channel', channelId: 'c2' }, '<div data-testid="channel-scroll"></div>'),
    ]) scrollUp(doc);
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('restarting');
  });
  it.each<[string, AppWindowTarget]>([
    ['artifact-a1', { kind: 'artifact', channelId: 'c1', attachmentId: 'a1' }],
  ])('다시 열리지 않는 창은 막는다: %s', async (name, target) => {
    openWindow(target);
    expect(await blockers()).toEqual([`${name}:not-reopened`]);
    expect(calls).toEqual([]);
  });
  const plan: AppWindowTarget = { kind: 'plan', channelId: 'c1', rootId: T1 };
  it('계획판 창과 저장됨 칸은 다시 열리지 않아도 막지 않는다', async () => {
    openWindow(plan);
    noteRailPanel('saved');
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('restarting');
  });
  it.each([
    ['unsaved-text', '<textarea>쓰던 글</textarea>'],
    ['dialog', '<div role="menu"></div>'],
    ['plan-start', '<div data-testid="plan-start-box"><select></select></div>'],
  ])('계획판 창 안의 %s 는 막는다', async (why, html) => {
    openWindow(plan, html);
    expect(await blockers()).toEqual([`plan-0b7e2c1a:${why}`]);
    expect(calls).toEqual([]);
  });
  it('그려지지 않은 계획판 창은 막는다', async () => {
    openWindow(plan, '', false);
    expect(await blockers()).toEqual(['plan-0b7e2c1a:unknown']);
  });
  it.each(['terminal', 'side-panel'] as const)('창 안의 %s 를 잃지 않는다', async (what) => {
    openWindow(thread);
    noteAppWindowInside(`thread-${T1}`, [what]);
    expect(await blockers()).toEqual([`thread-0b7e2c1a:${what}`]);
  });
  it('그려지지 않은 창, 장부에 없는 창은 모르는 것이라 막는다', async () => {
    openWindow(thread, '', false);
    windows.push('win-channel-c9');
    expect(await blockers()).toEqual(['thread-0b7e2c1a:unknown', 'channel-c9:unknown']);
  });
  it('걸린 것을 창마다 전부, 바뀔 때만 적는다', async () => {
    document.body.innerHTML = '<div data-testid="workspace"><div role="dialog"></div><textarea>비밀 글</textarea></div>';
    openWindow(thread, '<textarea>비밀 글</textarea>');
    agents = 'busy';
    const all = ['main:dialog', 'main:unsaved-text', 'thread-0b7e2c1a:unsaved-text', 'agents-busy'];
    expect(await blockers()).toEqual(all);
    await idleUpdateTick();
    expect(notes).toHaveLength(1);
    expect(JSON.stringify(notes)).not.toContain('비밀');
    fireEvent.keyDown(window, { key: 'a' });
    await idleUpdateTick();
    expect(notes.map((n) => n.blockers)).toEqual([all, ['in-use', ...all]]);
  });
  it('그 창에 손을 대는 것도 쓰는 것이다', async () => {
    const win = new EventTarget() as unknown as Window;
    const unwatch = watchIdleInput(win);
    away(IDLE_AFTER_MS);
    win.dispatchEvent(new Event('keydown'));
    expect(await idleUpdateTick()).toBe('in-use');
    unwatch();
    away(IDLE_AFTER_MS);
    win.dispatchEvent(new Event('keydown'));
    expect(await idleUpdateTick()).toBe('restarting');
    expect(notes.at(-1)).toEqual({ result: 'restarting', found: '9.9.9', blockers: [] });
  });
  it('기록하지 못해도 설치는 된다', async () => {
    setIdleUpdateSurface(surface({ note: async () => { throw new Error('disk full'); } }));
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('restarting');
  });
});

describe('실패', () => {
  it('같은 판은 세 번까지만, 사이를 벌려 가며 해 본다', async () => {
    const apply = vi.fn(async () => { throw new Error('disk full'); });
    setIdleUpdateSurface(surface({ apply }));
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('install-failed');
    expect(await idleUpdateTick()).toBe('tried');
    for (const gap of RETRY_AFTER_MS) {
      away(gap - 1);
      expect(await idleUpdateTick()).toBe('tried');
      away(1);
      expect(await idleUpdateTick()).toBe('install-failed');
    }
    away(30 * 24 * 60 * 60_000);
    expect(await idleUpdateTick()).toBe('tried');
    expect(apply).toHaveBeenCalledTimes(MAX_TRIES);
    expect(calls).not.toContain('relaunch');
  });

  it('내려받기 실패도 같은 수로 센다', async () => {
    const download = vi.fn(async () => { throw new Error('offline'); });
    setIdleUpdateSurface(surface({ download }));
    for (let i = 0; i < 6; i++) { away(RETRY_AFTER_MS[1]); await idleUpdateTick(); }
    expect(download).toHaveBeenCalledTimes(MAX_TRIES);
  });

  it('실패한 뒤에도 사람이 누르는 설치는 그대로 된다', async () => {
    setIdleUpdateSurface(surface({ apply: async () => { throw new Error('x'); } }));
    function Manual() {
      const { status, install } = useUpdateCheck();
      return <button onClick={() => void install('9.9.9')}>{status.kind}</button>;
    }
    render(<Manual />);
    away(IDLE_AFTER_MS);
    await act(async () => { expect(await idleUpdateTick()).toBe('install-failed'); });
    await waitFor(() => expect(screen.getByRole('button').textContent).toBe('available'));
    await act(async () => { fireEvent.click(screen.getByRole('button')); });
    expect(manual).toHaveBeenCalledWith('stable', '9.9.9');
  });
});

describe('보던 자리', () => {
  function signIn(accountId: string): void {
    const id = getActiveEntry().id;
    useCommunityRegistry.setState((r) => ({ entries: r.entries.map((e) => (e.id === id ? { ...e, baseUrl: 'https://a.example.com', accountId } : e)) }));
  }
  const leave = async () => {
    signIn('me');
    getActiveStore().getState().set({ activeChannelId: 'c1', threadRootId: 't1', myTurnOpen: true });
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('restarting');
  };
  it('다시 뜬 앱이 스레드와 화면을 한 번 되찾는다', async () => {
    await leave();
    expect(takePlace()).toEqual({ channelId: 'c1', threadRootId: 't1', railPanel: 'home', myTurnOpen: true, proposalsOpen: false });
    expect(takePlace()).toBeNull();
  });
  it('다른 계정이나 한참 뒤에 뜬 앱은 쓰지 않는다', async () => {
    await leave();
    signIn('other');
    expect(takePlace()).toBeNull();
    resetIdleUpdateForTest();
    setIdleUpdateSurface(surface());
    localStorage.clear();
    await leave();
    away(11 * 60_000);
    expect(takePlace()).toBeNull();
  });
});

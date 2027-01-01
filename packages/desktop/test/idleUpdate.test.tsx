// 쓰지 않을 때 자동 업데이트의 판정. 무엇이 막는지, 실패가 되풀이되지 않는지, 수동 설치가 그대로 남는지를 잰다.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import {
  IDLE_AFTER_MS, MAX_TRIES, RETRY_AFTER_MS, idleUpdateTick, noteRailPanel, resetIdleUpdateForTest, setIdleUpdateEnabled,
  setIdleUpdateSurface, startIdleUpdate, takePlace, type IdleUpdateSurface,
} from '../src/lib/idleUpdate';
import { setAppUpdater, type AppUpdater } from '../src/lib/appUpdater';
import { useUpdateCheck } from '../src/lib/useUpdateCheck';
import { getActiveEntry, getActiveStore, useCommunityRegistry } from '../src/state/communities';
import type { PendingUpload } from '../src/state/appStore';
import { useAppWindows } from '../src/lib/appWindows';

const T0 = new Date('2026-12-01T00:00:00Z').getTime();
let stop: () => void = () => {};
let latest: Awaited<ReturnType<AppUpdater['check']>>;
let calls: string[];
let agents: 'idle' | 'busy' | 'unknown';
let manual: ReturnType<typeof vi.fn<AppUpdater['downloadAndInstall']>>;

function surface(over: Partial<IdleUpdateSurface> = {}): IdleUpdateSurface {
  return {
    state: async () => ({ supported: true, agents }),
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
  useAppWindows.setState({ entries: [] });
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
    expect(await idleUpdateTick()).toBe('failed');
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
  const scrolled = (id: string) => () => {
    body(`<div data-testid="${id}"></div>`)();
    Object.defineProperties(document.querySelector(`[data-testid="${id}"]`)!, {
      scrollHeight: { value: 1000 }, clientHeight: { value: 300 }, scrollTop: { value: 100 },
    });
  };
  it.each<[string, () => void]>([
    ['attachment', () => getActiveStore().getState().set({ uploads: { u: upload('uploading') } })],
    ['attachment', () => getActiveStore().getState().set({ uploads: { u: upload('done') } })],
    ['terminal', () => getActiveStore().getState().set({ terminalTarget: { agentAccountId: 'a', channelId: 'c', threadRootId: 't' } })],
    ['extra-window', () => useAppWindows.setState({ entries: [{} as never] })],
    ['dialog', body('<div role="dialog"></div>')],
    ['unsaved-text', body('<textarea>고치던 글</textarea>')],
    ['saved-panel', () => noteRailPanel('saved')],
    ['reading', scrolled('channel-scroll')],
    ['reading', scrolled('thread-scroll')],
    ['not-in-workspace', () => { document.body.innerHTML = ''; }],
  ])('%s', async (why, arrange) => {
    arrange();
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe(why);
    expect(calls).toEqual([]);
  });

  it('작성창의 글은 기기에 저장되므로 막지 않는다', async () => {
    body('<div data-testid="composer"><textarea>쓰던 글</textarea></div>')();
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('restarting');
  });
});

describe('실패', () => {
  it('같은 판은 세 번까지만, 사이를 벌려 가며 해 본다', async () => {
    const apply = vi.fn(async () => { throw new Error('disk full'); });
    setIdleUpdateSurface(surface({ apply }));
    away(IDLE_AFTER_MS);
    expect(await idleUpdateTick()).toBe('failed');
    expect(await idleUpdateTick()).toBe('tried');
    for (const gap of RETRY_AFTER_MS) {
      away(gap - 1);
      expect(await idleUpdateTick()).toBe('tried');
      away(1);
      expect(await idleUpdateTick()).toBe('failed');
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
    await act(async () => { expect(await idleUpdateTick()).toBe('failed'); });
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

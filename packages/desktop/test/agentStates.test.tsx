/** 에이전트 상태 글·기다림 띠·고칠 것 — 옛 서버로 물러나는 길과 못 읽는 스레드를 함께 본다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentView } from '@harkroom/shared';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { AgentFixBand, AgentHaltBand, AgentStateText, usePolled } from '../src/components/settings/AgentStateView';
import { assumedState, bucketOf, disableStopsWork, fallbackState, lastActivityAt, minutesSince, withDisabled, type AgentActivityView, type AgentStateView } from '../src/lib/agentStates';
import { AgentList } from '../src/components/settings/AgentList';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';

const base: AgentStateView = { agentId: 'a', state: 'ready', reason: null, since: null, liveTurns: 0, attention: [] };
const NOW = Date.parse('2026-12-25T00:10:00Z');
const thread = { channelId: 'c', channelName: 'notice', channelKind: 'standard', rootId: 'r', title: 'Release notes', excerpt: null };
const activity = (t: typeof thread | null): AgentActivityView => ({
  ...base, state: 'stopping', working: [{ startedAt: '2026-12-25T00:07:00Z', thread: t }], recentThreads: [], connectionsChecked: true,
});

const onServer = (version: string | null) => useActiveStore.getState().set({ serverVersion: { version, commit: null, startedAt: '' } });

beforeEach(() => { usePrefsStore.getState().setLocale('en'); onServer('0.5.600'); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe('묶음과 옛 서버의 상태', () => {
  it('쉬는 에이전트는 고칠 것이 있어도 쉬는 중에 둔다', () => {
    const fix = [{ code: 'old_tokens', count: 2 }];
    expect(bucketOf({ ...base, attention: fix })).toBe('fix');
    expect(bucketOf({ ...base, state: 'resting', attention: fix })).toBe('resting');
    expect(bucketOf({ ...base, state: 'restarting' })).toBe('working');
    expect(bucketOf({ ...base, state: 'unknown' })).toBe('ready');
  });
  it('일하는 에이전트는 손볼 것만 있으면 일하는 중에, 새 일이 막혔으면 고칠 것에 둔다', () => {
    const minor = [{ code: 'old_tokens', count: 2 }, { code: 'old_version' }];
    for (const state of ['working', 'stopping', 'restarting'] as const) expect(bucketOf({ ...base, state, attention: minor })).toBe('working');
    expect(bucketOf({ ...base, state: 'working', attention: [...minor, { code: 'no_connection' }] })).toBe('fix');
    expect(bucketOf({ ...base, state: 'offline' })).toBe('fix');
  });
  it('모르는 것을 연결 안 됨이라고 하지 않는다', () => {
    const a = { id: 'a', disabled: false, stopRequestedAt: null, stopAckedAt: null };
    expect(fallbackState(a, null).state).toBe('unknown');
    expect(fallbackState(a, false).state).toBe('offline');
    expect(fallbackState({ ...a, disabled: true }, false)).toMatchObject({ state: 'resting', reason: 'disabled' });
    expect(fallbackState({ ...a, disabled: true, stopRequestedAt: 'x' }, true).state).toBe('stop_pending');
    expect(fallbackState({ ...a, stopRequestedAt: 'x' }, true).state).toBe('stop_pending');
    expect(fallbackState({ ...a, stopRequestedAt: 'x', stopAckedAt: 'y' }, true).state).toBe('stopping');
    expect(fallbackState({ ...a, stopRequestedAt: 'x', stopAckedAt: 'y' }, false).state).toBe('resting');
  });
  it('답이 없으면 짐작하지 않는다 — 전에 본 상태를 두고, 본 적이 없으면 비우거나 확인 안 됨이다', () => {
    const a = { id: 'a', disabled: false, stopRequestedAt: null, stopAckedAt: null };
    const off = { ...a, disabled: true };
    const asking = { last: undefined, asking: true, routeMissing: false };
    const failed = { ...asking, asking: false };
    for (const agent of [a, off]) {
      expect(assumedState(agent, true, asking)).toBeNull();
      expect(assumedState(agent, true, failed)?.state).toBe('unknown');
      expect(assumedState(agent, null, failed)).toMatchObject({ state: 'unknown', reason: 'disconnected' });
    }
    expect(assumedState(a, false, asking)?.state).toBe('offline');
    const working = { ...base, state: 'working' as const };
    expect(assumedState(a, true, { ...failed, last: working })).toBe(working);
    // 옛 서버만 접속과 사용 중지로 말한다.
    expect(assumedState(a, true, { ...failed, routeMissing: true })?.state).toBe('ready');
    expect(assumedState(off, true, { ...failed, routeMissing: true })?.state).toBe('resting');
  });
  it('다시 일하게 한 에이전트에는 전에 본 쉬는 중을 쓰지 않는다', () => {
    const a = { id: 'a', disabled: false, stopRequestedAt: null, stopAckedAt: null };
    const last = { ...base, state: 'resting' as const };
    expect(assumedState(a, true, { last, asking: true, routeMissing: false })).toBeNull();
    expect(assumedState({ ...a, disabled: true }, true, { last, asking: true, routeMissing: false })).toBe(last);
  });
  it('멈추게 했거나 접속이 끊긴 에이전트에는 전에 본 부를 수 있음을 쓰지 않는다', () => {
    const a = { id: 'a', disabled: false, stopRequestedAt: null, stopAckedAt: null };
    const failed = { last: { ...base, state: 'ready' as const }, asking: false, routeMissing: false };
    expect(assumedState(a, true, failed)).toBe(failed.last);
    expect(assumedState({ ...a, disabled: true }, true, failed)?.state).toBe('unknown');
    expect(assumedState({ ...a, stopRequestedAt: 'x' }, true, failed)?.state).toBe('stop_pending');
    expect(assumedState(a, false, failed)?.state).toBe('offline');
  });
  it('쉬게 한 뒤 사용 중지했으면 마치기를 기다린다고 하지 않는다 — 옛 서버는 그대로 둔다', () => {
    const stopping = { ...base, state: 'stopping' as const };
    expect(withDisabled(stopping, true, true).reason).toBe('disabled');
    expect(withDisabled(stopping, true, false)).toBe(stopping);
    expect(withDisabled(stopping, false, true)).toBe(stopping);
    expect(withDisabled({ ...base, state: 'stop_pending' }, true, true).reason).toBeNull();
  });
  it('마지막 활동은 목록 값과 최근 일한 스레드 가운데 늦은 쪽이다', () => {
    const at = (lastAt: string) => ({ recentThreads: [{ lastAt, thread }] });
    const [early, late] = ['2026-12-25T00:00:00Z', '2026-12-25T00:09:00Z'];
    expect(lastActivityAt(early, at(late))).toBe(late);
    expect(lastActivityAt(late, at(early))).toBe(late);
    expect(lastActivityAt(null, at(late))).toBe(late);
    expect(lastActivityAt(early, { recentThreads: [] })).toBe(early);
    expect(lastActivityAt(early, null)).toBe(early);
    expect(lastActivityAt(early, at('?'))).toBe(early);
  });
  it('경과는 0 아래로 가지 않는다', () => {
    expect(minutesSince('2026-12-25T00:20:00Z', NOW)).toBe(0);
    expect(minutesSince(null, NOW)).toBeNull();
  });
});

describe('띠', () => {
  const halt = (value: AgentStateView, a: AgentActivityView | null, open = vi.fn(), devices = vi.fn()) => {
    render(<AgentHaltBand value={value} activity={a} now={NOW} onOpenThread={open} onOpenDevices={devices} />);
    return { open, devices };
  };
  it('마치는 일과 10분 기다림을 말하고 스레드를 연다', () => {
    const { open } = halt({ ...base, state: 'stopping' }, activity(thread));
    expect(screen.getByTestId('agent-halt-work').textContent).toBe('Release notes · #notice · 3 min so far');
    expect(screen.getByTestId('agent-halt-band').textContent).toContain('up to 10 minutes');
    fireEvent.click(screen.getByText('Open thread'));
    expect(open).toHaveBeenCalledWith(thread);
  });
  it('못 읽는 스레드면 제목도 여는 버튼도 없다', () => {
    halt({ ...base, state: 'restarting' }, activity(null));
    expect(screen.getByTestId('agent-halt-work').textContent).toBe('Working in a conversation you cannot see · 3 min so far');
    expect(screen.queryByText('Open thread')).toBeNull();
  });
  it('사용 중지만 했으면 기다리지 않고 멈춘다고 말한다 — 쉬게 하기를 시키지 않는다', () => {
    halt({ ...base, state: 'stopping', reason: 'disabled' }, activity(thread));
    const text = screen.getByTestId('agent-halt-band').textContent;
    expect(text).toContain('does not wait for the work to finish');
    expect(text).not.toContain('Pause');
    expect(text).not.toContain('10 minutes');
  });
  it('옛 서버에서는 쉬게 하기로 멈추라고 알려 준다', () => {
    onServer('0.5.599');
    halt({ ...base, state: 'stopping', reason: 'disabled' }, activity(thread));
    const text = screen.getByTestId('agent-halt-band').textContent;
    expect(text).toContain('To stop the current work, use Pause.');
    expect(text).not.toContain('does not wait');
  });
  it('사용 중지로 멈추는 중이면 머리와 목록이 같은 말을 한다', () => {
    expect([disableStopsWork('0.5.600'), disableStopsWork('0.5.599'), disableStopsWork(null)]).toEqual([true, false, false]);
    const value = { ...base, state: 'stopping' as const, reason: 'disabled' };
    const off = { id: 'a', handle: 'a', displayName: 'a', kind: 'agent', disabled: true, lastTurnAt: null } as unknown as AgentView;
    const show = () => render(<>
      <AgentStateText value={value} />
      <AgentList agents={[off]} states={new Map([['a', value]])} load="ok" selectedId={null} canCreate={false} onPick={vi.fn()} onCreate={vi.fn()} onRetry={vi.fn()} />
    </>);
    show();
    expect(screen.getAllByText('Stopping current work')).toHaveLength(2);
    cleanup();
    onServer('0.5.599');
    show();
    expect(screen.getAllByText('Finishing current work, then resting')).toHaveLength(2);
  });
  it('아직 못 받았으면 몇 분째인지와 기기로 가는 길', () => {
    const { devices } = halt({ ...base, state: 'stop_pending', reason: 'device_offline', since: '2026-12-25T00:08:00Z' }, null);
    expect(screen.getByTestId('agent-halt-band').textContent).toContain('· 2 min');
    fireEvent.click(screen.getByText('View devices'));
    expect(devices).toHaveBeenCalled();
  });
  it('기다리는 것이 없으면 그리지 않는다', () => {
    halt(base, null);
    expect(screen.queryByTestId('agent-halt-band')).toBeNull();
  });
  it('고칠 것은 고치는 탭으로 보낸다', () => {
    const open = vi.fn();
    render(<AgentFixBand value={{ ...base, state: 'offline', attention: [{ code: 'device_offline' }, { code: 'old_tokens', count: 5 }] }} onOpen={open} />);
    expect(screen.getByText('5 old access tokens are still active')).toBeTruthy();
    fireEvent.click(screen.getByText('View in Permissions'));
    expect(open).toHaveBeenCalledWith('permissions');
  });
  it('일을 못 하는 것은 ✗ 로 위에, 손볼 것은 ! 로 아래에 적는다', () => {
    render(<AgentFixBand value={{ ...base, attention: [{ code: 'old_tokens', count: 5 }, { code: 'no_connection' }] }} onOpen={vi.fn()} />);
    const marks = [...screen.getByTestId('agent-fix-band').querySelectorAll('[aria-hidden]')].map((e) => e.textContent);
    expect(marks).toEqual(['✗', '!']);
  });
  it('상태는 색 말고 글자로도 읽힌다', () => {
    render(<AgentStateText value={{ ...base, state: 'offline' }} />);
    expect(screen.getByTestId('agent-state').textContent).toContain('Not connected');
  });
});

describe('되풀이해 읽기', () => {
  function Probe({ ask }: { ask: () => Promise<string> }) {
    const r = usePolled(ask, 1000);
    return <div data-testid="p">{r.off ? 'off' : (r.value ?? 'none')}</div>;
  }
  it('읽는 길이 없는 서버면 다시 묻지 않는다', async () => {
    vi.useFakeTimers();
    const ask = vi.fn(() => Promise.reject(Object.assign(new Error('x'), { status: 404 })));
    render(<Probe ask={ask} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(screen.getByTestId('p').textContent).toBe('off');
    expect(ask).toHaveBeenCalledTimes(1);
  });
  it('한 번 못 읽은 것은 앞 답을 지우지 않는다', async () => {
    vi.useFakeTimers();
    const ask = vi.fn<() => Promise<string>>().mockResolvedValueOnce('one').mockRejectedValue(new Error('io'));
    render(<Probe ask={ask} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(2500); });
    expect(screen.getByTestId('p').textContent).toBe('one');
    expect(ask.mock.calls.length).toBeGreaterThan(1);
  });
});

// 「내가 시킨 일」 줄(계획 s79 시안) — 서버가 준 칸으로만 서고, 멈춤은 턴이 목록에서 사라져야 말한다.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { AgentActivityView } from '@harkroom/shared';
import { RequestedTurns, STOP_DONE_MS, STOP_LATE_MS } from '../src/components/RequestedTurns';
import { ApiError } from '../src/lib/api';

const now = Date.parse('2026-12-25T09:00:00.000Z');
const row = (agent: string, over: Partial<AgentActivityView> = {}): AgentActivityView => ({
  agentAccountId: agent, channelId: 'c1', threadRootId: 'm1', harness: 'claude-code', mode: 'mention',
  startedAt: '2026-12-25T08:57:00.000Z', owned: false, requested: true, canStop: true, sessionId: `s-${agent}`, ...over,
});
const stop = vi.fn(async (_id: string): Promise<unknown> => ({ ok: true }));
const ui = (rows: AgentActivityView[] | null) => (
  <RequestedTurns read={rows ? { kind: 'known', value: rows } : { kind: 'unknown' }} rootId="m1" handleOf={(id) => id} stop={stop} />
);
const phase = (agent: string) => screen.queryByTestId(`requested-turn-${agent}`)?.getAttribute('data-phase') ?? null;
const press = async (agent: string) => {
  fireEvent.click(screen.getByTestId(`requested-turn-stop-${agent}`));
  await act(async () => { fireEvent.click(screen.getByTestId('confirm-ok')); });
};
const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

beforeEach(() => { vi.useFakeTimers(); vi.setSystemTime(now); stop.mockReset(); stop.mockResolvedValue({ ok: true }); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe('내가 시킨 일 줄', () => {
  it('내가 시킨 턴에만 선다 — 남이 시킨 턴·내 에이전트·다른 스레드·옛 서버의 줄에는 없다', () => {
    render(ui([
      row('a'),
      row('b', { requested: undefined, canStop: undefined, sessionId: undefined }),
      row('c', { owned: true }),
      row('d', { threadRootId: 'm2' }),
    ]));
    expect(phase('a')).toBe('working');
    for (const x of ['b', 'c', 'd']) expect(phase(x)).toBeNull();
    expect(screen.getByTestId('requested-turn-a').textContent).toContain('3');
  });

  it('함께 돌면 단추 대신 까닭을 적는다', () => {
    render(ui([row('a', { canStop: false, sessionId: undefined })]));
    expect(phase('a')).toBe('mixed');
    expect(screen.queryByTestId('requested-turn-stop-a')).toBeNull();
  });

  it('확인 창의 첫 초점은 「그대로 두기」이고, 그것을 누르면 보내지 않는다', () => {
    render(ui([row('a')]));
    fireEvent.click(screen.getByTestId('requested-turn-stop-a'));
    expect(document.activeElement).toBe(screen.getByTestId('confirm-cancel'));
    fireEvent.click(screen.getByTestId('confirm-cancel'));
    expect(stop).not.toHaveBeenCalled();
    expect(phase('a')).toBe('working');
  });

  it('접수는 「멈추는 중」이고, 목록에서 사라져야 「멈췄다」 — 5초 뒤 줄이 걷힌다', async () => {
    const v = render(ui([row('a')]));
    await press('a');
    expect(stop).toHaveBeenCalledWith('s-a');
    expect(phase('a')).toBe('stopping');
    v.rerender(ui(null));
    expect(phase('a')).toBe('stopping');
    // 임대가 먼저 끝나 표지만 빠진 줄 — 턴은 아직 돈다.
    v.rerender(ui([row('a', { requested: undefined, canStop: undefined, sessionId: undefined })]));
    expect(phase('a')).toBe('stopping');
    v.rerender(ui([]));
    expect(phase('a')).toBe('stopped');
    await pass(STOP_DONE_MS);
    expect(phase('a')).toBeNull();
  });

  it('확인 창을 연 채 그 일이 끝나도 창이 남고, 누르면 「이미 끝났다」 — 나중의 다른 일 앞에 다시 뜨지 않는다', async () => {
    let answer: (e: unknown) => void = () => {};
    stop.mockImplementation(() => new Promise((_ok, no) => { answer = no; }));
    const v = render(ui([row('a')]));
    fireEvent.click(screen.getByTestId('requested-turn-stop-a'));
    v.rerender(ui([]));
    expect(phase('a')).toBeNull();
    await act(async () => { fireEvent.click(screen.getByTestId('confirm-ok')); });
    // 답이 오기 전에는 목록에 없어도 「멈췄다」고 하지 않는다.
    expect(phase('a')).toBe('stopping');
    await act(async () => { answer(new ApiError(404, 'not_found', 'x')); });
    expect(phase('a')).toBe('ended');
    await pass(STOP_DONE_MS);
    v.rerender(ui([row('b')]));
    expect(phase('b')).toBe('working');
    expect(screen.queryByTestId('confirm-ok')).toBeNull();
  });

  it('누른 뒤의 상태만 읽어 준다', async () => {
    render(ui([row('a')]));
    const live = () => screen.getByTestId('requested-turn-a').querySelector('[aria-live]')?.getAttribute('aria-live');
    expect(live()).toBe('off');
    await press('a');
    expect(live()).toBe('polite');
  });

  it('30초가 지나도 남아 있으면 [다시 멈추기]', async () => {
    render(ui([row('a')]));
    await press('a');
    await pass(STOP_LATE_MS);
    expect(phase('a')).toBe('late');
    await act(async () => { fireEvent.click(screen.getByTestId('requested-turn-again-a')); });
    expect(stop).toHaveBeenCalledTimes(2);
    expect(phase('a')).toBe('stopping');
  });

  it.each([
    [new ApiError(404, 'not_found', 'x'), 'ended', false],
    [new ApiError(409, 'no_runner', 'x'), 'offline', true],
    [new ApiError(409, 'runner_outdated', 'x'), 'outdated', false],
    [new ApiError(403, 'forbidden', 'x'), 'denied', false],
    [new TypeError('network'), 'unsent', true],
  ] as const)('실패는 코드별로 말한다 — %s → %s', async (err, want, again) => {
    stop.mockRejectedValue(err);
    render(ui([row('a')]));
    await press('a');
    expect(phase('a')).toBe(want);
    expect(screen.queryByTestId('requested-turn-again-a') !== null).toBe(again);
    await pass(STOP_LATE_MS);
    expect(phase('a')).toBe(want === 'ended' ? 'working' : want);
  });

  it('네 줄부터는 셋만 보이고 접는다', () => {
    render(ui(['a', 'b', 'c', 'd', 'e'].map((x) => row(x))));
    expect(phase('d')).toBeNull();
    fireEvent.click(screen.getByTestId('requested-turns-more'));
    expect(phase('e')).toBe('working');
  });
});

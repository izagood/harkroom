/** 다른 스레드에 남은 일을 읽는 자리 — 잠깐 못 읽어도 앞 상태를 두고, 너무 오래면 버리고, 신호에 바로 그러나 몰리지 않게 다시 읽는다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen } from '@testing-library/react';
import {
  CHANNEL_ELSEWHERE_GAP_MS, ELSEWHERE_HOLD_MS, ELSEWHERE_POLL_MS, ELSEWHERE_SIGNAL_MAX_MS, ELSEWHERE_SIGNAL_MIN_MS,
  notifyElsewhereChanged, useElsewhereRead,
} from '../src/lib/elsewhereRead';

type Ask = (id: string) => Promise<string>;
function Probe({ ask, id = 'r1', community = 'a' }: { ask: Ask | null; id?: string; community?: string }) {
  return <span data-testid="s">{useElsewhereRead(ask, `${community}/${id}`, id, CHANNEL_ELSEWHERE_GAP_MS) ?? 'none'}</span>;
}
const text = () => screen.getByTestId('s').textContent;
const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const fail = (status?: number) => Object.assign(new Error('x'), status === undefined ? {} : { status });

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe('앞 상태를 두는 시간', () => {
  it.each([undefined, 500, 503, 408, 429])('잠깐 못 읽으면(%s) 앞 상태를 두고, 마지막으로 읽은 때부터 때가 되면 버린다', async (status) => {
    let down = false;
    const ask = vi.fn(async () => { if (down) throw fail(status); return 'working'; });
    render(<Probe ask={ask} />);
    await pass(0);
    expect(text()).toBe('working');
    down = true;
    await pass(ELSEWHERE_HOLD_MS - 1);
    expect(ask.mock.calls.length).toBeGreaterThan(1);
    expect(text()).toBe('working');
    await pass(1);
    expect(text()).toBe('none');
    down = false;
    await pass(ELSEWHERE_POLL_MS);
    expect(text()).toBe('working');
  });

  it('다시 읽히면 그때부터 새로 센다', async () => {
    let down = false;
    render(<Probe ask={async () => { if (down) throw fail(500); return 'working'; }} />);
    await pass(ELSEWHERE_POLL_MS * 2);
    down = true;
    await pass(ELSEWHERE_HOLD_MS - 1);
    expect(text()).toBe('working');
    await pass(1);
    expect(text()).toBe('none');
  });

  it.each([401, 403, 404])('거절(%s)이면 바로 버린다', async (status) => {
    let down = false;
    const ask = vi.fn(async () => { if (down) throw fail(status); return 'working'; });
    render(<Probe ask={ask} />);
    await pass(0);
    down = true;
    await pass(ELSEWHERE_POLL_MS);
    expect(text()).toBe('none');
    const asked = ask.mock.calls.length;
    await pass(ELSEWHERE_POLL_MS);
    act(() => notifyElsewhereChanged('r1'));
    await pass(CHANNEL_ELSEWHERE_GAP_MS + ELSEWHERE_SIGNAL_MAX_MS);
    // 길이 없는 서버에는 폴도 신호도 다시 묻지 않는다.
    if (status === 404) expect(ask).toHaveBeenCalledTimes(asked);
    else expect(ask.mock.calls.length).toBeGreaterThan(asked);
  });

  it('끊긴 동안에도 앞 상태를 두되 때가 되면 버리고, 이어지면 바로 읽는다', async () => {
    const ask = vi.fn(async () => 'working');
    const { rerender } = render(<Probe ask={ask} />);
    await pass(0);
    rerender(<Probe ask={null} />);
    await pass(ELSEWHERE_HOLD_MS - 1);
    expect(text()).toBe('working');
    await pass(1);
    expect(text()).toBe('none');
    expect(ask).toHaveBeenCalledTimes(1);
    rerender(<Probe ask={ask} />);
    await pass(0);
    expect(text()).toBe('working');
  });

  it('다른 스레드나 다른 커뮤니티로 옮기면 앞 상태를 보이지 않는다', async () => {
    const never: Ask = () => new Promise(() => {});
    const { rerender } = render(<Probe ask={async () => 'working'} />);
    await pass(0);
    rerender(<Probe ask={never} id="r2" />);
    expect(text()).toBe('none');
    rerender(<Probe ask={never} community="b" />);
    expect(text()).toBe('none');
  });
});

describe('신호', () => {
  it('내 것의 신호에만 곧 다시 읽고, 줄지어 온 것은 한 번으로 묶는다', async () => {
    let value = 'working';
    const ask = vi.fn(async () => value);
    render(<Probe ask={ask} />);
    await pass(CHANNEL_ELSEWHERE_GAP_MS);
    value = 'waiting';
    act(() => notifyElsewhereChanged('other'));
    await pass(ELSEWHERE_SIGNAL_MAX_MS);
    expect(ask).toHaveBeenCalledTimes(1);
    act(() => { for (let i = 0; i < 5; i += 1) notifyElsewhereChanged('r1', 'c1'); });
    await pass(ELSEWHERE_SIGNAL_MIN_MS - 1);
    expect(ask).toHaveBeenCalledTimes(1);
    await pass(ELSEWHERE_SIGNAL_MAX_MS);
    expect(ask).toHaveBeenCalledTimes(2);
    expect(text()).toBe('waiting');
  });

  it('신호가 이어져도 정한 간격보다 자주 읽지 않는다', async () => {
    const ask = vi.fn(async () => 'working');
    render(<Probe ask={ask} />);
    for (let i = 0; i < 40; i += 1) { act(() => notifyElsewhereChanged('r1')); await pass(500); }
    // 20초 — 처음 한 번과 5초마다 한 번.
    expect(ask.mock.calls.length).toBeGreaterThanOrEqual(4);
    expect(ask.mock.calls.length).toBeLessThanOrEqual(5);
  });

  it('읽는 중에 온 신호는 끝난 뒤 한 번 더 읽는다', async () => {
    const answers: ((v: string) => void)[] = [];
    const ask = vi.fn(() => new Promise<string>((r) => { answers.push(r); }));
    render(<Probe ask={ask} />);
    act(() => notifyElsewhereChanged('r1'));
    await pass(CHANNEL_ELSEWHERE_GAP_MS * 2);
    expect(ask).toHaveBeenCalledTimes(1);
    answers[0]!('old');
    await pass(ELSEWHERE_SIGNAL_MAX_MS);
    expect(ask).toHaveBeenCalledTimes(2);
    answers[1]!('new');
    await pass(0);
    expect(text()).toBe('new');
  });

  it('답이 안 오는 읽기가 있어도 폴은 계속 읽고, 늦은 답은 버린다', async () => {
    const answers: ((v: string) => void)[] = [];
    render(<Probe ask={() => new Promise<string>((r) => { answers.push(r); })} />);
    await pass(ELSEWHERE_POLL_MS);
    answers[1]!('new');
    await pass(0);
    answers[0]!('old');
    await pass(0);
    expect(text()).toBe('new');
  });
});

// V9b — 끝난 작업까지 읽는 길은 되풀이하지 않는다: 스레드를 열 때·서랍이 설 때·도는 턴이 줄었을 때만.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, renderHook } from '@testing-library/react';
import { useWorkCost } from '../src/lib/useWorkCost';
import { THREAD_TURNS_POLL_MS, notifyThreadTurnsChanged } from '../src/lib/threadTurns';

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

const flush = async () => { await act(async () => { await Promise.resolve(); await Promise.resolve(); }); };

describe('useWorkCost', () => {
  it('열 때 한 번 읽고, 시간이 지나도 신호가 와도 다시 읽지 않는다', async () => {
    const ask = vi.fn(async () => []);
    const { result } = renderHook(() => useWorkCost(ask, 'root', false, 0));
    await flush();
    expect(ask).toHaveBeenCalledTimes(1);
    expect(result.current.kind).toBe('known');
    notifyThreadTurnsChanged('root');
    await act(async () => { vi.advanceTimersByTime(THREAD_TURNS_POLL_MS * 5); });
    await flush();
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it('서랍이 설 때 한 번, 도는 턴이 줄었을 때 한 번 읽는다 — 늘 때는 읽지 않는다', async () => {
    const ask = vi.fn(async () => []);
    const { rerender } = renderHook(
      ({ shown, turns }: { shown: boolean; turns: number | null }) => useWorkCost(ask, 'root', shown, turns),
      { initialProps: { shown: false, turns: 0 as number | null } },
    );
    await flush();
    rerender({ shown: true, turns: 0 });
    await flush();
    expect(ask).toHaveBeenCalledTimes(2);
    rerender({ shown: true, turns: 2 });
    await flush();
    expect(ask).toHaveBeenCalledTimes(2);
    rerender({ shown: true, turns: null });
    rerender({ shown: true, turns: 1 });
    await flush();
    expect(ask).toHaveBeenCalledTimes(3);
    rerender({ shown: true, turns: 1 });
    await flush();
    expect(ask).toHaveBeenCalledTimes(3);
  });

  it('못 읽으면 모름이고, 읽는 길이 없는 서버면 다시 묻지 않는다', async () => {
    const fail = vi.fn(async () => { throw new Error('boom'); });
    const a = renderHook(({ shown }: { shown: boolean }) => useWorkCost(fail, 'root', shown, 0), { initialProps: { shown: false } });
    await flush();
    expect(a.result.current.kind).toBe('unknown');
    a.unmount();
    const missing = vi.fn(async () => { throw Object.assign(new Error('nope'), { status: 404 }); });
    const b = renderHook(({ shown }: { shown: boolean }) => useWorkCost(missing, 'root', shown, 0), { initialProps: { shown: false } });
    await flush();
    expect(b.result.current.kind).toBe('off');
    b.rerender({ shown: true });
    await flush();
    expect(missing).toHaveBeenCalledTimes(1);
  });

  it('한 번 못 읽었다고 보이던 값을 지우지 않는다', async () => {
    let ok = true;
    const ask = vi.fn(async () => { if (!ok) throw new Error('boom'); return [{ id: 'a', state: 'done' }]; });
    const { result, rerender } = renderHook(({ shown }: { shown: boolean }) => useWorkCost(ask, 'root', shown, 0), { initialProps: { shown: false } });
    await flush();
    ok = false;
    rerender({ shown: true });
    await flush();
    expect(ask).toHaveBeenCalledTimes(2);
    expect(result.current.kind).toBe('known');
  });

  it('묻는 길이 없으면(끊김 등) 묻지 않는다', async () => {
    const { result } = renderHook(() => useWorkCost(null, 'root', true, 0));
    await flush();
    expect(result.current.kind).toBe('checking');
  });
});

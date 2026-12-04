import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import {
  PERF_SETTLE_MS, PERF_TRACE_KEY, perfCount, perfJumpFinish, perfJumpHighlighted, perfJumpStart,
} from '../src/lib/perfTrace';
import { ApiClient } from '../src/lib/api';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller } from '../src/state/controller';
import { fakeApi, fakeWsFactory, msg } from './helpers/fakeApi';

/** 링크 이동 계측(S0) — 꺼져 있으면 아무것도 남기지 않고, 켜져 있으면 센 만큼 남긴다. */
describe('perfTrace', () => {
  let info: ReturnType<typeof vi.spyOn>;
  beforeEach(() => {
    perfJumpFinish();
    localStorage.removeItem(PERF_TRACE_KEY);
    delete window.__harkroomPerf;
    info = vi.spyOn(console, 'info').mockImplementation(() => undefined);
    useAppStore.getState().reset();
  });
  afterEach(() => {
    perfJumpFinish();
    localStorage.removeItem(PERF_TRACE_KEY);
    info.mockRestore();
    vi.useRealTimers();
  });

  it('꺼져 있으면 아무것도 기록하지 않는다', () => {
    perfJumpStart();
    perfCount('api');
    perfCount('holdTopRow');
    perfJumpHighlighted();
    expect(perfJumpFinish()).toBeNull();
    expect(window.__harkroomPerf).toBeUndefined();
    expect(info).not.toHaveBeenCalled();
  });

  it('켜져 있으면 센 만큼 한 줄 JSON 으로 남기고 window 에 둔다', () => {
    vi.useFakeTimers();
    localStorage.setItem(PERF_TRACE_KEY, '1');
    perfJumpStart();
    perfCount('api');
    perfCount('api');
    perfCount('loadOlder');
    perfJumpHighlighted();
    // 강조 뒤 정착 구간에도 센다.
    perfCount('holdTopRow');
    perfCount('restoreAnchor');
    perfCount('restoreAnchor');
    vi.advanceTimersByTime(PERF_SETTLE_MS);
    const s = window.__harkroomPerf!;
    expect(s).toMatchObject({
      kind: 'openMessage', api: 2, loadOlder: 1,
      scrollFix: { holdTopRow: 1, restoreAnchor: 2, total: 3 },
    });
    expect(typeof s.highlightMs).toBe('number');
    expect(info).toHaveBeenCalledTimes(1);
    const line = String(info.mock.calls[0]![0]);
    expect(line.startsWith('[harkroom.perf] ')).toBe(true);
    expect(JSON.parse(line.slice('[harkroom.perf] '.length))).toEqual(s);
    // 마감 뒤에는 세지 않는다.
    perfCount('api');
    expect(perfJumpFinish()).toBeNull();
  });

  it('점프 밖의 요청은 세지 않고, 다음 점프가 앞의 것을 마감한다', () => {
    localStorage.setItem(PERF_TRACE_KEY, '1');
    perfCount('api');
    perfJumpStart();
    perfCount('api');
    perfJumpStart();
    expect(window.__harkroomPerf).toMatchObject({ api: 1, highlightMs: null });
    expect(perfJumpFinish()).toMatchObject({ api: 0 });
  });

  it('ApiClient 의 요청 하나가 api 하나로 세진다', async () => {
    localStorage.setItem(PERF_TRACE_KEY, '1');
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ id: 'm1' }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);
    try {
      const api = new ApiClient('http://example.com', 'tok');
      perfJumpStart();
      await api.message('m1');
      await api.message('m2');
      expect(perfJumpFinish()).toMatchObject({ api: 2 });
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('openMessage 가 강조까지의 시간을 남기고, 점프 중 loadOlder 를 센다', async () => {
    localStorage.setItem(PERF_TRACE_KEY, '1');
    const old = msg('m-old', 'c1', 3, '옛날');
    const messages = vi.fn(async (_id: string, opts?: { around?: number }) => (
      opts?.around !== undefined
        ? { messages: [msg('m-2', 'c1', 2, '앞'), old, msg('m-4', 'c1', 4, '뒤')], hasMore: true }
        : { messages: [msg('m-99', 'c1', 99, '최신')], hasMore: false }
    ));
    const c = new Controller(fakeApi({ messages, message: vi.fn(async () => old) }), fakeWsFactory().makeWs);
    await c.start();

    await c.openMessage('m-old');
    // 첫 페이지가 과거 끝이라 자동 뒤채움은 돌지 않았다 — 사람이 올린 한 번만 센다.
    useAppStore.getState().set({ hasMore: { ...useAppStore.getState().hasMore, c1: true } });
    await c.loadOlder('c1');
    const s = perfJumpFinish()!;
    expect(s.highlightMs).not.toBeNull();
    expect(s.loadOlder).toBe(1);
    expect(useAppStore.getState().highlightedMessageId).toBe('m-old');
  });

  it('꺼져 있으면 openMessage 도 아무것도 남기지 않는다', async () => {
    const here = msg('m-here', 'c1', 5, '여기');
    const messages = vi.fn(async () => ({ messages: [here], hasMore: false }));
    const c = new Controller(fakeApi({ messages, message: vi.fn(async () => here) }), fakeWsFactory().makeWs);
    await c.start();
    await c.openMessage('m-here');
    expect(perfJumpFinish()).toBeNull();
    expect(info).not.toHaveBeenCalled();
  });
});

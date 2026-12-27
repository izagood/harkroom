/** 설정 › 참여한 커뮤니티의 「응답 시간」 — 무엇을 어떻게 재고, 언제 멈추고 다시 재는가. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen } from '@testing-library/react';
import { ApiClient, DIRECT_WAIT_MS, NOT_SENT_HEADER, PROBE_TIMEOUT_MS } from '../src/lib/api';
import { REMEASURE_MS, RETRY_MS, watchResponseTime, type ResponseTime } from '../src/lib/responseTime';
import { CommunitySettings } from '../src/components/settings/CommunitySettings';
import { resetCommunityRegistry, useCommunityRegistry } from '../src/state/communities';
import type { Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';

const KEY = 'https://a.example.com';
const LOCAL = 'http://127.0.0.1:51234/abcdefghijklmnop_-12';

beforeEach(() => { vi.useFakeTimers(); usePrefsStore.getState().setLocale('ko'); });
afterEach(() => {
  cleanup();
  resetCommunityRegistry();
  usePrefsStore.getState().setLocale('system');
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

/** 부를 때마다 정해 둔 만큼 걸리는 서버. `null` 은 연결 실패, `'hang'` 은 답이 없음, `'bad'` 는 502. */
function slowFetch(...delays: (number | null | 'hang' | 'bad')[]) {
  const calls: { url: string; init: RequestInit }[] = [];
  vi.stubGlobal('fetch', (url: string, init: RequestInit) => {
    const next = calls.length < delays.length ? delays[calls.length]! : delays.at(-1)!;
    calls.push({ url, init });
    return new Promise<Response>((resolve, reject) => {
      init.signal!.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
      if (next === null) reject(new TypeError('Load failed'));
      else if (next === 'bad') resolve(new Response('', { status: 502 }));
      else if (next !== 'hang') setTimeout(() => resolve(new Response('{}')), next);
    });
  });
  return calls;
}
const watch = (api: ApiClient, connected = true) => {
  const seen: ResponseTime[] = [];
  return { seen, stop: watchResponseTime(api, connected, (s) => seen.push(s)) };
};
const pass = (ms: number) => vi.advanceTimersByTimeAsync(ms);

describe('응답 시간 재기', () => {
  it('네 번 재어 첫 값을 버리고 중앙값을 낸다. 토큰은 싣지 않는다', async () => {
    const calls = slowFetch(600, 50, 48, 200);
    const { seen, stop } = watch(new ApiClient(KEY, 'secret'));
    expect(seen).toEqual([{ state: 'measuring' }]);
    await pass(900);
    expect(seen.at(-1)).toEqual({ state: 'measured', ms: 50 });
    expect(calls.map((c) => c.url)).toEqual(Array(4).fill(`${KEY}/healthz`));
    expect(calls.every((c) => c.init.headers === undefined)).toBe(true);
    stop();
  });

  it('30초마다 한 번 더 재어 최근 세 값으로 고치고, 멈추면 더 부르지 않는다', async () => {
    const calls = slowFetch(600, 50, 50, 50, 90, 90);
    const { seen, stop } = watch(new ApiClient(KEY));
    await pass(750);
    await pass(REMEASURE_MS + 90);
    expect(calls).toHaveLength(5);
    expect(seen.at(-1)).toEqual({ state: 'measured', ms: 50 });
    await pass(REMEASURE_MS + 90);
    expect(seen.at(-1)).toEqual({ state: 'measured', ms: 90 });
    stop();
    await pass(REMEASURE_MS * 3);
    expect(calls).toHaveLength(6);
  });

  const FAILURES = [['연결 실패', null, 0], ['실패 답', 'bad', 0], ['답이 없음', 'hang', PROBE_TIMEOUT_MS]] as const;

  it.each(FAILURES)('붙어 있는데 %s 이면 몇 초 뒤 처음부터 다시 재고, 되면 실패를 보이지 않는다', async (_n, failure, wait) => {
    const calls = slowFetch(10, 10, 10, 10, failure, 600, 20, 20, 20);
    const { seen, stop } = watch(new ApiClient(KEY));
    await pass(40 + REMEASURE_MS + wait);
    expect(calls).toHaveLength(5);
    await pass(RETRY_MS + 660);
    expect(calls).toHaveLength(9);
    expect(seen).toEqual([{ state: 'measuring' }, { state: 'measured', ms: 10 }, { state: 'measured', ms: 20 }]);
    stop();
  });

  it.each(FAILURES)('붙어 있는데 %s 이 두 번 이어지면 재지 못함이다. 다음 차례에 처음부터 다시 잰다', async (_n, failure, wait) => {
    const calls = slowFetch(failure, failure, 600, 20, 20, 20);
    const { seen, stop } = watch(new ApiClient(KEY));
    await pass(wait);
    expect(seen).toEqual([{ state: 'measuring' }]);
    await pass(RETRY_MS + wait);
    expect(calls).toHaveLength(2);
    expect(seen).toEqual([{ state: 'measuring' }, { state: 'failed' }]);
    await pass(REMEASURE_MS + 660);
    expect(calls).toHaveLength(6);
    expect(seen.at(-1)).toEqual({ state: 'measured', ms: 20 });
    stop();
  });

  it('두 번 실패한 뒤에도 다음 차례에 또 한 번의 기회를 준다', async () => {
    const calls = slowFetch(null, null, null, 10);
    const { seen, stop } = watch(new ApiClient(KEY));
    await pass(RETRY_MS + REMEASURE_MS);
    expect(calls).toHaveLength(3);
    await pass(RETRY_MS + 40);
    expect(seen).toEqual([{ state: 'measuring' }, { state: 'failed' }, { state: 'measured', ms: 10 }]);
    stop();
  });

  it('다시 재기를 기다리는 사이 멈추면 더 부르지 않는다', async () => {
    const calls = slowFetch(null);
    const { stop } = watch(new ApiClient(KEY));
    await pass(1);
    stop();
    await pass(RETRY_MS + REMEASURE_MS);
    expect(calls).toHaveLength(1);
  });

  it.each([['연결 실패', null, 0], ['답이 없음', 'hang', PROBE_TIMEOUT_MS]] as const)(
    '끊겨 있고 %s 이면 기다리지 않고 닿지 않음이다', async (_n, failure, wait) => {
      const calls = slowFetch(failure);
      const { seen, stop } = watch(new ApiClient(KEY), false);
      await pass(wait);
      expect(seen).toEqual([{ state: 'measuring' }, { state: 'unreachable' }]);
      await pass(RETRY_MS);
      expect(calls).toHaveLength(1);
      stop();
    });

  it('끊겨 있어도 서버가 5xx 로 답했으면 닿지 않음이 아니라 재지 못함이다', async () => {
    slowFetch('bad');
    const { seen, stop } = watch(new ApiClient(KEY), false);
    await pass(RETRY_MS);
    expect(seen).toEqual([{ state: 'measuring' }, { state: 'failed' }]);
    stop();
  });

  it('접속 주소가 바뀌면 재던 것을 버리고 새 길로 처음부터 잰다', async () => {
    const calls = slowFetch(10, 10, 10, 10, 'hang', 5, 4, 4, 4);
    const api = new ApiClient(KEY);
    const { seen, stop } = watch(api);
    await pass(40 + REMEASURE_MS);
    expect(calls).toHaveLength(5);
    api.setLocalAccess(LOCAL);
    expect(calls[4]!.init.signal!.aborted).toBe(true);
    expect(seen.at(-1)).toEqual({ state: 'measuring' });
    await pass(20);
    expect(calls.slice(5).map((c) => c.url)).toEqual(Array(4).fill(`${LOCAL}/healthz`));
    expect(seen).toEqual([{ state: 'measuring' }, { state: 'measured', ms: 10 }, { state: 'measuring' }, { state: 'measured', ms: 4 }]);
    api.setLocalAccess(LOCAL);
    expect(calls).toHaveLength(9);
    stop();
    api.setLocalAccess(null);
    await pass(REMEASURE_MS);
    expect(calls).toHaveLength(9);
  });

  it.each([['보내지 않았다고 답함', 'not-sent', 30], ['끊김', 'cut', 30], ['답이 없음', 'hang', DIRECT_WAIT_MS + 30]] as const)(
    '앱 입구가 %s 이면 https 로 간 시간까지 잰다 — 닿지 않음이 아니다', async (_n, door, ms) => {
      const urls: string[] = [];
      vi.stubGlobal('fetch', (url: string, init: RequestInit) => new Promise<Response>((resolve, reject) => {
        urls.push(url);
        init.signal!.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
        if (url.startsWith(KEY)) setTimeout(() => resolve(new Response('{}')), 30);
        else if (door === 'not-sent') resolve(new Response(null, { status: 503, headers: { [NOT_SENT_HEADER]: '1' } }));
        else if (door === 'cut') reject(new TypeError('Load failed'));
      }));
      const api = new ApiClient(KEY);
      api.setLocalAccess(LOCAL);
      const { seen, stop } = watch(api);
      await pass(ms * 4);
      expect(seen).toEqual([{ state: 'measuring' }, { state: 'measured', ms }]);
      expect(urls.slice(0, 2)).toEqual([`${LOCAL}/healthz`, `${KEY}/healthz`]);
      stop();
    });

  it('끊겨 있고 앱 입구도 https 도 답이 없으면 닿지 않음이다', async () => {
    slowFetch('hang');
    const api = new ApiClient(KEY);
    api.setLocalAccess(LOCAL);
    const { seen, stop } = watch(api, false);
    await pass(DIRECT_WAIT_MS + PROBE_TIMEOUT_MS);
    expect(seen.at(-1)).toEqual({ state: 'unreachable' });
    stop();
  });
});

describe('참여한 커뮤니티의 줄', () => {
  function open() {
    const entry = useCommunityRegistry.getState().claimActive({
      baseUrl: KEY, accountId: 'acct-a', controller: { api: new ApiClient(KEY, 't') } as unknown as Controller,
    });
    entry.store.getState().set({ connected: true });
    const view = render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    const line = () => screen.queryByTestId(`community-response-time-${entry.id}`)?.textContent ?? null;
    return { entry, line, view };
  }

  it('재는 중 → 잰 값 → 끊기면 앞 숫자를 남기지 않는다', async () => {
    slowFetch(10, 48, 48, 48, null);
    const { entry, line } = open();
    expect(line()).toBe('응답 시간 재는 중…');
    await act(() => pass(200));
    expect(line()).toBe('응답 시간 48ms');
    act(() => entry.store.getState().set({ connected: false }));
    expect(line()).toBe('응답 시간 재는 중…');
    await act(() => pass(1));
    expect(line()).toBe('응답 시간 · 서버에 닿지 않아 재지 못했다');
  });

  it.each([
    ['ko', '응답 시간 · 재지 못했다', '응답 시간 · 서버에 닿지 않아 재지 못했다'],
    ['en', 'Response time · could not measure', 'Response time · server unreachable'],
  ] as const)('%s: 붙어 있으면 재지 못했다고, 끊기면 서버에 닿지 않는다고 적는다', async (locale, failed, unreachable) => {
    usePrefsStore.getState().setLocale(locale);
    slowFetch(null);
    const { entry, line } = open();
    await act(() => pass(RETRY_MS));
    expect(line()).toBe(failed);
    act(() => entry.store.getState().set({ connected: false }));
    await act(() => pass(1));
    expect(line()).toBe(unreachable);
  });

  it('로그인이 끊기면 줄을 숨기고 재지 않는다. 화면을 닫아도 멈춘다', async () => {
    const calls = slowFetch(10);
    const { entry, line, view } = open();
    await act(() => pass(40));
    expect(calls).toHaveLength(4);
    act(() => useCommunityRegistry.getState().setSignedOut(entry.id, true));
    expect(line()).toBeNull();
    await act(() => pass(REMEASURE_MS * 2));
    expect(calls).toHaveLength(4);
    act(() => useCommunityRegistry.getState().setSignedOut(entry.id, false));
    await act(() => pass(40));
    expect(calls).toHaveLength(8);
    view.unmount();
    await pass(REMEASURE_MS * 2);
    expect(calls).toHaveLength(8);
  });
});

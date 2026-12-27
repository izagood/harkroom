import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../src/lib/api';

/** 「내 차례」 30초 되묻기 — 바뀐 것이 없으면 본문을 받지 않고(304), 태그를 못 읽는 옛 서버에는 조건 머리를 보내지 않는다. */
const body = (n: number) => ({ items: [], truncated: false, counts: null, seenAt: `${n}` });
const ok = (n: number, etag?: string) => new Response(JSON.stringify(body(n)), { status: 200, headers: etag ? { etag } : {} });
const sent = (f: ReturnType<typeof vi.fn>, i: number) => (f.mock.calls[i]![1] as { headers: Record<string, string> }).headers['if-none-match'];

afterEach(() => vi.unstubAllGlobals());

describe('inboxTodayOpen', () => {
  it('태그를 되돌려 보내고, 304 면 들고 있던 답을 준다', async () => {
    const f = vi.fn()
      .mockResolvedValueOnce(ok(1, '"a"'))
      .mockResolvedValueOnce(new Response(null, { status: 304 }))
      .mockResolvedValueOnce(ok(2, '"b"'))
      .mockResolvedValueOnce(new Response(null, { status: 304 }));
    vi.stubGlobal('fetch', f);
    const api = new ApiClient('https://s.example.com', 't');
    expect(await api.inboxTodayOpen()).toEqual(body(1));
    expect(await api.inboxTodayOpen()).toEqual(body(1));
    expect(await api.inboxTodayOpen()).toEqual(body(2));
    expect(await api.inboxTodayOpen()).toEqual(body(2));
    expect([0, 1, 2, 3].map((i) => sent(f, i))).toEqual([undefined, '"a"', '"a"', '"b"']);
    expect(f.mock.calls[0]![0]).toBe('https://s.example.com/inbox/today/open?counts=0');
  });

  it('태그가 안 읽히는 옛 서버에는 조건 머리를 보내지 않는다', async () => {
    const f = vi.fn(async () => ok(1));
    vi.stubGlobal('fetch', f);
    const api = new ApiClient('https://s.example.com', 't');
    await api.inboxTodayOpen();
    await api.inboxTodayOpen();
    expect(sent(f, 1)).toBeUndefined();
  });

  it('실패하거나 계정이 바뀌면 태그를 버린다', async () => {
    const f = vi.fn()
      .mockResolvedValueOnce(ok(1, '"a"'))
      .mockRejectedValueOnce(new TypeError('Failed to fetch'))
      .mockResolvedValueOnce(ok(2, '"b"'))
      .mockResolvedValueOnce(ok(3, '"c"'));
    vi.stubGlobal('fetch', f);
    const api = new ApiClient('https://s.example.com', 't');
    await api.inboxTodayOpen();
    await expect(api.inboxTodayOpen()).rejects.toThrow();
    await api.inboxTodayOpen();
    api.setToken('other');
    await api.inboxTodayOpen();
    expect([1, 2, 3].map((i) => sent(f, i))).toEqual(['"a"', undefined, undefined]);
  });
});

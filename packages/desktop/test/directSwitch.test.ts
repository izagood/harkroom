/** 직접 연결(앱 입구) ↔ https 를 오갈 때 글이 사라지거나 두 번 올라가지 않는다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, DIRECT_WAIT_MS, NOT_SENT_HEADER, READ_TIMEOUT_MS } from '../src/lib/api';
import { followLocalAccess, LOCAL_ACCESS_EVENT } from '../src/lib/localAccess';
import { connectWs } from '../src/lib/ws';

const KEY = 'https://a.example.com';
const LOCAL = 'http://127.0.0.1:51234/abcdefghijklmnop_-12';

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

/** 앱 입구와 https 뒤에 같은 서버가 하나 있다. 글은 `idempotency-key` 로 한 번만 저장한다. */
function world() {
  const w = { local: 'up' as 'up' | 'not-sent' | 'cut-before' | 'cut-after', posts: [] as string[], other: [] as string[], urls: [] as string[] };
  const serve = (method: string, path: string, headers: Record<string, string>) => {
    const key = headers['idempotency-key'];
    if (method === 'POST' && key) { if (!w.posts.includes(key)) w.posts.push(key); } else if (method !== 'GET') w.other.push(`${method} ${path}`);
    return new Response(path === '/ws-ticket' ? '{"ticket":"tk"}' : '{}', { status: 200 });
  };
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit = {}) => {
    w.urls.push(url);
    const headers = init.headers as Record<string, string>;
    const method = init.method ?? 'GET';
    if (!url.startsWith(LOCAL)) return serve(method, url.slice(KEY.length), headers);
    if (w.local === 'not-sent') return new Response(null, { status: 503, headers: { [NOT_SENT_HEADER]: '1' } });
    if (w.local === 'cut-before') throw new TypeError('Load failed');
    const res = serve(method, url.slice(LOCAL.length), headers);
    if (w.local === 'cut-after') throw new TypeError('Load failed');
    return res;
  }));
  const api = new ApiClient(KEY, 't');
  api.setLocalAccess(LOCAL);
  return { w, api };
}

/** 글 보내기와 같은 꼴(`idempotency-key`)·중복을 거르지 않는 쓰기. */
type Raw = { reqWithHeaders(m: string, p: string, b?: unknown, h?: Record<string, string>): Promise<unknown>; req(m: string, p: string, b?: unknown): Promise<unknown> };

describe('요청', () => {
  it.each(['up', 'not-sent', 'cut-before', 'cut-after'] as const)('길이 %s 여도 글은 정확히 한 번 올라간다', async (local) => {
    const { w, api } = world();
    w.local = local;
    await (api as unknown as Raw).reqWithHeaders('POST', '/channels/c/messages', { body: 'x' }, { 'idempotency-key': 'k1' });
    expect(w.posts).toEqual(['k1']);
    expect(w.urls[0]!.startsWith(LOCAL)).toBe(true);
  });

  it('중복을 거르지 않는 쓰기는 보내지 않은 것이 확실할 때만 다시 보낸다', async () => {
    const { w, api } = world();
    w.local = 'not-sent';
    await (api as unknown as Raw).req('PATCH', '/x', {});
    expect(w.other).toEqual(['PATCH /x']);
    w.local = 'cut-after';
    await expect((api as unknown as Raw).req('PATCH', '/y', {})).rejects.toThrow();
    expect(w.other).toEqual(['PATCH /x', 'PATCH /y']);
  });

  it('읽기와 티켓은 끊기면 https 로 다시 받는다', async () => {
    const { w, api } = world();
    w.local = 'cut-after';
    await (api as unknown as Raw).req('GET', '/x');
    expect(await api.wsTicket()).toBe('tk');
    expect(w.urls.filter((u) => u.startsWith(KEY))).toHaveLength(2);
  });

  it('끊기지 않고 느리기만 한 길에서 읽기는 https 로 넘어간다. 글이 아닌 쓰기는 기다린다', async () => {
    vi.useFakeTimers();
    const urls: string[] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init: RequestInit) => {
      urls.push(url);
      if (!url.startsWith(LOCAL)) return Promise.resolve(new Response('{"ok":1}', { status: 200 }));
      return new Promise((_, no) => { init.signal!.addEventListener('abort', () => no(new DOMException('x', 'AbortError'))); });
    }));
    const api = new ApiClient(KEY, 't');
    api.setLocalAccess(LOCAL);
    const read = (api as unknown as Raw).req('GET', '/x');
    void (api as unknown as Raw).req('PATCH', '/y', {});
    await vi.advanceTimersByTimeAsync(DIRECT_WAIT_MS);
    expect(await read).toEqual({ ok: 1 });
    await vi.advanceTimersByTimeAsync(READ_TIMEOUT_MS);
    expect(urls).toEqual([`${LOCAL}/x`, `${LOCAL}/y`, `${KEY}/x`]);
  });

  it('직접 연결이 받지 않는 라우트는 https 로 간다. 다른 403 은 그대로다', async () => {
    const { api } = world();
    const answer = (code: string) => vi.fn(async (url: string) => (url.startsWith(LOCAL)
      ? new Response(JSON.stringify({ error: { code, message: 'no' } }), { status: 403 })
      : new Response('{"ok":1}', { status: 200 })));
    vi.stubGlobal('fetch', answer('direct_not_allowed'));
    expect(await (api as unknown as Raw).req('POST', '/auth/x', {})).toEqual({ ok: 1 });
    vi.stubGlobal('fetch', answer('forbidden'));
    await expect((api as unknown as Raw).req('GET', '/x')).rejects.toBeInstanceOf(ApiError);
  });
});

class Sock {
  static all: Sock[] = [];
  static readonly OPEN = 1;
  readyState = 0;
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  onclose: ((e?: { code?: number }) => void) | null = null;
  constructor(public url: string) { Sock.all.push(this); }
  open(): void { this.readyState = 1; this.onopen?.(); }
  say(n: number): void { this.onmessage?.({ data: JSON.stringify({ type: 'message.created', n }) }); }
  close(): void { this.readyState = 3; this.onclose?.({ code: 1006 }); }
}

describe('이벤트 소켓', () => {
  beforeEach(() => { Sock.all = []; vi.stubGlobal('WebSocket', Sock); vi.useFakeTimers(); });
  const settle = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

  async function linked() {
    let at = KEY;
    const got: number[] = [];
    const log: string[] = [];
    const h = connectWs(() => at, async () => 'tk', {
      onEvent: (e) => { got.push((e as unknown as { n: number }).n); }, onOpen: () => { log.push('open'); }, onDown: () => { log.push('down'); },
    });
    await settle();
    Sock.all[0]!.open();
    return { h, got, log, go: (url: string) => { at = url; h.reroute!(); } };
  }

  it('새 소켓이 열린 뒤에 갈아탄다 — 끊김도, 빠지거나 두 번 온 이벤트도 없다', async () => {
    const { h, got, log, go } = await linked();
    const old = Sock.all[0]!;
    old.say(1);
    go(LOCAL);
    await settle();
    const next = Sock.all[1]!;
    expect(next.url).toBe(`${LOCAL.replace('http', 'ws')}/ws?ticket=tk`);
    old.say(2);
    next.open();
    expect(old.readyState).toBe(3);
    next.say(2);
    next.say(3);
    expect(got).toEqual([1, 2, 3]);
    expect(log).toEqual(['open', 'open']);
    h.close();
  });

  it('새 소켓이 안 열리면 있던 것을 그대로 쓴다', async () => {
    const { h, got, log, go } = await linked();
    go(LOCAL);
    await settle(10_100);
    expect(Sock.all[1]!.readyState).toBe(3);
    Sock.all[0]!.say(1);
    expect(got).toEqual([1]);
    expect(log).toEqual(['open']);
    h.close();
  });

  it('여는 사이 주소가 거둬지면 갈아타지 않는다', async () => {
    const { h, log, go } = await linked();
    go(LOCAL);
    await settle();
    go(KEY);
    Sock.all[1]!.open();
    expect(Sock.all[0]!.readyState).toBe(1);
    expect(log).toEqual(['open']);
    h.close();
  });

  it('직접 길이 죽으면 바로 https 로 다시 붙는다(Wi-Fi → 핫스팟)', async () => {
    const { h, log, go } = await linked();
    go(LOCAL);
    await settle();
    Sock.all[1]!.open();
    go(KEY);
    Sock.all[1]!.close();
    await settle(150);
    expect(Sock.all.at(-1)!.url).toBe('wss://a.example.com/ws?ticket=tk');
    Sock.all.at(-1)!.open();
    expect(log).toEqual(['open', 'open', 'down', 'open']);
    h.close();
  });
});

describe('주소를 듣는다', () => {
  it('다른 커뮤니티의 주소는 버리고, 끊기면 null 을 준다', async () => {
    let fire: (e: unknown) => void = () => undefined;
    const invoke = vi.fn(async (cmd: string) => (cmd === 'operator_local_access' ? LOCAL : 1));
    vi.stubGlobal('__TAURI_INTERNALS__', { invoke, transformCallback: (cb: typeof fire) => { fire = cb; return 7; } });
    const got: (string | null)[] = [];
    const off = await followLocalAccess(`${KEY}/`, (u) => got.push(u));
    expect(invoke).toHaveBeenCalledWith('plugin:event|listen', { event: LOCAL_ACCESS_EVENT, target: { kind: 'Any' }, handler: 7 });
    fire({ payload: { baseUrl: 'https://b.example.com', url: LOCAL } });
    fire({ payload: { baseUrl: KEY, url: null } });
    expect(got).toEqual([LOCAL, null]);
    off();
    fire({ payload: { baseUrl: KEY, url: LOCAL } });
    expect(got).toHaveLength(2);
  });
});

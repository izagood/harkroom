/** 커뮤니티 열쇠(`baseUrl`)와 접속 주소(`accessUrl`)는 따로다. */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../src/lib/api';
import { connectWs } from '../src/lib/ws';

const KEY = 'https://a.example.com';
const LOCAL = 'http://127.0.0.1:51234/abcdefghijklmnop_-12';

afterEach(() => vi.unstubAllGlobals());

function stubFetch() {
  const fn = vi.fn(async () => new Response('{"channels":[]}', { status: 200 }));
  vi.stubGlobal('fetch', fn);
  return () => (fn.mock.calls as unknown as [string][]).map(([u]) => u);
}

describe('접속 주소', () => {
  it('정하지 않으면 요청은 지금처럼 baseUrl 로 간다', async () => {
    const urls = stubFetch();
    const api = new ApiClient(`${KEY}/`, 't');
    await api.channels();
    await api.fetchAttachment('a1');
    expect(urls()).toEqual([`${KEY}/channels`, `${KEY}/attachments/a1`]);
    expect(api.accessUrl).toBe(KEY);
  });

  it('바꿔도 커뮤니티 열쇠와 화면에 남는 주소는 그대로이고, null 이면 돌아온다', async () => {
    const urls = stubFetch();
    const api = new ApiClient(KEY, 't');
    api.setLocalAccess(LOCAL);
    await api.channels();
    await api.fetchAttachment('a1');
    await api.fetchAvatar('u1');
    expect(urls()).toEqual([`${LOCAL}/channels`, `${LOCAL}/attachments/a1`, `${LOCAL}/accounts/u1/avatar`]);
    expect(api.baseUrl).toBe(KEY);
    expect(api.previewUrl('/p?sig=1')).toBe(`${KEY}/p?sig=1`);
    api.setLocalAccess(null);
    await api.channels();
    expect(urls().at(-1)).toBe(`${KEY}/channels`);
  });

  it.each([
    'http://127.0.0.1:51234',
    'http://127.0.0.1:0/abcdefghijklmnop',
    'http://127.0.0.1:70000/abcdefghijklmnop',
    'http://127.0.0.1:51234/short',
    'http://127.0.0.1:51234/abcdefghijklmnop/../x',
    'http://127.0.0.1.example.com:80/abcdefghijklmnop',
    'http://127.0.0.1:80@example.com/abcdefghijklmnop',
    'https://example.com/abcdefghijklmnop',
    'http://localhost:51234/abcdefghijklmnop',
  ])('이 기계 안의 주소가 아니면 거절한다: %s', (url) => {
    const api = new ApiClient(KEY, 't');
    expect(() => api.setLocalAccess(url)).toThrow();
    expect(api.accessUrl).toBe(KEY);
  });

  it('소켓은 붙을 때마다 접속 주소를 다시 묻는다', async () => {
    const opened: string[] = [];
    class FakeSocket {
      onclose: ((e: { code: number }) => void) | null = null;
      constructor(url: string) { opened.push(url); sockets.push(this); }
      close(): void { /* 시험용 */ }
    }
    const sockets: FakeSocket[] = [];
    vi.stubGlobal('WebSocket', FakeSocket);
    const api = new ApiClient(KEY, 't');
    const h = connectWs(() => api.accessUrl, async () => 'tk', { onEvent: () => {}, onOpen: () => {}, onDown: () => {} });
    await vi.waitFor(() => expect(opened).toHaveLength(1));
    api.setLocalAccess(LOCAL);
    sockets[0]!.onclose?.({ code: 1006 });
    await vi.waitFor(() => expect(opened).toHaveLength(2), { timeout: 3000 });
    h.close();
    expect(opened).toEqual(['wss://a.example.com/ws?ticket=tk', `${LOCAL.replace('http', 'ws')}/ws?ticket=tk`]);
  });
});

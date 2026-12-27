/**
 * 앱 입구 — 오퍼레이터가 서버와 직접 이어졌을 때 앱(Rust)이 알려 주는 `127.0.0.1` 주소를 따라간다.
 *
 * 주소가 서면 요청이 그리로 가고, `null` 이면 https 로 돌아간다. 오퍼레이터가 꺼지거나 죽으면 Rust 가 접속이 끊긴 그 자리에서
 * `null` 을 올린다. **주소에는 열쇠가 들어 있다 — 로그·저장·화면에 내지 않는다.**
 */
export const LOCAL_ACCESS_EVENT = 'harkroom://local-access';

interface TauriInternals {
  invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  transformCallback?: (cb: (payload: unknown) => void) => number;
}

const bare = (url: string) => url.replace(/\/+$/, '');

/** `baseUrl` 커뮤니티의 주소를 듣는다. Tauri 가 아니면 아무것도 하지 않는다. 돌려주는 함수로 그만 듣는다. */
export async function followLocalAccess(baseUrl: string, cb: (url: string | null) => void): Promise<() => void> {
  const api = (globalThis as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__;
  if (typeof api?.invoke !== 'function' || typeof api.transformCallback !== 'function') return () => undefined;
  const { invoke } = api;
  let off = false;
  let heard = false;
  const handler = api.transformCallback((e) => {
    const p = (e as { payload?: { baseUrl?: unknown; url?: unknown } } | null)?.payload;
    if (off || typeof p?.baseUrl !== 'string' || bare(p.baseUrl) !== bare(baseUrl)) return;
    heard = true;
    cb(typeof p.url === 'string' ? p.url : null);
  });
  const eventId = await invoke('plugin:event|listen', { event: LOCAL_ACCESS_EVENT, target: { kind: 'Any' }, handler });
  // 듣기 전에 선 주소. 묻는 사이 이벤트가 왔으면 그것이 더 새롭다.
  const now = await invoke('operator_local_access', { community: baseUrl }).catch(() => null);
  if (!off && !heard && typeof now === 'string') cb(now);
  return () => {
    off = true;
    void invoke('plugin:event|unlisten', { event: LOCAL_ACCESS_EVENT, eventId });
  };
}

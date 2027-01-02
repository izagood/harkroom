import { useCallback, useEffect, useReducer } from 'react';
import { compareRelease } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { ApiError, type ApiClient, type DecideCheck } from '../lib/api';

/** `GET /agents/:id/decide-check` 가 서버에 들어간 릴리스(P1 #1662). 그 앞 서버에는 묻지 않는다 — 지금처럼 소유자만 정하는 꼴이다. */
export const DECIDE_CHECK_SINCE = '0.4.315';

/** 앱으로 돌아왔을 때 이만큼 지난 답만 다시 묻는다. */
const STALE_MS = 5_000;

/** `none` 은 물을 것이 없거나(옛 서버·원본을 못 읽은 거울) 서버에 이 길이 없는 것이다. */
export type DecideState = {
  state: 'none' | 'loading' | 'failed' | 'ready';
  check: DecideCheck | null;
  /** 답이 있고, 누름이 거절된 뒤라면 그 뒤에 새로 받은 것이다. */
  fresh: boolean;
  /** 누름이 거절된 뒤나 사람이 눌러 다시 묻고 그 답을 준다. 못 받으면 null 이고 앞 답도 버린다. */
  recheck: () => Promise<DecideCheck | null>;
};

type Entry = { state: DecideState['state']; check: DecideCheck | null; asked: number; at: number; /** 앞 답이 거절로 틀린 것이 됐다 — 새 답을 받을 때까지 믿지 않는다. */ doubt: boolean; rev: unknown; subs: Set<() => void> };

/**
 * 끝난 카드는 (에이전트, 채널)마다 한 번 묻는다. 열린 카드는 요청 id 를 붙여 카드마다 묻는다 — 누가 시킨 일인지에 따라 답이 갈린다.
 * 커뮤니티마다 ApiClient 가 따로라 그 객체에 묶는다. 같은 카드를 그리는 자리들은 한 답을 같이 본다.
 */
const cache = new WeakMap<ApiClient, Map<string, Entry>>();

function entryOf(api: ApiClient, key: string): Entry {
  let byKey = cache.get(api);
  if (!byKey) { byKey = new Map(); cache.set(api, byKey); }
  let e = byKey.get(key);
  if (!e) { e = { state: 'loading', check: null, asked: 0, at: 0, doubt: false, rev: undefined, subs: new Set() }; byKey.set(key, e); }
  return e;
}

/**
 * 다시 묻는 동안은 앞 답을 둔다. 늦게 온 옛 답은 버린다.
 * 뒤에서 다시 묻다(앱으로 돌아옴·카드 바뀜) 실패하면 앞 답을 그대로 둔다 — 판정은 누를 때 서버가 한다.
 */
async function read(api: ApiClient, e: Entry, agentId: string, channelId: string, requestId: string | null): Promise<DecideCheck | null> {
  const n = ++e.asked;
  if (e.state === 'failed') { e.state = 'loading'; e.subs.forEach((f) => f()); }
  let state: DecideState['state'] = 'ready';
  let check: DecideCheck | null = null;
  try {
    check = await (requestId ? api.decideCheck(agentId, channelId, requestId) : api.decideCheck(agentId, channelId));
  } catch (err) {
    state = err instanceof ApiError && err.status === 404 ? 'none' : 'failed';
  }
  if (n === e.asked) {
    if (state !== 'failed') e.doubt = false;
    if (state !== 'failed' || e.doubt || !e.check) { e.state = state; e.check = check; }
    e.at = Date.now();
    e.subs.forEach((f) => f());
  }
  return check;
}

/** 시험에서 캐시를 비운다. */
export function resetDecideCheckCache(api: ApiClient): void {
  cache.delete(api);
}

/**
 * 이 사람이 이 카드를 정할 수 있나(designer 시안 v2 ②·③). 버튼은 화면의 힌트일 뿐이고 판정은 누를 때 서버가 다시 한다.
 * `requestId` 는 열린 카드에만 준다. 그때는 카드가 바뀌거나(`rev`) 앱으로 돌아오면 다시 묻는다.
 */
export function useDecideCheck(agentId: string | null, channelId: string | null, requestId: string | null = null, rev?: unknown): DecideState {
  const serverVersion = useActiveStore((s) => s.serverVersion?.version ?? null);
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const supported = serverVersion !== null && (compareRelease(serverVersion, DECIDE_CHECK_SINCE) ?? -1) >= 0;
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const key = supported && agentId && channelId && meId ? `${meId}:${agentId}:${channelId}:${requestId ?? ''}` : null;
  useEffect(() => {
    if (!key || !agentId || !channelId) return;
    const { api } = getController();
    const e = entryOf(api, key);
    e.subs.add(redraw);
    if (e.asked === 0 || e.state === 'failed' || (requestId && e.rev !== rev)) {
      e.rev = rev;
      void read(api, e, agentId, channelId, requestId);
    }
    const back = () => {
      if (document.visibilityState !== 'hidden' && e.at > 0 && Date.now() - e.at > STALE_MS) {
        e.at = Date.now();
        void read(api, e, agentId, channelId, requestId);
      }
    };
    if (requestId) window.addEventListener('focus', back);
    return () => { e.subs.delete(redraw); window.removeEventListener('focus', back); };
  }, [key, agentId, channelId, requestId, rev]);
  const recheck = useCallback(async () => {
    if (!key || !agentId || !channelId) return null;
    const { api } = getController();
    const e = entryOf(api, key);
    e.doubt = true;
    return read(api, e, agentId, channelId, requestId);
  }, [key, agentId, channelId, requestId]);
  if (!key) return { state: 'none', check: null, fresh: false, recheck };
  const e = entryOf(getController().api, key);
  return { state: e.state, check: e.check, fresh: !!e.check && !e.doubt, recheck };
}

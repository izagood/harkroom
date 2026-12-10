import { useEffect, useSyncExternalStore } from 'react';
import { REF_PREVIEW_MAX_IDS, type AttachmentMeta, type MessagePreview } from '@harkroom/shared';
import { getController } from '../state/controller';
import { sessionPrefix, sessionScopedKey } from './sessionKey';
import { onSessionEnd } from './sessionEnd';

/**
 * 앱 안 링크 칩(글·첨부)의 요약 캐시 — 소유자 결정 2026-12-10(P2).
 *
 * - **키**: 세션(`sessionScopedKey`) + 종류 + id. 다른 커뮤니티의 답을 빌려 쓰지 않는다.
 * - **묶음**: 한 틱(마이크로태스크) 동안 모인 id 를 `REF_PREVIEW_MAX_IDS` 개씩 한 번에 묻는다. 묻는 중인 id 는 다시 묻지 않는다.
 * - **비움**: 실시간 `message.updated`·`message.deleted` 가 오면 그 id 하나만 비운다(`evictRefPreview`). 세션이 끝나면 그 세션 것을 다 비운다.
 * - **옛 서버(404)**: 그 세션은 `unsupported` 로 적고 다시 묻지 않는다 — 칩은 지금처럼 맨 링크로 그린다.
 * - **그 밖의 실패**: `failed` 로 적는다(칩이 「불러오지 못함」을 그린다). 그 id 가 비워지면 다시 묻는다.
 * - **3초**: 답이 `REF_PREVIEW_TIMEOUT_MS` 안에 안 오면 그 묶음을 `failed` 로 적는다(시안 규칙 8). 늦게 온 답은 버린다.
 *   다시 연결되면(`retryFailedRefPreviews`) `failed` 만 비워 보고 있는 칩이 다시 묻는다.
 * - **늦은 답**: 묶음마다 표(`ticket`)를 쥐고 보낸다. 답이 왔을 때 그 키의 표가 바뀌었으면(세션 끝·계정 바뀜·3초 지남) 버린다.
 *   그래야 끝난 세션의 키로 `entries` 에 다시 들어가 앱을 끌 때까지 남는 일이 없다(#3102 security r1).
 */
export const REF_PREVIEW_TIMEOUT_MS = 3000;
export type RefKind = 'message' | 'attachment';
export type RefEntry<T> = T | { id: string; state: 'unsupported' } | { id: string; state: 'failed' };
export type MessageRefEntry = RefEntry<MessagePreview>;
export type AttachmentRefEntry = RefEntry<AttachmentMeta>;

const entries = new Map<string, MessageRefEntry | AttachmentRefEntry>();
/** 묻는 중인 키 → 그 묶음의 표. 표가 같을 때만 답을 적는다. */
const inFlight = new Map<string, object>();
const unsupported = new Set<string>();
const queues: Record<RefKind, Map<string, string>> = { message: new Map(), attachment: new Map() };
let scheduled: Record<RefKind, boolean> = { message: false, attachment: false };
const listeners = new Set<() => void>();
let version = 0;

function notify(): void {
  version++;
  for (const fn of listeners) fn();
}

const keyOf = (kind: RefKind, id: string) => sessionScopedKey(`${kind}:${id}`);

function dropPrefix(prefix: string): void {
  for (const key of [...entries.keys()]) if (key.startsWith(prefix)) entries.delete(key);
  for (const key of [...unsupported]) if (key.startsWith(prefix)) unsupported.delete(key);
  // 묻는 중인 표를 거둔다 — 늦게 온 답이 비운 자리에 다시 들어가지 않는다.
  for (const key of [...inFlight.keys()]) if (key.startsWith(prefix)) inFlight.delete(key);
  for (const q of Object.values(queues)) for (const key of [...q.keys()]) if (key.startsWith(prefix)) q.delete(key);
}

onSessionEnd((n) => {
  dropPrefix(sessionPrefix(n));
  notify();
});

/** 지금 세션의 것을 다 비운다 — 같은 세션에서 내 계정이 바뀌었을 때(`Controller.refreshMe`). 앞 계정이 보던 발췌를 남기지 않는다. */
export function clearRefPreviewsForSession(): void {
  const probe = sessionScopedKey('');
  if (probe === null) return;
  dropPrefix(probe);
  notify();
}

/** 다시 연결됐다 — 지금 세션의 `failed` 만 비운다. 보고 있는 칩은 다시 묻는다(n1). */
export function retryFailedRefPreviews(): void {
  const prefix = sessionScopedKey('');
  if (prefix === null) return;
  let hit = false;
  for (const [key, entry] of [...entries]) {
    if (key.startsWith(prefix) && entry.state === 'failed') { entries.delete(key); hit = true; }
  }
  if (hit) notify();
}

export function peekRefPreview(kind: 'message', id: string): MessageRefEntry | undefined;
export function peekRefPreview(kind: 'attachment', id: string): AttachmentRefEntry | undefined;
export function peekRefPreview(kind: RefKind, id: string): MessageRefEntry | AttachmentRefEntry | undefined {
  const key = keyOf(kind, id);
  if (!key) return undefined;
  const unsupportedKey = sessionScopedKey(kind);
  if (unsupportedKey && unsupported.has(unsupportedKey)) return { id, state: 'unsupported' };
  return entries.get(key);
}

/** 요약을 묻는다(없을 때만). 한 틱 동안 모아 한 번에 보낸다. */
export function requestRefPreview(kind: RefKind, id: string): void {
  const key = keyOf(kind, id);
  if (!key || entries.has(key) || inFlight.has(key)) return;
  const unsupportedKey = sessionScopedKey(kind);
  if (unsupportedKey && unsupported.has(unsupportedKey)) return;
  queues[kind].set(key, id);
  if (scheduled[kind]) return;
  scheduled[kind] = true;
  queueMicrotask(() => { scheduled[kind] = false; void flush(kind); });
}

async function flush(kind: RefKind): Promise<void> {
  const queue = queues[kind];
  const batch = [...queue.entries()];
  queue.clear();
  if (batch.length === 0) return;
  let api: { messagePreviews?: (ids: string[]) => Promise<{ previews: MessagePreview[] }>; attachmentMeta?: (ids: string[]) => Promise<{ attachments: AttachmentMeta[] }> };
  try { api = getController().api as typeof api; } catch { return; }
  const unsupportedKey = sessionScopedKey(kind);
  // 이 표면을 모르는 클라이언트(시험의 가짜 컨트롤러 등) — 옛 서버와 같이 맨 링크로 물러난다.
  if (typeof (kind === 'message' ? api?.messagePreviews : api?.attachmentMeta) !== 'function') {
    if (unsupportedKey) unsupported.add(unsupportedKey);
    notify();
    return;
  }
  for (let i = 0; i < batch.length; i += REF_PREVIEW_MAX_IDS) {
    const chunk = batch.slice(i, i + REF_PREVIEW_MAX_IDS);
    const ticket = {};
    for (const [key] of chunk) inFlight.set(key, ticket);
    /** 이 묶음의 표를 아직 쥔 키만 — 세션이 끝났거나 3초가 지났으면 빠진다. */
    const mine = () => chunk.filter(([key]) => inFlight.get(key) === ticket);
    const ids = chunk.map(([, id]) => id);
    let timer: ReturnType<typeof setTimeout> | undefined;
    const timeout = new Promise<'timeout'>((resolve) => { timer = setTimeout(() => resolve('timeout'), REF_PREVIEW_TIMEOUT_MS); });
    try {
      const call: Promise<(MessagePreview | AttachmentMeta)[]> = kind === 'message'
        ? api.messagePreviews!(ids).then((r) => r.previews)
        : api.attachmentMeta!(ids).then((r) => r.attachments);
      // 3초가 지나면 이 묶음은 실패로 적고 표를 거둔다. 늦게 온 답은 표가 없어 버려진다.
      call.catch(() => {});
      const rows = await Promise.race([call, timeout]);
      if (rows === 'timeout') {
        for (const [key, id] of mine()) entries.set(key, { id, state: 'failed' });
      } else {
        const byId = new Map(rows.map((r) => [r.id, r]));
        for (const [key, id] of mine()) {
          const row = byId.get(id);
          entries.set(key, (row ?? { id, state: 'missing' }) as MessageRefEntry);
        }
      }
    } catch (e) {
      const live = mine();
      if ((e as { status?: unknown }).status === 404) {
        if (unsupportedKey && live.length > 0) unsupported.add(unsupportedKey);
      } else {
        for (const [key, id] of live) entries.set(key, { id, state: 'failed' });
      }
    } finally {
      clearTimeout(timer);
      for (const [key] of mine()) inFlight.delete(key);
    }
    notify();
  }
}

/** 실시간으로 바뀌거나 지워진 글 — 그 id 하나만 비운다. 보고 있는 칩은 다시 묻는다. */
export function evictRefPreview(id: string): void {
  let hit = false;
  for (const kind of ['message', 'attachment'] as const) {
    const key = keyOf(kind, id);
    if (key && entries.delete(key)) hit = true;
  }
  if (hit) notify();
}

function subscribe(fn: () => void): () => void {
  listeners.add(fn);
  return () => { listeners.delete(fn); };
}

/** 칩이 쓰는 훅 — 없으면 묻고, 답이 오면 다시 그린다. `undefined` 는 「받는 중」이다. */
export function useRefPreview(kind: 'message', id: string | null): MessageRefEntry | undefined;
export function useRefPreview(kind: 'attachment', id: string | null): AttachmentRefEntry | undefined;
export function useRefPreview(kind: RefKind, id: string | null): MessageRefEntry | AttachmentRefEntry | undefined {
  useSyncExternalStore(subscribe, () => version);
  const entry = id ? peekRefPreview(kind as 'message', id) : undefined;
  const missing = id !== null && entry === undefined;
  useEffect(() => {
    if (missing && id) requestRefPreview(kind, id);
  }, [missing, kind, id]);
  return entry;
}

/** 시험 전용 — 모듈 상태를 비운다. */
export function resetRefPreviewCacheForTest(): void {
  entries.clear(); inFlight.clear(); unsupported.clear();
  queues.message.clear(); queues.attachment.clear();
  scheduled = { message: false, attachment: false };
  notify();
}

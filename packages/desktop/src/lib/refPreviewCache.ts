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
 */
export type RefKind = 'message' | 'attachment';
export type RefEntry<T> = T | { id: string; state: 'unsupported' } | { id: string; state: 'failed' };
export type MessageRefEntry = RefEntry<MessagePreview>;
export type AttachmentRefEntry = RefEntry<AttachmentMeta>;

const entries = new Map<string, MessageRefEntry | AttachmentRefEntry>();
const inFlight = new Set<string>();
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

onSessionEnd((n) => {
  const prefix = sessionPrefix(n);
  for (const key of [...entries.keys()]) if (key.startsWith(prefix)) entries.delete(key);
  for (const key of [...unsupported]) if (key.startsWith(prefix)) unsupported.delete(key);
  notify();
});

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
    for (const [key] of chunk) inFlight.add(key);
    const ids = chunk.map(([, id]) => id);
    try {
      const rows: (MessagePreview | AttachmentMeta)[] = kind === 'message'
        ? (await api.messagePreviews!(ids)).previews
        : (await api.attachmentMeta!(ids)).attachments;
      const byId = new Map(rows.map((r) => [r.id, r]));
      for (const [key, id] of chunk) {
        const row = byId.get(id);
        entries.set(key, (row ?? { id, state: 'missing' }) as MessageRefEntry);
      }
    } catch (e) {
      if ((e as { status?: unknown }).status === 404) {
        if (unsupportedKey) unsupported.add(unsupportedKey);
      } else {
        for (const [key, id] of chunk) entries.set(key, { id, state: 'failed' });
      }
    } finally {
      for (const [key] of chunk) inFlight.delete(key);
    }
  }
  notify();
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

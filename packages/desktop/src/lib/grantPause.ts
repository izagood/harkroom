import type { PausedGrantView } from './api';

/**
 * 비밀 허락 정지 카드(서버 `core/grant_pause.rs`)의 `meta.grantPause`. 비밀 이름·채널 이름은 실리지 않는다 — 그것은 비밀 주인이 연
 * 확인 창이 따로 읽는다. 버튼을 그리는 것은 표시일 뿐이고, 누가 풀 수 있는지는 서버의 다시 승인 라우트가 정한다.
 */
export interface GrantPauseItem { agentId: string; fields: string[]; grants: { id: string; at: string }[]; owner?: { from: string | null; to: string | null } }
export interface GrantPauseMeta {
  ownerId: string; actorId: string; cause: 'definition' | 'owner' | 'line' | 'device'; token: boolean;
  firstAt: string; lastAt: string; items: GrantPauseItem[];
}

const CAUSES = new Set(['definition', 'owner', 'line', 'device']);
const str = (v: unknown): v is string => typeof v === 'string';

/** 꼴이 어긋나면 null — 그때는 서버가 쓴 본문 글이 그대로 보인다. */
export function readGrantPause(meta: Record<string, unknown>): GrantPauseMeta | null {
  const p = meta.grantPause as Record<string, unknown> | undefined;
  if (!p || typeof p !== 'object' || p.v !== 1 || !str(p.ownerId) || !str(p.actorId) || !str(p.cause) || !CAUSES.has(p.cause)
    || !str(p.firstAt) || !str(p.lastAt) || !Array.isArray(p.items)) return null;
  const items: GrantPauseItem[] = [];
  for (const raw of p.items as Record<string, unknown>[]) {
    if (!raw || !str(raw.agentId) || !Array.isArray(raw.fields) || !Array.isArray(raw.grants)) return null;
    const grants = (raw.grants as { id?: unknown; at?: unknown }[]).filter((g) => str(g?.id) && str(g?.at)) as { id: string; at: string }[];
    const o = raw.owner as { from?: unknown; to?: unknown } | undefined;
    items.push({
      agentId: raw.agentId, fields: raw.fields.filter(str), grants,
      ...(o ? { owner: { from: str(o.from) ? o.from : null, to: str(o.to) ? o.to : null } } : {}),
    });
  }
  if (items.length === 0) return null;
  return { ownerId: p.ownerId, actorId: p.actorId, cause: p.cause as GrantPauseMeta['cause'], token: p.token === true, firstAt: p.firstAt, lastAt: p.lastAt, items };
}

/** 멈춘 허락 하나가 지금 다시 허락될 수 있나. `paused` 만 확인 창에서 고를 수 있다. */
export type GrantState = 'paused' | 'off' | 'owner' | 'expired' | 'noMachine' | 'done' | 'gone';

/**
 * `at` 은 카드가 센 정지의 시각이다. 지금 시각과 다르면 그 정지는 이미 풀렸고 뒤에 **또** 멈춘 것이다 — 그것은 다른 카드의 몫이라
 * 여기서 풀지 않는다(카드가 선 뒤에 멈춘 허락을 말없이 함께 풀지 않는다).
 */
export function grantState(g: PausedGrantView | undefined, at: string, me: string | undefined): GrantState {
  if (!g || g.agentDeleted) return 'gone';
  if (g.suspendedAt !== at) return 'done';
  if (g.agentOwnerId !== me) return 'owner';
  if (g.agentDisabled) return 'off';
  if (g.secretExpired) return 'expired';
  if (g.operatorId && !g.assignedOperatorId) return 'noMachine';
  return 'paused';
}

/** 멈춘 뒤 바뀐 칸 이름 — 새것부터, 겹치지 않게. */
export function changedFieldsOf(g: Pick<PausedGrantView, 'changes'>): string[] {
  return [...new Set(g.changes.flatMap((c) => c.fields))];
}

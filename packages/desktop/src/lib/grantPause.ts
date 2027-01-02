import type { AgentDeviceView, PausedGrantView } from './api';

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
export type GrantState = 'paused' | 'off' | 'owner' | 'expired' | 'noMachine' | 'notThere' | 'signedOut' | 'done' | 'gone';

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
  if (!g.operatorId) return 'paused';
  switch (g.deviceState) {
    case 'signed_out': return 'signedOut';
    case 'unassigned': return 'noMachine';
    case 'elsewhere': return 'notThere';
    // 옛 서버는 배정만 본다.
    case undefined: return g.assignedOperatorId ? 'paused' : 'noMachine';
    // 서버가 읽지 못했으면 막지 않는다 — 누르면 서버가 다시 판정한다.
    default: return 'paused';
  }
}

/** 지금 기본 기기 — `operatorId` 는 지금 등록의 id, `name` 은 모르면 null. */
export interface DefaultDevice { operatorId: string; name: string | null }

/**
 * 에이전트의 지금 기본 기기. 기기 고르기가 켜진 서버면 주인이 정해 둔 기기이고, 꺼졌거나 없는 서버(`view` 가 null)면 배정된 기기다.
 * 정한 것이 없거나 그 기기를 목록에서 찾지 못하면 null — 틀린 기기를 말하지 않는다.
 */
export function defaultDevice(view: AgentDeviceView | null, assigned: string | null): DefaultDevice | null {
  if (!view) return assigned ? { operatorId: assigned, name: null } : null;
  const d = view.agentDevice && view.devices.find((x) => x.id === view.agentDevice!.deviceId);
  return d?.operatorId ? { operatorId: d.operatorId, name: d.name } : null;
}

/** 멈춘 뒤 **또** 바뀌었나 — 그 허락의 기록이 둘 이상이면 그렇다. 첫 기록은 멈춘 그 일이고, 시각은 정지보다 조금 늦게 남는다. */
export function changedAgain(g: Pick<PausedGrantView, 'changes'>): boolean {
  return g.changes.length > 1;
}

/** 시각 범위 「오후 6:55~6:57」. 오전·오후가 같으면 한 번만 쓴다(한국어는 뒤, 영어는 앞에서 뺀다). 같은 분이면 하나다. */
export function clockRange(locale: string, fromIso: string, toIso: string): string {
  const fmt = new Intl.DateTimeFormat(locale, { hour: 'numeric', minute: '2-digit' });
  const from = fmt.formatToParts(new Date(fromIso));
  const to = fmt.formatToParts(new Date(toIso));
  const text = (ps: Intl.DateTimeFormatPart[]) => ps.map((p) => p.value).join('');
  if (text(from) === text(to)) return text(from);
  const period = (ps: Intl.DateTimeFormatPart[]) => ps.findIndex((p) => p.type === 'dayPeriod');
  const a = period(from);
  const b = period(to);
  if (a < 0 || b < 0 || from[a]!.value !== to[b]!.value) return `${text(from)}~${text(to)}`;
  const bare = (ps: Intl.DateTimeFormatPart[], i: number) => text(ps.filter((_, n) => n !== i)).trim();
  return a === 0 ? `${text(from)}~${bare(to, b)}` : `${bare(from, a)}~${text(to)}`;
}

/** 멈춘 뒤 바뀐 칸 이름 — 새것부터, 겹치지 않게. */
export function changedFieldsOf(g: Pick<PausedGrantView, 'changes'>): string[] {
  return [...new Set(g.changes.flatMap((c) => c.fields))];
}

/** 다시 허락한 답에 적힌 기기가 허락의 기기와 다르면 그 기기 id. 지금 서버는 기기를 그대로 두지만 옛 서버는 옮길 수 있다. */
export function movedDevice(g: { operatorId: string | null }, res: { operatorId?: string | null }): string | null {
  return g.operatorId && res.operatorId && res.operatorId !== g.operatorId ? res.operatorId : null;
}

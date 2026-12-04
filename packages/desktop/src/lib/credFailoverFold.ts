import type { MessageRow } from '@harkroom/shared';

/**
 * 실행 자격 넘김 줄(`meta.credFailover`, 「↪ … → 이 턴은 …(으)로 실행」)의 접기.
 *
 * 넘긴 턴마다 한 줄이 서므로 한도가 풀릴 때까지 같은 줄이 턴 수만큼 쌓인다. 줄 사이에는 그 턴의 글이 끼어
 * 이웃 묶기(`lib/loopWake`)로는 접히지 않는다. 그래서 **같은 묶음의 마지막 줄만** 남기고 앞의 것은 숨긴다 —
 * 이 줄이 말하는 것은 「지금도 넘겨 돌고 있다」이고, 그것은 최근 글 옆에 있어야 읽힌다.
 *
 * 묶음 = 이 스레드 안에서 같은 에이전트 · 같은 까닭 · 같은 (앞 줄 → 뒷 줄). 하나라도 다르면 따로 센다.
 */
export interface CredFailoverInfo { agentId: string; reason: string; from: string; to: string }

const side = (v: unknown): string | null => {
  if (!v || typeof v !== 'object') return null;
  const { name, kind } = v as { name?: unknown; kind?: unknown };
  return typeof name === 'string' && typeof kind === 'string' ? `${kind}\u0001${name}` : null;
};

/** 넘김 줄이면 그 묶음 재료, 아니면 null. 모양이 하나라도 틀리면 접지 않는다(그대로 한 줄). */
export function credFailoverOf(message: Pick<MessageRow, 'kind' | 'meta'>): CredFailoverInfo | null {
  if (message.kind !== 'system') return null;
  const m = (message.meta as Record<string, unknown> | null | undefined)?.credFailover;
  if (!m || typeof m !== 'object') return null;
  const { kind, reason, agentId, from, to } = m as Record<string, unknown>;
  const f = side(from); const t = side(to);
  if (kind !== 'cred.failover' || typeof reason !== 'string' || typeof agentId !== 'string' || !f || !t) return null;
  return { agentId, reason, from: f, to: t };
}

export function credFailoverKey(info: CredFailoverInfo): string {
  return [info.agentId, info.reason, info.from, info.to].join('\u0000');
}

/** 묶음의 마지막 줄 자리 — 줄은 그대로 그리고 끝에 「×N · 첫 시각부터」를 단다. */
export interface CredFoldSlot {
  kind: 'credFold';
  message: MessageRow;
  /** 묶음 열쇠(펼침 상태의 이름). */
  foldKey: string;
  /** 묶음의 줄 수(이 줄 포함, 2 이상). */
  count: number;
  /** 묶음 첫 줄의 시각. */
  firstAt: string;
  open: boolean;
}

/**
 * 같은 묶음의 넘김 줄을 마지막 하나로 접는다. 펼친 묶음(`open`)과 `revealId`(강조 점프의 대상)가 숨은 줄인 묶음은
 * 숨긴 줄을 **제자리에** 그대로 둔다 — 마지막 줄의 표지만 남는다.
 *
 * 다른 묶음(진행·주고받기·목적 확인) 뒤에 도는 후처리다 — `message` 자리만 본다.
 */
export function foldCredFailovers<S extends { kind: string }>(
  slots: readonly S[],
  open: ReadonlySet<string> = new Set(),
  revealId: string | null = null,
): Array<S | CredFoldSlot> {
  const groups = new Map<string, MessageRow[]>();
  const keyOfSlot: Array<string | null> = slots.map((slot) => {
    const m = slot.kind === 'message' ? (slot as unknown as { message: MessageRow }).message : null;
    const info = m ? credFailoverOf(m) : null;
    if (!m || !info) return null;
    const k = credFailoverKey(info);
    const g = groups.get(k);
    if (g) g.push(m); else groups.set(k, [m]);
    return k;
  });
  const out: Array<S | CredFoldSlot> = [];
  slots.forEach((slot, i) => {
    const k = keyOfSlot[i];
    const g = k ? groups.get(k)! : null;
    if (!k || !g || g.length < 2) { out.push(slot); return; }
    const m = (slot as unknown as { message: MessageRow }).message;
    const last = g[g.length - 1]!;
    const isOpen = open.has(k) || (revealId !== null && revealId !== last.id && g.some((x) => x.id === revealId));
    if (m.id === last.id) {
      out.push({ kind: 'credFold', message: m, foldKey: k, count: g.length, firstAt: g[0]!.createdAt, open: isOpen });
    } else if (isOpen) {
      out.push(slot);
    }
  });
  return out;
}

/** `revealId` 가 접혀 숨은 줄이면 그 묶음 열쇠 — 강조가 풀린 뒤에도 펼쳐 두려고 부르는 쪽이 기억한다. */
export function credFoldKeyHiding(messages: readonly MessageRow[], revealId: string | null): string | null {
  if (!revealId) return null;
  const target = messages.find((m) => m.id === revealId);
  const info = target ? credFailoverOf(target) : null;
  if (!info) return null;
  const k = credFailoverKey(info);
  let lastId: string | null = null; let n = 0;
  for (const m of messages) {
    const i = credFailoverOf(m);
    if (i && credFailoverKey(i) === k) { lastId = m.id; n += 1; }
  }
  return n >= 2 && lastId !== revealId ? k : null;
}

import type { AccountView } from '@harkroom/shared';

/** 공통 지시문의 판 하나. 아직 아무도 저장하지 않았으면 판 0·빈 글이다. */
export interface SharedRevision {
  revision: number;
  body: string;
  authorId: string | null;
  authorHandle: string | null;
  authorDisplayName: string | null;
  revertedFrom: number | null;
  createdAt: string | null;
  /** 소유자가 본문을 지운 때. 지운 판은 볼 수도 되돌릴 수도 없다. */
  redactedAt: string | null;
}
/** 판 목록의 한 줄 — 본문 대신 길이만 온다. */
export type SharedRevisionRow = Omit<SharedRevision, 'body'> & { length: number };

export interface SharedInstructionsView {
  current: SharedRevision;
  maxLength: number;
  canEdit: boolean;
  canRedact: boolean;
  /** 서버가 저장과 싣기를 켰는가. 꺼져 있으면 읽기만 된다. */
  writable: boolean;
  /** 저장·되돌리기의 답에만 있다. 바뀐 것이 없어 판이 늘지 않았으면 false. */
  saved?: boolean;
}

export interface SharedAffected {
  agentId: string; handle: string; displayName: string; ownerAccountId: string | null; mine: boolean;
  receivesBefore: boolean; receivesAfter: boolean; grantsKept: number; grantsSuspended: number;
}
/** 저장 전에 보여 줄 것. `token` 을 저장 요청에 실어야 하고, 그 사이 바뀌었으면 서버가 거절한다. */
export interface SharedPreview {
  token: string; revision: number; receivers: number; agents: number;
  grantsKept: number; grantsSuspended: number; affected: SharedAffected[];
}
export type SharedChange =
  | { body: string }
  | { revision: number }
  | { receivers: { agentId: string; receive: boolean }[] };

export interface SharedReceiver {
  agentId: string; handle: string; displayName: string; ownerAccountId: string | null;
  /** 켬·끔, 아직 아무도 고르지 않았으면 null. */
  setting: boolean | null;
  /** 지금 판을 실제로 받는가. */
  receives: boolean;
}

type Me = Pick<AccountView, 'id' | 'isAdmin'> | null | undefined;

/**
 * 받기를 바꿀 수 있는가. **이 판정은 여기 한 곳뿐이다** — 받는 에이전트 고르기와 에이전트 화면의 스위치가 함께 읽는다.
 * 켜기는 에이전트 주인만 한다(글을 읽고 켠다). 관리자는 주인 없는 에이전트만 켤 수 있고, 끄기는 누구 것이든 할 수 있다.
 * 최종 판정은 서버가 한다.
 */
export function canSwitchReceive(me: Me, ownerAccountId: string | null, next: boolean): boolean {
  if (!me) return false;
  if (ownerAccountId === me.id) return true;
  return me.isAdmin && (!next || ownerAccountId === null);
}

/** 내가 새 판을 저장하면 받게 되는가 — 아직 고르지 않은 에이전트는 저장한 사람이 주인일 때 받는다. */
export function receivesAfterSave(r: SharedReceiver, me: Me): boolean {
  return r.receives || (r.setting === null && !!me && r.ownerAccountId === me.id);
}

/** 빈칸뿐인 글은 서버가 빈 글로 저장한다 — 화면도 같은 것으로 견준다. */
export const cleanBody = (s: string): string => (s.trim() === '' ? '' : s);

export interface DiffLine { kind: 'add' | 'del'; text: string }

/** 바뀐 줄만, 글의 순서대로. 고친 줄은 삭제 다음에 추가로 나온다. */
export function changedLines(before: string, after: string): DiffLine[] {
  const split = (s: string) => (s === '' ? [] : s.split('\n'));
  const a = split(before);
  const b = split(after);
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head += 1;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail += 1;
  const x = a.slice(head, a.length - tail);
  const y = b.slice(head, b.length - tail);
  const w = y.length + 1;
  // 가장 긴 공통 줄 묶음(LCS). 글 상한이 4,000자라 표는 커도 4,001 × 4,001 이다.
  const len = new Uint16Array((x.length + 1) * w);
  for (let i = x.length - 1; i >= 0; i -= 1) {
    for (let j = y.length - 1; j >= 0; j -= 1) {
      len[i * w + j] = x[i] === y[j]
        ? len[(i + 1) * w + j + 1]! + 1
        : Math.max(len[(i + 1) * w + j]!, len[i * w + j + 1]!);
    }
  }
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && x[i] === y[j]) { i += 1; j += 1; }
    else if (i < x.length && (j === y.length || len[(i + 1) * w + j]! >= len[i * w + j + 1]!)) { out.push({ kind: 'del', text: x[i]! }); i += 1; }
    else { out.push({ kind: 'add', text: y[j]! }); j += 1; }
  }
  return out;
}

/** 409 응답에 함께 온 것 — 지금 판(`current`) 또는 새 미리보기(`preview`). */
export function conflictOf(e: unknown): { current?: SharedRevision; preview?: SharedPreview } | null {
  const err = e as { status?: unknown; payload?: unknown } | null;
  if (err?.status !== 409 || typeof err.payload !== 'object' || err.payload === null) return null;
  const p = err.payload as { current?: SharedRevision; preview?: SharedPreview };
  return p.current || p.preview ? p : null;
}

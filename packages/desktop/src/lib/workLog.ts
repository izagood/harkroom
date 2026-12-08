import { readDelegationMeta, type MessageRow } from '@harkroom/shared';

/**
 * CL-9 N6 — 작업 로그 칸(일에 붙임). 서버의 작업 로그 피드(`?thread=&lane=work`, N4·N5)가 글마다 실어 주는
 * `work: {id, delegationId, planStepId}` 로 글을 **일(계획 단계·위임)마다** 묶는다. 순수 함수다.
 *
 * - 묶는 열쇠: 계획 단계(`planStepId`)가 먼저, 없으면 위임(`delegationId`), 없으면 작업 행(`id`).
 * - 일을 모르는 글(`work: null` — 이관 전 옛 글 등)은 「일 없음」 묶음 하나로 맨 끝에 둔다. 버리지 않는다.
 * - 묶음 차례는 마지막 글이 늦은 것이 위(지금 움직이는 일이 먼저 보이게), 묶음 안 글은 seq 오름차순.
 */
export interface WorkRef {
  id: string | null;
  delegationId: string | null;
  planStepId: string | null;
  /** 그 일의 담당 계정 id — 피드가 실어 줄 때만 있다(없으면 null). 머리 이름은 이 값이 먼저다(designer n5). */
  assigneeId?: string | null;
}

export type WorkLogRow = MessageRow & { work?: WorkRef | null };

export type WorkLogKey =
  | { kind: 'step'; planStepId: string }
  | { kind: 'delegation'; delegationId: string }
  | { kind: 'work'; workId: string }
  | { kind: 'none' };

export interface WorkLogGroup {
  key: string;
  ref: WorkLogKey;
  rows: WorkLogRow[];
  lastAt: string;
}

const str = (v: unknown): string | null => (typeof v === 'string' && v.length > 0 ? v : null);

/** 행의 `work` 칸을 읽는다 — 모양이 어긋나면 「모른다」(null). */
export function readWorkRef(row: { work?: unknown }): WorkRef | null {
  const w = row.work;
  if (typeof w !== 'object' || w === null) return null;
  const r = w as Record<string, unknown>;
  const ref = { id: str(r.id), delegationId: str(r.delegationId), planStepId: str(r.planStepId) };
  if (ref.id === null && ref.delegationId === null && ref.planStepId === null) return null;
  const assigneeId = str(r.assigneeId);
  return assigneeId === null ? ref : { ...ref, assigneeId };
}

export function workLogKey(row: { work?: unknown }): WorkLogKey {
  const w = readWorkRef(row);
  if (w?.planStepId) return { kind: 'step', planStepId: w.planStepId };
  if (w?.delegationId) return { kind: 'delegation', delegationId: w.delegationId };
  if (w?.id) return { kind: 'work', workId: w.id };
  return { kind: 'none' };
}

function keyString(k: WorkLogKey): string {
  switch (k.kind) {
    case 'step': return `step:${k.planStepId}`;
    case 'delegation': return `delegation:${k.delegationId}`;
    case 'work': return `work:${k.workId}`;
    case 'none': return 'none';
  }
}

export function groupWorkLog(rows: readonly WorkLogRow[], rootId: string | null): WorkLogGroup[] {
  const by = new Map<string, WorkLogGroup>();
  const sorted = [...rows].filter((r) => r.id !== rootId && r.lane === 'work').sort((a, b) => a.seq - b.seq);
  for (const r of sorted) {
    const ref = workLogKey(r);
    const key = keyString(ref);
    const g = by.get(key);
    if (g) { g.rows.push(r); g.lastAt = r.createdAt; } else by.set(key, { key, ref, rows: [r], lastAt: r.createdAt });
  }
  return [...by.values()].sort((a, b) => {
    if (a.ref.kind === 'none') return 1;
    if (b.ref.kind === 'none') return -1;
    return Date.parse(b.lastAt) - Date.parse(a.lastAt);
  });
}

/**
 * 채팅 창에 그릴 글 — 작업 로그 칸(`lane = 'work'`) 글을 뺀다. 머리는 늘 남긴다. 칸이 없는 글(`null`·옛 서버)은
 * 서버 규칙 4 「못 정하면 채팅」과 같이 채팅에 둔다(숨기지 않는 쪽).
 */
export function chatFeed<T extends { id: string; lane?: string | null }>(rows: readonly T[], rootId: string | null): T[] {
  return rows.filter((m) => m.id === rootId || m.lane !== 'work');
}

/** 묶음 머리 이름의 주인 — 계정 id 또는(위임 글이 handle 만 줄 때) handle. */
export type GroupWho = { accountId: string } | { handle: string };

/**
 * 묶음 머리에 쓸 **담당**(designer n5). 첫 글 작성자는 위임한 쪽일 수 있어 「A에게 위임」이 거꾸로 읽힌다.
 * 차례: ① 피드 `work.assigneeId` ② 묶음 안 위임 글의 받는 이(`delegation.to`) ③ 위임 글이 아닌 첫 글의 작성자. 모르면 null.
 */
export function groupAssignee(rows: readonly WorkLogRow[]): GroupWho | null {
  for (const r of rows) {
    const id = readWorkRef(r)?.assigneeId;
    if (id) return { accountId: id };
  }
  for (const r of rows) {
    const to = readDelegationMeta(r.meta)?.to.filter((h) => typeof h === 'string' && h.length > 0) ?? [];
    if (to.length > 0) return { handle: to.join(', ') };
  }
  const worker = rows.find((r) => readDelegationMeta(r.meta) === null && typeof r.authorId === 'string' && r.authorId.length > 0);
  return worker ? { accountId: worker.authorId } : null;
}

/** 글의 첫 줄(빈 줄 건너뜀)을 `max` 자에서 자른다. 받는 글은 화면 글(`displayBody`)이어야 한다 — 원문은 멘션 토큰 꼴이다. */
export function firstLineOf(text: string, max = 60): string {
  const line = text.split('\n').map((l) => l.trim()).find((l) => l.length > 0) ?? '';
  return line.length > max ? `${line.slice(0, max)}…` : line;
}

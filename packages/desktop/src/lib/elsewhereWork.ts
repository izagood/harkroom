/**
 * 이 스레드에서 시작해 **다른 스레드**에서 도는 일과, 도는 턴이 없어도 기다리는 것 — `GET /threads/{rootId}/progress` 의 답.
 *
 * 볼 수 있는지는 서버가 정한다. 못 보는 채널의 일은 `elsewhere` 참·거짓 하나로만 오고, 무엇인지는 앱도 모른다.
 * 모르는 갈래(새 서버가 더한 `kind`)는 버린다 — 틀린 말을 세우느니 말하지 않는다.
 */
export type WaitKind = 'agent' | 'checks' | 'queue' | 'merge' | 'deploy' | 'release';
export type BlockReason = 'silent' | 'failed' | 'quota' | 'checks' | 'conflict' | 'queue' | 'review' | 'merge';

export interface ElsewhereTurn {
  agentAccountId: string;
  startedAt: string | null;
  doing: string | null;
  channelId: string;
  threadRootId: string;
}

export interface ElsewhereWait {
  kind: WaitKind;
  since: string | null;
  channelId: string;
  threadRootId: string;
  /** `agent` 일 때만. */
  agentAccountId: string | null;
  title: string | null;
  /** PR 을 기다릴 때만. */
  repo: string | null;
  number: number | null;
  checksFailed: boolean;
  /** `deploy`·`release` — 거짓이면 닿았는지 아직 모른다. */
  known: boolean;
  blocked: { reason: BlockReason | null; since: string | null } | null;
}

export interface ElsewhereWork {
  turns: ElsewhereTurn[];
  waits: ElsewhereWait[];
  /** 못 보는 채널에 안 끝난 일이 있다. */
  hidden: boolean;
}

const KINDS: ReadonlySet<string> = new Set<WaitKind>(['agent', 'checks', 'queue', 'merge', 'deploy', 'release']);
const REASONS: ReadonlySet<string> = new Set<BlockReason>(['silent', 'failed', 'quota', 'checks', 'conflict', 'queue', 'review', 'merge']);

type Raw = Record<string, unknown>;
const rows = (v: unknown): Raw[] => (Array.isArray(v) ? v.filter((x): x is Raw => typeof x === 'object' && x !== null) : []);
const text = (v: unknown): string | null => (typeof v === 'string' && v.length > 0 ? v : null);

export function readElsewhereWork(raw: unknown): ElsewhereWork {
  const r = (typeof raw === 'object' && raw !== null ? raw : {}) as Raw;
  const turns = rows(r.turns).flatMap((x): ElsewhereTurn[] => {
    const agentAccountId = text(x.agentAccountId);
    const threadRootId = text(x.threadRootId);
    const channelId = text(x.channelId);
    return agentAccountId && threadRootId && channelId ? [{ agentAccountId, channelId, threadRootId, startedAt: text(x.startedAt), doing: text(x.doing) }] : [];
  });
  const waits = rows(r.waits).flatMap((x): ElsewhereWait[] => {
    const threadRootId = text(x.threadRootId);
    const channelId = text(x.channelId);
    if (!threadRootId || !channelId || typeof x.kind !== 'string' || !KINDS.has(x.kind)) return [];
    const b = typeof x.blocked === 'object' && x.blocked !== null ? (x.blocked as Raw) : null;
    // 담당에서 막혔으면 까닭이, PR 에서 막혔으면 단계가 곧 까닭이다.
    const reason = b ? text(b.why) ?? text(b.stage) : null;
    return [{
      kind: x.kind as WaitKind,
      since: text(x.since),
      channelId,
      threadRootId,
      agentAccountId: text(x.agentAccountId),
      title: text(x.title),
      repo: text(x.repo),
      number: typeof x.number === 'number' ? x.number : null,
      checksFailed: x.checks === 'failed',
      known: x.known !== false,
      blocked: b ? { reason: reason && REASONS.has(reason) ? (reason as BlockReason) : null, since: text(b.since) } : null,
    }];
  });
  return { turns, waits, hidden: r.elsewhere === true };
}

/** 설 줄의 차례 — 막힌 것, 도는 것, 기다리는 것, 못 보는 채널. 접혀도 막힌 것이 먼저 보인다. 같은 갈래 안은 서버가 준 차례(오래된 것이 위)다. */
export type ElsewhereLine =
  | { kind: 'turn'; turn: ElsewhereTurn }
  | { kind: 'wait'; wait: ElsewhereWait }
  | { kind: 'hidden' };

export type ElsewhereState = 'stuck' | 'working' | 'waiting';

/** 머리 칩이 말할 상태 하나 — 줄의 차례와 같다. 남은 일이 없으면 `null`. */
export function elsewhereState(work: ElsewhereWork): ElsewhereState | null {
  if (work.waits.some((w) => w.blocked)) return 'stuck';
  if (work.turns.length > 0) return 'working';
  return work.waits.length > 0 || work.hidden ? 'waiting' : null;
}

export function elsewhereLines(work: ElsewhereWork): ElsewhereLine[] {
  const wait = (w: ElsewhereWait): ElsewhereLine => ({ kind: 'wait', wait: w });
  // 같은 작업 스레드의 PR 줄이 있으면 쉬는 담당 줄은 같은 일을 두 번 말한다 — 막힌 담당만 남긴다.
  const withPr = new Set(work.waits.filter((w) => w.kind !== 'agent').map((w) => w.threadRootId));
  return [
    ...work.waits.filter((w) => w.blocked).map(wait),
    ...work.turns.map((turn): ElsewhereLine => ({ kind: 'turn', turn })),
    ...work.waits.filter((w) => !w.blocked && !(w.kind === 'agent' && withPr.has(w.threadRootId))).map(wait),
    ...(work.hidden ? [{ kind: 'hidden' } as const] : []),
  ];
}

export type ElsewhereStates = Readonly<Record<string, ElsewhereState>>;

const STATES: ReadonlySet<unknown> = new Set<ElsewhereState>(['stuck', 'working', 'waiting']);

/** `GET /channels/{channelId}/progress` 의 답 — 스레드 머리마다 상태 하나. 모르는 상태는 버린다. */
export function readElsewhereStates(raw: unknown): ElsewhereStates {
  const threads = (raw as { threads?: unknown } | null)?.threads;
  if (typeof threads !== 'object' || threads === null) return {};
  return Object.fromEntries(Object.entries(threads).filter((e): e is [string, ElsewhereState] => STATES.has(e[1])));
}

/**
 * 목록이 말할 상태 — 이 스레드의 상태에 다른 스레드에 남은 일을 얹는다. 차례는 머리 칩(`headChip`)과 같다:
 * 내 차례 → 막힘 → 일하는 중 → 기다림 → 끝남. 얹을 것이 없으면 `null` 이다.
 */
export function overriddenBy(own: 'my-turn' | 'stuck' | 'running' | 'received' | 'waiting' | 'done' | 'stopped', elsewhere: ElsewhereState | undefined): 'stuck' | 'running' | 'waiting' | null {
  if (!elsewhere || own === 'my-turn' || own === 'stuck') return null;
  if (elsewhere === 'stuck') return 'stuck';
  if (own === 'running' || own === 'received') return null;
  if (elsewhere === 'working') return 'running';
  return own === 'waiting' ? null : 'waiting';
}

import { useCallback, useSyncExternalStore } from 'react';
import type { CollabFileChange, CollabOp, CollabProposal, CollabProposalsView, CollabRepoView } from '@harkroom/shared';
import { useCommunityRegistry } from '../state/communities';
import type { Controller } from '../state/controller';
import { ApiError } from './api';
import { errorTextNow } from './errorText';
import { sessionNumber } from './sessionEnd';
import { clean } from './systemText';

/**
 * 「변경 제안」 화면이 볼 것을 서버에 물어 오는 자리(`GET /collab/proposals`, `docs/hub-seat.md` 0단계).
 *
 * `known` 은 물어서 받은 답이고 `unknown` 은 **물었지만 답을 못 받은** 것이다. 둘을 같은 모양으로 그리면
 * 「제안 없음」이 서고, 사람은 아무도 일하지 않는 줄 안다. `checking` 은 첫 답 전이다.
 *
 * 폴러는 **세션(커뮤니티의 로그인 하나)마다 하나**다. 답은 물은 세션의 화면에만 선다 — 커뮤니티나 계정을
 * 바꾸면 앞 목록 대신 `checking` 이 서고 바로 다시 묻는다. 보는 화면이 없어지면 답을 버리고, 늦게 온 답도 버린다.
 *
 * 주기가 긴(20초) 까닭: 제안은 사람이 승인할 때까지 머무는 것이고, 이 요청은 저장소마다 avcs 를 한 번씩 두드린다.
 */
export type CollabSnapshot =
  | { kind: 'checking' }
  | {
    kind: 'known'; view: CollabProposalsView;
    /** 이 답을 받은 때(이 기기 시계). */
    checkedAt: string;
    /** 그 뒤에 다시 물었다가 실패했다 — `view` 는 앞서 받은 것이다. */
    failed?: string;
  }
  /** 물었지만 답을 못 받았다. 사유는 서버·전송이 쓴 문구를 그대로 옮긴다. */
  | { kind: 'unknown'; reason: string };

export const COLLAB_POLL_MS = 20_000;

const CHECKING: CollabSnapshot = { kind: 'checking' };
interface Poll { snapshot: CollabSnapshot; listeners: Set<() => void>; timer: ReturnType<typeof setInterval>; asked: number; shown: number }
/** 열쇠는 세션 번호다 — 로그인마다 컨트롤러가 새로 서므로 커뮤니티와 계정을 함께 가른다. */
const polls = new Map<number, Poll>();

async function askNow(controller: Controller): Promise<void> {
  const key = sessionNumber(controller);
  const poll = polls.get(key);
  if (!poll) return;
  const turn = ++poll.asked;
  let next: CollabSnapshot;
  try {
    next = { kind: 'known', view: cleanDeep(await controller.api.collabProposals()), checkedAt: new Date().toISOString() };
  } catch (err) {
    const reason = errorTextNow(err);
    // 볼 권한이 없다는 답이면 앞서 받은 것도 내린다. 그 밖의 실패는 읽던 것을 지우지 않는다.
    const refused = err instanceof ApiError && (err.status === 401 || err.status === 403);
    next = poll.snapshot.kind === 'known' && !refused ? { ...poll.snapshot, failed: reason } : { kind: 'unknown', reason };
  }
  // 그사이 화면이 닫혔거나, 뒤에 물은 답이 먼저 섰으면 버린다.
  if (polls.get(key) !== poll || turn < poll.shown) return;
  poll.shown = turn;
  poll.snapshot = next;
  for (const listener of poll.listeners) listener();
}

function watch(controller: Controller, listener: () => void): () => void {
  const key = sessionNumber(controller);
  let poll = polls.get(key);
  if (!poll) {
    poll = { snapshot: CHECKING, listeners: new Set(), timer: setInterval(() => { void askNow(controller); }, COLLAB_POLL_MS), asked: 0, shown: 0 };
    polls.set(key, poll);
    void askNow(controller);
  }
  const mine = poll;
  mine.listeners.add(listener);
  return () => {
    mine.listeners.delete(listener);
    if (mine.listeners.size) return;
    clearInterval(mine.timer);
    polls.delete(key);
  };
}

/** 지금 보는 커뮤니티의 세션. 아직 안 붙었으면 `null`. */
export const useCollabSession = (): Controller | null =>
  useCommunityRegistry((s) => s.entries.find((e) => e.id === s.activeId)?.controller ?? null);

/** `refresh` 는 [다시 시도] — 다음 주기를 기다리지 않고 지금 묻는다. */
export function useCollabProposals(session: Controller | null): { snapshot: CollabSnapshot; refresh: () => Promise<void> } {
  const subscribe = useCallback((fn: () => void) => (session ? watch(session, fn) : () => {}), [session]);
  const snapshot = useSyncExternalStore(subscribe, () => (session && polls.get(sessionNumber(session))?.snapshot) || CHECKING);
  const refresh = useCallback(async () => { if (session) await askNow(session); }, [session]);
  return { snapshot, refresh };
}

/**
 * 답의 모든 글에서 제어 문자와 방향 바꿈 문자를 지운다. 제목·경로·까닭은 저장소 밖의 누구나 적을 수 있어서, 두면
 * 파일 이름을 다른 이름처럼 보이게 할 수 있다. 자리마다 거르면 새 칸에서 빠뜨리므로 받을 때 한 번에 한다. 줄바꿈은 남긴다.
 */
export function cleanDeep<T>(value: T): T {
  if (typeof value === 'string') return value.split(/\r?\n/).map(clean).join('\n') as T;
  if (Array.isArray(value)) return value.map(cleanDeep) as T;
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, typeof v === 'string' && PATH_KEYS.has(k) ? markHidden(v) : cleanDeep(v)])) as T;
  }
  return value;
}

/** 파일 경로가 오는 칸. `key` 는 충돌의 자리(`file:경로`)다. */
const PATH_KEYS = new Set(['path', 'fromPath', 'key']);

/**
 * 경로의 보이지 않는 글자는 지우지 않고 `‹U+202E›` 로 적는다. 지우면 그 글자만 다른 파일들이 한 줄로 합쳐져
 * 바뀐 파일 수가 적게 보이고, 두면(폭 없는 글자) 다른 파일과 똑같아 보인다. 보통 공백이 아닌 공백과 빈 점자도 같다.
 * 표시에 쓰는 `‹` 도 바꾼다 — 이름에 `‹U+202E›` 라고 적은 파일이 진짜 숨은 글자가 든 파일과 합쳐지지 않게.
 */
const markHidden = (path: string): string => path.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}\u2800\u2039]|(?! )\p{Zs}/gu,
  (c) => `‹U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}›`);

/**
 * 화면에 적는 상태. 서버의 `state` 와 한 칸 다르다: 규칙이 막은 제안은 `state` 가 `rejected`·`open` 으로 와서
 * 사람이 거부한 것과 갈리지 않는다. 고르는 순서는 `CollabProposal.blockedByRule` 주석이 정본이다.
 */
export type ProposalKind = 'need' | 'rule' | 'review' | 'open' | 'accepted' | 'rejected' | 'unknown';

/** 이 칸이 없는 옛 서버에서는 서버와 같은 규칙(거부인데 까닭이 있다)으로 읽는다. */
export const opBlockedByRule = (op: CollabOp): boolean => op.blockedByRule ?? (op.status === 'rejected' && !!op.blockedReason);

export function proposalKind(p: CollabProposal): ProposalKind {
  if (p.state === 'needs_decision') return 'need';
  if (p.blockedByRule ?? p.ops.some(opBlockedByRule)) return 'rule';
  switch (p.state) {
    // 시험 실패가 아니다 — 저장소 멤버가 아닌 쪽이 내서 아직 받아들이지 않은 변경이다(avcs `quarantined`).
    case 'check_failed': return 'review';
    case 'open': return 'open';
    case 'accepted': return 'accepted';
    case 'rejected': return 'rejected';
    default: return 'unknown';
  }
}

export type OpKind = 'accepted' | 'need' | 'review' | 'rule' | 'waiting' | 'validating' | 'rejected' | 'superseded' | 'unknown';

export function opKind(op: CollabOp): OpKind {
  if (opBlockedByRule(op)) return 'rule';
  switch (op.status) {
    case 'accepted': return 'accepted';
    case 'needs_decision': return 'need';
    case 'quarantined': return 'review';
    case 'proposed': return 'waiting';
    case 'validating': return 'validating';
    case 'rejected': return 'rejected';
    case 'superseded': return 'superseded';
    default: return 'unknown';
  }
}

/** 목록의 거르개. **모름은 열림 쪽이다** — 모른다는 것은 아직 볼 것이 남았다는 뜻이다. */
export type CollabFilter = 'open' | 'done' | 'all';

export function matchesFilter(p: CollabProposal, filter: CollabFilter): boolean {
  if (filter === 'all') return true;
  const kind = proposalKind(p);
  return (filter === 'done') === (kind === 'accepted' || kind === 'rejected');
}

/** 거르개 옆의 수. 저장소를 가로질러 센다 — 사람이 묻는 것은 "내가 볼 것이 몇 개인가" 다. */
export const countFor = (repos: CollabRepoView[], filter: CollabFilter): number =>
  repos.reduce((n, r) => n + r.proposals.filter((p) => matchesFilter(p, filter)).length, 0);

/** 하크룸 계정과 이어지지 않는 키의 끝 네 글자. 끝자리가 같으면 같은 쪽으로 보인다. */
export const keyTail = (key: string): string => key.replace(/[^\p{L}\p{N}]+$/u, '').slice(-4);

/** 낸 쪽이 적은 시각이라 꼴을 믿지 않는다 — 읽지 못하면 없는 것으로 친다(그리다 멈추지 않게). */
export const validTime = (iso: string | null | undefined): string | null =>
  iso && !Number.isNaN(Date.parse(iso)) ? iso : null;

export interface ProposalCheck { oid: string; kind: string; result: string; actorKeyId: string | null; at: string | null }

/**
 * 제안 전체의 검증 기록. 한 기록이 여러 작업에 붙어 오므로 `oid` 로 한 번만 센다. `ordered` 는 시각이 모두 있어
 * 오래된 것부터 세웠다는 뜻이다 — 옛 서버는 시각도 종류도 따로 주지 않아 `summary`(「unit_test pass」)를 가른다.
 */
export function proposalChecks(p: CollabProposal): { checks: ProposalCheck[]; ordered: boolean } {
  const seen = new Map<string, ProposalCheck>();
  for (const e of p.ops.flatMap((o) => o.evidence)) {
    const cut = e.summary.lastIndexOf(' ');
    seen.set(e.oid, {
      oid: e.oid, actorKeyId: e.actorKeyId, at: validTime(e.createdAt),
      kind: e.kind ?? (cut < 0 ? e.summary : e.summary.slice(0, cut)),
      result: e.result ?? (cut < 0 ? '' : e.summary.slice(cut + 1)),
    });
  }
  const checks = [...seen.values()];
  const ordered = checks.every((c) => c.at);
  if (ordered) checks.sort((a, b) => Date.parse(a.at!) - Date.parse(b.at!));
  return { checks, ordered };
}

/** 바뀐 파일. 어느 작업에도 칸이 없으면 `null` — 옛 서버가 안 준 것이지 바뀐 파일이 없는 것이 아니다. */
export function proposalFiles(p: CollabProposal): CollabFileChange[] | null {
  if (p.ops.length > 0 && p.ops.every((o) => !o.files)) return null;
  const files = new Map<string, CollabFileChange>();
  for (const f of p.ops.flatMap((o) => o.files ?? [])) files.set(JSON.stringify([f.change, f.fromPath, f.path]), f);
  return [...files.values()];
}

type Conflict = CollabProposal['conflicts'][number];

/** 충돌의 까닭. avcs 가 만드는 정해진 영어 문장을 가른다. 모르는 글은 `raw` 다 — 뜻을 지어내지 않는다. */
export type ConflictReason =
  | { kind: 'overlap'; count: number } | { kind: 'tie' } | { kind: 'policyPick' } | { kind: 'policyDecide' } | { kind: 'raw'; text: string };

export function conflictReason(reason: string): ConflictReason {
  const overlap = /overlap on (\d+) line range/.exec(reason);
  if (overlap) return { kind: 'overlap', count: Number(overlap[1]) };
  if (reason.startsWith('score tie')) return { kind: 'tie' };
  if (reason.startsWith('requires human decision per policy')) return { kind: 'policyPick' };
  if (/rule [^:;]+: requires human decision/.test(reason)) return { kind: 'policyDecide' };
  return { kind: 'raw', text: reason };
}

/** 겹친 상대 — 같은 저장소에서 같은 충돌을 가진 다른 제안. */
export const conflictPeers = (repo: CollabRepoView, p: CollabProposal, c: Conflict): CollabProposal[] =>
  repo.proposals.filter((o) => o.intentOid !== p.intentOid && o.conflicts.some((x) => x.id === c.id));

/** 겹친 상대 없이 사람만 정하면 되는가. 후보 수를 안 주는 옛 서버에서는 까닭으로 가른다. */
export const isSoloDecision = (c: Conflict): boolean =>
  c.optionCount === undefined ? conflictReason(c.reason).kind === 'policyDecide' : c.optionCount === 1;

export const conflictPath = (key: string): string => key.replace(/^file:/, '');

/** 규칙이 막은 까닭 — 「믿을 수 있는 검사 결과가 없다」만 가르고, 그 밖은 `null`(받은 글을 그대로 보인다). */
export function missingCheck(reason: string): { check: string; result: string } | null {
  const m = /^rule [^:]+: missing trusted (.+)=(\w+)$/.exec(reason);
  return m ? { check: m[1]!, result: m[2]! } : null;
}

/** 그 결정이 **이 제안의 작업**을 어떻게 했나. 다른 제안과 겨룬 결정은 고른 것과 버린 것이 서로 다른 제안에 있다. */
export function decisionOutcome(p: CollabProposal, d: CollabProposal['decisions'][number]): 'accepted' | 'rejected' | 'mixed' | null {
  const mine = new Set(p.ops.map((o) => o.oid));
  const chose = d.chosenOps?.some((o) => mine.has(o));
  const dropped = d.rejectedOps?.some((o) => mine.has(o));
  if (chose) return dropped ? 'mixed' : 'accepted';
  return dropped ? 'rejected' : null;
}

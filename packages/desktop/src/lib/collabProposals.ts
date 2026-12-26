import { useEffect, useState } from 'react';
import type { CollabFileChange, CollabOp, CollabProposal, CollabProposalsView, CollabRepoView } from '@harkroom/shared';
import { getController } from '../state/controller';
import { errorTextNow } from './errorText';

/**
 * 「변경 제안」 화면이 볼 것을 서버에 물어 오는 자리(`GET /collab/proposals`, `docs/hub-seat.md` 0단계).
 *
 * ## 상태가 셋인 이유 — `agentTurns.ts` 와 같은 규율
 *
 * `known` 은 물어서 받은 답이고 `unknown` 은 **물었지만 답을 못 받은** 것이다. 둘을 같은
 * 모양으로 그리면 "제안 없음" 이 서고, 사람은 아무도 일하지 않는 줄 안다 — 그 칸이 하필
 * "내가 무엇을 막고 있나" 에 답하는 자리라 더 나쁘다. `checking` 은 첫 답 전이다.
 *
 * ## 폴러를 모듈에 두는 이유
 *
 * 이 훅을 부르는 곳이 둘이 되면(칸의 요약과 본문) 각자 타이머를 갖는 구조는 같은 요청을 두 번
 * 내고 두 화면이 서로 다른 순간을 보인다. `agentTurns.ts` 가 같은 이유로 이미 이 모양이다.
 *
 * 주기는 그보다 길다(20초). 저 목록은 "지금 도는 턴" 이라 26초짜리도 놓치면 안 되지만,
 * 제안은 사람이 승인하기 전까지 **머무는 것**이라 몇 초의 지연이 거짓을 만들지 않는다.
 * 이 요청은 저장소마다 avcs 를 한 번씩 두드리므로 주기를 짧게 잡는 값이 그쪽에서 든다.
 */
export type CollabSnapshot =
  /** 첫 답이 아직 안 왔다. 빈 목록과 **다르다.** */
  | { kind: 'checking' }
  | { kind: 'known'; view: CollabProposalsView; /** 이 답을 받은 때(이 기기 시계). */ checkedAt: string }
  /** 물었지만 답을 못 받았다. 사유는 서버·전송이 쓴 문구를 그대로 옮긴다. */
  | { kind: 'unknown'; reason: string };

export const COLLAB_POLL_MS = 20_000;

const listeners = new Set<(snapshot: CollabSnapshot) => void>();
let shared: CollabSnapshot = { kind: 'checking' };
let timer: ReturnType<typeof setInterval> | null = null;

async function askOnce(): Promise<void> {
  try {
    // 컨트롤러에서 그때그때 꺼낸다 — 훅 바깥에 잡아 두면 로그아웃·커뮤니티 전환으로
    // 클라이언트가 갈릴 때 옛 토큰으로 계속 묻는다(`agentTurns.ts` 와 같은 이유).
    shared = { kind: 'known', view: await getController().api.collabProposals(), checkedAt: new Date().toISOString() };
  } catch (err) {
    // 사유를 지어내지 않는다. 화면이 원인을 만들면 사람은 서버 로그를 볼 이유를 잃는다.
    shared = { kind: 'unknown', reason: errorTextNow(err) };
  }
  for (const listener of listeners) listener(shared);
}

/** [다시 시도] — 다음 주기를 기다리지 않고 지금 묻는다. */
export const refreshCollabProposals = askOnce;

export function useCollabProposals(enabled: boolean): CollabSnapshot {
  const [snapshot, setSnapshot] = useState<CollabSnapshot>(shared);
  useEffect(() => {
    if (!enabled) return;
    listeners.add(setSnapshot);
    setSnapshot(shared);
    if (!timer) {
      void askOnce();
      timer = setInterval(() => { void askOnce(); }, COLLAB_POLL_MS);
    }
    return () => {
      listeners.delete(setSnapshot);
      if (listeners.size || !timer) return;
      clearInterval(timer);
      timer = null;
      // 마지막 구독자가 떠나면 답을 버린다 — 다시 열었을 때 몇 분 전 목록이 먼저 서면
      // 그것은 "지금 무엇이 막혀 있나" 라는 이 칸의 물음에 거짓으로 답한다.
      shared = { kind: 'checking' };
    };
  }, [enabled]);
  return enabled ? snapshot : { kind: 'checking' };
}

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

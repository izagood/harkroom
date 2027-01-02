import { useCallback, useEffect, useRef, useState } from 'react';
import type { DecideCheck, DecideScopeCard } from '../lib/api';
import { cannotDecideText, noWeekParts, readDecideCard, refusedText, type Refused } from '../lib/cardDecide';
import { useT } from '../i18n/useT';
import { useDecideCheck } from './useDecideCheck';

/** 거절된 뒤 단추가 당겨져 다른 단추가 그 자리에 온다 — 이만큼 잠갔다 푼다. */
export const REFUSED_LOCK_MS = 500;

export type CardDecision = {
  check: DecideCheck | null;
  /** 이 카드에서 이 사람이 정할 수 있는 범위. 소유자·옛 서버면 null 이고 지금까지의 화면 그대로 그린다. */
  card: DecideScopeCard | null;
  /** 답이 아직 없다 — 단추를 짐작해서 보이지 않는다. */
  hold: 'loading' | 'failed' | null;
  /** 이 선택지를 눌러도 되나. */
  may: (optionId: string) => boolean;
  refused: Refused | null;
  locked: boolean;
  /** 누름이 `forbidden` 으로 거절됐다 — 다시 읽고 그 답으로 단추와 문구를 함께 바꾼다. 문구를 정했으면 참. */
  onForbidden: () => Promise<boolean>;
  clearRefused: () => void;
  retry: () => void;
};

/**
 * 승인 카드 하나의 단추를 고르는 값. `approvals` 는 이 카드에 실린 허락 선택지(거절 말고)다 — 거절된 뒤 허락할 길이 남았는지 말하는 데 쓴다.
 */
export function useCardDecision({ agentId, channelId, requestId, rev, isOwner, owner, approvals }: {
  agentId: string | null; channelId: string | null; requestId: string | null; rev: unknown;
  isOwner: boolean; owner: string | null; approvals: readonly string[];
}): CardDecision {
  const t = useT();
  const { state, check, fresh, recheck } = useDecideCheck(agentId, channelId, requestId, rev);
  const [refused, setRefused] = useState<Refused | null>(null);
  const [locked, setLocked] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; if (timer.current) clearTimeout(timer.current); }; }, []);
  // 다시 읽지 못했다고 적은 뒤 새 답이 왔다(앱으로 돌아옴·카드 바뀜) — 단추가 돌아왔으니 그 줄도 지운다.
  useEffect(() => { if (fresh && refused?.unread) setRefused(null); }, [fresh, refused]);
  const card = isOwner ? null : readDecideCard(check);
  const hold = isOwner || !requestId ? null : state === 'loading' || state === 'failed' ? state : null;
  const may = (id: string) => hold === null && (!card || card.options.includes(id));

  const onForbidden = async (): Promise<boolean> => {
    if (isOwner || !requestId) return false;
    setLocked(true);
    const next = await recheck();
    if (!alive.current) return true;
    const now = readDecideCard(next);
    timer.current = setTimeout(() => setLocked(false), REFUSED_LOCK_MS);
    if (now) { setRefused(refusedText(card, now, owner, approvals, t)); return true; }
    if (!next && card) { setRefused({ text: t('cardDecide.refused', { why: t('cardDecide.maybeChanged') }), unread: true, named: false }); return true; }
    return false;
  };
  const clearRefused = useCallback(() => setRefused(null), []);
  const retry = () => { void recheck().then((v) => { if (v && alive.current) setRefused((r) => (r?.unread ? null : r)); }); };
  return { check, card, hold, may, refused, locked, onForbidden, clearRefused, retry };
}

/** 정할 수 없는 사람의 한 줄 — 확인하는 중 · 확인하지 못함 · 누가 정하고 왜 나는 아닌가. 새 값이 없으면 null(부르는 쪽이 지금 문구를 쓴다). */
export function DecideWaiting({ d, owner }: { d: CardDecision; owner: string | null }) {
  const t = useT();
  if (d.refused?.unread || (d.refused?.named && !d.hold)) return null;
  const cls = 'mt-1 text-meta text-fg-subtle';
  if (d.hold === 'loading') return <p className={cls} role="status" data-testid="card-decide-loading"><span aria-hidden>◌</span> {t('cardDecide.checking')}</p>;
  if (d.hold === 'failed') {
    return (
      <p className="mt-1 text-meta text-fg" role="status" data-testid="card-decide-failed">
        <span aria-hidden className="font-semibold">!</span> {t('cardDecide.checkFailed')}{' '}
        <button type="button" data-testid="card-decide-retry" onClick={d.retry} className="text-accent underline underline-offset-2">{t('common.retry')}</button>
      </p>
    );
  }
  return d.card ? <p className={cls} data-testid="mandate-owner-only" data-why={d.card.why ?? undefined}>{cannotDecideText(d.card, owner, t)}</p> : null;
}

/** 7일 단추를 뺀 자리의 까닭 한 줄. */
export function NoWeekLine({ card, owner, left, className = 'mt-1.5' }: { card: DecideScopeCard; owner: string | null; left: boolean; className?: string }) {
  const { head, why } = noWeekParts(card, owner, left, useT());
  return (
    <p className={`flex gap-1.5 text-meta text-fg-muted ${className}`} data-testid="card-no-week" data-left={left ? 'true' : undefined}>
      <span aria-hidden>·</span>
      <span><b className="font-semibold text-fg">{head}</b> — {why}</span>
    </p>
  );
}

/** 누름이 거절된 까닭 — 사라지는 알림이 아니라 카드 안에 남긴다. */
export function RefusedLine({ d }: { d: CardDecision }) {
  const t = useT();
  if (!d.refused) return null;
  return (
    <p role="alert" className="mt-1.5 flex gap-1.5 text-meta text-warning" data-testid="card-decide-refused">
      <span aria-hidden className="font-semibold">!</span>
      <span>
        {d.refused.text}
        {d.refused.unread && <>{' '}<button type="button" data-testid="card-decide-recheck" disabled={d.hold === 'loading'} onClick={d.retry} className="text-accent underline underline-offset-2 disabled:text-fg-subtle disabled:no-underline">{t(d.hold === 'loading' ? 'cardDecide.checking' : 'cardDecide.recheck')}</button></>}
      </span>
    </p>
  );
}

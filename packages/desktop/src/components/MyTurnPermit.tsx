import { useMemo, type ReactNode } from 'react';
import type { InboxTodayOpenItem } from '@harkroom/shared';
import { permitOf } from '../lib/myTurn';
import type { SendOutcome } from '../lib/myTurnSend';
import { stampLabel } from '../lib/day';
import { plainText } from '../lib/plainText';
import { ApiError } from '../lib/api';
import { getCommunityController, useCommunityRegistry } from '../state/communities';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey, Translate } from '../i18n';
import { ActionButton } from './ui/ActionButton';
import { WeekNotes } from './CommandApproval';
import { AlsoThreads } from './SameRequest';
import { cardWarnings, LineBox, readCardSource } from './MandateLineBody';
import { OnceCardRows, onceErrorKey, readPermissionOnce, useOnceApproval } from './PermissionOncePanel';

const metaOf = (item: InboxTodayOpenItem) => ({ permissionRequest: item.permissionRequest });

export function permitTitleKey(item: InboxTodayOpenItem): MessageKey {
  const kind = item.permissionRequest?.kind;
  if (kind === 'tool') return 'myTurn.permit.tool';
  if (kind === 'command') return 'myTurn.permit.command';
  if (kind === 'merge') {
    const once = readPermissionOnce(metaOf(item));
    return !once ? 'myTurn.permit.mergeRepo' : once.reason === 'ci_not_green' ? 'myTurn.permit.mergeCi' : 'myTurn.permit.merge';
  }
  return 'myTurn.permit.other';
}

/** 접힌 줄에 보일 것. 규칙·명령은 자르지 않는다 — 끝이 잘리면 무엇을 허락하는지 잘못 읽힌다. */
export function permitSummary(item: InboxTodayOpenItem, t: Translate): string {
  const once = readPermissionOnce(metaOf(item));
  return once ? `${plainText(once.repo)} · PR #${once.number} · ${t(onceWhy(once.reason))}` : plainText(item.question);
}
const onceWhy = (reason: 'not_granted' | 'cause_not_human' | 'ci_not_green'): MessageKey =>
  reason === 'cause_not_human' ? 'mergeOnce.reasonNotHuman' : reason === 'ci_not_green' ? 'mergeOnce.reasonCi' : 'mergeOnce.reasonNotGranted';

/**
 * 펼친 허락 카드. 줄 상자·경고·머지 칸은 스레드의 카드와 **같은 부품**이다 — 여기서 새로 그리면 경고나 기한이 빠진다.
 * 고를 수 있는 것은 한 번짜리 허락과 거절뿐이고, 나머지는 스레드로 보낸다.
 */
export function MyTurnPermit({ item, who, place, thread, choose }: {
  item: InboxTodayOpenItem; who: string; place: string | null; thread: string | null;
  /** 없으면 읽기만 한다 — 보내기를 기다리는 동안 무엇을 허락하는지 보이는 자리. */
  choose?: {
    permit: (label: string, run: () => Promise<SendOutcome>) => void;
    answer: (act: 'deny' | 'permit', optionId: string, label: string) => void;
    threadButton: ReactNode; pickButton: ReactNode; close: () => void;
  };
}) {
  const t = useT();
  const locale = useLocale();
  const community = useCommunityRegistry((s) => s.activeId);
  const meta = useMemo(() => ({ meta: metaOf(item) }), [item]);
  const src = readCardSource(meta.meta);
  const permit = permitOf(item);
  const once = useOnceApproval(readPermissionOnce(meta.meta) ? meta : null, true);
  const options = item.permissionOptions ?? [];
  const canPermit = !!permit && (!permit.merge || once.isOwner);
  // 여기서 고를 수 없는 것이 카드에 있나 — 있으면 어디서 고르는지 말한다.
  const wider = !canPermit || options.some((o) => o.id !== permit.optionId && o.id !== 'deny');
  const files = Array.isArray(item.permissionRequest?.files) && item.permissionRequest.files.length > 0;
  const reason = item.reason ? plainText(item.reason) : null;

  const allow = () => {
    if (!permit || !choose) return;
    if (!permit.merge) { choose.answer('permit', permit.optionId, t(permit.optionId === 'approve_turn' ? 'myTurn.permit.turn' : 'myTurn.permit.once')); return; }
    const d = once.d;
    if (!d) return;
    // 화면에 보인 PR·커밋을 누를 때 붙잡아 보낸다 — 그 사이 카드가 바뀌면 서버가 거절한다.
    const body = { ...(once.ghUser ? { ghUser: once.ghUser } : {}), relaxChecks: false, number: d.number, headSha: d.headSha };
    choose.permit([t('myTurn.permit.mergeOnce'), once.ghUser].filter(Boolean).join(' · '), async () => {
      try {
        await getCommunityController(community).approvePermissionOnce(d.agentId, d.requestId, body);
        return { ok: true };
      } catch (e) {
        if (!(e instanceof ApiError) || e.status >= 500) return { ok: false, why: 'unknown' };
        const key = onceErrorKey(e.code);
        return key === 'mergeOnce.errUsed' || key === 'mergeOnce.errExpired' ? { ok: false, why: 'ended' } : { ok: false, why: 'refused', reason: t(key) };
      }
    });
  };

  return (
    <div data-testid="my-turn-permit" className="mt-2.5 border-t border-border pt-2.5 text-sub">
      <dl className="mb-2 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3.5 gap-y-0.5 [&_dt]:text-fg-muted">
        <dt>{t('myTurn.permit.agent')}</dt><dd>{who}</dd>
        <dt>{t('myTurn.permit.place')}</dt><dd>{[place, thread].filter(Boolean).join(' · ')}</dd>
        <dt>{t('myTurn.permit.at')}</dt><dd>{stampLabel(item.createdAt, locale)}</dd>
      </dl>
      {src?.line
        ? <LineBox line={src.line} show={permit ? [permit.optionId] : []} omitPr={!!once.d} warnings={cardWarnings(src)} notes={<WeekNotes src={src} deciding={false} joined={cardWarnings(src).length > 0} />} />
        : <p className="whitespace-pre-wrap rounded-row bg-surface-sunken px-2.5 py-1.5 font-mono">{plainText(item.question)}</p>}
      {once.d && <OnceCardRows s={once} canAct={canPermit && !!choose} noRelax />}
      {reason && (
        <>
          <p className="mt-2 flex flex-wrap items-center gap-1.5 text-fg-muted">
            {t('myTurn.permit.why')}<span className="rounded-full border border-border-strong px-1.5 text-meta">{t('myTurn.permit.whyBy')}</span>
          </p>
          <p className="whitespace-pre-wrap">{reason}</p>
        </>
      )}
      {choose && canPermit && !permit.merge && <AlsoThreads threads={item.alsoThreads ?? []} narrow />}
      {choose && <>
      <div className="mt-2.5 flex flex-wrap gap-2">
        {canPermit && (
          <ActionButton data-testid="my-turn-allow" onClick={allow}>
            {t(permit.merge ? 'myTurn.permit.mergeOnce' : permit.optionId === 'approve_turn' ? 'myTurn.permit.turn' : 'myTurn.permit.once')}
          </ActionButton>
        )}
        {options.some((o) => o.id === 'deny') && (
          <ActionButton data-testid="my-turn-deny" onClick={() => choose.answer('deny', 'deny', t('mandateCard.deny'))}>{t('mandateCard.deny')}</ActionButton>
        )}
      </div>
      {wider && <p className="mt-2 text-fg-muted">{t(files ? 'myTurn.permit.filesInThread' : canPermit ? 'myTurn.permit.widerInThread' : 'myTurn.permit.onlyInThread')} {choose.pickButton}</p>}
      <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-fg-muted">
        <button type="button" aria-expanded onClick={choose.close} className="rounded-row px-1.5 py-1 text-link hover:bg-surface-hover">{t('myTurn.collapse')}</button>
        {choose.threadButton}
        <span>{t('myTurn.frozen')}</span>
      </div>
      </>}
    </div>
  );
}

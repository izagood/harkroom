import { readLoopStall, readStuckCard, type MessageRow } from '@harkroom/shared';
import { selectAccountNames } from '../lib/accountNames';
import { quietSpanLabel, stallClockLabel } from '../lib/threadPlan';
import { useActiveStore } from '../state/communities';
import { useLocale, useT } from '../i18n/useT';
import { CardMessageLink } from './CardMessageLink';

/**
 * 목적 확인 멈춤 카드(`meta.loopStall`)에만 붙는 줄 둘 — 멈춘 까닭(V7)과 목적 글 링크.
 *
 * 옛 카드(`AskCard`)와 새 틀(`CardUi`, 서버가 `cardUi` 를 실은 글)이 같은 줄을 그리도록 한 곳에 둔다. 새 틀은 서버 트리만
 * 그려서, 이 줄이 `AskCard` 안에만 있을 때는 실제 멈춤 카드에서 까닭·링크가 화면에 나오지 않았다.
 */

/** 멈춘 까닭 한 줄 — 까닭이 없는 옛 카드·회차 상한 카드(머리가 이미 까닭이다)는 그리지 않는다. */
export function LoopStallWhy({ message, className = '' }: { message: Pick<MessageRow, 'meta'>; className?: string }) {
  const t = useT();
  const locale = useLocale();
  // 이름 쪽만 구독한다 — 상태·아바타 이벤트에 행마다 다시 그려지지 않도록(`lib/accountNames`).
  const accounts = useActiveStore(selectAccountNames);
  const stall = readLoopStall(message.meta);
  if (!stall?.reason || stall.cap) return null;
  // 넘긴 쪽 이름 — 모르는 계정이면 이름 없는 문장으로 물러난다.
  const lead = stall.leadId && Object.hasOwn(accounts, stall.leadId) ? accounts[stall.leadId]?.handle ?? null : null;
  return (
    <p data-testid="ask-loop-stall-why" data-reason={stall.reason} className={`flex flex-wrap items-baseline gap-x-1.5 border-l-[3px] border-dashed border-warning py-0.5 pl-1.5 text-meta text-fg ${className}`}>
      <span className="whitespace-nowrap font-semibold text-warning"><span aria-hidden="true">⏸ </span>{t('ask.loopStall.why')}</span>
      <span>
        {stall.reason === 'no_progress' ? t('ask.loopStall.why.root')
          : lead ? t('ask.loopStall.why.delegated', { who: `@${lead}` }) : t('ask.loopStall.why.delegatedNoWho')}
      </span>
      {stall.since && (
        <span className="text-fg-muted">
          <span aria-hidden="true">· </span>
          {t('ask.loopStall.why.last', { at: stallClockLabel(Date.parse(stall.since), Date.now(), locale), ago: quietSpanLabel(Date.parse(stall.since), Date.now(), locale) })}
        </span>
      )}
    </p>
  );
}

/**
 * 목적 글 링크 — 본문을 앱 언어로 덮으면 서버 본문의 목적 글 링크가 사라진다. 첫 `harkroom://message/<id>` 만 앱 안 링크로
 * 되살린다(LP4 n4). id 꼴은 `CardMessageLink`(→ `messageLinkFromMeta`)가 다시 본다.
 */
export function LoopStallGoal({ message, className = '' }: { message: Pick<MessageRow, 'meta' | 'body'>; className?: string }) {
  const t = useT();
  if (readLoopStall(message.meta) === null) return null;
  const goalId = /harkroom:\/\/message\/([0-9a-fA-F-]{36})/.exec(message.body ?? '')?.[1] ?? null;
  if (!goalId) return null;
  return (
    <p className={`text-meta ${className}`}>
      <CardMessageLink messageId={goalId} testId="ask-loop-stall-goal" className="text-fg-muted underline decoration-dotted underline-offset-2">{t('ask.loopStall.goal')}</CardMessageLink>
    </p>
  );
}

/** 막힘 카드(`meta.stuckCard`)의 작업 스레드 링크 — 옛 카드와 새 틀이 같은 줄을 그린다. 서버가 싣지 않았으면(못 보는 사람이 있을 수 있는 채널) 없다. */
export function StuckCardThread({ message, className = '' }: { message: Pick<MessageRow, 'meta'>; className?: string }) {
  const t = useT();
  const threadId = readStuckCard(message.meta)?.threadId;
  if (!threadId) return null;
  return (
    <p className={`text-meta ${className}`}>
      <CardMessageLink messageId={threadId} testId="ask-stuck-thread" className="text-fg-muted underline decoration-dotted underline-offset-2">{t('ask.stuck.thread')}</CardMessageLink>
    </p>
  );
}

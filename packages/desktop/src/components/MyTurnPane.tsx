import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { InboxTodayOpenItem } from '@harkroom/shared';
import { getCommunityController, useActiveStore, useCommunityRegistry } from '../state/communities';
import {
  callState, canAnswerInline, canExpand, itemKey, MY_TURN_GROUPS, openOf, permitOf, recheckPermit, refreshMyTurn, shownItems, useMyTurn, sectionOf, type MyTurnKind, type MyTurnSection,
} from '../lib/myTurn';
import { clearSend, leaveSends, pruneSends, queueSend, undoSend, useSends, type SendJob, type SendOutcome, type SendState } from '../lib/myTurnSend';
import { MyTurnPermit, permitSummary, permitTitleKey } from './MyTurnPermit';
import { useMarkSeen } from './useMarkSeen';
import { useSteadyCards } from './useSteadyCards';
import { bodyWithHandles, lineWithHandles } from '../lib/mention';
import { effectiveThreadTitle, ruleTitleFromText } from '../lib/threadTitle';
import { monthDayLabel, stampLabel } from '../lib/day';
import { monthDayTime } from './MandateLineBody';
import { plainText } from '../lib/plainText';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';
import { readHarnessError } from '../lib/harnessError';
import { HarnessErrorText } from './HarnessErrorText';
import { ActionButton } from './ui/ActionButton';
import { EmptyState, ErrorState, LoadingState } from './ui/PaneState';
import { CheckGlyph, CrossGlyph, LockGlyph, QuestionGlyph, StopGlyph } from './ui/glyphs';

/**
 * 「내 차례」 가운데 화면 — 여러 스레드에서 나를 기다리는 질문·허락·못 한 일을 모은다. 차례는
 * 「내가 정할 것」 → 일이 이어지고 있는 허락(접힘) → 「못 한 일」이고, 묶음 안은 최신순이다.
 *
 * 누른 것은 5초 뒤에 보낸다(`lib/myTurnSend`). 허락은 줄을 펼친 뒤에만, 한 번짜리만 고른다. 펼쳤거나 보내기를 기다리는
 * 동안에는 줄 순서를 얼리고, 펼친 카드의 화면 위치도 지킨다(`useSteadyCards`) — 밀리면 다른 카드를 허락하게 된다.
 * 알림과 조회 실패는 목록을 밀지 않게 아래에 겹쳐 띄운다.
 *
 * 스레드를 여는 순간 본문을 채널로 되돌리는 일은 부르는 쪽(`Workspace`)이 한다.
 */
const KIND: Record<MyTurnKind, { label: MessageKey; one: MessageKey; mark: ReactNode; tone: string }> = {
  ask: { label: 'myTurn.kind.ask', one: 'myTurn.kindOne.ask', mark: <QuestionGlyph size={13} />, tone: 'bg-accent-surface text-accent-text' },
  permission: { label: 'myTurn.kind.permission', one: 'myTurn.kindOne.permission', mark: <LockGlyph size={13} />, tone: 'bg-state-active-surface text-link' },
  blocked: { label: 'myTurn.kind.blocked', one: 'myTurn.kindOne.blocked', mark: <StopGlyph size={13} />, tone: 'bg-danger-surface text-danger' },
};
const STALE: Record<'thread_done' | 'newer_card', MessageKey> = { thread_done: 'myTurn.stale.threadDone', newer_card: 'myTurn.stale.newerCard' };
const FILTERS = ['all', 'ask', 'permission', 'blocked'] as const;

export function MyTurnPane({ onOpenThread }: {
  /** 카드의 스레드로 간다. 인자는 **카드 글 id**(없으면 스레드 머리)다. */
  onOpenThread: (messageId: string) => void;
}) {
  const community = useCommunityRegistry((s) => s.activeId);
  // 커뮤니티를 바꾸면 떠난 것이다 — 통째로 다시 세워 앞 커뮤니티의 기다림을 끝낸다.
  return <Pane key={community} community={community} onOpenThread={onOpenThread} />;
}

function Pane({ community, onOpenThread }: { community: string; onOpenThread: (messageId: string) => void }) {
  const t = useT();
  const snapshot = useMyTurn(true);
  const sends = useSends(community);
  const [filter, setFilter] = useState<(typeof FILTERS)[number]>('all');
  const [openKey, setOpenKey] = useState<string | null>(null);
  const prev = useRef<InboxTodayOpenItem[]>([]);
  const drawn = useRef<ReadonlySet<string>>(new Set());
  // 접힌 허락 묶음은 이 화면을 떠나면 다시 접힌다.
  const [permitsOpen, setPermitsOpen] = useState(false);
  const sections = useRef<ReadonlyMap<string, MyTurnSection>>(new Map());

  const open = openOf(snapshot);
  const busy = [...sends.values()].some((s) => s.k === 'wait' || s.k === 'sending');
  const shown = shownItems(prev.current, open?.items ?? [], !!open && prev.current.length > 0 && (openKey !== null || busy), (key) => {
    const s = sends.get(key);
    // 부른 것은 에이전트가 움직이면 목록에서 빠지는 것이 끝이다. 답·허락은 무엇을 골랐는지 떠날 때까지 보인다.
    return !!s && ((s.k === 'sent' && s.job.act !== 'call') || (s.k === 'fail' && s.failure.why === 'ended') || s.k === 'cancelled');
  });
  useEffect(() => { if (open) prev.current = shown.items; });

  const loaded = open !== null;
  useEffect(() => {
    if (loaded) pruneSends(community, new Set((openOf(snapshot)?.items ?? []).map(itemKey)));
    // 화면을 연 때 한 번만 치운다 — 그 뒤에 생긴 결과는 떠날 때까지 남긴다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loaded, community]);
  useEffect(() => () => leaveSends(community), [community]);

  const pending = shown.items.filter((i) => { const k = sends.get(itemKey(i))?.k; return k !== 'sent' && !shown.gone.has(itemKey(i)); });
  const fresh = pending.filter((i) => i.isNew).length;
  const counts = Object.fromEntries(MY_TURN_GROUPS.map((k) => [k, pending.filter((i) => i.kind === k).length])) as Record<MyTurnKind, number>;
  // 펼친 동안에는 거르기에 안 맞게 된 줄(기다림이 끝난 다른 종류)도 빼지 않는다.
  const visible = shown.items.filter((i) => filter === 'all' || i.kind === filter || sends.get(itemKey(i))?.k === 'wait' || (openKey !== null && drawn.current.has(itemKey(i))));
  useEffect(() => { drawn.current = new Set(visible.map(itemKey)); });
  // 펼쳤거나 보내는 동안, 그리고 답한 카드는 처음 선 묶음에 남는다 — 묶음을 옮기면 줄이 밀린다.
  const placed = new Map(shown.items.map((i) => {
    const key = itemKey(i);
    const stay = openKey !== null || busy || sends.has(key) ? sections.current.get(key) : undefined;
    return [key, stay ?? sectionOf(i)] as const;
  }));
  useEffect(() => { sections.current = placed; });
  const inSection = (s: MyTurnSection) => visible.filter((i) => placed.get(itemKey(i)) === s);
  const permits = inSection('permits');
  const waitingPermits = permits.filter((i) => pending.includes(i));
  const list = useRef<HTMLDivElement>(null);
  useSteadyCards(list, openKey);
  const retry = <ActionButton size="sm" onClick={() => void refreshMyTurn()}>{t('myTurn.retry')}</ActionButton>;

  const failed = snapshot.kind === 'unknown' && (
    <ErrorState frame="box" compact={!!open} title={t('myTurn.loadFailed')} detail={t(open ? 'myTurn.loadFailedKept' : 'myTurn.loadFailedDetail')}
      action={retry} raw={{ label: t('myTurn.rawError'), text: snapshot.reason }} />
  );
  const card = (item: InboxTodayOpenItem) => {
    const key = itemKey(item);
    return (
      <Card key={key} community={community} cardKey={key} item={item} send={sends.get(key)} gone={shown.gone.has(key)}
        expanded={openKey === key} otherOpen={openKey !== null && openKey !== key} onExpand={(on) => setOpenKey(on ? key : null)} onOpenThread={onOpenThread} />
    );
  };
  const notices = !!open && (!!failed || shown.waiting > 0);

  return (
    <main data-testid="my-turn-pane" className="@container flex min-w-0 flex-1 flex-col bg-surface-raised">
      <header className="flex min-h-[47px] flex-wrap items-center gap-x-3 gap-y-2 border-b border-border px-5 py-2 @max-[20rem]:px-3">
        <h1 className="shrink-0 whitespace-nowrap text-name font-semibold">{t('myTurn.title')}</h1>
        {open && shown.items.length > 0 && (
          <>
            <span data-testid="my-turn-summary" className="text-sub text-fg-muted">
              {open.truncated ? t('myTurn.summaryMore', { count: open.items.length }) : t('myTurn.summary', { count: pending.length, fresh })}
            </span>
            <div role="group" aria-label={t('myTurn.filterAria')} className="ml-auto flex flex-wrap gap-1.5">
              {FILTERS.map((f) => (
                <button key={f} type="button" aria-pressed={filter === f} data-testid={`my-turn-filter-${f}`}
                  onClick={() => { setFilter(f); setOpenKey(null); setPermitsOpen(f === 'permission'); }}
                  className={`whitespace-nowrap rounded-full border px-2.5 py-0.5 text-sub ${filter === f
                    ? 'border-link bg-state-active-surface font-semibold text-fg' : 'border-border-strong text-fg-muted hover:bg-surface-hover'}`}>
                  {filter === f && <span aria-hidden="true">✓ </span>}
                  {t(f === 'all' ? 'myTurn.filterAll' : KIND[f].label)} {f === 'all' ? pending.length : counts[f]}
                </button>
              ))}
            </div>
          </>
        )}
      </header>
      <div className="relative flex min-h-0 flex-1 flex-col">
      {/* 아래 여백은 늘 같다 — 겹쳐 뜬 알림에 끝 카드가 가려도 더 내려 볼 수 있고, 알림이 오가도 스크롤이 튀지 않는다.
          알림이 떠 있으면 스크롤 여백도 준다 — 키보드로 옮겨 간 버튼이 알림 뒤에 서지 않게. */}
      <div ref={list} className={`min-h-0 flex-1 overflow-y-auto px-5 @max-[20rem]:px-2 pb-72 pt-3 [overflow-anchor:none] ${notices ? 'scroll-pb-72' : ''}`}>
        <div className="flex max-w-[960px] flex-col gap-2.5">
          {snapshot.kind === 'checking' && <LoadingState shape="cards" label={t('myTurn.loading')} />}
          {!open && failed}
          {snapshot.kind === 'known' && shown.items.length === 0 && (
            <div data-testid="my-turn-empty"><EmptyState title={t('myTurn.empty')} detail={t('myTurn.emptyHint')} icon={<CheckGlyph size={28} width={1.5} />} /></div>
          )}
          {shown.items.length > 0 && visible.length === 0 && <EmptyState title={t('myTurn.emptyKind')} detail={t('myTurn.emptyKindHint')} />}
          <Section title={t('myTurn.section.decide')} id="decide" items={inSection('decide')} card={card} />
          {permits.length > 0 && (
            <section aria-label={t('myTurn.kind.permission')} data-testid="my-turn-section-permits">
              <button type="button" aria-expanded={permitsOpen} data-testid="my-turn-permits-toggle"
                onClick={() => { if (permitsOpen && permits.some((i) => itemKey(i) === openKey)) setOpenKey(null); setPermitsOpen(!permitsOpen); }}
                className="flex w-full flex-wrap items-baseline gap-x-1.5 rounded-row border border-border px-3 py-2 text-left text-sub text-fg-muted hover:bg-surface-hover">
                <span aria-hidden="true">{permitsOpen ? '▾' : '▸'}</span>
                <span className="font-semibold text-fg">{waitingPermits.length > 0 ? t('myTurn.permits.count', { count: waitingPermits.length }) : t('myTurn.kind.permission')}</span>
                {waitingPermits.some((i) => i.isNew) && <span className="font-semibold text-accent-text">· {t('myTurn.permits.fresh', { count: waitingPermits.filter((i) => i.isNew).length })}</span>}
                <span>· {t(waitingPermits.length > 0 ? 'myTurn.permits.goingOn' : 'myTurn.permits.allAnswered')}</span>
              </button>
              <ul className="flex flex-col gap-2.5 [&:not(:empty)]:mt-2.5">
                {/* 접어도 보내는 중이거나 보내지 못한 카드는 남긴다 — 되돌리기와 까닭이 거기에 있다. */}
                {permits.filter((i) => permitsOpen || itemKey(i) === openKey || HELD.has(sends.get(itemKey(i))?.k ?? '')).map(card)}
              </ul>
            </section>
          )}
          <Section title={t('myTurn.kind.blocked')} id="unfinished" items={inSection('unfinished')} card={card} />
          {open?.truncated && (
            <p data-testid="my-turn-truncated" className="rounded-row bg-surface-sunken px-3 py-2 text-sub text-fg-muted">
              {t('myTurn.truncated', { count: open.items.length })}
            </p>
          )}
        </div>
      </div>
      {notices && (
        <div data-testid="my-turn-notices" className="@container absolute inset-x-5 @max-[20rem]:inset-x-2 bottom-3 flex max-w-[960px] flex-col gap-2 [&>*]:shadow-float">
          {shown.waiting > 0 && (
            <p role="status" data-testid="my-turn-held" className="rounded-row border border-border-strong bg-surface-raised px-3 py-2 text-sub text-fg-muted">
              {t('myTurn.held', { count: shown.waiting })}
            </p>
          )}
          {failed}
        </div>
      )}
      </div>
    </main>
  );
}

/** 접힌 묶음에서도 보이는 보내기 상태. */
const HELD: ReadonlySet<string> = new Set<SendState['k']>(['wait', 'sending', 'fail', 'nocall', 'cancelled']);

function Section({ title, id, items, card }: { title: string; id: string; items: InboxTodayOpenItem[]; card: (item: InboxTodayOpenItem) => ReactNode }) {
  if (items.length === 0) return null;
  return (
    <section aria-label={title} data-testid={`my-turn-section-${id}`}>
      <h2 className="px-0.5 pb-1.5 pt-1 text-sub font-semibold text-fg-muted">{title}</h2>
      <ul className="flex flex-col gap-2.5">{items.map(card)}</ul>
    </section>
  );
}

function Card({ community, cardKey, item, send, gone, expanded, otherOpen, onExpand, onOpenThread }: {
  community: string; cardKey: string; item: InboxTodayOpenItem; send: SendState | undefined;
  /** 얼린 사이 서버 목록에서 빠졌다 — 다른 곳에서 끝났다. */
  gone: boolean;
  expanded: boolean;
  /** 다른 카드가 펼쳐져 있다 — 이 카드가 줄어 그 카드를 밀지 않게 한다. */
  otherOpen: boolean; onExpand: (on: boolean) => void; onOpenThread: (messageId: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams);
  const channel = useActiveStore((s) => s.channels.find((c) => c.id === item.channelId));
  const card = useRef<HTMLLIElement>(null);
  useMarkSeen(card, community, item);
  // 누른 버튼은 사라진다 — 키보드로 누른 사람의 자리를 이 카드에 남긴다.
  const hold = () => card.current?.focus();

  const handles = (text: string) => plainText(bodyWithHandles(text, accounts, groups, teams ?? undefined));
  const call = item.kind === 'blocked' ? callState(item) : null;
  // 원문은 `<…>` 안까지 남이 쓴 글이라 `handles` 와 같은 거르개를 지난 뒤에 읽는다.
  const harnessError = item.kind === 'blocked' && item.failure ? readHarnessError(handles(item.question)) : null;
  // 막힌 스레드 줄의 쓴 이는 스레드를 연 사람이다 — 멈춘 에이전트라고 적지 않는다.
  const agent = call === 'no_agent' || !item.authorId ? null : accounts[item.authorId]?.handle ?? null;
  const who = agent ?? t('common.someone');
  const place = channel ? `${channel.visibility === 'private' ? '🔒' : '#'}${channel.name}` : null;
  const named = effectiveThreadTitle({
    manual: item.threadTitle?.manual, agent: item.threadTitle?.agent, rule: item.threadExcerpt ? ruleTitleFromText(plainText(lineWithHandles(item.threadExcerpt, accounts, groups, teams ?? undefined))) : null,
  })?.text;
  // 에이전트나 사람이 단 제목도 거른다 — 서버는 방향 문자를 지우지 않는다.
  const thread = named ? plainText(named) : null;
  const kind = KIND[item.kind];
  const title = item.kind === 'ask' ? handles(item.question)
    : item.kind === 'permission' ? t(permitTitleKey(item), { who })
      : t(item.lapsedPermission ? 'myTurn.blocked.lapsed' : call === 'no_agent' ? 'myTurn.blocked.noResult' : call === 'thread' ? 'myTurn.blocked.waits' : 'myTurn.blocked.failed', { who });

  const queue = (job: Omit<SendJob, 'settled'>) => {
    // 부른 뒤에는 목록을 다시 묻지 않는다 — 에이전트가 움직여야 빠지므로 다음 주기로 충분하다.
    // 기다리는 동안은 보내기 상태가 줄을 얼린다 — 펼침은 여기서 끝낸다(남으면 보낸 뒤에도 얼어 있다).
    onExpand(false);
    queueSend(community, cardKey, job.act === 'call' ? job : { ...job, settled: () => void refreshMyTurn(community) });
    hold();
  };
  const permit = permitOf(item);
  const recheck = permit ? () => recheckPermit(community, cardKey, permit) : undefined;
  const answer = (act: 'answer' | 'deny' | 'permit', optionId: string, label: string) => queue({
    act, label, ...(act === 'permit' ? { recheck } : {}), run: async (): Promise<SendOutcome> => asOutcome(await getCommunityController(community).answerAsk(item.messageId!, optionId, item.channelId)),
  });
  const callAgain = () => {
    const body = t('speech.failure.retryDraft', { handle: who });
    // 열쇠를 누를 때 정한다 — 답을 못 받아 다시 보내도 글이 두 번 서지 않는다.
    const once = crypto.randomUUID();
    queue({
      act: 'call', label: t('myTurn.callAgain'), run: async () => {
        try {
          const c = getCommunityController(community);
          const { notified } = await c.api.postMessage(item.channelId, body, item.threadRootId, once);
          return notified && !notified.truncated && !notified.ids.includes(item.authorId!) ? { ok: false, nocall: true } : { ok: true };
        } catch (err) {
          return asOutcome({ status: Number((err as { status?: unknown }).status) || 0, message: err instanceof Error ? err.message : String(err) });
        }
      },
    });
  };

  const target = item.messageId ?? item.threadRootId;
  const openThread = (label: MessageKey = 'myTurn.openThread') => (
    <button type="button" onClick={() => onOpenThread(target)} className="rounded-row px-1.5 py-1 text-sub text-link hover:bg-surface-hover">{t(label)}</button>
  );
  const inThread = <ActionButton onClick={() => onOpenThread(target)}>{t('myTurn.pickInThread')}</ActionButton>;
  const sent = send?.k === 'sent';
  // 허락은 보내기 전까지 무엇을 허락하는지 보인다. 그 사이 다른 카드를 펼쳤으면 그것을 접을 때까지 남긴다.
  const detailKept = useRef(false);
  const showDetail = !!send && !expanded && ((send.k === 'wait' && send.job.act === 'permit') || (otherOpen && detailKept.current));
  useEffect(() => { detailKept.current = showDetail; });

  const controls = (() => {
    if (gone) return <><Note>{t('myTurn.gone')}</Note><Buttons>{openThread()}</Buttons></>;
    if (item.kind === 'ask') {
      return (
        <Buttons>
          {canAnswerInline(item) ? item.options!.map((o) => (
            <ActionButton key={o.id} variant={o.recommended ? 'solid' : 'normal'} onClick={() => answer('answer', o.id, o.label)}>
              {plainText(o.label)}
              {o.recommended && <span className="shrink-0 rounded-full border border-current px-1.5 text-meta font-bold">{t('myTurn.recommended')}</span>}
            </ActionButton>
          )) : inThread}
          {canAnswerInline(item) && openThread()}
        </Buttons>
      );
    }
    if (item.kind === 'permission') {
      if (expanded) {
        return (
          <MyTurnPermit item={item} who={who} place={place} thread={thread ?? null}
            choose={{
              permit: (label, run) => queue({ act: 'permit', label, run, recheck }), answer, threadButton: openThread(),
              pickButton: openThread('myTurn.pickInThread'), close: () => { onExpand(false); hold(); },
            }} />
        );
      }
      return (
        <>
          <Note mono={item.permissionRequest?.kind !== 'merge'}>{permitSummary(item, t)}</Note>
          <Buttons>
            {canExpand(item) ? <><ActionButton aria-expanded={false} data-testid="my-turn-expand" onClick={() => onExpand(true)}>{t('myTurn.expand')}</ActionButton>{openThread()}</> : inThread}
          </Buttons>
        </>
      );
    }
    const why = call === 'useless' ? 'myTurn.blocked.useless' : call === 'no_agent' ? 'myTurn.blocked.noAgent' : call === 'thread' ? 'myTurn.blocked.thread' : null;
    return (
      <>
        {harnessError ? <Note><HarnessErrorText error={harnessError} /></Note> : item.question && <Note mono={!!item.lapsedPermission}>{item.lapsedPermission ? plainText(item.question) : handles(item.question)}</Note>}
        {item.lapsedPermission && <Small>{t('myTurn.blocked.lapsedAt', { at: monthDayTime(item.createdAt, locale) })}</Small>}
        {call === 'not_allowed' && item.callDeniedAt ? <Failed title={t('myTurn.nocall')} detail={t('myTurn.nocallDetail', { who })} />
          : call === 'not_allowed' ? <Small>{t('myTurn.blocked.notAllowed', { who })}</Small> : why && <Small>{t(why)}</Small>}
        <Buttons>
          {call === 'can' && agent && <ActionButton onClick={callAgain}>{t('myTurn.callAgain')}</ActionButton>}
          {openThread()}
        </Buttons>
      </>
    );
  })();

  return (
    <li ref={card} tabIndex={-1} data-card={cardKey} data-testid={`my-turn-card-${item.kind}`} data-new={item.isNew || undefined} data-stale={item.staleHint ?? undefined} data-send={send?.k}
      className={`rounded-card border px-4 @max-[20rem]:px-2.5 pb-3.5 pt-3 [overflow-wrap:anywhere] ${sent || gone ? 'bg-surface' : 'bg-surface-raised'} ${
        item.isNew && !sent ? 'border-border-strong shadow-[inset_3px_0_0_var(--color-accent)]' : 'border-border'}`}>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sub text-fg-muted">
        <span className="inline-flex items-center gap-1.5 font-semibold text-fg">
          <span aria-hidden="true" className={`grid size-[18px] place-items-center rounded-sm ${kind.tone}`}>{kind.mark}</span>
          {t(item.lapsedPermission ? 'myTurn.kindOne.lapsed' : kind.one)}
        </span>
        <span className="min-w-0">{[place, call === 'no_agent' ? t('myTurn.agentUnknown') : agent].filter(Boolean).join(' · ')}</span>
        {item.isNew && !sent && <span className="whitespace-nowrap rounded-full border border-accent px-1.5 text-meta font-bold text-accent-text">{t('myTurn.newMark')}</span>}
        {item.staleHint && <span className="whitespace-nowrap rounded-full border border-dashed border-border-strong px-1.5 text-meta font-semibold">{t(STALE[item.staleHint])}</span>}
        <span className="ml-auto whitespace-nowrap" title={stampLabel(item.createdAt, locale)}>{monthDayLabel(item.createdAt, locale)}</span>
      </div>
      <h3 className={`mt-1.5 text-name font-semibold ${sent ? 'text-fg-muted' : 'text-fg'}`}>{title}</h3>
      {thread && <p className="text-sub text-fg-muted">{t('myTurn.thread', { title: thread })}</p>}
      {showDetail && <MyTurnPermit item={item} who={who} place={place} thread={thread ?? null} />}
      <SendArea send={send} who={who} openThread={openThread()} onUndo={() => { undoSend(community, cardKey); if (send?.k === 'wait' && send.job.act === 'permit') onExpand(true); hold(); }}
        onRetry={() => { if (send?.k === 'fail') { queueSend(community, cardKey, send.job); hold(); } }} onClear={() => clearSend(community, cardKey)}>
        {controls}
      </SendArea>
    </li>
  );
}

/** 보내기의 지금 모습. 보낼 것이 없으면(또는 되돌렸으면) 카드의 버튼을 그대로 둔다. */
function SendArea({ send, who, openThread, onUndo, onRetry, onClear, children }: {
  send: SendState | undefined; who: string; openThread: ReactNode; onUndo: () => void; onRetry: () => void; onClear: () => void; children: ReactNode;
}) {
  const t = useT();
  if (!send) return children;
  if (send.k === 'undone' || send.k === 'cancelled') {
    return <>{children}<p role="status" className="mt-2 text-sub text-fg-muted">{t(send.k === 'undone' ? 'myTurn.undone' : 'myTurn.cancelled')}</p></>;
  }
  const { act, label } = send.job;
  if (send.k === 'wait') {
    return (
      <div data-testid="my-turn-wait" className="mt-2.5 flex flex-wrap items-center gap-3 rounded-row border border-link bg-state-active-surface px-3 py-2.5">
        <span aria-hidden="true" className="grid size-[26px] shrink-0 place-items-center rounded-full border-2 border-link text-sub font-bold text-link">{send.left}</span>
        <div role="status" className="min-w-0 flex-[1_1_220px]">
          <p className="font-semibold">{t('myTurn.wait', { label: plainText(label) })}</p>
          <p className="text-sub text-fg-muted">
            {act === 'call' && `${t('myTurn.waitCall', { who })} `}{t(act === 'permit' ? 'myTurn.waitPermit' : 'myTurn.waitLeave')}
          </p>
        </div>
        <ActionButton size="sm" onClick={onUndo}>{t('myTurn.undo')}</ActionButton>
      </div>
    );
  }
  if (send.k === 'sending') return <p role="status" className="mt-2.5 text-body text-fg-muted">{t('myTurn.sending')}</p>;
  if (send.k === 'sent') {
    return (
      <div role="status" data-testid="my-turn-sent" className="mt-2.5 flex flex-wrap items-center gap-2 text-body text-fg-muted">
        <span aria-hidden="true" className="text-link"><CheckGlyph size={16} /></span>
        <span className="min-w-0 flex-[1_1_200px]">
          {act === 'call' ? t('myTurn.sent.call', { who })
            : t(act === 'permit' ? 'myTurn.sent.permit' : act === 'deny' ? 'myTurn.sent.deny' : 'myTurn.sent.answer', { label: plainText(label) })}
        </span>
        {openThread}
      </div>
    );
  }
  if (send.k === 'nocall') return <Failed title={t('myTurn.nocall')} detail={t('myTurn.nocallDetail', { who })} action={openThread} />;
  const { why, reason } = send.failure;
  const detail = why === 'ended' ? t('myTurn.fail.ended')
    : why === 'unknown' ? t('myTurn.fail.unknown') : reason ?? t('myTurn.fail.refused');
  return (
    <Failed detail={detail}
      title={t(why === 'ended' ? 'myTurn.fail.titleEnded' : why === 'unknown' ? 'myTurn.fail.titleUnknown' : act === 'permit' ? 'myTurn.fail.titlePermit' : act === 'call' ? 'myTurn.nocall' : 'myTurn.fail.title')}
      // 허락은 다시 보내지 않는다 — 카드를 다시 펼쳐 지금 값을 보고 고른다.
      action={<>{why !== 'ended' && <ActionButton size="sm" onClick={act === 'permit' ? onClear : onRetry}>{t(act === 'permit' ? 'myTurn.reopen' : 'myTurn.retry')}</ActionButton>}{openThread}</>} />
  );
}

function asOutcome(err: { status: number; code?: string; message: string } | null): SendOutcome {
  if (!err) return { ok: true };
  if (err.status === 0 || err.status >= 500) return { ok: false, why: 'unknown' };
  // 위임장·일 때문에 막힌 409 는 카드가 아직 열려 있다.
  if ((err.status === 409 && err.code !== 'mandate_unavailable' && err.code !== 'work_closed') || err.status === 404) return { ok: false, why: 'ended' };
  return { ok: false, why: 'refused', reason: err.message };
}

/** 긴 이름은 카드 밖으로 넘치지 않고 접힌다. */
function Buttons({ children }: { children: ReactNode }) {
  return (
    <div className="mt-2.5 flex flex-wrap items-center gap-2 [&_.action-button]:h-auto [&_.action-button]:min-h-[32px] [&_.action-button]:max-w-full [&_.action-button]:shrink [&_.action-button]:whitespace-normal [&_.action-button]:py-1 [&_.action-button]:text-left">
      {children}
    </div>
  );
}
const Small = ({ children }: { children: ReactNode }) => <p className="mt-2 text-sub text-fg-muted">{children}</p>;
const Note = ({ children, mono = false }: { children: ReactNode; mono?: boolean }) => (
  <div className={`mt-2 whitespace-pre-wrap rounded-row bg-surface-sunken px-2.5 py-1.5 text-sub ${mono ? 'font-mono' : ''}`}>{children}</div>
);
function Failed({ title, detail, action }: { title: string; detail: ReactNode; action?: ReactNode }) {
  return (
    <div role="alert" data-testid="my-turn-failed" className="mt-2.5 flex flex-wrap items-center gap-3 rounded-row border border-accent bg-accent-surface px-3 py-2.5">
      <span aria-hidden="true" className="grid size-5 shrink-0 place-items-center rounded-sm bg-accent text-fg-on-strong"><CrossGlyph /></span>
      <div className="min-w-0 flex-[1_1_220px]"><p className="font-semibold">{title}</p><p className="text-sub text-fg-muted">{detail}</p></div>
      {action}
    </div>
  );
}

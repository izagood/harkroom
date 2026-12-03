import { useState } from 'react';
import type { InboxTodayOpenItem } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { canAnswerInline, groupMyTurn, refreshMyTurn, useMyTurn, type MyTurnKind } from '../lib/myTurn';
import { bodyWithHandles } from '../lib/mention';
import { shortStampLabel, stampLabel } from '../lib/day';
import { errorTextNow } from '../lib/errorText';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';

/**
 * 「내 차례」 가운데 화면(s219, 소유자 2026-12-02 A안). **여러 스레드의 열린 카드 모음만** 그린다 —
 * 시안에 있던 「오늘 끝」 목록·도는 중/기다림 수는 이 판에 넣지 않았다(결정: 모음만).
 *
 * 자리는 `AgentTower` 와 같다: 본문(채널) 자리를 잠시 빌리고, 스레드는 오른쪽 형제 패널로 연다.
 * 스레드를 여는 순간 본문을 채널로 되돌리는 일은 부르는 쪽(`Workspace`)이 한다.
 */

const GROUP_LABEL: Record<MyTurnKind, MessageKey> = {
  permission: 'myTurn.group.permission',
  ask: 'myTurn.group.ask',
  blocked: 'myTurn.group.blocked',
};

/** 묶음 표지. 색만으로 가르지 않게 글자(! ? ×)를 같이 둔다 — 색각 차이·흑백 캡처에서도 읽힌다. */
const GROUP_MARK: Record<MyTurnKind, { glyph: string; tone: string }> = {
  permission: { glyph: '!', tone: 'bg-warning-surface text-warning' },
  ask: { glyph: '?', tone: 'bg-accent-surface text-accent-text' },
  blocked: { glyph: '×', tone: 'bg-danger-surface text-danger' },
};

const STALE_LABEL: Record<'thread_done' | 'newer_card', MessageKey> = {
  thread_done: 'myTurn.stale.threadDone',
  newer_card: 'myTurn.stale.newerCard',
};

export function MyTurnPane({ onOpenThread }: {
  /**
   * 카드의 스레드로 간다. 인자는 **카드 글 id**(없으면 스레드 머리) — `openMessage` 가 그 글까지
   * 데려가므로 사람이 스레드 안에서 카드를 다시 찾지 않는다.
   */
  onOpenThread: (messageId: string) => void;
}) {
  const t = useT();
  const snapshot = useMyTurn(true);

  return (
    <main data-testid="my-turn-pane" className="flex min-w-0 flex-1 flex-col bg-surface-raised">
      <header className="flex items-center gap-2 border-b border-border px-4 py-2">
        <h1 className="shrink-0 whitespace-nowrap px-1 text-name font-semibold">{t('myTurn.title')}</h1>
      </header>
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto px-4 pb-6 pt-2">
        {snapshot.kind === 'checking' && (
          <p className="px-1 py-6 text-meta text-fg-subtle">{t('myTurn.loading')}</p>
        )}
        {snapshot.kind === 'unknown' && (
          <div role="alert" className="mt-3 flex items-center gap-2 rounded-card border border-danger-border bg-danger-surface px-3 py-2 text-meta text-danger">
            <span className="min-w-0 flex-1">{t('myTurn.loadFailed', { reason: snapshot.reason })}</span>
            <button className="shrink-0 rounded-row px-2 py-0.5 hover:bg-surface-hover" onClick={() => void refreshMyTurn()}>
              {t('myTurn.retry')}
            </button>
          </div>
        )}
        {snapshot.kind === 'known' && snapshot.open.items.length === 0 && (
          <div data-testid="my-turn-empty" className="grid flex-1 place-items-center py-10 text-center text-fg-muted">
            <div>
              <div aria-hidden="true" className="mb-1 text-title text-success">✓</div>
              <p className="text-body font-semibold text-fg">{t('myTurn.empty')}</p>
              <p className="mt-1 text-meta">{t('myTurn.emptyHint')}</p>
            </div>
          </div>
        )}
        {snapshot.kind === 'known' && groupMyTurn(snapshot.open.items).map((group) => (
          <section key={group.kind} aria-label={t(GROUP_LABEL[group.kind])} className="mt-3">
            <h2 className="mb-1.5 px-1 text-meta font-semibold text-fg-muted">
              {t(GROUP_LABEL[group.kind])} · {group.items.length}
            </h2>
            <ul className="flex flex-col gap-1.5">
              {group.items.map((item) => (
                <MyTurnCard key={`${item.kind}:${item.messageId ?? item.permissionRequestId ?? item.threadRootId}`} item={item} onOpenThread={onOpenThread} />
              ))}
            </ul>
          </section>
        ))}
        {snapshot.kind === 'known' && snapshot.open.truncated && (
          <p data-testid="my-turn-truncated" className="mt-3 rounded-row border border-dashed border-border-strong px-3 py-2 text-center text-meta text-fg-muted">
            {t('myTurn.truncated')}
          </p>
        )}
      </div>
    </main>
  );
}

function MyTurnCard({ item, onOpenThread }: { item: InboxTodayOpenItem; onOpenThread: (messageId: string) => void }) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams);
  const channel = useActiveStore((s) => s.channels.find((c) => c.id === item.channelId));
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const mark = GROUP_MARK[item.kind];
  const author = item.authorId ? accounts[item.authorId]?.handle ?? null : null;
  const channelLabel = channel ? `${channel.visibility === 'private' ? '🔒' : '#'}${channel.name}` : null;
  // 권한 규칙은 고정폭으로, 줄바꿈을 허락한다 — 긴 kubectl 규칙도 끝까지 읽혀야 승인 여부를 정한다.
  const isRule = item.kind === 'permission';
  const question = isRule ? item.question : bodyWithHandles(item.question, accounts, groups, teams ?? undefined);
  const target = item.messageId ?? item.threadRootId;

  const answer = async (optionId: string) => {
    if (!item.messageId) return;
    setBusy(optionId);
    setError(null);
    try {
      await getController().api.answerAsk(item.channelId, item.messageId, optionId);
    } catch (err) {
      // 409(먼저 누른 사람이 있다)도 여기로 온다. 문구는 서버 것을 그대로 옮기고, 목록을 다시 받아
      // 이미 닫힌 카드를 치운다.
      setError(t('myTurn.answerFailed', { reason: errorTextNow(err) }));
    } finally {
      setBusy(null);
      void refreshMyTurn();
    }
  };

  return (
    <li
      data-testid={`my-turn-card-${item.kind}`}
      data-new={item.isNew || undefined}
      data-stale={item.staleHint ?? undefined}
      className={`grid grid-cols-[auto_1fr_auto] items-start gap-x-2.5 gap-y-1 rounded-card border bg-surface px-3 py-2.5 ${
        item.isNew ? 'border-accent shadow-[inset_3px_0_0_var(--color-accent)]' : 'border-border'
      } ${item.staleHint ? 'opacity-75' : ''}`}
    >
      <span aria-hidden="true" className={`grid h-[22px] w-[22px] place-items-center rounded-row text-meta font-bold ${mark.tone}`}>
        {mark.glyph}
      </span>
      {/* 권한 규칙은 자르지 않는다 — 끝(`:*`·대상 인자)이 잘리면 무엇을 허락하는 카드인지 목록에서 잘못 읽힌다. 질문 글만 두 줄로 줄인다. */}
      <p className={`min-w-0 text-body font-semibold [overflow-wrap:anywhere] ${isRule ? 'font-mono text-meta' : 'line-clamp-2'}`} title={question}>
        {item.isNew && <span className="sr-only">{t('myTurn.newMark')} · </span>}
        {question}
      </p>
      <span className="whitespace-nowrap text-meta text-fg-subtle" title={stampLabel(item.createdAt, locale)}>
        {shortStampLabel(item.createdAt, locale)}
      </span>
      <div className="col-start-2 flex min-w-0 flex-wrap items-center gap-1.5 text-meta text-fg-muted">
        {channelLabel && <span className="truncate">{channelLabel}</span>}
        {channelLabel && author && <span aria-hidden="true">·</span>}
        {author && <span>{author}</span>}
        {item.staleHint && (
          <span className="rounded-full bg-surface-sunken px-1.5 text-fg-muted">{t(STALE_LABEL[item.staleHint])}</span>
        )}
      </div>
      {item.reason && (
        <p className="col-span-2 col-start-2 rounded-row bg-surface-sunken px-2 py-1 text-meta text-fg-muted [overflow-wrap:anywhere]">
          {item.reason}
        </p>
      )}
      <div className="col-span-2 col-start-2 mt-1 flex flex-wrap items-center gap-1.5">
        {canAnswerInline(item) && item.options!.map((option) => (
          <button
            key={option.id}
            disabled={busy !== null}
            onClick={() => void answer(option.id)}
            className="max-w-full truncate rounded-row border border-border bg-surface-raised px-2.5 py-1 text-meta text-fg hover:bg-surface-hover disabled:opacity-50"
          >
            {option.label}
          </button>
        ))}
        <button
          onClick={() => onOpenThread(target)}
          className="rounded-row px-2 py-1 text-meta text-link hover:bg-surface-hover"
        >
          {item.kind === 'ask' && !canAnswerInline(item) && item.options?.length ? t('myTurn.pickInThread') : t('myTurn.openThread')}
        </button>
      </div>
      {error && <p role="alert" className="col-span-2 col-start-2 text-meta text-danger">{error}</p>}
    </li>
  );
}

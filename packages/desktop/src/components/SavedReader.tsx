import { useEffect, useState, type MouseEvent } from 'react';
import type { SavedMessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useSavedList } from '../state/savedList';
import { displayBody } from '../lib/mention';
import { monthDayLabel, stampLabel } from '../lib/day';
import { errorText } from '../lib/errorText';
import { useLocale, useT } from '../i18n/useT';
import { Attachments } from './Attachments';
import { Identity } from './Identity';
import { MessageBody } from './MessageBody';
import { useSavedPlace } from './SavedMessages';
import type { SectionId } from './settings/sections';
import { shownHandle } from '../lib/accountNames';

const NO_TEAMS_FALLBACK: never[] = [];

const BUTTON = 'inline-flex h-8 items-center whitespace-nowrap rounded-row border px-3 text-body font-semibold disabled:opacity-60';
const NORMAL = `${BUTTON} border-border-strong bg-surface-raised text-fg enabled:hover:bg-surface-hover`;
/** 이 화면의 주 버튼은 검정이다 — 주황은 「내 차례」에 답하는 버튼에만 쓴다. */
const SOLID = `${BUTTON} border-fg bg-fg text-surface hover:opacity-90`;

/**
 * 저장한 글을 읽는 칸 — 본문(채널) 자리를 빌린다. 왼쪽에서 고른 글이 여기 서고, 그 글이 있는
 * 채널로는 [스레드에서 열기]를 눌러야 옮겨 간다.
 *
 * 읽는 중에 글이 지워지거나 볼 수 없게 되면 목록(`state/savedList`)이 그 행의 글을 비우고, 이 칸은
 * 같은 렌더에 까닭만 남긴다 — 본문·쓴 사람·채널 이름을 따로 들고 있지 않는다.
 */
export function SavedReader({ onOpenThread, onOpenProfile, onOpenSettings }: {
  onOpenThread: (messageId: string) => void;
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const placeOf = useSavedPlace();
  const { load, selected } = useSavedList();
  const row = load.kind === 'ready' ? selected : null;
  const when = row && (row.message?.createdAt ?? row.createdAt);

  return (
    <main data-testid="saved-reader" className="flex min-w-0 flex-1 flex-col bg-surface">
      <header className="flex min-w-0 items-center gap-2.5 border-b border-border px-5 py-2">
        <h1 className="shrink-0 whitespace-nowrap text-name font-semibold">{t('saved.label')}</h1>
        {row && when && (
          <span className="min-w-0 truncate text-meta text-fg-muted" title={stampLabel(when, locale)}>
            {placeOf(row)}{' · '}
            {row.message ? monthDayLabel(when, locale) : t('saved.savedOn', { date: monthDayLabel(when, locale) })}
          </span>
        )}
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-6">
        {row ? (
          <SavedCard key={row.messageId} row={row} onOpenThread={onOpenThread} onOpenProfile={onOpenProfile} onOpenSettings={onOpenSettings} />
        ) : (
          <p data-testid="saved-reader-empty" className="py-20 text-center text-body font-semibold text-fg">
            {load.kind === 'loading' ? t('saved.loading') : load.kind === 'error' ? t('saved.readFailed') : t('saved.noneSelected')}
          </p>
        )}
      </div>
    </main>
  );
}

function SavedCard({ row, onOpenThread, onOpenProfile, onOpenSettings }: {
  row: SavedMessageRow;
  onOpenThread: (messageId: string) => void;
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS_FALLBACK;
  const meId = useActiveStore((s) => s.me?.id);
  const { toggle, unsave } = useSavedList();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const { message } = row;
  const gone = message === null;
  useEffect(() => setFailed(null), [gone]);

  // 한 번 누르면 다음 글이 같은 자리에 선다 — 두 번 누름의 둘째가 그 글까지 치우지 않게 한다.
  const once = (run: () => void) => (e: MouseEvent) => { if (e.detail <= 1) run(); };
  const drop = once(() => {
    setBusy(true);
    setFailed(null);
    // 성공하면 이 행이 목록에서 빠져 칸이 다음 글로 바뀐다.
    unsave(row).catch((err: unknown) => { setFailed(errorText(err, t)); }).finally(() => setBusy(false));
  });
  const failure = failed !== null && (
    <p role="alert" className="mt-2 text-meta text-danger [overflow-wrap:anywhere]">{t('saved.unsaveFailed', { reason: failed })}</p>
  );

  if (message === null) {
    return (
      <article data-testid="saved-reader-gone" className="max-w-[960px] rounded-card border border-border bg-surface-raised px-5 py-10 text-center">
        <span className="mx-auto mb-3 grid size-11 place-items-center rounded-full bg-surface-sunken text-fg-muted">
          <svg aria-hidden="true" width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
            {row.deleted ? <path d="m5 5 10 10M15 5 5 15" /> : <><rect x="4" y="9" width="12" height="8" rx="1.5" /><path d="M6.5 9V6.5a3.5 3.5 0 0 1 7 0V9" /></>}
          </svg>
        </span>
        <h2 className="text-body font-semibold text-fg">{row.deleted ? t('saved.deletedTitle') : t('saved.unavailableTitle')}</h2>
        <p className="mx-auto mb-3.5 mt-1.5 max-w-[440px] break-keep text-body text-fg-muted">
          {row.deleted ? t('saved.deletedDetail') : t('saved.unavailableDetail')}
        </p>
        <button data-testid="saved-reader-unsave" disabled={busy} onClick={drop} className={NORMAL}>{t('saved.unsave')}</button>
        {failure}
      </article>
    );
  }

  const author = accounts[message.authorId];
  const refIds = Array.isArray(message.meta.mentionRefs) ? (message.meta.mentionRefs as unknown[]).filter((id): id is string => typeof id === 'string') : undefined;
  const body = displayBody(message, accounts, groups, teams);
  return (
    <article data-testid="saved-reader-message" className="max-w-[960px] rounded-card border border-border bg-surface-raised px-[18px] py-4">
      <div className="flex gap-3">
        <Identity account={author} className="h-8 w-8 shrink-0 text-body" variant="avatar" />
        <div className="min-w-0 flex-1">
          <p className="flex flex-wrap items-baseline gap-x-2">
            <b className="text-name font-semibold">{message.authorId === meId ? t('saved.me') : shownHandle(author, t)}</b>
            <span className="text-meta text-fg-muted">{stampLabel(message.createdAt, locale)}</span>
          </p>
          {body.trim() && (
            <MessageBody body={body} messageId={message.id} createdAt={message.createdAt} refIds={refIds} onOpenProfile={onOpenProfile} onOpenSettings={onOpenSettings} />
          )}
          <Attachments attachments={message.attachments} message={message} />
        </div>
      </div>
      <div className="mt-3.5 flex flex-wrap items-center gap-2">
        <button data-testid="saved-reader-open" onClick={() => onOpenThread(row.messageId)} className={SOLID}>{t('saved.openThread')}</button>
        <button data-testid="saved-reader-toggle" onClick={once(() => toggle(row))} className={NORMAL}>
          {row.state === 'open' ? t('saved.markDone') : t('saved.markOpen')}
        </button>
        <button data-testid="saved-reader-unsave" disabled={busy} onClick={drop} className="h-8 rounded-row px-1.5 text-body text-fg-muted enabled:hover:underline disabled:opacity-60">
          {t('saved.unsave')}
        </button>
      </div>
      {failure}
    </article>
  );
}

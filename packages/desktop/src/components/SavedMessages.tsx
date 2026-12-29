import type { SavedMessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useSavedList, type SavedTab } from '../state/savedList';
import { displayBody } from '../lib/mention';
import { monthDayLabel, stampLabel } from '../lib/day';
import { savedPlace, savedPreview } from '../lib/savedText';
import { useLocale, useT } from '../i18n/useT';
import { shownHandle } from '../lib/accountNames';

/** 빈 배열 리터럴을 매 렌더 새로 만들지 않는다. */
const NO_TEAMS_FALLBACK: never[] = [];

/** 글이 있는 곳의 이름 — 못 보는 곳이면 그렇다고만 말한다(`savedPlace`). 목록과 읽기 칸이 함께 쓴다. */
export function useSavedPlace(): (row: SavedMessageRow) => string {
  const t = useT();
  const channels = useActiveStore((s) => s.channels);
  const dms = useActiveStore((s) => s.dms);
  const accounts = useActiveStore((s) => s.accounts);
  const meId = useActiveStore((s) => s.me?.id ?? null);
  return (row) => {
    const place = savedPlace(row, { channels, dms, accounts, meId }, t);
    return place === null ? t('saved.hiddenChannel') : place || t('sidebar.dm.justMe');
  };
}

export function CheckGlyph() {
  return (
    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
      <path d="m3.5 8.5 3 3 6-7" />
    </svg>
  );
}

/**
 * 저장한 글 목록 — 레일의 「저장」을 고르면 사이드바에 선다. 줄을 누르면 본문 자리의 읽기 칸
 * (`SavedReader`)에 그 글이 서고, 목록은 그대로 남는다.
 *
 * 조회 실패를 빈 목록으로 삼키지 않는다 — "저장한 것이 없다"와 "못 읽었다"는 다른 화면이다.
 */
export function SavedMessages() {
  const t = useT();
  const { entries, load, tab, setTab, retry, counts, nothing } = useSavedList();

  const chip = (value: SavedTab, label: string) => (
    <button
      role="tab"
      aria-selected={tab === value}
      data-testid={`saved-tab-${value}`}
      className={`whitespace-nowrap rounded-full border px-2.5 py-0.5 text-meta ${
        tab === value ? 'border-link bg-state-active-surface font-semibold text-fg' : 'border-border-strong text-fg-muted hover:bg-surface-raised'
      }`}
      onClick={() => setTab(value)}
    >
      {counts ? t('saved.tabCount', { label, count: counts[value] }) : label}
    </button>
  );

  return (
    <section aria-label={t('saved.label')} data-testid="saved-panel">
      <h2 className="px-2 pb-2 text-body font-bold text-fg">{t('saved.label')}</h2>
      {!nothing && (
        <div role="tablist" aria-label={t('saved.label')} className="mb-2 flex flex-wrap items-center gap-1.5 px-2">
          {chip('open', t('saved.tabOpen'))}
          {chip('done', t('saved.tabDone'))}
        </div>
      )}
      {load.kind === 'error' && (
        <div role="alert" className="mx-1 rounded-row border border-danger-border bg-danger-surface p-2.5 text-meta text-danger [overflow-wrap:anywhere]">
          <p className="font-semibold">{t('saved.listFailed')}</p>
          <p className="mt-0.5 text-fg-muted">{load.message}</p>
          <button onClick={retry} className="mt-2 rounded-row border border-border-strong bg-surface-raised px-2.5 py-1 font-semibold text-fg hover:bg-surface-hover">
            {t('saved.retry')}
          </button>
        </div>
      )}
      {load.kind === 'loading' && <p role="status" className="px-2 text-meta text-fg-muted">{t('saved.loading')}</p>}
      {load.kind === 'ready' && entries.length === 0 && (
        <div data-testid="saved-empty" className="break-keep px-3 py-10 text-center text-meta text-fg-muted">
          <p className="mb-1 text-body font-semibold text-fg">
            {nothing ? t('saved.empty') : tab === 'open' ? t('saved.emptyOpen') : t('saved.emptyDone')}
          </p>
          {nothing && t('saved.emptyHint')}
        </div>
      )}
      {load.kind === 'ready' && entries.length > 0 && (
        <ul className="flex flex-col gap-0.5">{entries.map((row) => <SavedRow key={row.messageId} row={row} />)}</ul>
      )}
    </section>
  );
}

/**
 * 줄 하나. 바깥을 `<button>` 으로 감싸지 않는다 — 안의 체크 버튼이 버튼 안의 버튼이 된다.
 * 지워졌거나 볼 수 없는 글에는 체크가 없다: 할 일로 남겨 둘 내용이 없고, 읽기 칸에서 저장을 푼다.
 */
function SavedRow({ row }: { row: SavedMessageRow }) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  // 집합·팀 토큰(#845)도 이름으로 되돌린다 — 안 주면 미리보기에 `@알 수 없음` 이 뜬다.
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS_FALLBACK;
  const meId = useActiveStore((s) => s.me?.id);
  const placeOf = useSavedPlace();
  const { selected, select, toggle, failures } = useSavedList();
  const { message } = row;
  const on = selected?.messageId === row.messageId;
  const failure = failures[row.messageId];
  const when = message?.createdAt ?? row.createdAt;
  const author = message && (message.authorId === meId ? t('saved.me') : shownHandle(accounts[message.authorId], t));
  const checkLabel = row.state === 'open' ? t('saved.markDone') : t('saved.markOpen');
  const files = message?.attachments.map((a) => a.filename).join(', ') ?? '';

  return (
    <li className={`rounded-row ${on ? 'bg-surface-raised ring-1 ring-border' : 'hover:bg-surface-hover'}`}>
      <div className="flex items-start gap-2 p-2">
        <button
          data-testid={`saved-entry-${row.messageId}`}
          aria-current={on ? 'true' : undefined}
          onClick={() => select(row.messageId)}
          className="flex min-w-0 flex-1 flex-col gap-0.5 text-left"
        >
          <span className="flex w-full min-w-0 items-center gap-1.5 text-meta text-fg-muted">
            <span className="min-w-0 truncate">{placeOf(row)}{author && ` · ${author}`}</span>
            <span className="ml-auto shrink-0" title={stampLabel(when, locale)}>
              {message ? monthDayLabel(when, locale) : t('saved.savedOn', { date: monthDayLabel(when, locale) })}
            </span>
          </span>
          {message ? (
            <span className="line-clamp-2 text-fg [overflow-wrap:anywhere]">
              {savedPreview(displayBody(message, accounts, groups, teams)) || files}
            </span>
          ) : (
            <span className="text-meta text-fg-muted">
              <b className="font-semibold">{row.deleted ? t('saved.deleted') : t('saved.unavailable')}</b>
              {' · '}
              {row.deleted ? t('saved.deletedWhy') : t('saved.unavailableWhy')}
            </span>
          )}
        </button>
        {message && (
          <button
            data-testid={`saved-toggle-${row.messageId}`}
            aria-label={checkLabel}
            title={checkLabel}
            onClick={() => toggle(row)}
            className={`grid size-7 shrink-0 place-items-center rounded-row border ${
              row.state === 'done' ? 'border-link bg-state-active-surface text-link' : 'border-border-strong bg-surface-raised text-fg-muted hover:bg-surface-hover'
            }`}
          >
            <CheckGlyph />
          </button>
        )}
      </div>
      {failure && (
        <p role="status" data-testid={`saved-move-failed-${row.messageId}`} title={failure.reason} className="px-2 pb-2 text-meta text-danger">
          <span aria-hidden="true">✗ </span>
          {failure.to === 'done' ? t('saved.moveDoneFailed') : t('saved.moveOpenFailed')}{' '}
          <button onClick={() => toggle(row)} className="font-semibold text-link hover:underline">{t('saved.retry')}</button>
        </p>
      )}
    </li>
  );
}

import { useEffect, useMemo, useState } from 'react';
import type { ThreadResultRow } from '@harkroom/shared';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';
import { ApiError } from '../lib/api';
import { setLaneView } from '../lib/laneView';
import { filterResults, groupResults, type ResultKindFilter } from '../lib/threadResults';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';

/** 한 번에 받는 줄 수 — 서버 최대값. 끝(`hasMore: false`)까지 넘긴다(200 상한 없음). */
const PAGE_LIMIT = 500;

const KINDS: readonly { id: ResultKindFilter; key: MessageKey }[] = [
  { id: 'all', key: 'thread.results.kind.all' },
  { id: 'artifact', key: 'thread.results.kind.artifact' },
  { id: 'report', key: 'thread.results.kind.report' },
  { id: 'merge', key: 'thread.results.kind.merge' },
  { id: 'ask', key: 'thread.results.kind.ask' },
];

const KIND_LABEL: Record<ThreadResultRow['result']['kind'], MessageKey> = {
  artifact: 'thread.results.kind.artifact',
  report: 'thread.results.kind.report',
  merge: 'thread.results.kind.merge',
  ask: 'thread.results.kind.ask',
};

type Load =
  | { state: 'loading' }
  | { state: 'ready'; rows: ThreadResultRow[] }
  | { state: 'unsupported' }
  | { state: 'failed' };

/**
 * 스레드 「결과물」 탭(s132 D) — 글 목록 대신 미리보기·보고·PR(머지 줄)·카드만 보인다.
 * `GET …/threads/:rootId/results` 를 `hasMore` 가 거짓이 될 때까지 넘겨 모두 받는다. 옛 서버(404)면 조용한 한 줄로 물러난다.
 * 「자리로」는 보기를 「대화」로 되돌리고 검색·링크와 **같은** 강조 점프(`openMessage`)로 그 글에 간다 — 접힌 작업 띠도 그 길이 편다.
 */
export function ThreadResults({ channelId, rootId, refreshKey = 0 }: { channelId: string; rootId: string; refreshKey?: number }) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const [load, setLoad] = useState<Load>({ state: 'loading' });
  const [kind, setKind] = useState<ResultKindFilter>('all');
  const [query, setQuery] = useState('');

  useEffect(() => {
    let alive = true;
    void (async () => {
      const api = getController().api;
      const seen = new Map<string, ThreadResultRow>();
      let before: number | null = null;
      try {
        for (;;) {
          const page = await api.threadResults(channelId, rootId, { before, limit: PAGE_LIMIT });
          if (!alive) return;
          for (const r of page.messages) seen.set(r.id, r);
          if (!page.hasMore || page.nextBefore == null || page.nextBefore === before) break;
          before = page.nextBefore;
        }
        setLoad({ state: 'ready', rows: [...seen.values()].sort((a, b) => a.seq - b.seq) });
      } catch (err) {
        if (!alive) return;
        setLoad(err instanceof ApiError && err.status === 404 ? { state: 'unsupported' } : { state: 'failed' });
      }
    })();
    return () => { alive = false; };
  }, [channelId, rootId, refreshKey]);

  const entries = useMemo(
    () => (load.state === 'ready' ? groupResults(load.rows, (id) => accounts[id]?.kind === 'human') : []),
    [load, accounts],
  );
  const shown = useMemo(() => filterResults(entries, kind, query), [entries, kind, query]);

  const jump = (row: ThreadResultRow) => {
    setLaneView(meId, 'chat');
    void getController().openMessage(row.id, row);
  };

  if (load.state !== 'ready') {
    const key: MessageKey = load.state === 'loading' ? 'thread.results.loading'
      : load.state === 'unsupported' ? 'thread.results.unsupported' : 'thread.results.failed';
    return <div data-testid={`thread-results-${load.state}`} className="flex-1 px-4 py-3 text-meta text-fg-muted">{t(key)}</div>;
  }
  return (
    <div data-testid="thread-results" className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-wrap items-center gap-1 border-b border-border px-4 py-2">
        <input
          data-testid="thread-results-search"
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t('thread.results.search')}
          aria-label={t('thread.results.search')}
          className="mr-1 min-w-0 flex-1 rounded-row border border-border bg-surface px-2 py-px text-meta"
        />
        {KINDS.map((k) => (
          <button
            key={k.id}
            type="button"
            aria-pressed={kind === k.id}
            data-testid={`thread-results-kind-${k.id}`}
            onClick={() => setKind(k.id)}
            className={kind === k.id
              ? 'rounded-row bg-fg px-2 py-px text-meta font-semibold text-surface'
              : 'rounded-row px-2 py-px text-meta text-fg-muted hover:bg-surface-sunken'}
          >
            {t(k.key)}
          </button>
        ))}
      </div>
      <div className="flex-1 overflow-y-auto py-1">
        {shown.length === 0 && (
          <div data-testid="thread-results-empty" className="px-4 py-3 text-meta text-fg-muted">
            {t(entries.length === 0 ? 'thread.results.empty' : 'thread.results.noMatch')}
          </div>
        )}
        {shown.map((e) => (
          <div key={e.key} data-testid="thread-result-entry" data-message-id={e.row.id}
            className="flex items-start gap-2 px-4 py-1.5 hover:bg-surface-sunken">
            <div className="min-w-0 flex-1">
              <div className="flex items-baseline gap-2">
                <span className="shrink-0 text-meta text-fg-muted">{t(KIND_LABEL[e.kind])}</span>
                <span data-testid="thread-result-title" className="truncate">{e.title}</span>
              </div>
              <div className="flex flex-wrap gap-2 text-meta text-fg-muted">
                <span>{accounts[e.row.authorId]?.displayName ?? ''}</span>
                <span>{new Date(e.row.createdAt).toLocaleString(locale, { dateStyle: 'short', timeStyle: 'short' })}</span>
                {e.versions && (
                  <span data-testid="result-versions">{t('thread.result.versions', { version: e.versions.version, count: e.versions.count })}</span>
                )}
                {e.answer && (
                  <span data-testid="result-answered" className="text-state-done">
                    {e.answer.label == null ? t('thread.result.answered') : t('thread.result.answeredWith', { label: e.answer.label })}
                  </span>
                )}
              </div>
            </div>
            <button
              type="button"
              data-testid="thread-result-jump"
              title={t('thread.results.jumpTitle')}
              onClick={() => jump(e.row)}
              className="shrink-0 rounded-row px-2 py-px text-meta text-fg-muted hover:bg-surface-sunken hover:text-fg"
            >
              {t('thread.results.jump')}
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}

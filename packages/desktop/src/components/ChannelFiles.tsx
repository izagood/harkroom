import { useCallback, useEffect, useState } from 'react';
import type { ChannelFileRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { formatSize } from './Attachments';
import { useLocale, useT } from '../i18n/useT';
import { errorText } from '../lib/errorText';
import { monthDayLabel, stampLabel } from '../lib/day';
import { FILE_KINDS, fileKind, type FileKind } from '../lib/fileKind';
import { useWindowView } from '../state/windowView';
import { ActionButton } from './ui/ActionButton';
import { EmptyState, ErrorState, LoadingState } from './ui/PaneState';

const KIND_KEY = {
  image: 'channel.files.kind.image',
  doc: 'channel.files.kind.doc',
  data: 'channel.files.kind.data',
} as const satisfies Record<FileKind, string>;

/**
 * 채널 파일 색인(#232) — 이 채널에 오간 첨부를 최신순으로 모아 보여 준다. 본문 링크는 들어가지 않는다.
 *
 * **종류 거르기는 받아 온 줄에만 건다.** 서버는 종류로 거르지 않고 총수도 주지 않는다(채널이 크면 느리다).
 * 그래서 칩에 수를 적지 않고, 맞는 것이 안 보여도 뒤에 더 있으면 「없다」고 말하지 않는다.
 */
export function FilesPanel({ files, loading, error, moreError = false, hasMore, onRetry, onLoadMore, onOpen }: {
  files: ChannelFileRow[];
  loading: boolean;
  error: string | null;
  /** 이어 받기가 실패했다 — 이미 보이는 줄은 그대로 둔다. */
  moreError?: boolean;
  hasMore: boolean;
  onRetry: () => void;
  onLoadMore: () => void;
  onOpen: (file: ChannelFileRow) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const [kind, setKind] = useState<FileKind | null>(null);
  const shown = kind === null ? files : files.filter((f) => fileKind(f) === kind);

  return (
    <section className="flex h-full w-full min-w-0 flex-col overflow-y-auto bg-surface-raised px-4 py-3" aria-label={t('channel.files.label')}>
      {loading && files.length === 0 && <LoadingState label={t('channel.files.loading')} />}

      {/* 못 불러온 것과 파일이 없는 것은 **다른 상태다**(docs/design.md §4). */}
      {!loading && error !== null && (
        <ErrorState
          title={t('channel.files.loadFailed')}
          detail={error}
          action={<ActionButton size="sm" onClick={onRetry}>{t('common.retry')}</ActionButton>}
        />
      )}

      {!loading && error === null && files.length === 0 && (
        <EmptyState title={t('channel.files.empty')} detail={t('channel.files.emptyDetail')} />
      )}

      {error === null && files.length > 0 && (
        <>
          <div role="group" aria-label={t('channel.files.filter')} className="mb-2 flex flex-wrap gap-1.5">
            {([null, ...FILE_KINDS] as const).map((k) => (
              <button
                key={k ?? 'all'}
                type="button"
                aria-pressed={kind === k}
                className={`rounded-full border px-2.5 py-0.5 text-sub ${kind === k
                  ? 'border-link bg-state-active-surface font-semibold text-fg'
                  : 'border-border-strong text-fg-muted hover:bg-surface-hover'}`}
                onClick={() => setKind(k)}
              >
                {kind === k && <span aria-hidden="true">✓ </span>}
                {t(k === null ? 'channel.files.kind.all' : KIND_KEY[k])}
              </button>
            ))}
          </div>
          {shown.length === 0 && (
            <p data-testid="files-no-match" className="py-4 text-center text-sub text-fg-muted">
              {t(hasMore ? 'channel.files.noMatchYet' : 'channel.files.noMatch')}
            </p>
          )}
          <ul>
            {shown.map((f) => (
              <li key={f.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-border px-1 py-2.5">
                <span className="w-11 shrink-0 rounded-row border border-border-strong py-0.5 text-center text-meta text-fg-muted">
                  {t(KIND_KEY[fileKind(f)])}
                </span>
                <span className="min-w-0 flex-[1_1_14rem]">
                  <span className="block font-semibold text-fg [overflow-wrap:anywhere]">{f.filename}</span>
                  <span className="block text-sub text-fg-muted" title={stampLabel(f.createdAt, locale)}>
                    {formatSize(f.sizeBytes)} · {accounts[f.authorId]?.handle ?? t('channel.files.unknownAuthor')} · {monthDayLabel(f.createdAt, locale)}
                  </span>
                </span>
                {/* 내려받기가 아니라 그 글로 간다 — 파일을 다시 찾는 사람이 원하는 것은 대개 그 파일이 오간 맥락이다. */}
                <button
                  type="button"
                  aria-label={t('channel.files.openPostOf', { name: f.filename })}
                  className="shrink-0 rounded-sm px-1 text-sub text-link hover:underline"
                  onClick={() => onOpen(f)}
                >
                  {t('channel.files.openPost')} <span aria-hidden="true">→</span>
                </button>
              </li>
            ))}
          </ul>
          {hasMore && (
            <div className="flex flex-wrap items-center justify-center gap-2 border-t border-border py-3">
              {moreError && <span role="alert" className="text-sub text-danger">{t('channel.files.moreFailed')}</span>}
              <ActionButton size="sm" busy={loading} onClick={onLoadMore}>
                {t(moreError ? 'common.retry' : 'channel.files.more')}
              </ActionButton>
            </div>
          )}
        </>
      )}
    </section>
  );
}

/** 한 페이지에 담을 메시지 수. 서버의 `limit` 은 메시지를 센다(첨부가 아니다). */
const PAGE = 50;

/** 이 채널의 파일을 불러와 `FilesPanel` 에 넘긴다. */
export function ChannelFiles({ channelId }: { channelId: string }) {
  const t = useT();
  const view = useWindowView();
  const [files, setFiles] = useState<ChannelFileRow[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [moreError, setMoreError] = useState(false);

  /** `before` 가 없으면 첫 페이지다. 이어 붙일 때는 기존 목록 뒤에 놓는다(최신순 유지). */
  const load = useCallback(async (before?: number) => {
    setLoading(true);
    setError(null);
    setMoreError(false);
    try {
      const page = await getController().api.channelFiles(channelId, { before, limit: PAGE });
      setFiles((prev) => (before === undefined ? page.files : [...prev, ...page.files]));
      setHasMore(page.hasMore);
    } catch (e) {
      // 이어 받기가 실패했으면 받아 둔 줄은 맞는 줄이다 — 지우지 않고 그 자리에서 다시 시도하게 한다.
      if (before !== undefined) { setMoreError(true); return; }
      setFiles([]);
      setHasMore(false);
      setError(errorText(e, t, t('channel.files.unknownError')));
    } finally {
      setLoading(false);
    }
  }, [channelId, t]);

  useEffect(() => { void load(); }, [load]);

  return (
    <FilesPanel
      files={files}
      loading={loading}
      error={error}
      moreError={moreError}
      hasMore={hasMore}
      onRetry={() => void load()}
      onLoadMore={() => { const last = files[files.length - 1]; if (last) void load(last.messageSeq); }}
      // 누른 창만 움직인다 — 채널 창에서 열었으면 그 창 안에서 간다(메인은 그대로).
      onOpen={(f) => void view.openMessage(f.messageId).catch(() => {})}
    />
  );
}

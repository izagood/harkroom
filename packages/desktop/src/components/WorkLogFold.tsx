import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { getController } from '../state/controller';
import { groupProgress } from '../lib/progressGroup';
import { stampLabel, timeRangeLabels } from '../lib/day';
import { useLocale, useT } from '../i18n/useT';
import { LaneLogList } from './LaneLogList';
import { ActionButton } from './ui/ActionButton';
import { ErrorState, LoadingState } from './ui/PaneState';
import type { SectionId } from './settings/sections';

/** 한 번에 받는 줄 수. 넘치면 목록 위의 「앞 기록 더 보기」로 이어 받는다. */
const PAGE = 50;

/** `lane` 인자를 모르는 옛 서버는 사람에게 간 글까지 섞어 준다 — 기록만 남긴다. */
const isRecord = (m: MessageRow): boolean => m.lane === 'work' || m.kind === 'progress' || m.kind === 'wake';

/** 두 쪽을 id 로 합쳐 시간순으로. 다시 받은 줄이 이긴다(고친 글). */
function merge(prev: MessageRow[], next: MessageRow[]): MessageRow[] {
  const byId = new Map(prev.map((m) => [m.id, m]));
  for (const m of next) byId.set(m.id, m);
  return [...byId.values()].sort((a, b) => a.seq - b.seq);
}

/**
 * 채널 글 아래의 「작업 기록 보기」(대화 쪽 시안 11판). 스레드를 열지 않고 그 자리에서 에이전트들이 주고받은
 * 위임·진행·보고를 시간순으로 본다. 줄은 **눌렀을 때** 받는다 — 채널을 열 때마다 스레드마다 받지 않는다.
 *
 * 처음·끝 시각은 서버의 `workLog` 다. 그 값이 없는 서버면 시각만 빼고 그린다(지어내지 않는다).
 */
export function WorkLogFold({ message, onOpenProfile, onOpenSettings }: {
  message: MessageRow;
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const [open, setOpen] = useState(false);
  const [rows, setRows] = useState<MessageRow[] | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [failed, setFailed] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [moreFailed, setMoreFailed] = useState(false);
  const loadedOnce = useRef(false);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);

  const { id, channelId } = message;
  const loadLatest = useCallback(async () => {
    setFailed(false);
    try {
      const page = await getController().api.messages(channelId, { thread: id, lane: 'work', limit: PAGE });
      if (!alive.current) return;
      setRows((prev) => merge(prev ?? [], page.messages.filter(isRecord)));
      // 다시 받을 때는 이미 이어 받은 앞쪽이 있다 — 「더 있음」은 첫 받기의 답만 믿는다.
      if (!loadedOnce.current) setHasMore(page.hasMore);
      loadedOnce.current = true;
    } catch {
      if (alive.current) setFailed(true);
    }
  }, [channelId, id]);

  // 펼쳐 둔 동안 스레드에 줄이 늘면(`activityCount`) 최신 쪽을 다시 받는다.
  useEffect(() => { if (open) void loadLatest(); }, [open, message.activityCount, loadLatest]);

  const loadOlder = async () => {
    const first = rows?.[0];
    if (!first) return;
    setLoadingMore(true);
    setMoreFailed(false);
    try {
      const page = await getController().api.messages(channelId, { thread: id, lane: 'work', before: first.seq, limit: PAGE });
      if (!alive.current) return;
      setRows((prev) => merge(prev ?? [], page.messages.filter(isRecord)));
      setHasMore(page.hasMore);
    } catch {
      if (alive.current) setMoreFailed(true);
    } finally {
      if (alive.current) setLoadingMore(false);
    }
  };

  const slots = useMemo(() => groupProgress(rows ?? []), [rows]);
  const span = message.workLog;
  const range = span
    ? (span.firstAt === span.lastAt ? stampLabel(span.firstAt, locale) : t('channel.workLog.range', rangeText(span, locale)))
    : null;

  if (!open) {
    return (
      <button
        type="button"
        data-testid="work-log-toggle"
        aria-expanded={false}
        className="mt-1.5 flex max-w-full items-center gap-2 self-start rounded-row border border-dashed border-border-strong px-2.5 py-1 text-left text-sub text-fg-muted hover:bg-surface-hover"
        onClick={() => setOpen(true)}
      >
        <span aria-hidden="true">›</span>
        <span className="min-w-0 truncate">{t('channel.workLog.show')}</span>
        {range && <span data-testid="work-log-range" className="shrink-0 text-meta">{range}</span>}
      </button>
    );
  }

  return (
    <div data-testid="work-log" className="mt-1.5 min-w-0">
      {rows === null && !failed && <div className="px-3 py-1"><LoadingState label={t('channel.workLog.loading')} /></div>}
      {failed && (
        <ErrorState
          frame="box"
          title={t('channel.workLog.failed')}
          action={<ActionButton size="sm" onClick={() => void loadLatest()}>{t('common.retry')}</ActionButton>}
        />
      )}
      {rows !== null && !failed && rows.length === 0 && (
        <p className="border-l-2 border-border-strong px-3 py-1 text-sub text-fg-muted">{t('channel.workLog.empty')}</p>
      )}
      {rows !== null && rows.length > 0 && (
        <>
          {hasMore && (
            <div className="mb-1 flex flex-wrap items-center gap-2">
              <ActionButton size="sm" variant="quiet" busy={loadingMore} onClick={() => void loadOlder()}>
                {t('channel.workLog.older')}
              </ActionButton>
              {moreFailed && <span role="alert" className="text-sub text-danger">{t('channel.workLog.olderFailed')}</span>}
            </div>
          )}
          <LaneLogList items={slots} look="record" inThread onOpenProfile={onOpenProfile} onOpenSettings={onOpenSettings} />
        </>
      )}
      <button
        type="button"
        data-testid="work-log-toggle"
        aria-expanded
        className="mt-1 rounded-sm px-1 text-sub text-link hover:underline"
        onClick={() => setOpen(false)}
      >
        {t('channel.workLog.hide')}
      </button>
    </div>
  );
}

function rangeText(span: { firstAt: string; lastAt: string }, locale: Parameters<typeof stampLabel>[1]): { from: string; to: string } {
  // 오늘 안의 기록이면 시각만, 아니면 앞에 날짜를 붙인다 — 「오후 10:49」만으로는 어느 날인지 모른다.
  const { from, to } = timeRangeLabels(span.firstAt, span.lastAt, locale);
  const long = Date.parse(span.lastAt) - Date.parse(span.firstAt) > 24 * 60 * 60_000;
  return { from: long ? from : stampLabel(span.firstAt, locale), to: long ? stampLabel(span.lastAt, locale) : to };
}

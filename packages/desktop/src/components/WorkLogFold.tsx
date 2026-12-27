import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';
import { groupProgress } from '../lib/progressGroup';
import { dayLabel, localDayKey, stampNoYearLabel, timeLabel, timeRangeLabels } from '../lib/day';
import type { Locale } from '../i18n';
import { useLocale, useT } from '../i18n/useT';
import { LaneLogList } from './LaneLogList';
import { ActionButton } from './ui/ActionButton';
import { ErrorState, LoadingState } from './ui/PaneState';
import type { SectionId } from './settings/sections';

/** 한 번에 받는 줄 수. 넘치면 목록 위의 「앞 기록 더 보기」로 이어 받는다. */
const PAGE = 50;

/** `lane` 인자를 모르는 옛 서버는 사람에게 간 글까지 섞어 준다 — 기록만 남긴다. */
const isRecord = (m: MessageRow): boolean => m.lane === 'work' || m.kind === 'progress' || m.kind === 'wake';

/** 받는 사이에 지워진 글은 옛 본문을 달고 올 수 있다 — 이미 아는 삭제를 한 번 더 뺀다. */
function received(page: MessageRow[]): MessageRow[] {
  const gone = new Set(useActiveStore.getState().goneMessageIds);
  return page.filter((m) => isRecord(m) && !gone.has(m.id));
}

const bySeq = (a: MessageRow, b: MessageRow): number => a.seq - b.seq;

/** 받은 쪽들이 덮는 seq 범위. **거르기 전** 줄로 잰다 — 옛 서버는 한 쪽을 모두 사람 글로 채울 수 있다. */
interface Covered { lo: number; hi: number }

/**
 * 채널 글 아래의 「작업 기록 보기」(대화 쪽 시안 11판). 스레드를 열지 않고 그 자리에서 에이전트들이 주고받은
 * 위임·진행·보고를 시간순으로 본다. 줄은 **눌렀을 때** 받는다 — 채널을 열 때마다 스레드마다 받지 않는다.
 *
 * 줄은 이 부품이 따로 들고 있으므로 **지운 글은 여기서도 빼야 한다**: 삭제 신호(`goneMessageIds`)로 바로 빼고,
 * 끊긴 사이 지워진 것은 최신 쪽을 다시 받을 때 그 쪽이 덮는 범위를 통째로 갈아서 뺀다. 접거나 다시 이어지면
 * 앞쪽까지 버리고 새로 받는다.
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
  const covered = useRef<Covered | null>(null);
  // 버린 목록에 늦은 답이 붙지 않게: 새로 시작할 때마다 `epoch`, 최신 쪽을 받을 때마다 `latestSeq` 가 는다.
  const epoch = useRef(0);
  const latestSeq = useRef(0);
  const connected = useActiveStore((s) => s.connected);
  const goneIds = useActiveStore((s) => s.goneMessageIds);
  const live = useActiveStore((s) => (open ? s.messages[message.channelId] : undefined));

  const { id, channelId } = message;
  const reset = useCallback(() => {
    epoch.current += 1;
    covered.current = null;
    setRows(null);
    setHasMore(false);
    setFailed(false);
    setLoadingMore(false);
    setMoreFailed(false);
  }, []);
  useEffect(() => () => { epoch.current += 1; }, []);

  const loadLatest = useCallback(async () => {
    const myEpoch = epoch.current;
    const mySeq = ++latestSeq.current;
    const stale = (): boolean => myEpoch !== epoch.current || mySeq !== latestSeq.current;
    setFailed(false);
    try {
      const page = await getController().api.messages(channelId, { thread: id, lane: 'work', limit: PAGE });
      if (stale()) return;
      const seqs = page.messages.map((m) => m.seq);
      const lo = page.hasMore && seqs.length > 0 ? Math.min(...seqs) : 0;
      const hi = Math.max(0, ...seqs);
      const before = covered.current;
      // 이 쪽 앞에 이미 받은 줄이 빈틈없이 이어질 때만 그 앞쪽을 남긴다. 사이가 비면 이 쪽부터 다시 센다.
      const keep = before !== null && before.lo < lo && before.hi >= lo;
      const fresh = received(page.messages);
      covered.current = { lo: keep ? before.lo : lo, hi };
      setRows((prev) => [...(keep ? (prev ?? []).filter((m) => m.seq < lo) : []), ...fresh].sort(bySeq));
      if (!keep) setHasMore(page.hasMore);
    } catch {
      if (!stale()) setFailed(true);
    }
  }, [channelId, id]);

  // 펼쳐 둔 동안 스레드에 줄이 늘면(`activityCount`) 최신 쪽을 다시 받는다.
  useEffect(() => { if (open) void loadLatest(); }, [open, message.activityCount, loadLatest]);

  // 끊긴 사이의 삭제는 신호가 오지 않는다 — 다시 이어지면 이어 받은 앞쪽까지 버리고 새로 받는다.
  const wasConnected = useRef(connected);
  useEffect(() => {
    const back = connected && !wasConnected.current;
    wasConnected.current = connected;
    if (back && open) { reset(); void loadLatest(); }
  }, [connected, open, reset, loadLatest]);

  useEffect(() => {
    const gone = new Set(goneIds);
    setRows((prev) => (prev?.some((m) => gone.has(m.id)) ? prev.filter((m) => !gone.has(m.id)) : prev));
  }, [goneIds]);

  const loadOlder = async () => {
    const from = covered.current;
    if (!from) return;
    const myEpoch = epoch.current;
    setLoadingMore(true);
    setMoreFailed(false);
    try {
      const page = await getController().api.messages(channelId, { thread: id, lane: 'work', before: from.lo, limit: PAGE });
      // 그 사이 목록이 새로 시작했으면(접음·다시 이어짐·앞이 끊김) 이 쪽은 붙을 자리가 없다.
      if (myEpoch !== epoch.current || covered.current?.lo !== from.lo) return;
      const lo = page.hasMore && page.messages.length > 0 ? Math.min(...page.messages.map((m) => m.seq)) : 0;
      const older = received(page.messages);
      covered.current = { ...covered.current, lo };
      setRows((prev) => [...older, ...(prev ?? []).filter((m) => m.seq >= from.lo)].sort(bySeq));
      setHasMore(page.hasMore);
    } catch {
      if (myEpoch === epoch.current) setMoreFailed(true);
    } finally {
      if (myEpoch === epoch.current) setLoadingMore(false);
    }
  };

  // 다른 사람이 고친 글은 스토어에 제자리로 들어온다. 더 새로 고쳐진 쪽을 그린다.
  const shown = useMemo(() => {
    if (!rows || !live) return rows ?? [];
    const byId = new Map(live.map((m) => [m.id, m]));
    return rows.map((m) => {
      const now = byId.get(m.id);
      return now && (now.editedAt ?? '') > (m.editedAt ?? '') ? now : m;
    });
  }, [rows, live]);
  const slots = useMemo(() => groupProgress(shown), [shown]);
  const span = message.workLog;
  const range = span
    ? (span.firstAt === span.lastAt ? stampNoYearLabel(span.firstAt, locale) : t('channel.workLog.range', rangeText(span, locale)))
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
        {/* 좁으면 시각이 다음 줄로 내려간다 — 무엇을 여는 단추인지는 언제나 보인다. */}
        <span className="flex min-w-0 flex-wrap items-baseline gap-x-2">
          <span className="shrink-0 whitespace-nowrap">{t('channel.workLog.show')}</span>
          {range && <span data-testid="work-log-range" className="min-w-0 max-w-full truncate text-meta" title={range}>{range}</span>}
        </span>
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
      {rows !== null && !failed && !hasMore && rows.length === 0 && (
        <p className="border-l-2 border-border-strong px-3 py-1 text-sub text-fg-muted">{t('channel.workLog.empty')}</p>
      )}
      {rows !== null && (rows.length > 0 || hasMore) && (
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
        onClick={() => { setOpen(false); reset(); }}
      >
        {t('channel.workLog.hide')}
      </button>
    </div>
  );
}

function rangeText(span: { firstAt: string; lastAt: string }, locale: Locale): { from: string; to: string } {
  // 오늘 안의 기록이면 시각만, 아니면 앞에 날짜를 붙인다 — 「오후 10:49」만으로는 어느 날인지 모른다.
  const now = new Date();
  const long = Date.parse(span.lastAt) - Date.parse(span.firstAt) > 24 * 60 * 60_000;
  // 앞은 다른 날인데 끝이 오늘이면 「오늘」을 붙인다 — 시각만 서면 앞에 적힌 날의 시각으로 읽힌다.
  const endedToday = localDayKey(span.lastAt) === localDayKey(now.toISOString()) && localDayKey(span.firstAt) !== localDayKey(span.lastAt);
  if (endedToday) {
    return { from: stampNoYearLabel(span.firstAt, locale), to: `${dayLabel(span.lastAt, locale, now)} ${timeLabel(span.lastAt, locale)}` };
  }
  return {
    from: stampNoYearLabel(span.firstAt, locale),
    to: long ? stampNoYearLabel(span.lastAt, locale) : timeRangeLabels(span.firstAt, span.lastAt, locale).to,
  };
}

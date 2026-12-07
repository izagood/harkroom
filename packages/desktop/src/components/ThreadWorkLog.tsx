import { useEffect, useMemo, useState } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { getController } from '../state/controller';
import { groupProgress } from '../lib/progressGroup';
import { groupWorkLog, type WorkLogGroup, type WorkLogRow } from '../lib/workLog';
import { stampLabel } from '../lib/day';
import { useLocale, useT } from '../i18n/useT';
import { LaneLogList } from './LaneLogList';
import type { SectionId } from './settings/sections';

/** 작업 로그 피드 한 번에 받는 글 수 — 서버 상한(200) 안. 넘으면 「앞 글 더 있음」 한 줄로 말한다. */
const WORK_LOG_LIMIT = 200;

export type WorkLogRead =
  | { kind: 'loading' }
  | { kind: 'ok'; rows: WorkLogRow[]; hasMore: boolean }
  | { kind: 'unknown' };

/**
 * CL-9 N6 — 스레드의 작업 로그 피드(`?thread=&lane=work`)를 읽는다. 받아 둔 글 수(`refreshKey`)가 바뀌면 다시 읽는다 —
 * 실시간으로 온 글에는 어느 일의 글인지(`work`)가 실리지 않아서, 일마다 묶으려면 피드를 다시 받는다.
 */
export function useThreadWorkLog(channelId: string | null, rootId: string | null, refreshKey: number): WorkLogRead {
  const [read, setRead] = useState<WorkLogRead>({ kind: 'loading' });
  useEffect(() => {
    if (!channelId || !rootId) { setRead({ kind: 'loading' }); return; }
    let live = true;
    (async () => {
      try {
        const page = await getController().api.messages(channelId, { thread: rootId, lane: 'work', limit: WORK_LOG_LIMIT });
        if (live) setRead({ kind: 'ok', rows: page.messages as WorkLogRow[], hasMore: page.hasMore });
      } catch {
        if (live) setRead({ kind: 'unknown' });
      }
    })();
    return () => { live = false; };
  }, [channelId, rootId, refreshKey]);
  return read;
}

function GroupTitle({ group }: { group: WorkLogGroup }) {
  const t = useT();
  const r = group.ref;
  const label = r.kind === 'step' ? t('thread.workLog.step', { step: r.planStepId })
    : r.kind === 'delegation' ? t('thread.workLog.delegation', { id: r.delegationId.slice(0, 8) })
    : r.kind === 'work' ? t('thread.workLog.work', { id: r.workId.slice(0, 8) })
    : t('thread.workLog.none');
  return <span className="min-w-0 truncate font-medium text-fg">{label}</span>;
}

/**
 * 작업 로그 칸 — 채팅 창에서 뺀 작업 글(`lane = 'work'`)을 **일(계획 단계·위임)마다** 묶어 보인다(설계 CL-9 ③).
 * 묶음마다 접고 펴며, 펴면 지금의 한 줄 목록(`LaneLogList`, CL-5·6)을 그대로 쓴다. 가장 최근에 움직인 일 하나만 펴 둔다.
 */
export function ThreadWorkLog({ read, rootId, onOpenProfile, onOpenSettings }: {
  read: WorkLogRead;
  rootId: string | null;
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const groups = useMemo(() => (read.kind === 'ok' ? groupWorkLog(read.rows, rootId) : []), [read, rootId]);
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const isOpen = (g: WorkLogGroup, i: number): boolean => open[g.key] ?? i === 0;

  return (
    <section data-testid="thread-work-log" aria-label={t('thread.workLog.title')} className="flex flex-col pb-2">
      <div className="flex items-center gap-2 px-3 py-2">
        <span className="font-semibold text-fg">{t('thread.workLog.title')}</span>
        {read.kind === 'ok' && <span className="text-fg-subtle">{t('thread.workLog.count', { count: read.rows.length })}</span>}
      </div>
      {read.kind === 'unknown' && (
        <p data-testid="thread-work-log-notice" className="mx-3 mb-1 rounded-row border border-dashed border-border px-2 py-1 text-fg-muted">
          {t('thread.workLog.unreadable')}
        </p>
      )}
      {read.kind === 'ok' && groups.length === 0 && (
        <p data-testid="thread-work-log-empty" className="px-3 py-1 text-fg-subtle">{t('thread.workLog.empty')}</p>
      )}
      {read.kind === 'ok' && read.hasMore && (
        <p data-testid="thread-work-log-more" className="px-3 py-1 text-fg-subtle">{t('thread.workLog.more', { count: WORK_LOG_LIMIT })}</p>
      )}
      {groups.map((g, i) => {
        const expanded = isOpen(g, i);
        return (
          <div key={g.key} data-testid="thread-work-log-group" data-key={g.key} className="border-t border-border first-of-type:border-t-0">
            <button
              type="button"
              aria-expanded={expanded}
              onClick={() => setOpen((o) => ({ ...o, [g.key]: !expanded }))}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left hover:bg-surface-sunken"
            >
              <span aria-hidden="true" className="text-fg-subtle">{expanded ? '▾' : '▸'}</span>
              <GroupTitle group={g} />
              <span className="ml-auto shrink-0 text-fg-subtle">
                {t('thread.workLog.groupMeta', { count: g.rows.length, time: stampLabel(g.lastAt, locale) })}
              </span>
            </button>
            {expanded && (
              <div className="pb-1">
                <LaneLogList items={groupProgress(g.rows as MessageRow[])} inThread onOpenProfile={onOpenProfile} onOpenSettings={onOpenSettings} />
              </div>
            )}
          </div>
        );
      })}
    </section>
  );
}

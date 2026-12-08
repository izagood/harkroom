import { useEffect, useMemo, useState } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';
import { groupProgress } from '../lib/progressGroup';
import { firstLineOf, groupAssignee, groupWorkLog, type WorkLogGroup, type WorkLogRow } from '../lib/workLog';
import { selectAccountNames } from '../lib/accountNames';
import { displayBody } from '../lib/mention';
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
  // 읽은 결과에 어느 스레드 것인지 같이 둔다 — 스레드를 옮기면 새 피드가 오기 전까지 앞 스레드 묶음 대신 「읽는 중」이다.
  const [read, setRead] = useState<{ key: string; read: WorkLogRead }>({ key: '', read: { kind: 'loading' } });
  const key = `${channelId ?? ''}:${rootId ?? ''}`;
  useEffect(() => {
    if (!channelId || !rootId) return;
    let live = true;
    (async () => {
      try {
        const page = await getController().api.messages(channelId, { thread: rootId, lane: 'work', limit: WORK_LOG_LIMIT });
        if (live) setRead({ key, read: { kind: 'ok', rows: page.messages as WorkLogRow[], hasMore: page.hasMore } });
      } catch {
        if (live) setRead({ key, read: { kind: 'unknown' } });
      }
    })();
    return () => { live = false; };
  }, [channelId, rootId, refreshKey, key]);
  return read.key === key && channelId && rootId ? read.read : { kind: 'loading' };
}

const NO_TEAMS_FALLBACK: never[] = [];

/**
 * 묶음 머리 — 사람이 읽는 이름을 쓴다(designer #1). 단계는 계획판의 단계 제목, 위임·작업은 **담당** 이름(n5)과
 * 첫 글의 첫 줄. 첫 줄은 화면 글(`displayBody`)에서 자른다 — 원문은 멘션이 토큰 꼴이다(security nit).
 * 담당을 모르면 「?에게 위임」 대신 앞말만 둔다(n4). id 는 hover(`title`)로만 남긴다.
 */
function GroupTitle({ group, rootId }: { group: WorkLogGroup; rootId: string | null }) {
  const t = useT();
  const r = group.ref;
  const stepTitle = useActiveStore((s) =>
    r.kind === 'step' && rootId ? s.threadPlans[rootId]?.doc.steps.find((x) => x.id === r.planStepId)?.title ?? '' : '');
  const accounts = useActiveStore(selectAccountNames);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS_FALLBACK;
  const assignee = groupAssignee(group.rows);
  const who = assignee === null ? '' : 'handle' in assignee ? assignee.handle : accounts[assignee.accountId]?.handle ?? '';
  const first = group.rows[0];
  const line = first ? firstLineOf(displayBody(first, accounts, groups, teams)) : '';
  const lead = r.kind === 'delegation'
    ? (who ? t('thread.workLog.delegation', { who }) : t('thread.workLog.delegationNoName'))
    : (who ? t('thread.workLog.work', { who }) : t('thread.workLog.workNoName'));
  const label = r.kind === 'step' ? (stepTitle ? `${r.planStepId} · ${stepTitle}` : t('thread.workLog.step', { step: r.planStepId }))
    : r.kind === 'none' ? t('thread.workLog.none')
    : [lead, line].filter((x) => x.length > 0).join(' · ');
  const hover = r.kind === 'step' ? r.planStepId : r.kind === 'delegation' ? r.delegationId : r.kind === 'work' ? r.workId : undefined;
  return <span title={hover} className="min-w-0 truncate font-medium text-fg">{label}</span>;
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
      {read.kind === 'loading' && (
        <p data-testid="thread-work-log-loading" className="px-3 py-1 text-fg-subtle">{t('thread.workLog.loading')}</p>
      )}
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
              <GroupTitle group={g} rootId={rootId} />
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

import { useState } from 'react';
import { readDelegationMeta, readReportMeta, type MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { selectAccountNames } from '../lib/accountNames';
import { displayBody } from '../lib/mention';
import { firstLine } from '../lib/agentExchange';
import type { Slot } from '../lib/progressGroup';
import { stampLabel } from '../lib/day';
import { useT, useLocale } from '../i18n/useT';
import { MessageItem } from './MessageItem';
import type { SectionId } from './settings/sections';

const NO_TEAMS_FALLBACK: never[] = [];

const KIND_KEY = {
  delegation: 'speech.lane.kind.delegation',
  report: 'speech.lane.kind.report',
  progress: 'speech.lane.kind.progress',
  wake: 'speech.lane.kind.wake',
  system: 'speech.lane.kind.system',
  post: 'speech.lane.kind.post',
} as const;

/** 한 줄의 종류 — 시안 s350 A안의 「위임·보고·진행·예약·시스템·글」. */
export function laneRowKind(m: MessageRow): 'delegation' | 'report' | 'progress' | 'wake' | 'system' | 'post' {
  if (m.kind === 'progress') return 'progress';
  if (m.kind === 'wake') return 'wake';
  if (m.kind === 'system') return 'system';
  if (readDelegationMeta(m.meta)) return 'delegation';
  if (readReportMeta(m.meta)) return 'report';
  return 'post';
}

/**
 * 작업 로그 구간을 펼친 모양(CL-5, s350 시안 A안): **시간순 한 줄 목록**(시각 · 종류 · 누가 → 누구 ·
 * 첫 줄)이고, 줄을 누르면 그 자리에서 본문이 열린다(두 번째 펼침). 스크롤 자리는 바뀌지 않는다.
 * 진행 묶음은 첫 줄 하나로 선다.
 */
export function LaneLogList({ items, inThread, onOpenProfile, onOpenSettings }: {
  items: Slot[];
  inThread?: boolean;
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const names = useActiveStore(selectAccountNames);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS_FALLBACK;
  const [openIds, setOpenIds] = useState<ReadonlySet<string>>(() => new Set());
  const rows = items.map((it) => (it.kind === 'message' ? it.message : it.messages[0]!));

  return (
    <ul data-testid="lane-log-list" className="ml-4 mr-4 border-l-2 border-border-agent">
      {rows.map((m) => {
        const kind = laneRowKind(m);
        const to = readDelegationMeta(m.meta)?.to ?? [];
        const open = openIds.has(m.id);
        return (
          <li key={m.id} data-testid="lane-log-row" data-kind={kind}>
            <button
              aria-expanded={open}
              className="flex w-full min-w-0 items-center gap-1.5 px-2 py-0.5 text-left text-meta hover:bg-surface-hover"
              onClick={() => setOpenIds((s) => {
                const n = new Set(s);
                if (n.has(m.id)) n.delete(m.id); else n.add(m.id);
                return n;
              })}
            >
              <span className="shrink-0 tabular-nums text-fg-subtle">{stampLabel(m.createdAt, locale)}</span>
              <span className="shrink-0 text-fg-agent">{t(KIND_KEY[kind])}</span>
              <span className="shrink-0 text-fg-muted">
                {accounts[m.authorId]?.handle ?? '…'}{to.length > 0 ? ` → ${to.join('·')}` : ''}
              </span>
              <span className="min-w-0 truncate text-fg-subtle">{firstLine(displayBody(m, names, groups, teams))}</span>
            </button>
            {open && (
              <MessageItem message={m} inThread={inThread} onOpenProfile={onOpenProfile} onOpenSettings={onOpenSettings} />
            )}
          </li>
        );
      })}
    </ul>
  );
}

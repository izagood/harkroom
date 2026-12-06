import { useEffect, useState } from 'react';
import { readDelegationMeta, readReportMeta, type MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { selectAccountNames } from '../lib/accountNames';
import { displayBody } from '../lib/mention';
import { firstLine } from '../lib/agentExchange';
import type { Slot } from '../lib/progressGroup';
import { dateTimeLabel, localDayKey, stampLabel, timeLabel } from '../lib/day';
import { useT, useLocale } from '../i18n/useT';
import { MessageItem } from './MessageItem';
import { ProgressRow } from './ProgressRow';
import type { SectionId } from './settings/sections';

const NO_TEAMS_FALLBACK: never[] = [];

const KIND_KEY = {
  delegation: 'speech.lane.kind.delegation',
  report: 'speech.lane.kind.report',
  progress: 'speech.lane.kind.progress',
  wake: 'speech.lane.kind.wake',
  system: 'speech.lane.kind.system',
  deny: 'speech.lane.kind.deny',
  post: 'speech.lane.kind.post',
} as const;

export type LaneRowKind = keyof typeof KIND_KEY;

/**
 * 종류 칩의 색 — 시안 s350 A안(위임 보라 · 보고 초록 · 진행 파랑 · 거부 빨강 · 예약·시스템·글 회색).
 * 모두 기존 토큰이다(라이트·다크 둘 다 정의돼 있다). 훑을 때 종류가 색으로 갈리게 한다(designer #2952 nit).
 */
const KIND_TONE: Record<LaneRowKind, string> = {
  delegation: 'bg-surface-lane text-fg-lane',
  report: 'bg-success-surface text-success',
  progress: 'bg-state-active-surface text-state-active',
  deny: 'bg-danger-surface text-danger',
  wake: 'bg-surface-sunken text-fg-muted',
  system: 'bg-surface-sunken text-fg-muted',
  post: 'bg-surface-sunken text-fg-muted',
};

/**
 * 한 줄의 종류 — 시안 s350 A안의 「위임·보고·진행·예약·거부·시스템·글」.
 * 「거부」는 권한·머지 거절 카드(`permissionRequest`·`permissionMirror`·`mergeDenial`)다 — 「시스템」에 묻히지 않게 따로 센다.
 */
export function laneRowKind(m: MessageRow): LaneRowKind {
  const meta = m.meta as Record<string, unknown> | null | undefined;
  if (meta && (meta.permissionRequest !== undefined || meta.permissionMirror !== undefined || meta.mergeDenial !== undefined)) {
    return 'deny';
  }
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
  const rows = items.map((it) => (it.kind === 'message' ? it.message : it.messages[0]!));
  /**
   * **강조 점프(saved·검색·링크)의 대상이 이 목록 안이면 그 줄을 열어 둔다.** 닫힌 줄은
   * `MessageItem` 을 그리지 않으므로 강조도 `scrollIntoView` 도 일어나지 않는다 — 바깥 띠만
   * 펼치고 줄을 닫아 두면 점프가 한 줄 요약에서 멈춘다. 진행 묶음은 안의 어느 글이든 그 줄이다.
   * 강조가 풀려도 다시 닫지 않는다(`AgentExchange` 와 같은 이유 — 사람은 아직 읽는 중이다).
   */
  const highlightedRow = useActiveStore((s) => {
    const h = s.highlightedMessageId;
    if (h === null) return null;
    const it = items.find((x) => (x.kind === 'message' ? x.message.id === h : x.messages.some((m) => m.id === h)));
    return it ? (it.kind === 'message' ? it.message.id : it.messages[0]!.id) : null;
  });
  const [openIds, setOpenIds] = useState<ReadonlySet<string>>(
    () => new Set(highlightedRow ? [highlightedRow] : []),
  );
  useEffect(() => {
    if (highlightedRow) setOpenIds((s) => (s.has(highlightedRow) ? s : new Set(s).add(highlightedRow)));
  }, [highlightedRow]);

  return (
    // 칸은 목록 전체가 한 grid 이고 줄·버튼은 subgrid 다 — 줄마다 grid 를 두면 날짜가 붙은 줄만
    // 칸이 넓어져 종류 칩·누가 칸이 줄마다 어긋난다(시각 · 종류 · 누가 → 누구 · 첫 줄).
    <ul data-testid="lane-log-list" className="ml-4 mr-4 grid grid-cols-[max-content_max-content_minmax(0,max-content)_minmax(0,1fr)] border-l-2 border-border-agent">
      {rows.map((m, i) => {
        const kind = laneRowKind(m);
        const to = readDelegationMeta(m.meta)?.to ?? [];
        const open = openIds.has(m.id);
        const slot = items[i]!;
        // 줄마다 시각만 — 날짜는 목록 안에서 **날이 바뀌는 줄**에만 붙인다(띠의 「마지막 …」과
        // 날짜 구분선이 이미 날짜를 말한다, designer #2952 판정 2). 날이 바뀐 줄은 그날이 **오늘**이어도
        // 날짜를 낸다 — `stampLabel` 은 오늘이면 시각만 내서 어제 밤 → 오늘 새벽 경계가 사라졌다(#2952 nit ①).
        const dayChanged = i > 0 && localDayKey(m.createdAt) !== localDayKey(rows[i - 1]!.createdAt);
        const stamp = dayChanged ? dateTimeLabel(m.createdAt, locale) : timeLabel(m.createdAt, locale);
        // 강조된 줄도 줄 버튼은 열린 줄 배경만 — 강조 색은 그 아래 `MessageItem` 이 칠한다. 둘 다 칠하면
        // 한 글이 두 겹(다크에서 적갈+황토)으로 보였다(#2952 nit ②, 다크 그림 확인).
        const tone = open || highlightedRow === m.id ? 'bg-surface-sunken' : '';
        return (
          <li key={m.id} className="col-span-full grid grid-cols-subgrid" data-testid="lane-log-row" data-kind={kind} data-highlighted={highlightedRow === m.id || undefined}>
            <button
              aria-expanded={open}
              title={stampLabel(m.createdAt, locale)}
              className={`col-span-full grid min-w-0 grid-cols-subgrid items-center gap-1.5 px-2 py-0.5 text-left text-meta hover:bg-surface-hover ${tone}`}
              onClick={() => setOpenIds((s) => {
                const n = new Set(s);
                if (n.has(m.id)) n.delete(m.id); else n.add(m.id);
                return n;
              })}
            >
              <span data-testid="lane-log-stamp" className="shrink-0 tabular-nums text-fg-subtle">{stamp}</span>
              <span data-testid="lane-log-kind" className={`justify-self-start truncate rounded px-1 ${KIND_TONE[kind]}`}>{t(KIND_KEY[kind])}</span>
              <span className="truncate text-fg-muted">
                {accounts[m.authorId]?.handle ?? '…'}{to.length > 0 ? ` → ${to.join('·')}` : ''}
              </span>
              <span className="min-w-0 truncate text-fg-subtle">{firstLine(displayBody(m, names, groups, teams))}</span>
            </button>
            {open && (
              <div className="col-span-full min-w-0">
                {slot.kind === 'progress'
                  ? <ProgressRow messages={slot.messages} endedAt={slot.endedAt} />
                  : <MessageItem message={m} inThread={inThread} onOpenProfile={onOpenProfile} onOpenSettings={onOpenSettings} />}
              </div>
            )}
          </li>
        );
      })}
    </ul>
  );
}

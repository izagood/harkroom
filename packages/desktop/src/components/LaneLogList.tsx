import { Fragment, useEffect, useState } from 'react';
import { isServerLine, parseSystemI18n, readDelegationMeta, readReportMeta, type MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { selectAccountNames, shownHandle } from '../lib/accountNames';
import { displayBody } from '../lib/mention';
import { firstLine } from '../lib/agentExchange';
import type { Slot } from '../lib/progressGroup';
import { dayDividerLabel, localDayKey, stampLabel, timeLabel } from '../lib/day';
import { useT, useLocale } from '../i18n/useT';
import { Identity } from './Identity';
import { MessageItem } from './MessageItem';
import { ProgressRow } from './ProgressRow';
import { useServerLineText } from './ServerLineRow';
import type { SectionId } from './settings/sections';
import { useWindowKey } from '../state/windowView';

const NO_TEAMS_FALLBACK: never[] = [];

const KIND_KEY = {
  delegation: 'speech.lane.kind.delegation',
  report: 'speech.lane.kind.report',
  progress: 'speech.lane.kind.progress',
  wake: 'speech.lane.kind.wake',
  merge: 'speech.lane.kind.merge',
  system: 'speech.lane.kind.system',
  post: 'speech.lane.kind.post',
} as const;

export type LaneRowKind = keyof typeof KIND_KEY;

/**
 * 종류 칩의 색 — 시안 s350 A안(위임 보라 · 보고 초록 · 진행 파랑 · 예약·시스템·글 회색).
 * 시안의 「거부」(빨강, 막힌 도구 줄)는 그 줄을 작업 로그 칸에 표지와 함께 남기는 출처가 생기면 더한다.
 * 모두 기존 토큰이다(라이트·다크 둘 다 정의돼 있다). 훑을 때 종류가 색으로 갈리게 한다(designer #2952 nit).
 */
/** 회색 칩은 면이 바탕과 가까워(특히 다크) 안쪽 테두리 한 줄로 칩 모양을 세운다(designer #2953 nit). */
const GRAY_CHIP = 'bg-surface-sunken text-fg-muted ring-1 ring-inset ring-border';

const KIND_TONE: Record<LaneRowKind, string> = {
  delegation: 'bg-surface-lane text-fg-lane',
  report: 'bg-success-surface text-success',
  progress: 'bg-state-active-surface text-state-active',
  wake: GRAY_CHIP,
  merge: 'bg-success-surface text-success',
  system: GRAY_CHIP,
  post: GRAY_CHIP,
};

/**
 * 한 줄의 종류 — 시안 s350 A안의 「위임·보고·진행·예약·시스템·글」.
 * 권한·머지 카드는 사람에게 가는 글이라 `human` 칸이다(서버 칸 규칙 3) — 이 목록에 들어오지 않는다.
 */
export function laneRowKind(m: MessageRow): LaneRowKind {
  if (m.kind === 'progress') return 'progress';
  if (m.kind === 'wake') return 'wake';
  if (m.kind === 'system') {
    // 머지 결과 줄은 서버가 `meta.i18n` 키(`system.merge.merged*`)를 싣는다 — 본문 글자로 짐작하지 않는다.
    const key = parseSystemI18n((m.meta as { i18n?: unknown } | null)?.i18n)?.key;
    return key?.startsWith('system.merge.merged') ? 'merge' : 'system';
  }
  if (readDelegationMeta(m.meta)) return 'delegation';
  if (readReportMeta(m.meta)) return 'report';
  return 'post';
}

/** 이 줄 수 이상인 구간은 펼치면 **1시간 묶음**으로 한 번 더 접는다(시안 s350 ④ D2 — 50줄 미만은 바로 줄). */
export const LANE_HOUR_GROUP_MIN = 50;
/** 한 시간 묶음이 이보다 길면 앞 `LANE_HOUR_PAGE` 줄만 그리고 「N줄 더」를 둔다(시안 ④ 「40줄쯤 넘으면 20줄」). */
export const LANE_HOUR_PAGE_MIN = 40;
export const LANE_HOUR_PAGE = 20;

/** 띠·묶음 머리에 세는 종류 — 사람이 신경 쓸 것만(시안 ④: 진행·예약은 뺀다). 「거부」는 출처가 생기면 더한다. */
export const LANE_COUNTED_KINDS = ['delegation', 'report', 'merge'] as const;

/** 종류별 수(0인 종류는 뺀다) — 띠와 묶음 머리가 같은 셈을 쓴다. */
export function laneKindCounts(rows: MessageRow[]): { kind: LaneRowKind; count: number }[] {
  const n = new Map<LaneRowKind, number>();
  for (const m of rows) { const k = laneRowKind(m); n.set(k, (n.get(k) ?? 0) + 1); }
  return LANE_COUNTED_KINDS.flatMap((kind) => (n.get(kind) ? [{ kind, count: n.get(kind)! }] : []));
}

/** 로컬 시각 한 시간 묶음의 키(날짜 포함 — 자정을 넘는 구간에서 어제 02시와 오늘 02시가 섞이지 않게). */
export function localHourKey(iso: string): string {
  const d = new Date(iso);
  return `${localDayKey(iso)}T${String(d.getHours()).padStart(2, '0')}`;
}

/**
 * 작업 로그 구간을 펼친 모양(CL-5, s350 시안 A안): **시간순 한 줄 목록**(시각 · 종류 · 누가 → 누구 ·
 * 첫 줄)이고, 줄을 누르면 그 자리에서 본문이 열린다(두 번째 펼침). 스크롤 자리는 바뀌지 않는다.
 * 진행 묶음은 첫 줄 하나로 선다.
 */
export function LaneLogList({ items, inThread, viewAll = false, look = 'thread', runningBelow, onOpenProfile, onOpenSettings }: {
  items: Slot[];
  inThread?: boolean;
  /** 머리 「전체」 보기 — 시간 묶음도 펼치고 「N줄 더」도 걷는다(접힌 줄을 모두 펼친다는 약속, designer #2959 1). */
  viewAll?: boolean;
  /**
   * 줄의 모양(대화 쪽 시안 11판). `thread` 스레드 안(시각 · 종류 · 누가 → 누구 · 첫 줄),
   * `posts` 채널에 선 작업 글(얼굴 · 누가 · 첫 줄 · 시각), `record` 글 아래의 작업 기록(종류 · 누가 · 첫 줄 · 시각).
   */
  look?: 'thread' | 'posts' | 'record';
  /** 목록 끝줄이 「일하는 중」을 말하는 에이전트들(`AgentExchange` 와 같은 값). */
  runningBelow?: ReadonlySet<string>;
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const names = useActiveStore(selectAccountNames);
  const serverLine = useServerLineText();
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS_FALLBACK;
  const rows = items.map((it) => (it.kind === 'message' ? it.message : it.messages[0]!));
  /**
   * **강조 점프(saved·검색·링크)의 대상이 이 목록 안이면 그 줄을 열어 둔다.** 닫힌 줄은
   * `MessageItem` 을 그리지 않으므로 강조도 `scrollIntoView` 도 일어나지 않는다 — 바깥 띠만
   * 펼치고 줄을 닫아 두면 점프가 한 줄 요약에서 멈춘다. 진행 묶음은 안의 어느 글이든 그 줄이다.
   * 강조가 풀려도 다시 닫지 않는다(`AgentExchange` 와 같은 이유 — 사람은 아직 읽는 중이다).
   */
  const highlightKey = useWindowKey();
  const highlightedRow = useActiveStore((s) => {
    const h = s.highlightIn === highlightKey ? s.highlightedMessageId : null;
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

  const toggle = (set: typeof setOpenIds, id: string) => set((s) => {
    const n = new Set(s);
    if (n.has(id)) n.delete(id); else n.add(id);
    return n;
  });

  /** 줄에 적는 첫 줄 — 서버가 세운 알림 줄은 앱 언어로 짓는다. */
  const lineOf = (m: MessageRow): string => (isServerLine(m) ? serverLine(m) : firstLine(displayBody(m, names, groups, teams)));

  /** 한 줄(`i` 는 `rows` 자리, `first` 는 그 줄이 속한 덩어리의 첫 자리 — 덩어리 첫 줄 앞에는 날짜 구분 줄을 세우지 않는다). */
  const renderRow = (i: number, first: number) => {
    const m = rows[i]!;
    const kind = laneRowKind(m);
    const to = readDelegationMeta(m.meta)?.to ?? [];
    const open = openIds.has(m.id);
    const isSystem = kind === 'system' || kind === 'merge';
    const slot = items[i]!;
    // 줄 시각은 늘 hh:mm — 날이 바뀌는 자리에는 **날짜 구분 줄 하나**를 세운다. 날짜를 줄 시각에
    // 붙이면 subgrid 라서 그 한 줄 폭이 시각 칸 전체를 넓혀 모든 줄이 밀린다(designer #2953 2).
    // 구분 줄은 그날이 오늘이어도 날짜를 낸다(어제 밤 → 오늘 새벽 경계, #2952 nit ①).
    const dayChanged = i > first && localDayKey(m.createdAt) !== localDayKey(rows[i - 1]!.createdAt);
    // 강조된 줄도 줄 버튼은 열린 줄 배경만 — 강조 색은 그 아래 `MessageItem` 이 칠한다. 둘 다 칠하면
    // 한 글이 두 겹(다크에서 적갈+황토)으로 보였다(#2952 nit ②, 다크 그림 확인).
    const tone = open || highlightedRow === m.id ? 'bg-surface-sunken' : '';
    return (
      <Fragment key={m.id}>
      {dayChanged && (
        <li data-testid="lane-log-day" className="col-span-full px-2 pb-0.5 pt-1 text-meta text-fg-subtle">
          {dayDividerLabel(m.createdAt, locale)}
        </li>
      )}
      <li className="col-span-full grid grid-cols-subgrid" data-testid="lane-log-row" data-kind={kind} data-highlighted={highlightedRow === m.id || undefined}>
        {look === 'thread' ? (
          <button
            aria-expanded={open}
            title={stampLabel(m.createdAt, locale)}
            className={`col-span-full grid min-w-0 grid-cols-subgrid items-center gap-1.5 px-2 py-0.5 text-left text-meta hover:bg-surface-hover ${tone}`}
            onClick={() => toggle(setOpenIds, m.id)}
          >
            <span data-testid="lane-log-stamp" className="shrink-0 tabular-nums text-fg-subtle">{timeLabel(m.createdAt, locale)}</span>
            <span data-testid="lane-log-kind" className={`justify-self-start truncate rounded px-1 ${KIND_TONE[kind]}`}>{t(KIND_KEY[kind])}</span>
            <span className="truncate text-fg-muted">
              {/* 시스템 줄(머지 포함)의 authorId 는 말한 사람이 아니라 **그 줄을 일으킨 계정**이다 — 그 이름을 적으면
                  그 계정이 머지를 말한 것처럼 읽힌다(designer #2954 n2, 시안 「02:11 머지 시스템 #2810 머지됨」). */}
              {kind === 'system' || kind === 'merge'
                ? t('speech.lane.systemAuthor')
                : <>{shownHandle(accounts[m.authorId], t)}{to.length > 0 ? ` → ${to.join('·')}` : ''}</>}
            </span>
            <span className="min-w-0 truncate text-fg-subtle">{lineOf(m)}</span>
          </button>
        ) : (
          <button
            aria-expanded={open}
            title={stampLabel(m.createdAt, locale)}
            className={`col-span-full grid min-w-0 grid-cols-subgrid items-center gap-2 rounded-row px-1.5 py-1 text-left text-sub text-fg-muted hover:bg-surface-hover ${tone}`}
            onClick={() => toggle(setOpenIds, m.id)}
          >
            {look === 'posts' ? (
              <span className="flex items-center gap-2">
                <span aria-hidden="true" className="w-2.5">{open ? '⌄' : '›'}</span>
                {isSystem
                  ? <span aria-hidden="true" className="h-5 w-5" />
                  : <Identity account={accounts[m.authorId]} className="h-5 w-5" variant="avatar" />}
              </span>
            ) : (
              <span data-testid="lane-log-kind" className="min-w-11 rounded-row border border-border-strong px-1 text-center text-meta">{t(KIND_KEY[kind])}</span>
            )}
            {/* 이름과 첫 줄은 한 칸이다 — 이름 칸을 따로 두면 긴 이름 하나가 모든 줄의 글 자리를 먹는다. */}
            <span className="min-w-0 truncate">
              <b className="font-semibold text-fg">{isSystem ? t('speech.lane.systemAuthor') : shownHandle(accounts[m.authorId], t)}</b>
              {!isSystem && to.length > 0 ? ` → ${to.join(' · ')}` : ''} {lineOf(m)}
            </span>
            <span data-testid="lane-log-stamp" className="tabular-nums text-meta">{timeLabel(m.createdAt, locale)}</span>
          </button>
        )}
        {open && (
          <div className="col-span-full min-w-0">
            {slot.kind === 'progress'
              ? <ProgressRow messages={slot.messages} endedAt={slot.endedAt} saidBelow={runningBelow?.has(m.authorId)} keepLine />
              : <MessageItem message={m} inThread={inThread} onOpenProfile={onOpenProfile} onOpenSettings={onOpenSettings} />}
          </div>
        )}
      </li>
      </Fragment>
    );
  };

  /**
   * **긴 구간(≥ 50줄)은 1시간 묶음으로 한 번 더 접는다**(시안 s350 ④ D2). 묶음 머리는
   * 「HH시 · N줄 · 위임 a · 보고 b · 머지 c」이고 처음엔 닫혀 있다 — 강조 점프 대상이 든 묶음만 연다.
   * 한 묶음이 40줄을 넘으면 앞 20줄 + 「N줄 더」(시안 ④). 50줄 미만은 지금처럼 바로 줄이다.
   */
  const hours = rows.length >= LANE_HOUR_GROUP_MIN ? hourBlocks(rows) : null;
  const highlightedHour = hours && highlightedRow
    ? hours.find((h) => rows.slice(h.start, h.end).some((m) => m.id === highlightedRow))?.key ?? null
    : null;
  const [openHours, setOpenHours] = useState<ReadonlySet<string>>(() => new Set(highlightedHour ? [highlightedHour] : []));
  const [fullHours, setFullHours] = useState<ReadonlySet<string>>(() => new Set());
  useEffect(() => {
    if (highlightedHour) {
      setOpenHours((s) => (s.has(highlightedHour) ? s : new Set(s).add(highlightedHour)));
      setFullHours((s) => (s.has(highlightedHour) ? s : new Set(s).add(highlightedHour)));
    }
  }, [highlightedHour]);

  return (
    // 칸은 목록 전체가 한 grid 이고 줄·버튼은 subgrid 다 — 줄마다 grid 를 두면 날짜가 붙은 줄만
    // 칸이 넓어져 종류 칩·누가 칸이 줄마다 어긋난다(시각 · 종류 · 누가 → 누구 · 첫 줄).
    <ul data-testid="lane-log-list" className={look === 'thread'
      ? 'ml-4 mr-4 grid grid-cols-[max-content_max-content_minmax(0,max-content)_minmax(0,1fr)] border-l-2 border-border-agent'
      : 'grid grid-cols-[max-content_minmax(0,1fr)_max-content] border-l-2 border-border-strong pl-1.5'}>
      {hours === null
        ? rows.map((_, i) => renderRow(i, 0))
        : hours.map((h, hi) => {
          // 「전체」에서는 묶음이 다 열린 채로 서고 머리는 누를 수 없다 — 「대화」로 돌아오면 띠째 접히니
          // 따로 되돌릴 상태가 없다(손으로 연 묶음 상태는 그대로 남는다).
          const open = viewAll || openHours.has(h.key);
          const len = h.end - h.start;
          const paged = !viewAll && len > LANE_HOUR_PAGE_MIN && !fullHours.has(h.key);
          const shownEnd = paged ? h.start + LANE_HOUR_PAGE : h.end;
          const counts = laneKindCounts(rows.slice(h.start, h.end));
          const newDay = hi > 0 && localDayKey(rows[h.start]!.createdAt) !== localDayKey(rows[hours[hi - 1]!.start]!.createdAt);
          return (
            <Fragment key={h.key}>
              {newDay && (
                <li data-testid="lane-log-day" className="col-span-full px-2 pb-0.5 pt-1 text-meta text-fg-subtle">
                  {dayDividerLabel(rows[h.start]!.createdAt, locale)}
                </li>
              )}
              <li className="col-span-full" data-testid="lane-log-hour" data-open={open || undefined}>
                <button
                  aria-expanded={open}
                  disabled={viewAll}
                  className="flex w-full min-w-0 items-center gap-1.5 border-t border-border px-2 py-0.5 text-left text-meta text-fg-muted enabled:hover:bg-surface-hover"
                  onClick={() => toggle(setOpenHours, h.key)}
                >
                  <span aria-hidden="true" className="shrink-0 text-fg-subtle">{open ? '▾' : '▸'}</span>
                  <span className="shrink-0 font-medium text-fg">{t('speech.lane.hour', { hour: String(new Date(rows[h.start]!.createdAt).getHours()).padStart(2, '0') })}</span>
                  <span className="min-w-0 truncate text-fg-subtle">
                    {t('speech.lane.lines', { count: len })}
                    {counts.map((c) => ` · ${t(KIND_KEY[c.kind])} ${c.count}`).join('')}
                  </span>
                </button>
              </li>
              {open && Array.from({ length: shownEnd - h.start }, (_, k) => renderRow(h.start + k, h.start))}
              {open && paged && (
                <li className="col-span-full">
                  <button
                    data-testid="lane-log-more"
                    className="px-2 py-0.5 text-meta text-fg-agent hover:underline"
                    onClick={() => setFullHours((s) => new Set(s).add(h.key))}
                  >
                    {t('speech.lane.more', { count: h.end - shownEnd })}
                  </button>
                </li>
              )}
            </Fragment>
          );
        })}
    </ul>
  );
}

/** 이어진 같은 시간의 줄을 한 덩어리로(`rows` 는 시간순). */
function hourBlocks(rows: MessageRow[]): { key: string; start: number; end: number }[] {
  const out: { key: string; start: number; end: number }[] = [];
  rows.forEach((m, i) => {
    const key = localHourKey(m.createdAt);
    const last = out[out.length - 1];
    if (last && last.key === key) last.end = i + 1; else out.push({ key, start: i, end: i + 1 });
  });
  return out;
}

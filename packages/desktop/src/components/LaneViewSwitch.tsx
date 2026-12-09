import type { KeyboardEvent } from 'react';
import { useT } from '../i18n/useT';
import { useActiveStore } from '../state/communities';
import { LANE_VIEWS, setLaneView, useLaneView, type LaneView } from '../lib/laneView';

/**
 * 머리 오른쪽 「대화 / 전체」 두 칸 스위치(CL-5 ⑥, 시안 s350 `.seg`). 켜진 칸은 글색 바탕·바탕색 글.
 * 라디오 묶음이라 화면 읽기는 「보기: 대화(선택됨)」로 읽는다. ARIA radiogroup 관례대로 Tab 은 켜진 칸
 * 하나에만 서고, ←/→(↑/↓)로 칸을 바꾼다(designer #2959 n2).
 *
 * 스레드 패널은 셋째 칸 「결과물」(s132 D, `withResults`)을 단다 — 화살표는 셋을 돈다. 채널 머리에는 결과물이
 * 없으므로 두 칸이고, 그때 `results` 는 「대화」로 읽는다(채널 글 목록은 `all` 일 때만 펼친다).
 */
export function LaneViewSwitch({ className = '', withResults = false }: { className?: string; withResults?: boolean }) {
  const t = useT();
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const stored = useLaneView(meId);
  const views = withResults ? LANE_VIEWS : LANE_VIEWS.filter((v) => v !== 'results');
  const view: LaneView = views.includes(stored) ? stored : 'chat';
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) return;
    e.preventDefault();
    const step = e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 1;
    const next = views[(views.indexOf(view) + step + views.length) % views.length]!;
    setLaneView(meId, next);
    e.currentTarget.querySelector<HTMLButtonElement>(`[data-testid="lane-view-${next}"]`)?.focus();
  };
  const opt = (v: LaneView, label: string) => (
    <button
      type="button"
      role="radio"
      aria-checked={view === v}
      tabIndex={view === v ? 0 : -1}
      data-testid={`lane-view-${v}`}
      onClick={() => setLaneView(meId, v)}
      className={view === v
        ? 'bg-fg px-2 py-px font-semibold text-surface'
        : 'px-2 py-px text-fg-muted hover:bg-surface-sunken'}
    >
      {label}
    </button>
  );
  return (
    <div
      role="radiogroup"
      aria-label={t('speech.lane.view.label')}
      title={t('speech.lane.view.title')}
      data-testid="lane-view-switch"
      onKeyDown={onKeyDown}
      className={`inline-flex shrink-0 overflow-hidden whitespace-nowrap rounded-row border border-border text-meta ${className}`}
    >
      {opt('chat', t('speech.lane.view.chat'))}
      {opt('all', t('speech.lane.view.all'))}
      {withResults && opt('results', t('speech.lane.view.results'))}
    </div>
  );
}

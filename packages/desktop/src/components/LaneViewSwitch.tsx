import type { KeyboardEvent } from 'react';
import { useT } from '../i18n/useT';
import { useActiveStore } from '../state/communities';
import { LANE_VIEWS, setLaneView, useLaneView, type LaneView } from '../lib/laneView';

/**
 * 머리 오른쪽 「대화 / 전체」 두 칸 스위치(CL-5 ⑥, 시안 s350 `.seg`). 켜진 칸은 글색 바탕·바탕색 글.
 * 라디오 묶음이라 화면 읽기는 「보기: 대화(선택됨)」로 읽는다. ARIA radiogroup 관례대로 Tab 은 켜진 칸
 * 하나에만 서고, ←/→(↑/↓)로 칸을 바꾼다(designer #2959 n2).
 *
 * 스레드는 이 스위치 대신 ⋯ 메뉴의 「보이는 글」로 고른다(시안 6판) — 거기에만 있는 셋째 값 `results` 는 여기서 「대화」로 읽는다.
 */
const VIEWS: readonly LaneView[] = LANE_VIEWS.filter((v) => v !== 'results');

export function LaneViewSwitch({ className = '' }: { className?: string }) {
  const t = useT();
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const stored = useLaneView(meId);
  const view: LaneView = VIEWS.includes(stored) ? stored : 'chat';
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) return;
    e.preventDefault();
    const step = e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 1;
    const next = VIEWS[(VIEWS.indexOf(view) + step + VIEWS.length) % VIEWS.length]!;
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
    </div>
  );
}

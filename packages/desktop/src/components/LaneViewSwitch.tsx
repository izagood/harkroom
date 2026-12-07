import { useT } from '../i18n/useT';
import { useActiveStore } from '../state/communities';
import { setLaneView, useLaneView, type LaneView } from '../lib/laneView';

/**
 * 머리 오른쪽 「대화 / 전체」 두 칸 스위치(CL-5 ⑥, 시안 s350 `.seg`). 켜진 칸은 글색 바탕·바탕색 글.
 * 라디오 묶음이라 화면 읽기는 「보기: 대화(선택됨)」로 읽는다.
 */
export function LaneViewSwitch({ className = '' }: { className?: string }) {
  const t = useT();
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const view = useLaneView(meId);
  const opt = (v: LaneView, label: string) => (
    <button
      type="button"
      role="radio"
      aria-checked={view === v}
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
      className={`inline-flex shrink-0 overflow-hidden whitespace-nowrap rounded-row border border-border text-meta ${className}`}
    >
      {opt('chat', t('speech.lane.view.chat'))}
      {opt('all', t('speech.lane.view.all'))}
    </div>
  );
}

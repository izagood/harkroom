import { ListGlyph } from './ui/glyphs';
import type { ThreadPlanPanel } from '../lib/useThreadPlanPanel';
import { useT } from '../i18n/useT';

/**
 * 스레드 머리의 「계획 n/m」 버튼 — 옆 칸(`ThreadSide`)에 계획을 열고 닫는다.
 * 수는 판을 받은 뒤 **개인 진행률**(GET)을 쓴다(R2). 채널 목록 칩은 청중 값 그대로다.
 */
export function ThreadPlanButton({ panel, visible, onToggle }: {
  panel: ThreadPlanPanel;
  /** 지금 계획이 보이는가 — 열려 있어도 옆 칸의 다른 탭에 가려 있으면 아니다. */
  visible: boolean;
  onToggle: () => void;
}) {
  const t = useT();
  const { plan, progress, popped } = panel;
  if (!panel.shown || !progress) return null;
  const counts = plan && plan.progress.total > 0 ? plan.progress : progress;
  return (
    <button
      type="button"
      data-testid="plan-button"
      aria-expanded={visible}
      aria-label={[t('plan.button.aria', { done: counts.done, total: counts.total }),
        ...(counts.blocked > 0 ? [t('plan.button.ariaBlocked', { n: counts.blocked })] : []),
        popped ? t('window.inWindow') : visible ? t('plan.button.close') : t('plan.button.open')].join(', ')}
      title={popped ? t('window.inWindow') : undefined}
      data-popped={popped ? 'true' : undefined}
      onClick={popped ? panel.focusWindow : onToggle}
      onKeyDown={(e) => { if (e.key === 'Escape' && visible) { e.stopPropagation(); onToggle(); } }}
      className="inline-flex h-[28px] shrink-0 items-center gap-1.5 whitespace-nowrap rounded-row border border-border-strong bg-surface-raised px-2.5 text-sub font-semibold text-fg hover:bg-surface-hover aria-expanded:bg-surface-hover"
    >
      {/* 새 창으로 뗀 동안 좁으면 목록 그림 자리에 ⧉ 만 선다 — 글자까지 두면 닫기 버튼이 밀려난다. */}
      <span className={popped ? 'flex @max-[900px]:hidden' : 'flex @max-[470px]:hidden'}><ListGlyph /></span>
      {popped && <span aria-hidden="true" className="text-state-active @min-[900px]:hidden">⧉</span>}
      <span className="truncate">{t('plan.chip', { done: counts.done, total: counts.total })}</span>
      <ProgressBar done={counts.done} total={counts.total} />
      {popped
        ? <span data-testid="plan-button-popped" className="text-state-active @max-[900px]:hidden">⧉ {t('window.inWindow')}</span>
        : null}
    </button>
  );
}

function ProgressBar({ done, total }: { done: number; total: number }) {
  const pct = total > 0 ? Math.round((done / total) * 100) : 0;
  return (
    <span aria-hidden="true" className="relative h-1 w-11 shrink-0 overflow-hidden @max-[600px]:hidden rounded-full bg-surface-sunken outline outline-1 outline-border">
      <span className="absolute inset-y-0 left-0 bg-state-active" style={{ width: `${pct}%` }} />
    </span>
  );
}

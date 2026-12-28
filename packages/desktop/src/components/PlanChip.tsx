import type { PlanProgress } from '@harkroom/shared';
import { planUndisposedCount, planTone } from '../lib/threadPlan';
import { useT } from '../i18n/useT';

/**
 * 계획 진행 칩(P5·D2·W10) — 「계획 n/N · 막힘 n」 + 미니 막대. **막힘만 빨강**이다(`ThreadStateBadge` 의 강조 규칙과 같다 —
 * 진행률은 「현재 상태」라 강조색을 받지 않고, 사람이 손을 대야 하는 막힘만 받는다).
 * 값은 서버가 센 청중 기준 진행률을 그대로 쓴다. 단계가 하나도 없으면 그리지 않는다.
 * 「· 손볼 곳 n」은 서버가 미처분으로 판정한 단계 수다 — 경고색 글자만 덧붙이고 면·막대 색은 바꾸지 않는다(모바일 칩과 같다). 모르면(0) 안 붙인다.
 */
export function PlanChip({ progress, className = '' }: { progress: (PlanProgress & { undisposed?: number }) | null | undefined; className?: string }) {
  const t = useT();
  const tone = planTone(progress);
  if (!progress || tone === 'empty') return null;
  const undisposed = planUndisposedCount(progress);
  const pct = Math.round((progress.done / progress.total) * 100);
  return (
    <span
      data-testid="plan-chip"
      data-tone={tone}
      className={`inline-flex max-w-full flex-wrap items-center gap-x-1 rounded-row px-1.5 text-meta font-medium ${TONE[tone]} ${className}`}
    >
      {t('plan.chip', { done: progress.done, total: progress.total })}
      {tone === 'blocked' && <span data-testid="plan-chip-blocked">{t('plan.chip.blocked', { n: progress.blocked })}</span>}
      {undisposed > 0 && <span data-testid="plan-chip-attn" className="font-semibold text-warning">{t('plan.chip.attn', { n: undisposed })}</span>}
      <span aria-hidden="true" className="relative h-1 w-8 overflow-hidden rounded-full bg-surface-sunken">
        <span className={`absolute inset-y-0 left-0 ${BAR[tone]}`} style={{ width: `${pct}%` }} />
      </span>
    </span>
  );
}

const TONE: Record<'blocked' | 'done' | 'active', string> = {
  blocked: 'bg-danger-surface text-state-stuck',
  active: 'text-fg-muted',
  done: 'text-fg-subtle',
};
const BAR: Record<'blocked' | 'done' | 'active', string> = {
  blocked: 'bg-state-stuck',
  active: 'bg-state-running',
  done: 'bg-state-done',
};

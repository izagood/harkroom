/**
 * 대화 안 카드 네 가지의 테두리(시안 6판). **선의 모양이 종류마다 다르다** — 색을 못 가려도 갈린다.
 *
 * - `question` 주황 실선 + 왼쪽 굵은 띠 · `permission` 굵은 실선 + 자물쇠 · `stuck` 점선 + ✕ · `report` 회색 실선 + ✓
 */
export const CARD_FRAME = {
  question: 'border border-state-turn bg-surface-raised shadow-[inset_4px_0_0_var(--color-state-turn)]',
  permission: 'border-2 border-state-active bg-surface-raised',
  stuck: 'border border-dashed border-danger bg-surface-raised',
  report: 'border border-border-strong bg-surface-raised',
} as const;

/** 카드 머리의 종류 이름 — 그림 + 낱말. */
export const CARD_KIND = 'inline-flex shrink-0 items-center gap-1.5 text-sub font-bold';

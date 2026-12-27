import type { ButtonHTMLAttributes, MouseEvent, ReactNode, Ref } from 'react';
import { SpinnerGlyph } from './glyphs';

/**
 * 새 화면의 버튼. `settings/primitives` 의 `Button` 과 이름을 가른 것은 그것이 옛 모습(높이·글자)을
 * 그대로 지켜야 하기 때문이다 — 설정 화면을 새 모습으로 옮기는 PR 이 하나씩 이것으로 갈아탄다.
 *
 * - `primary` 주황 채움 — 스레드에서 **내 차례인 카드에 답하는 버튼에만** 쓴다. 한 화면에 하나.
 * - `solid` 검정 채움 — 그 밖의 모든 화면의 주 버튼.
 * - `normal` 테두리 · `quiet` 글자만.
 * - `danger` 빨간 글자 + 테두리 — 되돌릴 수 없는 일의 입구. `danger-solid` 는 확인창의 마지막 버튼.
 */
export type ActionVariant = 'primary' | 'solid' | 'normal' | 'quiet' | 'danger' | 'danger-solid';

const TONE: Record<ActionVariant, string> = {
  primary: 'border-accent bg-accent font-semibold text-fg-on-strong enabled:not-aria-disabled:hover:bg-accent-hover',
  solid: 'border-fg bg-fg font-semibold text-surface enabled:not-aria-disabled:hover:opacity-90',
  normal: 'border-border-strong bg-surface-raised font-semibold text-fg enabled:not-aria-disabled:hover:bg-surface-hover',
  quiet: 'border-transparent font-medium text-fg-muted enabled:not-aria-disabled:hover:bg-surface-hover',
  danger: 'border-danger-border bg-surface-raised font-semibold text-danger enabled:not-aria-disabled:hover:bg-danger-surface',
  'danger-solid': 'border-danger bg-danger font-semibold text-fg-on-strong enabled:not-aria-disabled:hover:bg-danger-hover',
};
/** 못 누를 때는 종류와 상관없이 한 모양이다 — 흐린 주황은 「눌러도 되는 주황」과 헷갈린다. */
const OFF = 'border-transparent bg-surface-hover font-semibold text-fg-subtle';

type Native = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'className' | 'style' | 'children'>;

export function ActionButton({ variant = 'normal', size = 'md', busy = false, icon, disabled, type = 'button', onClick, children, ref, ...rest }: Native & {
  variant?: ActionVariant;
  /** `md` 32px · `sm` 28px. */
  size?: 'md' | 'sm';
  /**
   * 누른 일이 도는 중 — 두 번 눌리지 않게 잠그고 바퀴를 돌린다. 모양은 흐려지지 않는다.
   * `disabled` 가 아니라 `aria-disabled` 로 잠근다: `disabled` 가 되면 키보드로 누른 사람이 포커스를 잃는다.
   */
  busy?: boolean;
  icon?: ReactNode;
  children: ReactNode;
  ref?: Ref<HTMLButtonElement>;
}) {
  // 폼의 제출 버튼이어도 막힌다 — Enter 로 내는 제출도 이 버튼의 클릭을 거친다.
  const swallow = (e: MouseEvent) => { e.preventDefault(); e.stopPropagation(); };
  return (
    <button
      {...rest}
      ref={ref}
      type={type}
      disabled={disabled}
      aria-disabled={busy || undefined}
      aria-busy={busy || undefined}
      onClick={busy ? swallow : onClick}
      className={`action-button inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap rounded-row border ${
        size === 'sm' ? 'h-[28px] px-2.5 text-sub' : 'h-[32px] px-3.5 text-body'
      } ${disabled && !busy ? OFF : TONE[variant]}`}
    >
      {busy ? <SpinnerGlyph /> : icon}
      {children}
    </button>
  );
}

/** 그림만 있는 32×32 버튼. 보이는 글자가 없으므로 `label` 이 필수다(이름 겸 도움말). */
export function IconButton({ label, disabled, type = 'button', children, ref, ...rest }: Omit<Native, 'aria-label' | 'title'> & {
  label: string;
  children: ReactNode;
  ref?: Ref<HTMLButtonElement>;
}) {
  return (
    <button
      {...rest}
      ref={ref}
      type={type}
      disabled={disabled}
      aria-label={label}
      title={label}
      className="grid size-[32px] shrink-0 place-items-center rounded-row text-fg-muted enabled:hover:bg-surface-hover disabled:text-fg-subtle"
    >
      {children}
    </button>
  );
}

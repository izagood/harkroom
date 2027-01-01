import { useEffect, useId, useRef, type KeyboardEvent, type ReactNode } from 'react';
import { useT } from '../../i18n/useT';
import { Button, Switch } from './primitives';

/**
 * 설정 10판의 줄 부품. 새 모습으로 옮긴 화면만 쓴다 — 아직 안 옮긴 화면은 `primitives` 의
 * `SettingsGroup`·`ReadonlyRow`·`Toggle` 을 그대로 쓰고, 그 화면을 옮기는 PR 이 하나씩 갈아탄다.
 */

/** 제목 + 상자 + 상자 아래 한 줄 안내. 줄 사이 선은 여기서만 긋는다. */
export function SettingBox({ title, hint, children }: { title?: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <section className="mb-6">
      {title && <h3 className="mb-2 text-body font-semibold text-fg">{title}</h3>}
      <div className="divide-y divide-border rounded-card border border-border bg-surface-raised">{children}</div>
      {hint && <div className="mt-2 break-keep px-0.5 text-meta text-fg-muted">{hint}</div>}
    </section>
  );
}

/**
 * 한 줄 — 왼쪽에 이름과 설명, 오른쪽에 값이나 조작. 자리가 모자라면 오른쪽이 **아래로** 내려간다.
 * `below` 는 그 줄에 딸린 것(고치는 칸·결과 글)이 줄 전체 폭으로 서는 자리다.
 */
export function SettingRow({ label, note, lead, children, below, testId, labelId, noteId }: {
  label: ReactNode; note?: ReactNode; lead?: ReactNode; children?: ReactNode; below?: ReactNode;
  testId?: string; labelId?: string; noteId?: string;
}) {
  return (
    <div data-testid={testId} className="flex flex-wrap items-center gap-x-3.5 gap-y-2 px-3.5 py-3">
      <div className="flex min-w-0 flex-[1_1_260px] items-center gap-3.5">
        {lead}
        <div className="min-w-0 break-keep [overflow-wrap:anywhere]">
          <div id={labelId} className="font-medium text-fg">{label}</div>
          {note && <div id={noteId} className="text-meta text-fg-muted">{note}</div>}
        </div>
      </div>
      {children}
      {below && <div className="min-w-0 basis-full">{below}</div>}
    </div>
  );
}

/** 줄 오른쪽의 버튼 묶음 — 자리가 모자라면 하나씩 떨어지지 않고 함께 내려간다. */
export function RowActions({ children }: { children: ReactNode }) {
  return <div className="ml-auto flex flex-wrap items-center justify-end gap-2">{children}</div>;
}

/** 켜고 끄는 줄. 글을 눌러도 켜지고, 설명은 스위치에 이어 읽힌다. */
export function SwitchRow({ label, suffix, note, describedBy = [], checked, disabled, onChange, testId }: {
  testId?: string;
  label: string;
  /** 이름 뒤에 흐리게 붙는 말(「(Ludicrous)」). 접근성 이름에는 넣지 않는다. */
  suffix?: string;
  note: string; describedBy?: string[]; checked: boolean; disabled?: boolean; onChange(next: boolean): void;
}) {
  const noteId = useId();
  return (
    <label className={`flex items-center gap-3.5 px-3.5 py-3 ${disabled ? 'opacity-50' : 'cursor-pointer'}`}>
      <span className="min-w-0 flex-1 break-keep">
        <span className="block font-medium text-fg">{label}{suffix && <span className="font-normal text-fg-muted"> {suffix}</span>}</span>
        <span id={noteId} className="block text-meta text-fg-muted">{note}</span>
      </span>
      <Switch testId={testId} ariaLabel={label} ariaDescribedBy={[noteId, ...describedBy].join(' ')} checked={checked} disabled={disabled} onChange={onChange} />
    </label>
  );
}

/**
 * 몇 개 중 하나. 고른 칸은 **✓ 와 테두리**로도 갈린다 — 색만으로 말하지 않는다.
 * 라디오 묶음이라 Tab 은 고른 칸 하나에만 서고, 화살표로 옮기면 바로 골라진다.
 */
export function ChoiceSeg<T extends string | number>({ label, describedBy, value, options, dense = false, disabled = false, onChange }: {
  label: string; describedBy?: string; value: T;
  /** 칸이 많은 묶음 — 옆 여백을 줄여 한 줄에 들어가게 한다. */
  dense?: boolean;
  /** 저장하는 동안 — 초점은 남기고 고르기만 막는다. */
  disabled?: boolean;
  options: { value: T; label: string; ariaLabel?: string }[];
  onChange(next: T): void;
}) {
  const at = options.findIndex((o) => o.value === value);
  const onKey = (e: KeyboardEvent<HTMLDivElement>): void => {
    const step = e.key === 'ArrowRight' || e.key === 'ArrowDown' ? 1 : e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    if (disabled) return;
    const next = (Math.max(at, 0) + step + options.length) % options.length;
    onChange(options[next]!.value);
    e.currentTarget.querySelectorAll<HTMLElement>('[role="radio"]')[next]?.focus();
  };
  return (
    <div role="radiogroup" aria-label={label} aria-describedby={describedBy} onKeyDown={onKey}
      className="inline-flex max-w-full flex-wrap gap-px overflow-hidden rounded-row border border-border-strong bg-border">
      {options.map((o, i) => {
        const on = i === at;
        return (
          <button
            key={o.value}
            type="button"
            role="radio"
            aria-checked={on}
            aria-disabled={disabled || undefined}
            aria-label={o.ariaLabel}
            tabIndex={on || (at < 0 && i === 0) ? 0 : -1}
            className={`flex-auto whitespace-nowrap ${dense ? 'px-2.5' : 'px-3.5'} py-1.5 ${on
              ? 'bg-state-active-surface font-semibold text-fg ring-2 ring-inset ring-state-active'
              : 'bg-surface-raised text-fg hover:bg-surface-hover'}${disabled ? ' cursor-default opacity-60' : ''}`}
            onClick={() => { if (!disabled) onChange(o.value); }}
          >
            {on && <span aria-hidden="true" className="text-state-active">✓ </span>}
            {o.label}
          </button>
        );
      })}
    </div>
  );
}

/** 짧은 꼬리표. `now` 는 지금 것(보는 중·관리자)에만. */
/** `wrap` — 사람 이름처럼 길이를 모르는 글이면 줄을 바꾼다. */
export function Tag({ tone = 'plain', wrap = false, children }: { tone?: 'plain' | 'now'; wrap?: boolean; children: ReactNode }) {
  return (
    <span className={`inline-block rounded-sm px-1.5 text-meta font-semibold ${wrap ? 'min-w-0 max-w-full [overflow-wrap:anywhere]' : 'shrink-0 whitespace-nowrap'} ${
      tone === 'now' ? 'bg-state-active-surface text-state-active' : 'bg-surface-sunken text-fg-muted'}`}>
      {children}
    </span>
  );
}

/** 상태 한 마디 — 표식의 **모양**이 갈리고 글자가 늘 함께 선다(적록색약). */
export function Mark({ kind, children, testId }: { kind: 'ok' | 'off' | 'attention'; children: ReactNode; testId?: string }) {
  return (
    <span data-testid={testId} className={`inline-flex items-center gap-1.5 text-meta font-medium ${kind === 'ok' ? 'text-state-active' : 'text-accent'}`}>
      <span aria-hidden="true" className={kind === 'ok' ? 'font-semibold' : 'grid size-4 shrink-0 place-items-center rounded-sm bg-accent font-semibold text-fg-on-strong'}>
        {kind === 'ok' ? '✓' : kind === 'off' ? '✕' : '!'}
      </span>
      {children}
    </span>
  );
}

/** 못 읽었다 — 「없다」와 갈라 말하고, 다시 읽는 단추를 바로 옆에 둔다. */
export function LoadError({ title, note, onRetry, testId }: { title: string; note?: string; onRetry(): void; testId?: string }) {
  const t = useT();
  return (
    <div role="alert" data-testid={testId} className="mb-6 flex flex-wrap items-center gap-3 rounded-card border border-accent bg-surface-raised px-3.5 py-3">
      <span aria-hidden className="grid size-4 shrink-0 place-items-center rounded-sm bg-accent text-meta font-semibold text-fg-on-strong">✕</span>
      <div className="min-w-0 flex-1 break-keep">
        <div className="font-medium text-fg">{title}</div>
        {note && <div className="text-meta text-fg-muted">{note}</div>}
      </div>
      <Button onClick={onRetry}>{t('common.retry')}</Button>
    </div>
  );
}

/** 처음 읽는 동안의 빈 줄. */
export function Skeleton({ label, rows = 3 }: { label: string; rows?: number }) {
  return (
    <div role="status" aria-label={label} className="space-y-2">
      {Array.from({ length: rows }, (_, n) => <div key={n} className="h-14 animate-pulse rounded-card bg-surface-sunken motion-reduce:animate-none" />)}
    </div>
  );
}

/** 아직 아무것도 없을 때 — 무엇이 생기면 여기 뜨는지까지 말한다. */
export function EmptyBox({ title, note, children, testId }: { title: string; note: string; children?: ReactNode; testId?: string }) {
  return (
    <div data-testid={testId} className="break-keep rounded-card border border-border px-4 py-8 text-center">
      <div className="font-semibold text-fg">{title}</div>
      <div className="mt-1 text-meta text-fg-muted">{note}</div>
      {children && <div className="mt-4">{children}</div>}
    </div>
  );
}

/** 줄 아래 붙는 확인 띠. 무슨 일이 일어나는지 적고, 되돌리는 단추가 앞에 선다. */
export function ConfirmBand({ children, actions, testId, label }: { children: ReactNode; actions: ReactNode; testId?: string; label?: string }) {
  return (
    <div role="group" aria-label={label} data-testid={testId} className="flex flex-wrap items-center gap-2 rounded-row bg-surface-sunken px-3 py-2.5">
      <div className="min-w-0 flex-[1_1_260px] break-keep text-fg">{children}</div>
      {actions}
    </div>
  );
}

/**
 * 누른 자리에 서는 결과 한 줄 — 실패(alert)나 끝남(status). 화면 맨 아래 줄에서 눌렀으면 글이 화면 밖에 서므로, 설 때 보일
 * 만큼만 화면을 옮긴다(이미 보이면 그대로다).
 */
export function RowNote({ children, ok = false, className = '', testId }: { children: ReactNode; ok?: boolean; className?: string; testId?: string }) {
  const el = useRef<HTMLParagraphElement>(null);
  useEffect(() => { el.current?.scrollIntoView?.({ block: 'nearest' }); }, []);
  return (
    <p ref={el} role={ok ? 'status' : 'alert'} data-testid={testId}
      className={`scroll-my-4 text-meta [overflow-wrap:anywhere] ${ok ? 'text-fg' : 'text-danger'} ${className}`}>{children}</p>
  );
}

/** 접힘 화살표. 글자 ▸ 는 글꼴에 따라 점처럼 작아 SVG 를 돌려 쓴다(펼침 = 아래로). */
export function ChevronGlyph({ open }: { open: boolean }) {
  return (
    <svg aria-hidden="true" data-open={open} viewBox="0 0 12 12" width="13" height="13"
      className={`inline-block shrink-0 align-[-0.1em] ${open ? 'rotate-90' : ''}`}>
      <path d="M4 1.5 8.5 6 4 10.5" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** 줄을 펼치는 화살표 버튼. 펼친 칸의 id 를 `controls` 로 잇는다. */
export function Chevron({ open, label, onToggle, controls, testId }: { open: boolean; label: string; onToggle(): void; controls?: string; testId?: string }) {
  return (
    <button type="button" data-testid={testId} aria-expanded={open} aria-controls={open ? controls : undefined} aria-label={label}
      className="size-6 shrink-0 rounded-row text-fg-muted hover:bg-surface-hover" onClick={onToggle}>
      <ChevronGlyph open={open} />
    </button>
  );
}

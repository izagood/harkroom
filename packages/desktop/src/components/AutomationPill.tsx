import { useState, type ReactNode } from 'react';
import { useT } from '../i18n/useT';

/**
 * 자동화(064)가 쓴 글의 본문을 「⚡ 이름 ›」 알약 한 줄로 접는다(시안 v2).
 *
 * - 화면 모양만 바꾼다 — 본문은 그대로 children 으로 받아 펼쳤을 때 그 자리에 그린다.
 * - 상태(완료·실행 중·실패)는 알약에 싣지 않는다. 완료는 담당의 ✅ 반응이, 진행은 답글 줄이 말한다.
 * - 기본은 접힘이고 실패여도 저절로 펼치지 않는다.
 */
export function AutomationPill({ name, children }: { name: string; children: ReactNode }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  return (
    <div data-testid="automation-pill" className="mt-0.5 max-w-[640px]">
      <button
        type="button"
        data-testid="automation-pill-toggle"
        aria-expanded={open}
        aria-label={t(open ? 'message.automation.pillCollapse' : 'message.automation.pillExpand', { name })}
        onClick={() => setOpen((v) => !v)}
        className={`min-w-0 max-w-full items-center gap-[7px] border border-border bg-surface px-3 py-[6px] text-left shadow-[0_1px_2px_rgba(0,0,0,.04)] hover:bg-surface-sunken ${
          open ? 'flex w-full rounded-t-[14px] border-b-0' : 'inline-flex rounded-full'
        }`}
      >
        <span aria-hidden="true" className="flex-none">⚡</span>
        <span className="min-w-0 flex-1 truncate font-semibold text-fg">{name}</span>
        <span aria-hidden="true" className="flex-none font-bold text-fg-subtle">{open ? '⌄' : '›'}</span>
      </button>
      {open && (
        <div
          data-testid="automation-pill-body"
          className="rounded-b-[14px] border border-border bg-surface px-3 py-2"
          style={{ borderTopStyle: 'dashed' }}
        >
          {children}
        </div>
      )}
    </div>
  );
}

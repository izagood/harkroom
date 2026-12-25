/**
 * 제목·버튼 옆의 물음표(에이전트 설정 시안의 `.q`). 늘 보일 필요가 없는 설명을 올리거나 누르면 띄운다.
 *
 * WebKit 은 버튼을 눌러도 포커스를 주지 않아 `:focus` 만으로는 눌러서 열 수 없다 — 그래서 상태로 연다.
 * 설명은 버튼의 이름이기도 하다: 스크린리더는 말풍선을 찾아가지 않고 바로 읽는다.
 */
import { useState } from 'react';

export function HelpMark({ text, testId }: { text: string; testId?: string }) {
  const [open, setOpen] = useState(false);
  return (
    <span className="relative inline-flex" onMouseEnter={() => setOpen(true)} onMouseLeave={() => setOpen(false)}>
      <button
        type="button"
        aria-label={text}
        data-testid={testId}
        className="flex h-5 w-5 items-center justify-center rounded-full border border-border-strong text-meta text-fg-muted hover:bg-surface-hover"
        onClick={() => setOpen(true)}
        onFocus={() => setOpen(true)}
        onBlur={() => setOpen(false)}
        onKeyDown={(e) => { if (e.key === 'Escape' && open) { e.stopPropagation(); setOpen(false); } }}
      >
        ?
      </button>
      {open && (
        <span role="tooltip" aria-hidden
          className="absolute top-full left-1/2 z-20 mt-1 w-56 -translate-x-1/2 whitespace-normal rounded-row border border-border bg-surface-raised px-2 py-1.5 text-meta font-normal text-fg shadow-lg">
          {text}
        </span>
      )}
    </span>
  );
}

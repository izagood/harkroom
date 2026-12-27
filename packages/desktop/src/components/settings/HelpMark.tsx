/**
 * 제목·버튼 옆의 물음표(에이전트 설정 시안의 `.q`). 늘 보일 필요가 없는 설명을 올리거나 누르면 띄운다.
 *
 * WebKit 은 버튼을 눌러도 포커스를 주지 않아 `:focus` 만으로는 눌러서 열 수 없다 — 그래서 상태로 연다.
 * 설명은 버튼의 이름이기도 하다: 스크린리더는 말풍선을 찾아가지 않고 바로 읽는다.
 */
import { useLayoutEffect, useRef, useState } from 'react';

const EDGE = 8;

/** 말풍선이 잘리지 않는 좌우 범위 — 넘친 것을 자르는 조상들과 창이 겹치는 곳이다. */
function visibleRange(el: HTMLElement): [number, number] {
  let left = 0;
  let right = document.documentElement.clientWidth;
  for (let p = el.parentElement; p; p = p.parentElement) {
    if (getComputedStyle(p).overflowX === 'visible') continue;
    const r = p.getBoundingClientRect();
    left = Math.max(left, r.left + p.clientLeft);
    right = Math.min(right, r.left + p.clientLeft + p.clientWidth);
  }
  return [left + EDGE, right - EDGE];
}

/** 가운데 맞춘 말풍선을 범위 안으로 미는 거리. 범위가 더 좁으면 글이 시작하는 왼쪽을 맞춘다. */
export function shiftInto(tip: { left: number; right: number }, [left, right]: [number, number]): number {
  if (tip.left < left) return left - tip.left;
  if (tip.right > right) return Math.max(right - tip.right, left - tip.left);
  return 0;
}

export function HelpMark({ text, testId }: { text: string; testId?: string }) {
  const [open, setOpen] = useState(false);
  const tip = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const el = tip.current;
      if (!el) return;
      el.style.marginLeft = '0px';
      el.style.marginLeft = `${shiftInto(el.getBoundingClientRect(), visibleRange(el))}px`;
    };
    place();
    window.addEventListener('resize', place);
    return () => window.removeEventListener('resize', place);
  }, [open, text]);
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
        <span ref={tip} role="tooltip" aria-hidden
          className="absolute top-full left-1/2 z-20 mt-1 w-56 -translate-x-1/2 whitespace-normal rounded-row border border-border bg-surface-raised px-2 py-1.5 text-meta font-normal text-fg shadow-lg">
          {text}
        </span>
      )}
    </span>
  );
}

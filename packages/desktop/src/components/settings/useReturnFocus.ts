import { useEffect, useRef, type RefObject } from 'react';

/**
 * 줄 안에서 고치는 칸이 닫히면 포커스를 그 칸을 연 단추로 돌린다. 칸과 함께 포커스가 사라졌을 때만이다 —
 * 그 사이 사람이 다른 곳(다른 줄의 칸)으로 옮겨 갔으면 빼앗지 않는다.
 */
export function useReturnFocus(editing: boolean, opener: RefObject<HTMLElement | null>): void {
  const was = useRef(editing);
  useEffect(() => {
    const closed = was.current && !editing;
    was.current = editing;
    if (!closed) return;
    const doc = opener.current?.ownerDocument;
    if (doc && (!doc.activeElement || doc.activeElement === doc.body)) opener.current?.querySelector('button')?.focus();
  }, [editing, opener]);
}

import { useLayoutEffect, useRef, type RefObject } from 'react';

/**
 * 펼친 카드의 **화면 위치**를 지킨다 — 버튼을 누르려는 순간 위쪽 줄이 늘거나 줄면 다른 것을 누르게 된다.
 *
 * - 위가 늘면 그만큼 스크롤을 내린다. 스크롤은 목록이 늘어난 만큼 늘 더 내려갈 수 있다.
 * - 위가 줄면 맨 위에서는 스크롤로 메울 수 없다. 그래서 펼친 동안 다른 카드는 높이를 줄이지 않는다.
 *
 * 카드는 `data-card` 로 찾는다. 다 접으면 붙잡은 높이를 놓는다.
 */
export function useSteadyCards(list: RefObject<HTMLElement | null>, openKey: string | null): void {
  const last = useRef<{ openKey: string | null; at: Map<string, number> }>({ openKey: null, at: new Map() });
  useLayoutEffect(() => {
    const box = list.current;
    if (!box) return;
    const cards = [...box.querySelectorAll<HTMLElement>('[data-card]')];
    // 펼친 카드가 바뀌면 앞에 붙잡은 높이는 버린다 — 접힌 카드에 빈자리가 남는다.
    if (last.current.openKey !== openKey) for (const c of cards) c.style.minHeight = '';
    if (openKey !== null) {
      for (const c of cards) c.style.minHeight = c.dataset.card === openKey ? '' : `${c.getBoundingClientRect().height}px`;
    }
    // 스크롤과 상관없는 자리로 견준다 — 사람이 그 사이 스크롤한 것은 되돌리지 않는다.
    const place = (c: HTMLElement) => c.getBoundingClientRect().top + box.scrollTop;
    const open = openKey === null ? undefined : cards.find((c) => c.dataset.card === openKey);
    const before = openKey === null ? undefined : last.current.at.get(openKey);
    if (open && before !== undefined) {
      const moved = place(open) - before;
      if (Math.abs(moved) >= 1) box.scrollTop += moved;
    }
    last.current = { openKey, at: new Map(cards.map((c) => [c.dataset.card!, place(c)])) };
  });
}

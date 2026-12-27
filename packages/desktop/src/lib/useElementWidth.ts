import { useLayoutEffect, useState } from 'react';
import { viewOf } from './hostDocument';

/**
 * 요소의 지금 폭(테두리까지 — 사람이 끄는 칸 폭과 같은 값). 재지 못하면(첫 그리기·`ResizeObserver` 가 없는 환경) `null` 이다 — 부르는 쪽은 `null` 을 넓은 것으로 본다.
 * 모양만 바뀌면 컨테이너 쿼리(`@max-[…]`)를 쓴다. 이 훅은 **있는 항목이 달라질 때**만 쓴다(메뉴 항목·옆 칸 자리):
 * CSS 로 숨긴 메뉴 항목은 화살표 이동에 그대로 걸린다.
 */
export function useElementWidth(el: HTMLElement | null): number | null {
  const [width, setWidth] = useState<number | null>(null);
  // 그리기 전에 잰다 — 좁은 칸이 한 순간 넓은 배치로 번쩍이지 않게.
  useLayoutEffect(() => {
    if (!el) { setWidth(null); return; }
    // 새 창 안의 요소는 그 창의 관찰자로 잰다.
    const Observer = (viewOf(el.ownerDocument) as Window & typeof globalThis).ResizeObserver as typeof ResizeObserver | undefined;
    if (!Observer) return;
    const measure = () => setWidth(el.offsetWidth);
    const ro = new Observer(measure);
    ro.observe(el);
    measure();
    return () => ro.disconnect();
  }, [el]);
  return width;
}

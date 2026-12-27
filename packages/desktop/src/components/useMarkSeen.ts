import { useEffect, type RefObject } from 'react';
import type { InboxTodayOpenItem } from '@harkroom/shared';
import { markSeen } from '../lib/myTurn';

/** 이만큼 화면에 머물러야 본 것이다 — 빠르게 넘긴 줄은 새것으로 남는다. */
const DWELL_MS = 1_000;

/** 「새로 옴」 카드가 화면에 머물면 봤다고 적는다. 관찰자가 없는 곳에서는 그려진 것을 본 것으로 친다. */
export function useMarkSeen(ref: RefObject<HTMLElement | null>, community: string, item: InboxTodayOpenItem): void {
  const id = item.isNew ? item.messageId : null;
  useEffect(() => {
    const el = ref.current;
    if (!id || !el) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const see = (on: boolean) => {
      clearTimeout(timer);
      if (on) timer = setTimeout(() => { if (document.visibilityState !== 'hidden') markSeen(community, id); }, DWELL_MS);
    };
    if (typeof IntersectionObserver === 'undefined') { see(true); return () => clearTimeout(timer); }
    // 화면보다 긴 카드도 있어 비율은 낮게 잡는다.
    const io = new IntersectionObserver((es) => see(es.some((e) => e.isIntersecting)), { threshold: 0.3 });
    io.observe(el);
    return () => { clearTimeout(timer); io.disconnect(); };
  }, [ref, community, id]);
}

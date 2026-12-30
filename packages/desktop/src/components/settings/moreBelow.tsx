import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { useT } from '../../i18n/useT';

/** 높이가 정해진 칸에 아래로 더 있는가. `content` 가 바뀌면 다시 잰다. */
export function useMoreBelow<T extends HTMLElement>(content: unknown) {
  const box = useRef<T>(null);
  const [more, setMore] = useState(false);
  const measure = useCallback(() => {
    const el = box.current;
    if (el) setMore(el.scrollHeight - el.clientHeight - el.scrollTop > 4);
  }, []);
  useLayoutEffect(() => {
    measure();
    if (typeof ResizeObserver === 'undefined' || !box.current) return;
    const seen = new ResizeObserver(measure);
    seen.observe(box.current);
    return () => seen.disconnect();
  }, [measure, content]);
  return { box, more, measure };
}

export function MoreBelow({ testId }: { testId?: string }) {
  const t = useT();
  return <p data-testid={testId} className="mt-1.5 text-meta text-fg-muted"><span aria-hidden="true">↓ </span>{t('skills.more')}</p>;
}

import { useCallback, useEffect, useState } from 'react';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import type { CardWork } from '../lib/api';

/** 묻는 중과 못 받음을 가른다 — 묻는 중에는 허락 버튼을 잠그고, 못 받으면 다시 물을 수 있게 한다. */
export type CardWorkState = { state: 'loading' | 'failed'; work: null; retry: () => void } | { state: 'ready'; work: CardWork; retry: () => void };

/**
 * 일에 더하는 카드가 이 사람에게 말할 것. 카드 meta 가 바뀔 때마다(`rev`) 다시 묻는다 — 일이 멈추면 버튼도 사라져야 한다.
 * 다시 묻는 동안은 앞 답을 둔다. 판정은 누를 때 서버가 다시 한다.
 */
export function useCardWork(agentId: string | null, requestId: string | null, rev: unknown): CardWorkState {
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const key = agentId && requestId && meId ? `${meId}:${agentId}:${requestId}` : null;
  const [value, setValue] = useState<{ key: string; v: CardWork | null } | null>(null);
  const [tries, setTries] = useState(0);
  useEffect(() => {
    if (!key || !agentId || !requestId) return;
    let alive = true;
    getController().api.cardWork(agentId, requestId).then(
      (v) => { if (alive) setValue({ key, v }); },
      () => { if (alive) setValue({ key, v: null }); },
    );
    return () => { alive = false; };
  }, [key, agentId, requestId, rev, tries]);
  const retry = useCallback(() => { setValue(null); setTries((n) => n + 1); }, []);
  if (!key || value?.key !== key) return { state: 'loading', work: null, retry };
  return value.v ? { state: 'ready', work: value.v, retry } : { state: 'failed', work: null, retry };
}

import { useEffect, useState } from 'react';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import type { CardWork } from '../lib/api';

/**
 * 일에 더하는 카드가 이 사람에게 말할 것. 카드 meta 가 바뀔 때마다(`rev`) 다시 묻는다 — 일이 멈추면 버튼도 사라져야 한다.
 * 받기 전·실패면 null 이고, 그때는 이름도 버튼도 그리지 않는다. 판정은 누를 때 서버가 다시 한다.
 */
export function useCardWork(agentId: string | null, requestId: string | null, rev: unknown): CardWork | null {
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const key = agentId && requestId && meId ? `${meId}:${agentId}:${requestId}` : null;
  const [value, setValue] = useState<{ key: string; v: CardWork | null } | null>(null);
  useEffect(() => {
    if (!key || !agentId || !requestId) return;
    let alive = true;
    getController().api.cardWork(agentId, requestId).then(
      (v) => { if (alive) setValue({ key, v }); },
      () => { if (alive) setValue({ key, v: null }); },
    );
    return () => { alive = false; };
  }, [key, agentId, requestId, rev]);
  return key && value?.key === key ? value.v : null;
}

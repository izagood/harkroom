import { useEffect, useState } from 'react';
import { reconnectCommunity } from '../state/controller';

/** 누른 뒤 이만큼 잠근다 — 그 안에 붙으면 단추가 사라지고, 아니면 다시 누를 수 있다. */
const RECONNECT_LOCK_MS = 4_000;

/** 끊긴 커뮤니티를 지금 다시 붙이는 단추의 상태. 커뮤니티 메뉴와 설정의 줄이 함께 쓴다. */
export function useReconnect(entryId: string): { reconnecting: boolean; reconnect(): void } {
  const [reconnecting, setReconnecting] = useState(false);
  useEffect(() => {
    if (!reconnecting) return;
    const timer = setTimeout(() => setReconnecting(false), RECONNECT_LOCK_MS);
    return () => clearTimeout(timer);
  }, [reconnecting]);
  return {
    reconnecting,
    reconnect: () => { if (!reconnecting) { setReconnecting(true); reconnectCommunity(entryId); } },
  };
}

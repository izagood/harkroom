import { create } from 'zustand';

/**
 * 예약이 바뀌었다는 신호. 채널 작성칸과 답글 칸이 한 화면에 함께 서고 둘 다 같은 채널의 예약을 보인다 —
 * 한쪽에서 걸거나 취소하면 다른 쪽도 다시 받아야 취소한 예약이 남아 보이지 않는다.
 * `by` 는 바꾼 작성칸이다: 그 칸은 스스로 다시 받으므로 신호를 듣지 않는다.
 */
export const useScheduledChange = create<{ channelId: string | null; by: string; n: number }>(() => ({ channelId: null, by: '', n: 0 }));

export function announceScheduledChange(channelId: string, by: string): void {
  useScheduledChange.setState((s) => ({ channelId, by, n: s.n + 1 }));
}

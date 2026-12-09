import { useSyncExternalStore } from 'react';

/**
 * 머리 「대화 / 전체」 스위치(CL-5 ⑥, 시안 s350 D3).
 *
 * - `chat`(기본): 작업 로그·옛 주고받음은 접힌 줄로 둔다 — 사람 칸 글만 펼쳐 읽는다.
 * - `all`: 접힌 줄을 **한 번에 모두** 펼친 지금 모습(디버그·옛 습관용).
 * - `results`(s132 D): 스레드 패널이 글 목록 대신 결과물(미리보기·보고·PR·카드)만 보인다. 이번 화면에서만
 *   기억한다 — 앱을 다시 열면 「결과물」이 아니라 대화로 연다(저장소에는 `all` 만 남긴다).
 *
 * **보는 사람별로 기억한다** — 키에 내 계정 id 를 붙인다(같은 기기에서 계정을 바꿔도 남의 값을
 * 물려받지 않는다). 저장소가 막혀도(사생활 창 등) 기본값으로 그린다 — 기억은 편의일 뿐이다.
 * 「대화」로 돌아오면 펼친 구간은 모두 접힌다(펼침 상태는 각 접힌 줄의 손 상태와 `all` 의 OR 이다).
 */
export type LaneView = 'chat' | 'all' | 'results';

/** 스위치의 칸 차례 — 화살표가 이 차례로 돈다. `results`(s132 D)는 스레드 패널에만 선다. */
export const LANE_VIEWS: readonly LaneView[] = ['chat', 'all', 'results'];

const KEY_PREFIX = 'harkroom.laneView';
const listeners = new Set<() => void>();
const cache = new Map<string, LaneView>();

export function laneViewKey(accountId: string | null | undefined): string {
  return accountId ? `${KEY_PREFIX}:${accountId}` : KEY_PREFIX;
}

export function readLaneView(accountId: string | null | undefined): LaneView {
  const key = laneViewKey(accountId);
  const hit = cache.get(key);
  if (hit) return hit;
  let v: LaneView = 'chat';
  try { if (localStorage.getItem(key) === 'all') v = 'all'; } catch { /* 저장소가 막혀도 기본값 */ }
  cache.set(key, v);
  return v;
}

export function setLaneView(accountId: string | null | undefined, v: LaneView): void {
  const key = laneViewKey(accountId);
  cache.set(key, v);
  try {
    if (v === 'all') localStorage.setItem(key, 'all');
    else localStorage.removeItem(key);
  } catch { /* 기억 못 해도 이번 화면은 바뀐다 */ }
  for (const l of listeners) l();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => { listeners.delete(l); };
}

/** 시험용 — 모듈 캐시를 비운다. */
export function resetLaneViewCache(): void { cache.clear(); }

export function useLaneView(accountId: string | null | undefined): LaneView {
  return useSyncExternalStore(subscribe, () => readLaneView(accountId), () => 'chat');
}

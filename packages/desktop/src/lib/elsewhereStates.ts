import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react';
import type { MessageKey } from '../i18n';
import { getCommunityController } from '../state/communities';
import { getController } from '../state/controller';
import { readElsewhereStates, type ElsewhereState, type ElsewhereStates } from './elsewhereWork';
import { CHANNEL_ELSEWHERE_GAP_MS, useElsewhereRead } from './elsewhereRead';

const NONE: ElsewhereStates = {};

/** 지금 그리는 목록의 스레드마다, 다른 스레드에 남은 일의 상태. 안 주면 없는 것이다(옛 서버·꺼짐). */
export const ElsewhereStatesContext = createContext<ElsewhereStates>(NONE);

export const useElsewhereState = (rootId: string): ElsewhereState | undefined => useContext(ElsewhereStatesContext)[rootId];

/** 상태를 문장으로 — 머리의 자세히 칸과 칩 말풍선이 같은 말을 쓴다. */
export const ELSEWHERE_FACT: Record<ElsewhereState, MessageKey> = { stuck: 'elsewhere.stuck', working: 'elsewhere.working', waiting: 'elsewhere.waiting' };

/** 채널의 상태들 — 신호와 느린 폴로 맞추고, 잠깐 못 읽으면 앞 것을 둔다(`useElsewhereRead`). 값이 같으면 앞 것을 그대로 준다(줄마다 다시 그리지 않게). */
export function useChannelElsewhere(channelId: string | null, communityId: string | null, connected: boolean): ElsewhereStates {
  const ask = useCallback(
    async (id: string) => readElsewhereStates(await getCommunityController(communityId!).api.channelElsewhere(id)),
    [communityId],
  );
  const read = useElsewhereRead(channelId && communityId && connected ? ask : null, `${communityId}/${channelId}`, channelId ?? '', CHANNEL_ELSEWHERE_GAP_MS);
  const last = useRef(NONE);
  const next = read ?? NONE;
  if (JSON.stringify(next) !== JSON.stringify(last.current)) last.current = next;
  return last.current;
}

/** 여러 채널의 상태들을 **열 때 한 번** 읽는다 — 잠깐 떴다 닫히는 빠른 찾기 창의 것이다. 못 읽은 채널은 빠진다(그 줄은 서버가 적은 상태를 말한다). */
export function useElsewhereOnce(channelIds: readonly string[]): ElsewhereStates {
  const [states, setStates] = useState(NONE);
  const key = [...new Set(channelIds)].sort().join(',');
  useEffect(() => {
    setStates(NONE);
    if (!key) return;
    let alive = true;
    for (const id of key.split(',')) {
      getController().api.channelElsewhere(id).then(
        (raw) => { if (alive) setStates((prev) => ({ ...prev, ...readElsewhereStates(raw) })); },
        () => {},
      );
    }
    return () => { alive = false; };
  }, [key]);
  return states;
}

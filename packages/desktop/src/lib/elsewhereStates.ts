import { createContext, useCallback, useContext, useRef } from 'react';
import type { MessageKey } from '../i18n';
import { getCommunityController } from '../state/communities';
import { readElsewhereStates, type ElsewhereState, type ElsewhereStates } from './elsewhereWork';
import { useThreadRead } from './threadTurns';

const NONE: ElsewhereStates = {};

/** 지금 그리는 목록의 스레드마다, 다른 스레드에 남은 일의 상태. 안 주면 없는 것이다(옛 서버·꺼짐). */
export const ElsewhereStatesContext = createContext<ElsewhereStates>(NONE);

export const useElsewhereState = (rootId: string): ElsewhereState | undefined => useContext(ElsewhereStatesContext)[rootId];

/** 상태를 문장으로 — 머리의 자세히 칸과 칩 말풍선이 같은 말을 쓴다. */
export const ELSEWHERE_FACT: Record<ElsewhereState, MessageKey> = { stuck: 'elsewhere.stuck', working: 'elsewhere.working', waiting: 'elsewhere.waiting' };

/** 채널의 상태들 — 바뀌었다는 신호가 없어 느린 폴로 맞춘다. 값이 같으면 앞 것을 그대로 준다(줄마다 다시 그리지 않게). */
export function useChannelElsewhere(channelId: string | null, communityId: string | null, connected: boolean): ElsewhereStates {
  const ask = useCallback(
    async (id: string) => readElsewhereStates(await getCommunityController(communityId!).api.channelElsewhere(id)),
    [communityId],
  );
  const read = useThreadRead(channelId && communityId && connected ? ask : null, channelId ?? '');
  const last = useRef(NONE);
  const next = read.kind === 'known' ? read.value : NONE;
  if (JSON.stringify(next) !== JSON.stringify(last.current)) last.current = next;
  return last.current;
}

import { useCallback, useEffect, useRef, useState } from 'react';
import type { RoleAnswer } from '@harkroom/shared';
import { ApiError } from './api';
import { isRouteMissing } from './threadTurns';
import { useFailureOf, type UseFailure } from './useGrants';
import { getController } from '../state/controller';

export type RoleState =
  | { kind: 'checking' }
  /** 이 서버에는 역할이 없다 — 절을 그리지 않는다. */
  | { kind: 'off' }
  /** 못 읽었다. 「역할이 없다」가 아니다. */
  | { kind: 'error' }
  | { kind: 'ready'; answer: RoleAnswer };

/** `stamp` 가 바뀌면 다시 읽는다 — 책임자나 지시문을 저장하면 역할의 답도 달라진다. 다시 읽는 동안은 앞의 답을 둔다. */
export function useAgentRole(agentId: string | null, stamp: string): { state: RoleState; reload: () => Promise<void>; take: (answer: RoleAnswer) => void } {
  const [held, setHeld] = useState<{ id: string | null; state: RoleState }>({ id: null, state: { kind: 'off' } });
  const round = useRef(0);
  const reload = useCallback(async () => {
    const mine = ++round.current;
    if (agentId === null) return;
    let state: RoleState;
    try {
      const answer = await getController().agentRole(agentId);
      state = typeof answer?.canEdit === 'boolean' ? { kind: 'ready', answer } : { kind: 'off' };
    } catch (err) {
      state = { kind: isRouteMissing(err) ? 'off' : 'error' };
    }
    if (mine === round.current) setHeld({ id: agentId, state });
  }, [agentId]);
  useEffect(() => { void reload(); return () => { round.current += 1; }; }, [reload, stamp]);
  const take = useCallback((answer: RoleAnswer) => { round.current += 1; setHeld({ id: agentId, state: { kind: 'ready', answer } }); }, [agentId]);
  return { state: agentId === null ? { kind: 'off' } : held.id === agentId ? held.state : { kind: 'checking' }, reload, take };
}

export type RoleFailure = UseFailure | 'changed' | 'gone';
export function roleFailureOf(err: unknown): RoleFailure {
  if (err instanceof ApiError && err.code === 'role_changed') return 'changed';
  if (err instanceof ApiError && err.code === 'not_available') return 'gone';
  return useFailureOf(err);
}

/** 서버의 `is_repo` 와 같은 꼴. `*` 는 없다. */
export const isRepoName = (s: string): boolean => {
  const m = /^([A-Za-z0-9][A-Za-z0-9._-]{0,99})\/([A-Za-z0-9._-]{1,100})$/.exec(s);
  return m !== null && !/^\.+$/.test(m[2]!);
};

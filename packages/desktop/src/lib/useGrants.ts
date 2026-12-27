import { useCallback, useEffect, useRef, useState } from 'react';
import type { UseAfter, UseAfterRow, UseGrantList, UseItems, UseLevel, UseSeen, UseStage } from '@harkroom/shared';
import { ApiError, requestFailureKind } from './api';
import { isRouteMissing } from './threadTurns';
import { getController, type Controller } from '../state/controller';

export type UseGrantsState =
  /** 아직 모른다. `known` 이면 이 서버가 앞서 목록을 준 적이 있다 — 옛 화면을 잠깐 비추지 않는다. */
  | { kind: 'checking'; known: boolean }
  /** 길이 없거나 꺼졌다 — 옛 「누가 부를 수 있나」가 선다. */
  | { kind: 'off' }
  | { kind: 'error' }
  | { kind: 'ready'; list: UseGrantList };

const supported = new WeakSet<Controller>();

/**
 * `told` 는 서버가 계정 답에 「이 목록을 열 수 있다」고 실었는지다. 이 서버가 목록을 줄 수 있는지 모른 채 읽기가 실패하면 옛 화면을
 * 그대로 둔다 — 길이 없는 서버에서 연결이 잠깐 끊긴 것을 새 화면의 오류로 그리지 않는다.
 */
export function useUseGrants(agentId: string | null, told: boolean): { state: UseGrantsState; reload: () => Promise<void> } {
  const [state, setState] = useState<UseGrantsState>({ kind: 'off' });
  const round = useRef(0);
  const reload = useCallback(async () => {
    const mine = ++round.current;
    if (agentId === null) { setState({ kind: 'off' }); return; }
    const controller = getController();
    try {
      const list = await controller.listUseGrants(agentId);
      if (mine !== round.current) return;
      if (!Array.isArray(list?.grants)) { setState({ kind: 'off' }); return; }
      supported.add(controller);
      setState({ kind: 'ready', list });
    } catch (err) {
      if (mine === round.current) setState({ kind: !isRouteMissing(err) && (told || supported.has(controller)) ? 'error' : 'off' });
    }
  }, [agentId, told]);
  useEffect(() => {
    if (agentId !== null) setState({ kind: 'checking', known: told || supported.has(getController()) });
    void reload();
    return () => { round.current += 1; };
  }, [agentId, told, reload]);
  return { state, reload };
}

/** 쓰기가 안 됐을 때 — 「안 바뀌었다」와 「모른다」를 가른다. */
export type UseFailure = 'busy' | 'off' | 'unsure' | 'failed';
export function useFailureOf(err: unknown): UseFailure {
  if (err instanceof ApiError) {
    if (err.status === 503 && err.code === 'busy') return 'busy';
    if (err.status === 404) return 'off';
    // 서버 앞의 문이 끊은 답은 서버가 썼는지 말해 주지 않는다.
    return err.status >= 500 ? 'unsure' : 'failed';
  }
  return requestFailureKind(err) !== null ? 'unsure' : 'failed';
}

export const seenOf = (after: UseAfter): UseSeen =>
  after.kind === 'known' ? after.rows.map((r) => ({ key: r.key, after: r.after })) : null;

const refs = (i: UseItems | undefined): Map<string, UseItems> => {
  const m = new Map<string, UseItems>();
  if (!i) return m;
  const none: UseItems = { secrets: [], apis: [], memory: false, mcp: [] };
  for (const x of i.secrets) m.set(`s:${x.id}`, { ...none, secrets: [x] });
  for (const x of i.apis) m.set(`a:${x.id}`, { ...none, apis: [x] });
  if (i.memory) m.set('m', { ...none, memory: true });
  for (const x of i.mcp) m.set(`c:${x}`, { ...none, mcp: [x] });
  return m;
};
const join = (list: Iterable<UseItems>): UseItems => {
  const out: UseItems = { secrets: [], apis: [], memory: false, mcp: [] };
  for (const x of list) { out.secrets.push(...x.secrets); out.apis.push(...x.apis); out.mcp.push(...x.mcp); out.memory ||= x.memory; }
  return out;
};

/** 한 자리의 단계·항목·기한이 저마다 어떻게 되나. 항목은 수가 아니라 하나하나 견준다. */
export interface LevelChange {
  stage: 'up' | 'same' | 'down';
  items: 'up' | 'same' | 'down' | 'off';
  gained: UseItems;
  kept: UseItems;
  expiry: 'up' | 'new' | 'same' | 'down';
}
const until = (l: UseLevel): number => (l.expiresAt === null ? Infinity : Date.parse(l.expiresAt));

/** `gains` 는 서버 판정이다 — 견준 값과 다르면 늘어나는 쪽으로 적는다. `ended` 는 앞 수준이 끝난 허용이었다는 뜻이다. */
export function levelChange(was: UseLevel | null, now: UseLevel, gains?: UseAfterRow['gains'], ended = false): LevelChange {
  const before = refs(was?.items);
  const after = refs(now.items);
  const more = refs(gains?.items);
  for (const [k, v] of after) if (!before.has(k)) more.set(k, v);
  const stage = was === null || gains?.stage || now.stage > was.stage ? 'up' : now.stage === was.stage ? 'same' : 'down';
  const lost = [...before.keys()].some((k) => !after.has(k));
  return {
    stage,
    items: more.size > 0 ? 'up' : !lost ? 'same' : after.size === 0 ? 'off' : 'down',
    gained: join(more.values()),
    kept: join([...after].filter(([k]) => !more.has(k)).map(([, v]) => v)),
    expiry: was === null ? (ended ? 'up' : 'new') : gains?.expiry || until(now) > until(was) ? 'up' : until(now) === until(was) ? 'same' : 'down',
  };
}

/** 앞뒤를 견준 요약 — 줄의 까닭, 창의 머리, 단추가 같은 값을 읽는다. */
export interface Growth {
  /** 허용이 없던 자리가 다시 열린다. */
  revives: UseStage | null;
  rises: UseStage | null;
  items: UseItems;
  /** 기한이 `none` 이면 없어지고, `later` 면 늦춰진다. */
  expiry: 'none' | 'later' | null;
  /** 가장 높게 남는 단계. */
  top: UseStage | null;
  /** 단계가 그대로 남는 자리가 있다. */
  stays: boolean;
}

const high = (rows: { after: UseLevel | null }[]): UseStage | null =>
  rows.reduce<UseStage | null>((m, r) => (r.after && (m === null || r.after.stage > m) ? r.after.stage : m), null);

/** `seen` 을 주면 거둘 때가 아니라 창을 열 때와 견준다. */
export function growthOf(rows: UseAfterRow[], seen?: UseAfter): Growth {
  const old = seen?.kind === 'known' ? new Map(seen.rows.map((r) => [r.key, r.after] as const)) : null;
  const list = rows.flatMap((r) => {
    if (!r.after) return [];
    const was = old ? old.get(r.key) ?? null : r.before;
    return [{ after: r.after, was, change: levelChange(was, r.after, old ? undefined : r.gains) }];
  });
  const later = list.filter((x) => x.change.expiry === 'up');
  return {
    revives: high(list.filter((x) => x.was === null)),
    rises: high(list.filter((x) => x.was !== null && x.change.stage === 'up')),
    items: join(new Map(list.flatMap((x) => [...refs(x.change.gained)])).values()),
    expiry: later.length === 0 ? null : later.some((x) => x.after.expiresAt === null) ? 'none' : 'later',
    top: high(list),
    stays: list.some((x) => x.change.stage === 'same'),
  };
}

/** 창을 열 때 본 것보다 늘어난 자리만. */
export function grownRows(seen: UseAfter, now: UseAfter): { row: UseAfterRow; was: UseLevel | null }[] {
  if (now.kind !== 'known') return [];
  const old = new Map(seen.kind === 'known' ? seen.rows.map((r) => [r.key, r.after] as const) : []);
  return now.rows.map((row) => ({ row, was: old.get(row.key) ?? null })).filter(({ row, was }) => {
    if (!row.after) return false;
    const c = levelChange(was, row.after);
    return c.stage === 'up' || c.items === 'up' || c.expiry === 'up' || c.expiry === 'new';
  });
}

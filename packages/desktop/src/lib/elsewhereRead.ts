/**
 * 다른 스레드에 남은 일(`/progress`)을 읽는 자리 — 스레드 화면과 채널 목록이 함께 쓴다.
 *
 * 서버는 맡긴 일의 턴이 시작하거나 끝나면 값 없는 신호(`thread.progress.changed`)를 보낸다. 신호가 없는 서버와
 * 신호가 오지 않는 변화(PR·막힘·보고)는 느린 폴이 맞춘다.
 *
 * 잠깐 못 읽거나 끊겨도 앞의 답을 `ELSEWHERE_HOLD_MS` 까지 그대로 둔다 — 도는 일을 「끝남」이라 하지 않는다.
 * 그보다 오래 못 읽으면 버린다 — 끝났을지 모르는 일을 「일하는 중」이라 하지 않는다.
 */
import { useEffect, useState } from 'react';
import { isRouteMissing } from './threadTurns';

export const ELSEWHERE_POLL_MS = 30_000;
/** 마지막으로 읽은 때부터 이만큼. 폴 두 번을 놓치는 것까지 견딘다. */
export const ELSEWHERE_HOLD_MS = 90_000;
/** 신호를 받고 읽기까지 기다리는 시간의 아래·위. 여러 앱이 같은 신호에 한꺼번에 묻지 않게 그 사이에서 흩는다. */
export const ELSEWHERE_SIGNAL_MIN_MS = 300;
export const ELSEWHERE_SIGNAL_MAX_MS = 1_300;
/** 신호가 이어져도 앞 읽기를 시작한 뒤 이만큼은 쉰다. 목록은 채널 전체를 세는 무거운 조회라 더 길다. */
export const THREAD_ELSEWHERE_GAP_MS = 2_000;
export const CHANNEL_ELSEWHERE_GAP_MS = 5_000;

const bus = new Map<string, Set<() => void>>();

/** 이 id(스레드 머리 또는 채널)의 일이 바뀌었다. 그것을 보고 있는 화면만 다시 읽는다. */
export function notifyElsewhereChanged(...ids: string[]): void {
  for (const id of ids) for (const wake of bus.get(id) ?? []) wake();
}

/** 잠깐의 실패인가. 그 밖의 거절(권한이 사라짐·길이 없음)에는 앞의 답을 남기지 않는다. */
function isPassing(err: unknown): boolean {
  const status = typeof err === 'object' && err !== null ? (err as { status?: unknown }).status : undefined;
  return typeof status !== 'number' || status < 400 || status >= 500 || status === 408 || status === 429;
}

interface Held<T> { scope: string; at: number; value: T }

/**
 * `ask` 가 `null` 이면 묻지 않는다(끊긴 동안) — 앞의 답은 때가 될 때까지 남는다.
 * `scope`(커뮤니티와 id)가 바뀌면 앞의 답은 바로 버린다.
 */
export function useElsewhereRead<T>(ask: ((id: string) => Promise<T>) | null, scope: string, id: string, gapMs: number): T | null {
  const [held, setHeld] = useState<Held<T> | null>(null);

  useEffect(() => {
    if (!held) return;
    const timer = setTimeout(() => setHeld((h) => (h === held ? null : h)), ELSEWHERE_HOLD_MS);
    return () => clearTimeout(timer);
  }, [held]);

  useEffect(() => {
    if (!ask) return;
    let alive = true;
    let off = false;
    let round = 0;
    let busy = false;
    let again = false;
    let startedAt = 0;
    let pending: ReturnType<typeof setTimeout> | null = null;

    const read = () => {
      if (off) return;
      // 답이 안 오는 읽기에 폴이 묶이지 않게, 새 읽기가 앞 읽기를 대신한다.
      const mine = ++round;
      busy = true;
      startedAt = Date.now();
      ask(id).then(
        (value) => { if (alive && mine === round) setHeld({ scope, at: Date.now(), value }); },
        (err: unknown) => {
          if (!alive || mine !== round) return;
          off = isRouteMissing(err);
          // 잠든 컴퓨터에서는 위의 타이머가 늦는다 — 시각으로도 가린다.
          setHeld((h) => (h && isPassing(err) && Date.now() - h.at < ELSEWHERE_HOLD_MS ? h : null));
        },
      ).finally(() => {
        if (!alive || mine !== round) return;
        busy = false;
        if (again) { again = false; onSignal(); }
      });
    };
    const onSignal = () => {
      if (off || pending !== null) return;
      // 읽는 중에 온 신호는 그 답에 안 담겼을 수 있다 — 끝난 뒤 한 번 더 읽는다.
      if (busy) { again = true; return; }
      const spread = ELSEWHERE_SIGNAL_MIN_MS + Math.random() * (ELSEWHERE_SIGNAL_MAX_MS - ELSEWHERE_SIGNAL_MIN_MS);
      const wait = Math.max(spread, startedAt + gapMs - Date.now());
      pending = setTimeout(() => { pending = null; read(); }, wait);
    };

    const wakes = bus.get(id) ?? new Set<() => void>();
    bus.set(id, wakes);
    wakes.add(onSignal);
    read();
    const timer = setInterval(read, ELSEWHERE_POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
      if (pending !== null) clearTimeout(pending);
      wakes.delete(onSignal);
      if (wakes.size === 0) bus.delete(id);
    };
  }, [ask, scope, id, gapMs]);

  return held && held.scope === scope ? held.value : null;
}

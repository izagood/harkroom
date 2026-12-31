/**
 * 내 API 키 사용량을 읽는다(「AI 연결」의 「API 키 사용량」).
 *
 * 세 경우를 가른다: 기능이 없거나(404) 꺼진(`enabled: false`) 서버는 `off` — 키 줄이 앞 모습 그대로 선다. 읽지 못했으면 `failed` 다.
 * 어느 쪽도 0 으로 그리지 않는다. 사람·커뮤니티·기간이 바뀌면 앞에 보낸 요청의 늦은 답은 버린다.
 *
 * 첫 답 전에는 기능이 켜졌는지 모른다 — 앞 모습의 줄을 그린다(`off`). 기록하지 않는 서버에서 「서버에 기록한다」가 잠깐 보이면 거짓말이다.
 */
import { useCallback, useEffect, useRef, useState } from 'react';

import { ApiError } from '../../lib/api';
import { KEY_USAGE_DAYS, parseKeyUsage, type KeyUsage, type KeyUsageDays } from '../../lib/keyUsage';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';

const DAYS = 'harkroom.keyUsage.days';

/**
 * 켜져 있다고 답한 서버·사람(`scopeOf`). 다음에 열 때는 첫 답 전부터 새 화면으로 시작한다. 켜짐만 기억하고 사용량·키 이름은 넣지 않으며,
 * 앱이 떠 있는 동안 메모리에만 둔다 — 디스크에 적으면 꺼진 뒤에도 새 화면이 먼저 선다.
 */
const seenOn = new Set<string>();
export const forgetKeyUsageSeen = (): void => seenOn.clear();

export interface KeyUsageState {
  /** 앞 모습의 키 줄을 그린다 — 기능이 없거나 꺼졌거나, 아직 켜졌는지 모른다. */
  off: boolean;
  /** 고른 기간의 값. `null` = 아직 읽는 중이거나 못 읽었다. */
  usage: KeyUsage | null;
  /** 마지막 읽기가 실패했다. 같은 기간의 앞선 값이 있으면 `usage` 는 그대로다. */
  failed: boolean;
  /** 지난 30일 안에 쓴 지운 키가 있다. 다른 기간을 읽는 동안에도 앞서 안 값을 둔다 — 칸이 사라졌다 다시 서지 않게. */
  recentDeleted: boolean;
  days: KeyUsageDays;
  setDays(days: KeyUsageDays): void;
  reload(): void;
}

const savedDays = (): KeyUsageDays => {
  try { return KEY_USAGE_DAYS.find((d) => String(d) === localStorage.getItem(DAYS)) ?? 7; } catch { return 7; }
};
const apiOf = () => { try { return getController().api ?? null; } catch { return null; } };
/** 누구의 값인가 — 서버와 계정. 같은 서버에 계정 둘로 들어올 수 있어 둘 다 쓴다. */
const scopeOf = (baseUrl: string | undefined, me: string | undefined) => `${baseUrl ?? ''}|${me ?? ''}`;

/** `view`: 첫 답 전(`unknown`) · 새 화면(`on` — 켜졌거나 첫 읽기가 실패했다) · 기능 없음(`off`). */
interface Got { scope: string; view: 'unknown' | 'on' | 'off'; usage: KeyUsage | null; failed: boolean }
const fresh = (scope: string): Got => ({ scope, view: seenOn.has(scope) ? 'on' : 'unknown', usage: null, failed: false });

/** `keys` — 지금 키 목록의 표. 키를 넣거나 지우면 다시 읽는다. `null` 이면 아직 읽지 않는다. */
export function useKeyUsage(keys: string | null): KeyUsageState {
  const me = useActiveStore((s) => s.me?.id);
  const api = apiOf();
  const supported = !!me && typeof api?.keyUsage === 'function';
  const [days, setDaysState] = useState(savedDays);
  const scope = scopeOf(api?.baseUrl, me);
  const [held, setGot] = useState(() => fresh(scope));
  // 사람이 바뀐 직후의 첫 그리기는 아직 앞사람의 값을 들고 있다 — 주인이 다르면 그리지 않는다.
  const got = held.scope === scope ? held : fresh(scope);
  const seq = useRef(0);

  const read = useCallback(async () => {
    const target = apiOf();
    if (typeof target?.keyUsage !== 'function') return;
    const n = ++seq.current;
    const settle = (usage: KeyUsage | null) => {
      if (usage) seenOn.add(scope); else seenOn.delete(scope);
      setGot({ scope, view: usage ? 'on' : 'off', usage, failed: false });
    };
    try {
      const usage = parseKeyUsage(await target.keyUsage(days));
      if (n === seq.current) settle(usage);
    } catch (e) {
      if (n !== seq.current) return;
      if (e instanceof ApiError && e.status === 404) settle(null);
      else setGot((last) => {
        const cur = last.scope === scope ? last : fresh(scope);
        return { ...cur, view: cur.view === 'off' ? 'off' : 'on', failed: true };
      });
    }
  }, [days, scope]);

  useEffect(() => {
    setGot(fresh(scope));
    return () => { seq.current += 1; };
  }, [api, scope]);
  useEffect(() => { if (supported && keys !== null) void read(); }, [api, supported, keys, read]);

  return {
    off: !supported || got.view !== 'on',
    // 다른 기간의 값을 고른 기간 아래에 두지 않는다.
    usage: got.usage?.days === days ? got.usage : null,
    failed: got.failed, recentDeleted: got.usage?.deletedKeyUsedRecently === true, days, reload: () => void read(),
    setDays: (next) => {
      if (next === days) return;
      setDaysState(next);
      setGot((cur) => ({ ...cur, failed: false }));
      try { localStorage.setItem(DAYS, String(next)); } catch { /* 이번 화면에서만 바뀐다 */ }
    },
  };
}

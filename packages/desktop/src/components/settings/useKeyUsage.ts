/**
 * 내 API 키 사용량을 읽는다(「AI 연결」의 「API 키 사용량」).
 *
 * 세 경우를 가른다: 기능이 없거나(404) 꺼진(`enabled: false`) 서버는 `off` — 키 줄이 앞 모습 그대로 선다. 읽지 못했으면 `failed` 다.
 * 어느 쪽도 0 으로 그리지 않는다. 사람·커뮤니티·기간이 바뀌면 앞에 보낸 요청의 늦은 답은 버린다.
 */
import { useCallback, useEffect, useRef, useState } from 'react';

import { ApiError } from '../../lib/api';
import { KEY_USAGE_DAYS, parseKeyUsage, type KeyUsage, type KeyUsageDays } from '../../lib/keyUsage';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';

const DAYS = 'harkroom.keyUsage.days';

export interface KeyUsageState {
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

/** `keys` — 지금 키 목록의 표. 키를 넣거나 지우면 다시 읽는다. `null` 이면 아직 읽지 않는다. */
export function useKeyUsage(keys: string | null): KeyUsageState {
  const me = useActiveStore((s) => s.me?.id);
  const api = apiOf();
  const supported = !!me && typeof api?.keyUsage === 'function';
  const [days, setDaysState] = useState(savedDays);
  const [got, setGot] = useState<{ off: boolean; usage: KeyUsage | null; failed: boolean }>({ off: false, usage: null, failed: false });
  const seq = useRef(0);

  const read = useCallback(async () => {
    const target = apiOf();
    if (typeof target?.keyUsage !== 'function') return;
    const n = ++seq.current;
    try {
      const usage = parseKeyUsage(await target.keyUsage(days));
      if (n === seq.current) setGot({ off: usage === null, usage, failed: false });
    } catch (e) {
      if (n !== seq.current) return;
      if (e instanceof ApiError && e.status === 404) setGot({ off: true, usage: null, failed: false });
      else setGot((cur) => ({ ...cur, failed: true }));
    }
  }, [days]);

  useEffect(() => {
    setGot({ off: false, usage: null, failed: false });
    return () => { seq.current += 1; };
  }, [api, me]);
  useEffect(() => { if (supported && keys !== null) void read(); }, [api, me, supported, keys, read]);

  return {
    off: !supported || got.off,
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

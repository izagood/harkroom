/**
 * 내 모든 기기의 AI 사용량을 서버에서 읽고, 안내 확인·새로고침·스위치를 보낸다(「AI 연결」·「실행 기기」).
 *
 * 값에는 계정 이름(팀 이름·메일)이 있다 — 이 훅의 메모리에만 두고 로그·저장소에 쓰지 않는다. 사람이나 커뮤니티가 바뀌면 그 자리에서
 * 비우고, 그 전에 보낸 요청의 늦은 답은 버린다.
 */
import { useCallback, useEffect, useRef, useState } from 'react';

import type { Translate } from '../../i18n';
import { nothingToRead, parseAllUsage, pressNote, REREAD_GAP_MS, type AllUsage, type PressNote, type RefreshState } from '../../lib/allUsage';
import { ApiError } from '../../lib/api';
import { errorText } from '../../lib/errorText';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';

/** 누른 직후의 한 줄은 이만큼 지나면 맞지 않는 말이 된다. */
const NOTE_MS = 60_000;
const COLLAPSED = 'harkroom.usageNotice.collapsed';

export interface AllUsageState {
  /** `null` = 아직 모르거나 이 기능이 없는 서버다 — 화면은 앞 모습 그대로 선다. */
  usage: AllUsage | null;
  /** 읽지 못했다. 앞서 읽은 값이 있으면 `usage` 는 그대로다. */
  failed: boolean;
  /** 이 화면에서 방금 확인했다. */
  confirmed: boolean;
  saving: boolean;
  saveError: unknown;
  note: PressNote | 'startFailed' | null;
  now: number;
  /** 안내를 접었는가. 이 컴퓨터에만 기억한다. */
  collapsed: boolean;
  setCollapsed(on: boolean): void;
  reload(): void;
  confirm(): Promise<void>;
  /** 다른 기기들도 다시 재게 한다. `ids` 를 주면 그 기기만. */
  refresh(localRead: boolean, ids?: string[]): Promise<void>;
  setUpload(id: string, on: boolean): Promise<void>;
}

const apiOf = () => { try { return getController().api ?? null; } catch { return null; } };
type Api = NonNullable<ReturnType<typeof apiOf>>;
const collapsedKey = (api: Api | null, me: string | undefined) => `${COLLAPSED}:${api?.baseUrl ?? ''}|${me ?? ''}`;

/** 「안내 보기」 — 접어 둔 것을 펼친 뒤 「AI 연결」을 연다. */
export function expandUsageNotice(me: string | undefined): void {
  try { localStorage.removeItem(collapsedKey(apiOf(), me)); } catch { /* 못 지우면 접힌 줄이 남고, 거기서 펼칠 수 있다 */ }
}

/** 실패 까닭. 서버가 답하지 않은 것은 「서버에 닿지 못했다」다. */
export const saveReason = (e: unknown, t: Translate): string => (e instanceof ApiError ? errorText(e, t) : t('allUsage.unreachable'));

const EMPTY = { usage: null, failed: false, confirmed: false, saving: false, saveError: null, note: null, noteAt: 0 } as const;
type Data = Pick<AllUsageState, 'usage' | 'failed' | 'confirmed' | 'saving' | 'saveError' | 'note'> & { /** 그 줄을 세운 때 — 같은 말이 다시 서도 새로 센다. */ noteAt: number };

export function useAllUsage(): AllUsageState {
  const me = useActiveStore((s) => s.me?.id);
  const usageRevision = useActiveStore((s) => s.usageRevision);
  const operatorsRevision = useActiveStore((s) => s.operatorsRevision);
  const api = apiOf();
  const supported = !!me && typeof api?.providerUsage === 'function';
  const [data, setData] = useState<Data>(EMPTY);
  const [now, setNow] = useState(() => Date.now());
  const [collapsed, setCollapsedState] = useState(false);
  /** 이 사람·이 커뮤니티의 표. 바뀌면 앞에 떠난 요청의 답을 모두 버린다. */
  const scope = useRef<object>({});
  const seq = useRef(0);
  /** 서버 시각 − 이 컴퓨터 시각. */
  const skew = useRef(0);
  const usageRef = useRef<AllUsage | null>(null);
  usageRef.current = data.usage;

  const read = useCallback(async (): Promise<AllUsage | null> => {
    const mine = scope.current;
    const target = apiOf();
    if (typeof target?.providerUsage !== 'function') return null;
    seq.current += 1;
    const n = seq.current;
    try {
      const usage = parseAllUsage(await target.providerUsage());
      if (mine !== scope.current || n !== seq.current) return null;
      if (usage?.now) skew.current = usage.now - Date.now();
      setNow(Date.now());
      setData((d) => ({ ...d, usage, failed: false }));
      return usage;
    } catch (e) {
      // 기능이 없는 서버(404)는 실패가 아니다.
      if (mine === scope.current && n === seq.current) setData((d) => ({ ...d, failed: !(e instanceof ApiError && e.status === 404) }));
      return null;
    }
  }, []);

  useEffect(() => {
    scope.current = {};
    setData(EMPTY);
    try { setCollapsedState(localStorage.getItem(collapsedKey(api, me)) === '1'); } catch { setCollapsedState(false); }
    return () => { scope.current = {}; };
  }, [api, me]);
  useEffect(() => { if (supported) void read(); }, [api, me, supported, usageRevision, operatorsRevision, read]);

  // 열어 둔 채로 시간이 지나면 「옛 값」·「초기화됨」이 되어야 한다.
  useEffect(() => {
    if (!supported) return;
    const id = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(id);
  }, [supported]);

  // 답이 없는 기기는 알림도 오지 않는다 — 기다림이 끝나는 때 한 번 다시 읽는다.
  const ends = Math.max(0, ...(data.usage?.devices ?? []).map((d) => (d.refresh?.state === 'reading' ? d.refresh.endsAt ?? 0 : 0)));
  useEffect(() => {
    if (!ends) return;
    const id = setTimeout(() => void read(), Math.max(1_000, ends - (Date.now() + skew.current) + 500));
    return () => clearTimeout(id);
  }, [ends, read]);

  // 시작하지 못했다는 줄은 [다시 시도]가 붙어 있으므로 남긴다.
  const { note, noteAt } = data;
  useEffect(() => {
    if (!note || note === 'startFailed') return;
    const id = setTimeout(() => setData((d) => (d.noteAt === noteAt ? { ...d, note: null } : d)), NOTE_MS);
    return () => clearTimeout(id);
  }, [note, noteAt]);

  const patch = (mine: object, next: (d: Data) => Data) => { if (mine === scope.current) setData(next); };

  const confirm = async () => {
    const mine = scope.current;
    const target = apiOf();
    if (!target || data.saving) return;
    setData((d) => ({ ...d, saving: true, saveError: null }));
    try {
      await target.confirmUsageNotice();
      patch(mine, (d) => ({ ...d, saving: false, confirmed: true, usage: d.usage && { ...d.usage, needsNotice: false } }));
      if (mine === scope.current) void read();
    } catch (e) {
      if (mine !== scope.current) return;
      // 서버는 적었는데 답만 끊겼을 수 있다 — 한 번 다시 읽고 판단한다.
      const after = await read();
      patch(mine, (d) => (after && !after.needsNotice
        ? { ...d, saving: false, confirmed: !(e instanceof ApiError && e.code === 'usage_off') }
        : { ...d, saving: false, saveError: e }));
    }
  };

  const refresh = async (localRead: boolean, ids?: string[]) => {
    const mine = scope.current;
    const target = apiOf();
    setData((d) => ({ ...d, note: null }));
    if (!target || !usageRef.current?.canRefresh || usageRef.current.needsNotice) return;
    const serverNow = Date.now() + skew.current;
    if (ids && usageRef.current.devices.some((x) => ids.includes(x.id) && x.refresh?.startedAt && serverNow < x.refresh.startedAt + REREAD_GAP_MS)) {
      setData((d) => ({ ...d, note: 'soon', noteAt: Date.now() }));
      return;
    }
    try {
      const out = await target.refreshProviderUsage(ids);
      patch(mine, (d) => ({
        ...d, noteAt: Date.now(),
        note: pressNote(out.started, out.devices.map((x) => {
          const known = d.usage?.devices.find((y) => y.id === x.operatorId);
          return { state: x.state as RefreshState, nothing: !!known && nothingToRead(known) };
        }), localRead),
      }));
      if (mine === scope.current) void read();
    } catch (e) {
      if (mine !== scope.current) return;
      // 안내를 아직 확인하지 않았거나 기능이 꺼졌다 — 다시 읽으면 화면이 그 모습이 된다.
      if (e instanceof ApiError && e.status === 409) void read();
      else setData((d) => ({ ...d, note: 'startFailed' }));
    }
  };

  const setUpload = async (id: string, on: boolean) => {
    const mine = scope.current;
    try {
      await apiOf()!.setUsageUpload(id, on);
    } catch (e) {
      if (mine !== scope.current) return;
      // 서버는 바꿨는데 답만 끊겼을 수 있다 — 한 번 다시 읽고 판단한다.
      const after = await read();
      if (mine === scope.current && after?.devices.find((x) => x.id === id)?.upload !== on) throw e;
      return;
    }
    patch(mine, (d) => ({ ...d, usage: d.usage && { ...d.usage, devices: d.usage.devices.map((x) => (x.id === id ? { ...x, upload: on } : x)) } }));
    if (mine === scope.current) void read();
  };

  return {
    ...data, now, collapsed, confirm, refresh, setUpload, reload: () => void read(),
    setCollapsed: (on) => {
      setCollapsedState(on);
      try { if (on) localStorage.setItem(collapsedKey(api, me), '1'); else localStorage.removeItem(collapsedKey(api, me)); } catch { /* 이번 화면에서만 접힌다 */ }
    },
  };
}

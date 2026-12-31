/**
 * 제공업체 계정 화면의 **풀 카드 기기 칩** 원본(실행 자격 화면 개선 P4, 2026-12-10).
 *
 * 기기 칩은 서버의 풀 줄이 실은 `presence[]`(기기마다 그 풀을 보고했는가·쓸 수 있는 계정 수)로 그린다 — 이 기기 데몬이 읽은
 * 풀 목록만으로는 다른 기기에 같은 풀이 있는지 모른다. 「이 기기」는 **이 앱이 도는 기기**다: 지금 서버 주소에 등록된 이 맥
 * 오퍼레이터 id(`listLocalAgents` 의 `operatorId`).
 *
 * **모름과 없음을 가른다**: 못 읽었거나(옛 서버·주인 아님·실패·읽는 중) 내 풀 줄을 못 찾으면 `null` — 카드는 기기 줄을
 * 그리지 않는다. 「보고한 기기가 없다」는 서버가 `presence: []` 를 실제로 줬을 때만이다. 풀 줄은 **내 것(`mine`)만** 맞춘다 —
 * 관리자에게는 남의 같은 이름 풀 줄도 오므로, 이름·하네스만으로 찾으면 남의 기기가 내 풀 카드에 붙는다.
 */
import { useEffect, useRef, useState } from 'react';

import type { Translate } from '../../i18n';
import { poolHolders, type AccountSide, type ExecCredentialRow } from '../../lib/api';
import { hasOperatorLocalSurface, listLocalAgents } from '../../lib/operatorLocal';
import { operatorNameOf } from '../../lib/operatorName';
import { getController } from '../../state/controller';
import type { PoolDevice } from './DeviceChip';

export interface PoolDeviceIndex {
  /** 이 하네스(러너 하네스 id)의 그 이름 풀(내 것)이 서버에서 어느 기기에 있나. 모르면 `null`, 보고한 기기가 없으면 빈 배열. */
  devicesOf(runnerHarness: string, poolName: string): PoolDevice[] | null;
  thisDeviceId: string | null;
  /** 내 풀 줄 가운데 서버가 아는 것 전부. 못 읽었으면 null. */
  rows: readonly ExecCredentialRow[] | null;
  devicesOfRow(row: ExecCredentialRow): PoolDevice[] | null;
  /** 받은 자격 줄 전부(풀·키·기기 로그인, 남의 것 포함). 못 읽었으면 null. */
  lines: readonly ExecCredentialRow[] | null;
  /** 내 기기의 이름. 목록에 없는 기기면 null, 이름이 없으면 빈 글. */
  deviceName(operatorId: string): string | null;
  /** 서버에 적은 「회사 / 개인」 표시를 목록에도 적는다. */
  noteSide(id: string, side: AccountSide | null): void;
  /** 이 화면이 떠 있는 사이 여기서 지우지 않았는데 표시가 사라진 줄 — 계정이 바뀌었을 수 있다. 다시 적으면 빠진다. */
  sideLost: ReadonlySet<string>;
  reload(): void;
}

/** 기기 이름을 쉼표로. 이 앱이 도는 기기는 「이 기기」, 이름을 모르는 것은 「이름 모르는 기기」. 쓸 계정이 없는 기기에는 「로그인 필요」를 붙인다. */
export function deviceNames(devices: readonly PoolDevice[], thisDeviceId: string | null, t: Translate): string {
  return devices.map((d) => {
    const name = d.operatorId === thisDeviceId ? t('aiConn.thisDevice') : d.name || t('aiConn.unnamedDevice');
    return d.state === 'loggedOut' ? t('aiConn.deviceNeedsLogin', { name }) : name;
  }).join(', ');
}

/** 서버 풀 줄 하나의 `presence[]` → 기기 칩. 계정 수 0 = 풀은 있는데 로그인된 계정이 없다. 보고 전(null)은 있음으로 친다(고르기와 같다).
 * 그 기기에서 사라진 풀은 싣지 않는다 — 로그인해서 풀리는 일이 아니다.
 * `presence` 가 없으면(옛 서버·주인 아님) 모름 = `null`. */
export function poolDevicesOf(row: ExecCredentialRow, names: ReadonlyMap<string, string>): PoolDevice[] | null {
  return poolHolders(row)?.map((p) => (p.usable === 0
    ? { operatorId: p.operatorId, name: names.get(p.operatorId) ?? '', state: 'loggedOut', reason: 'logged_out' }
    : { operatorId: p.operatorId, name: names.get(p.operatorId) ?? '', state: 'present' })) ?? null;
}

/**
 * 풀 줄 목록에서 **내** 그 이름 풀 줄을 찾는다(보안 검토 막음 1). `mine` 이 없는 옛 서버 줄은 맞추지 않는다 — 남의 줄을
 * 내 것으로 짐작하느니 모름으로 둔다. 못 찾으면 `null`(모름).
 */
export function findPoolDevices(
  rows: readonly ExecCredentialRow[] | null, names: ReadonlyMap<string, string>, runnerHarness: string, poolName: string,
): PoolDevice[] | null {
  if (!rows) return null;
  const row = rows.find((r) => r.kind === 'pool' && r.mine === true && r.poolName === poolName
    && (r.harness === runnerHarness || r.harnesses.includes(runnerHarness)));
  return row ? poolDevicesOf(row, names) : null;
}

export function usePoolDevices(enabled = true): PoolDeviceIndex {
  const [again, setAgain] = useState(0);
  const [rows, setRows] = useState<ExecCredentialRow[] | null>(null);
  const [names, setNames] = useState<ReadonlyMap<string, string>>(new Map());
  const [sideLost, setSideLost] = useState<ReadonlySet<string>>(new Set());
  /** 마지막으로 안 표시. 다시 읽은 것과 견준다. */
  const sides = useRef(new Map<string, AccountSide>());
  /** 표시를 적으면 오른다 — 그 전에 떠난 읽기의 답은 옛 표시라 버린다. */
  const wrote = useRef(0);
  const [thisDeviceId, setThisDeviceId] = useState<string | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    let ctl: ReturnType<typeof getController>;
    // 컨트롤러가 아직 없으면(시험·첫 렌더) 칩 줄만 빈다 — 카드는 그대로 선다.
    try { ctl = getController(); } catch { return () => { live = false; }; }
    const api = ctl.api;
    if (api && typeof api.execCredentials === 'function') {
      const at = wrote.current;
      void api.execCredentials().then((r) => {
        if (!live) return;
        // 버리기만 하면 그 사이 서버가 지운 다른 줄의 표시가 남는다 — 한 번 더 읽는다.
        if (at !== wrote.current) { setAgain((n) => n + 1); return; }
        const lost = r.filter((x) => !x.accountSide && sides.current.has(x.id)).map((x) => x.id);
        sides.current = new Map(r.flatMap((x) => (x.accountSide ? [[x.id, x.accountSide] as const] : [])));
        setSideLost((prev) => new Set([...prev, ...lost].filter((id) => !sides.current.has(id))));
        setRows(r);
      }).catch(() => {});
    }
    void Promise.resolve().then(() => ctl.operators()).then((ops) => {
      if (live) setNames(new Map((ops ?? []).map((o) => [o.id, operatorNameOf(o) ?? ''])));
    }).catch(() => {});
    const baseUrl = api?.baseUrl ?? null;
    if (hasOperatorLocalSurface() && baseUrl) {
      void listLocalAgents().then((r) => {
        const c = r.communities.find((x) => x.baseUrl === baseUrl);
        if (live) setThisDeviceId(c?.registered && c.operatorId ? c.operatorId : null);
      }).catch(() => {});
    }
    return () => { live = false; };
  }, [enabled, again]);
  return {
    thisDeviceId,
    rows: rows && rows.filter((r) => r.kind === 'pool' && r.mine === true),
    lines: rows,
    deviceName: (id) => names.get(id) ?? null,
    sideLost,
    noteSide: (id, side) => {
      wrote.current += 1;
      if (side) sides.current.set(id, side); else sides.current.delete(id);
      setSideLost((prev) => new Set([...prev].filter((x) => x !== id)));
      setRows((prev) => prev && prev.map((r) => (r.id === id ? { ...r, accountSide: side } : r)));
    },
    devicesOfRow: (row) => poolDevicesOf(row, names),
    reload: () => setAgain((n) => n + 1),
    devicesOf: (runnerHarness, poolName) => findPoolDevices(rows, names, runnerHarness, poolName),
  };
}

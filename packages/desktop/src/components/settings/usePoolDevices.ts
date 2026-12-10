/**
 * 제공업체 계정 화면의 **풀 카드 기기 칩** 원본(실행 자격 화면 개선 P4, 2026-12-10).
 *
 * 기기 칩은 서버의 풀 줄이 실은 `presence[]`(기기마다 그 풀을 보고했는가·쓸 수 있는 계정 수)로 그린다 — 이 기기 데몬이 읽은
 * 풀 목록만으로는 다른 기기에 같은 풀이 있는지 모른다. 「이 기기」는 **이 앱이 도는 기기**다: 지금 서버 주소에 등록된 이 맥
 * 오퍼레이터 id(`listLocalAgents` 의 `operatorId`).
 *
 * 못 읽으면(옛 서버·주인 아님·실패) 칩 줄은 비고 카드는 그대로 선다 — 화면을 막지 않는다.
 */
import { useEffect, useState } from 'react';

import type { ExecCredentialRow } from '../../lib/api';
import { hasOperatorLocalSurface, listLocalAgents } from '../../lib/operatorLocal';
import { operatorNameOf } from '../../lib/operatorName';
import { getController } from '../../state/controller';
import type { PoolDevice } from './DeviceChip';

export interface PoolDeviceIndex {
  /** 이 하네스(러너 하네스 id)의 그 이름 풀이 서버에서 어느 기기에 있나. 모르면 빈 배열. */
  devicesOf(runnerHarness: string, poolName: string): PoolDevice[];
  thisDeviceId: string | null;
}

/** 서버 풀 줄 하나의 `presence[]` → 기기 칩. 계정 수 0 = 풀은 있는데 로그인된 계정이 없다. 보고 전(null)은 있음으로 친다(고르기와 같다). */
export function poolDevicesOf(row: ExecCredentialRow, names: ReadonlyMap<string, string>): PoolDevice[] {
  return (row.presence ?? []).map((p) => (p.usable === 0
    ? { operatorId: p.operatorId, name: names.get(p.operatorId) ?? '', state: 'loggedOut', reason: 'logged_out' }
    : { operatorId: p.operatorId, name: names.get(p.operatorId) ?? '', state: 'present' }));
}

export function usePoolDevices(): PoolDeviceIndex {
  const [rows, setRows] = useState<ExecCredentialRow[]>([]);
  const [names, setNames] = useState<ReadonlyMap<string, string>>(new Map());
  const [thisDeviceId, setThisDeviceId] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    let ctl: ReturnType<typeof getController>;
    // 컨트롤러가 아직 없으면(시험·첫 렌더) 칩 줄만 빈다 — 카드는 그대로 선다.
    try { ctl = getController(); } catch { return () => { live = false; }; }
    const api = ctl.api;
    if (api && typeof api.execCredentials === 'function') {
      void api.execCredentials().then((r) => { if (live) setRows(r.filter((x) => x.kind === 'pool')); }).catch(() => {});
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
  }, []);
  return {
    thisDeviceId,
    devicesOf(runnerHarness, poolName) {
      const row = rows.find((r) => r.poolName === poolName
        && (r.harness === runnerHarness || r.harnesses.includes(runnerHarness)));
      return row ? poolDevicesOf(row, names) : [];
    },
  };
}

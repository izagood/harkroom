import { describe, expect, it } from 'vitest';

import type { ExecCredentialRow } from '../../lib/api';
import { poolDevicesOf } from './usePoolDevices';

const ROW: ExecCredentialRow = {
  id: 'c1', name: 'main', kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: 'op-a', poolName: 'main', usable: true,
  presence: [{ operatorId: 'op-a', usable: 2 }, { operatorId: 'op-b', usable: 0 }, { operatorId: 'op-c', usable: null }],
};

describe('poolDevicesOf — 풀 카드 기기 칩(P4)', () => {
  it('계정 0 은 로그아웃, 보고 전(null)은 있음(고르기와 같다), 이름은 오퍼레이터 목록에서', () => {
    const names = new Map([['op-a', 'mac-a'], ['op-b', 'linux-b']]);
    expect(poolDevicesOf(ROW, names)).toEqual([
      { operatorId: 'op-a', name: 'mac-a', state: 'present' },
      { operatorId: 'op-b', name: 'linux-b', state: 'loggedOut', reason: 'logged_out' },
      { operatorId: 'op-c', name: '', state: 'present' },
    ]);
  });

  it('presence 가 없으면(옛 서버·주인 아님) 칩이 없다 — 첫 기기로 짐작하지 않는다', () => {
    expect(poolDevicesOf({ ...ROW, presence: null }, new Map())).toEqual([]);
    expect(poolDevicesOf({ ...ROW, presence: undefined }, new Map())).toEqual([]);
  });
});

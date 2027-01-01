import { describe, expect, it } from 'vitest';

import type { ExecCredentialRow } from '../../lib/api';
import { findPoolDevices, poolDevicesOf } from './usePoolDevices';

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

  it('그 기기에서 사라진 풀(계정 0개)은 로그아웃이 아니라 없음이다 — 그 기기를 세지 않는다', () => {
    const row = (presence: ExecCredentialRow['presence']) => ({ ...ROW, presence });
    const gone = { operatorId: 'op-a', usable: 0, accounts: 0 };
    expect(poolDevicesOf(row([gone]), new Map())).toEqual([]);
    expect(poolDevicesOf(row([gone, { operatorId: 'op-b', usable: 0, accounts: 2 }, { operatorId: 'op-c', usable: null, accounts: null }]), new Map())).toEqual([
      { operatorId: 'op-b', name: '', state: 'loggedOut', reason: 'logged_out' },
      { operatorId: 'op-c', name: '', state: 'present' },
    ]);
  });

  it('presence 가 없으면(옛 서버·주인 아님) 모름(null) — 첫 기기로 짐작하지 않고 「없다」고도 하지 않는다', () => {
    expect(poolDevicesOf({ ...ROW, presence: null }, new Map())).toBeNull();
    expect(poolDevicesOf({ ...ROW, presence: undefined }, new Map())).toBeNull();
  });

  it('presence: [] 를 실제로 받았을 때만 「보고한 기기가 없다」(빈 배열)', () => {
    expect(poolDevicesOf({ ...ROW, presence: [] }, new Map())).toEqual([]);
  });
});

describe('findPoolDevices — 내 풀 줄만 맞춘다(보안 막음 1)', () => {
  const MINE: ExecCredentialRow = { ...ROW, id: 'mine', mine: true, presence: [{ operatorId: 'op-a', usable: 1 }] };
  const OTHERS: ExecCredentialRow = { ...ROW, id: 'theirs', mine: false, presence: [{ operatorId: 'op-x', usable: 3 }] };

  it('같은 이름의 남의 줄이 앞에 있어도 내 줄의 칩이 나온다', () => {
    expect(findPoolDevices([OTHERS, MINE], new Map(), 'claude-code', 'main')).toEqual([
      { operatorId: 'op-a', name: '', state: 'present' },
    ]);
  });

  it('내 줄이 없거나(남의 줄뿐) mine 이 없는 옛 서버 줄이면 모름(null)', () => {
    expect(findPoolDevices([OTHERS], new Map(), 'claude-code', 'main')).toBeNull();
    expect(findPoolDevices([{ ...MINE, mine: undefined }], new Map(), 'claude-code', 'main')).toBeNull();
  });

  it('아직 못 읽었으면(null) 모름', () => {
    expect(findPoolDevices(null, new Map(), 'claude-code', 'main')).toBeNull();
  });

  it('하네스가 다르면 맞추지 않는다', () => {
    expect(findPoolDevices([MINE], new Map(), 'codex', 'main')).toBeNull();
  });
});

import { describe, expect, it } from 'vitest';
import { canRenamePool, poolMaybeOn, type ExecCredentialRow } from './api';

const pool = (over: Partial<ExecCredentialRow> = {}): ExecCredentialRow => ({
  id: 'c1', name: 'p', kind: 'pool', harnesses: ['claude-code'], keyLinkId: null,
  operatorId: 'opA', poolName: 'main', usable: true, ...over,
});

// X6a — 단계 고르기 on 서버만 `mine`·`presenceDevices` 를 싣는다. 없으면(off·옛 서버) 지금 판정 그대로.
describe('canRenamePool', () => {
  it('off: 첫 기기 주인이면 바꾼다', () => {
    expect(canRenamePool(pool(), new Set(['opA']))).toBe(true);
    expect(canRenamePool(pool(), new Set(['opB']))).toBe(false);
  });
  it('on: 서버의 mine 을 따른다(첫 기기 주인 여부와 상관없이)', () => {
    expect(canRenamePool(pool({ mine: true }), new Set())).toBe(true);
    expect(canRenamePool(pool({ mine: false }), new Set(['opA']))).toBe(false);
  });
  it('풀이 아니면 안 된다', () => {
    expect(canRenamePool(pool({ kind: 'key', mine: true }), new Set(['opA']))).toBe(false);
  });
});

describe('poolMaybeOn', () => {
  it('off: 첫 기기와 견준다', () => {
    expect(poolMaybeOn(pool(), 'opA')).toBe(true);
    expect(poolMaybeOn(pool(), 'opB')).toBe(false);
  });
  it('on: 기기를 가르지 않고 서버에 맡긴다', () => {
    expect(poolMaybeOn(pool({ presenceDevices: 2 }), 'opB')).toBe(true);
    expect(poolMaybeOn(pool({ presenceDevices: null }), 'opB')).toBe(false);
  });
});

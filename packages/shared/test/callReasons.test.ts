import { describe, it, expect } from 'vitest';
import { CALL_REASON_LEGACY, RUNNER_OPT_IN_INBOX_REASONS, callIdOf, legacyInboxReason } from '../src/index.js';

/** 부름 재설계 P2 — 새 사유 이름·callId 를 옛 이름과 같이 받는다(서버가 새 이름을 쓰기 전에 먼저). */
describe('부름 사유 새 이름', () => {
  it('새 이름은 짝인 옛 사유로 접힌다', () => {
    expect(legacyInboxReason('call_received')).toBe('team_delegated');
    expect(legacyInboxReason('call_done')).toBe('delegation_done');
    expect(legacyInboxReason('call_update')).toBe('delegation_update');
    expect(legacyInboxReason('call_followup')).toBe('delegation_followup');
    expect(Object.keys(CALL_REASON_LEGACY)).toHaveLength(4);
  });
  it('그 밖의 사유는 그대로다(모르는 사유 포함)', () => {
    expect(legacyInboxReason('mention')).toBe('mention');
    expect(legacyInboxReason('delegation_done')).toBe('delegation_done');
    expect(legacyInboxReason('toString')).toBe('toString');
  });
  it('러너 옵트인은 옛 이름과 새 이름을 같이 밝힌다', () => {
    expect(RUNNER_OPT_IN_INBOX_REASONS).toEqual(['delegation_update', 'call_update']);
  });
});

describe('callIdOf', () => {
  it('callId 를 먼저, 없으면 delegationId, 그다음 id', () => {
    expect(callIdOf({ callId: 'c', delegationId: 'd', id: 'i' })).toBe('c');
    expect(callIdOf({ delegationId: 'd', id: 'i' })).toBe('d');
    expect(callIdOf({ callId: '', id: 'i' })).toBe('i');
    expect(callIdOf({})).toBeNull();
    expect(callIdOf(null)).toBeNull();
  });
});

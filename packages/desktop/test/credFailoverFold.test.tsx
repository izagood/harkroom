import { describe, expect, it } from 'vitest';
import type { MessageRow } from '@harkroom/shared';
import { credFailoverOf, credFoldKeyHiding, foldCredFailovers } from '../src/lib/credFailoverFold';

/**
 * 실행 자격 넘김 줄 접기 — 같은 묶음(에이전트·까닭·앞 줄→뒷 줄)은 마지막 줄만 남는다. 줄 사이에 다른 글이 끼어도 묶는다.
 */
const line = (id: string, over: Record<string, unknown> = {}, at = '2026-12-03T09:02:00.000Z'): MessageRow => ({
  id, seq: 1, channelId: 'c', threadRootId: 't', authorId: 'agent1', body: '↪ …', kind: 'system',
  meta: {
    accountId: 'agent1',
    credFailover: { kind: 'cred.failover', reason: 'quota', agentId: 'agent1', from: { name: 'A', kind: 'pool' }, to: { name: 'B', kind: 'pool' }, ...over },
    i18n: { key: 'system.credFailover.quota', args: { agentId: 'agent1', from: 'A', to: 'B' } },
  },
  createdAt: at, editedAt: null, reactions: [], attachments: [], replyCount: null, lastReplyAt: null, participantIds: null,
} as unknown as MessageRow);
const say = (id: string): MessageRow => ({ ...line(id), kind: 'message', meta: {}, body: 'hi' } as unknown as MessageRow);
const slot = (message: MessageRow) => ({ kind: 'message' as const, message });
const ids = (out: ReturnType<typeof foldCredFailovers>) => out.map((s) => `${s.kind}:${(s as { message: MessageRow }).message.id}`);

describe('credFailoverOf', () => {
  it('모양이 틀리면 넘김 줄이 아니다', () => {
    expect(credFailoverOf(line('a'))).toEqual({ agentId: 'agent1', reason: 'quota', from: 'pool\u0001A', to: 'pool\u0001B' });
    expect(credFailoverOf(say('a'))).toBeNull();
    expect(credFailoverOf(line('a', { kind: 'other' }))).toBeNull();
    expect(credFailoverOf(line('a', { from: { name: 7, kind: 'pool' } }))).toBeNull();
    expect(credFailoverOf(line('a', { to: null }))).toBeNull();
    expect(credFailoverOf({ ...line('a'), kind: 'message' } as unknown as MessageRow)).toBeNull();
  });
});

describe('foldCredFailovers', () => {
  it('사이에 글이 끼어도 같은 묶음은 마지막 줄만 남고 수와 첫 시각을 든다', () => {
    const out = foldCredFailovers([slot(line('l1', {}, '2026-12-03T09:02:00.000Z')), slot(say('m1')), slot(line('l2')), slot(say('m2')), slot(line('l3'))]);
    expect(ids(out)).toEqual(['message:m1', 'message:m2', 'credFold:l3']);
    expect(out[2]).toMatchObject({ kind: 'credFold', count: 3, firstAt: '2026-12-03T09:02:00.000Z', open: false });
  });

  it('하나뿐이면 그대로 둔다', () => {
    const one = [slot(line('l1')), slot(say('m1'))];
    expect(foldCredFailovers(one)).toEqual(one);
  });

  it('까닭·짝·에이전트가 다르면 따로 센다', () => {
    const out = foldCredFailovers([
      slot(line('q1')), slot(line('k1', { reason: 'key_cap' })), slot(line('c1', { to: { name: 'C', kind: 'pool' } })),
      slot(line('x1', { agentId: 'agent2' })), slot(line('kind1', { to: { name: 'B', kind: 'key' } })),
      slot(line('q2')), slot(line('k2', { reason: 'key_cap' })),
    ]);
    expect(ids(out)).toEqual(['message:c1', 'message:x1', 'message:kind1', 'credFold:q2', 'credFold:k2']);
    expect(out.slice(3).map((s) => (s as { count: number }).count)).toEqual([2, 2]);
  });

  it('펼친 묶음은 숨긴 줄이 제자리에 서고 마지막 줄의 표지는 남는다', () => {
    const slots = [slot(line('l1')), slot(say('m1')), slot(line('l2'))];
    const key = (foldCredFailovers(slots)[1] as { foldKey: string }).foldKey;
    const out = foldCredFailovers(slots, new Set([key]));
    expect(ids(out)).toEqual(['message:l1', 'message:m1', 'credFold:l2']);
    expect(out[2]).toMatchObject({ open: true, count: 2 });
  });

  it('강조 점프의 대상이 숨은 줄이면 그 묶음을 펼친다 — 마지막 줄이 대상이면 펼치지 않는다', () => {
    const slots = [slot(line('l1')), slot(say('m1')), slot(line('l2'))];
    expect(ids(foldCredFailovers(slots, new Set(), 'l1'))).toEqual(['message:l1', 'message:m1', 'credFold:l2']);
    expect(ids(foldCredFailovers(slots, new Set(), 'l2'))).toEqual(['message:m1', 'credFold:l2']);
    expect(ids(foldCredFailovers(slots, new Set(), 'm1'))).toEqual(['message:m1', 'credFold:l2']);
    const rows = slots.map((s) => s.message);
    expect(credFoldKeyHiding(rows, 'l1')).not.toBeNull();
    expect(credFoldKeyHiding(rows, 'l2')).toBeNull();
    expect(credFoldKeyHiding(rows, 'm1')).toBeNull();
    expect(credFoldKeyHiding(rows, null)).toBeNull();
  });

  it('다른 묶음 자리(진행·주고받기)는 건드리지 않는다', () => {
    const other = { kind: 'progress' as const, messages: [line('p1'), line('p2')] };
    const out = foldCredFailovers<{ kind: string }>([other, slot(line('l1'))]);
    expect(out).toHaveLength(2);
    expect(out[0]).toBe(other);
  });
});

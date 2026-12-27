import { describe, it, expect } from 'vitest';
import { decideThreadStatus, isStoppedStatus, THREAD_STATUS_EMOJI, THREAD_STATUS_STOPPED, type ThreadStatusFacts } from '../src/threadStatus.js';

const base: ThreadStatusFacts = {
  humanAsk: null, failure: null, deniedMention: null, agentWait: null, openWake: null,
  pendingMention: null, last: { kind: 'user', authorId: 'bot', authorIsAgent: true }, agentInvolved: true,
};
const live = new Set(['bot']);
const f = (o: Partial<ThreadStatusFacts>): ThreadStatusFacts => ({ ...base, ...o });

describe('decideThreadStatus — 위에서부터 이긴다', () => {
  it('에이전트가 안 낀 스레드는 상태를 달지 않는다', () => {
    expect(decideThreadStatus(f({ agentInvolved: false }), live)).toBeNull();
  });
  it('사람 앞 미답 물음이 실패보다 세다(🙋 > 🚨)', () => {
    const d = decideThreadStatus(f({
      humanAsk: { askerId: 'bot', prompt: '어느 쪽?' }, failure: { accountId: 'bot', what: 'x' },
    }), live);
    expect(d).toEqual({ status: 'my-turn', accountId: 'bot', reason: '어느 쪽?' });
  });
  it('안 풀린 실패·막힌 부름은 막힘', () => {
    expect(decideThreadStatus(f({ failure: { accountId: 'bot', what: 'MCP 인증' } }), live)?.status).toBe('stuck');
    expect(decideThreadStatus(f({ deniedMention: { authorId: 'h', targets: ['bot'] } }), live)?.status).toBe('stuck');
  });
  it('계정 관문(account_gate) 실패는 🚨 가 아니라 🙋 — 그 터미널에서 한 번 답하면 풀린다', () => {
    expect(decideThreadStatus(f({ failure: { accountId: 'bot', what: '설정 확인 대기', gate: true } }), live))
      .toEqual({ status: 'my-turn', accountId: 'bot', reason: '설정 확인 대기' });
    // 관문이 아닌 실패는 그대로 막힘이다.
    expect(decideThreadStatus(f({ failure: { accountId: 'bot', what: 'x', gate: false } }), live)?.status).toBe('stuck');
  });
  it('폴더 신뢰(folder_trust)도 관문과 같은 🙋 다', () => {
    expect(decideThreadStatus(f({ failure: { accountId: 'bot', what: '폴더 신뢰', code: 'folder_trust' } }), live))
      .toEqual({ status: 'my-turn', accountId: 'bot', reason: '폴더 신뢰' });
    expect(decideThreadStatus(f({ failure: { accountId: 'bot', what: 'x', gate: true, code: 'folder_trust' } }), live)?.status)
      .toBe('my-turn');
  });
  it('늦은 시작(slow_start)은 🚨 가 아니라 ⏳ — 막힘·사람 물음은 이긴다', () => {
    const slow = { accountId: 'bot', what: '늦은 시작', code: 'slow_start' };
    expect(decideThreadStatus(f({ failure: slow }), live))
      .toEqual({ status: 'waiting', accountId: 'bot', reason: '늦은 시작' });
    expect(decideThreadStatus(f({ failure: slow, deniedMention: { authorId: 'h', targets: ['bot'] } }), live)?.status)
      .toBe('stuck');
    expect(decideThreadStatus(f({
      failure: slow, last: { kind: 'progress', authorId: 'bot', authorIsAgent: true },
    }), new Set())?.status).toBe('stuck');
    expect(decideThreadStatus(f({ failure: slow, humanAsk: { askerId: 'bot', prompt: 'q' } }), live)?.status).toBe('my-turn');
    // 깨움이 열려 있으면 그쪽 사유가 앞선다.
    expect(decideThreadStatus(f({ failure: slow, openWake: { accountId: 'bot', wakeAt: 't' } }), live)?.reason).toBe('t');
  });
  it('사람이 멈춘 것(canceled)은 막힘도 끝남도 아니라 멈춤이다 — 열린 것이 있으면 그쪽이 앞선다', () => {
    const stopped = { accountId: 'bot', what: '멈춤', code: 'canceled' };
    const d = decideThreadStatus(f({ failure: stopped }), live);
    expect(d).toEqual({ status: 'done', accountId: 'bot', reason: THREAD_STATUS_STOPPED });
    expect(isStoppedStatus(d)).toBe(true);
    expect(isStoppedStatus(decideThreadStatus(f({}), live))).toBe(false);
    expect(decideThreadStatus(f({ failure: stopped, openWake: { accountId: 'bot', wakeAt: 't' } }), live)?.status).toBe('waiting');
    expect(decideThreadStatus(f({ failure: stopped, pendingMention: { agentId: 'bot' } }), live)?.status).toBe('received');
  });
  it('마지막 말이 진행인데 러너가 죽었으면 막힘, 모르면 도는 중', () => {
    const progress = f({ last: { kind: 'progress', authorId: 'bot', authorIsAgent: true } });
    expect(decideThreadStatus(progress, new Set())?.status).toBe('stuck');
    expect(decideThreadStatus(progress, null)?.status).toBe('running');
    expect(decideThreadStatus(progress, live)?.status).toBe('running');
  });
  it('깨움을 걸고 꺼진 러너는 죽은 것이 아니라 기다리는 것이다', () => {
    const d = decideThreadStatus(f({
      last: { kind: 'progress', authorId: 'bot', authorIsAgent: true },
      openWake: { accountId: 'bot', wakeAt: '2026-10-01T00:00:00Z' },
    }), new Set());
    expect(d?.status).toBe('waiting');
  });
  it('에이전트를 기다리는 물음이 깨움보다 먼저다', () => {
    const d = decideThreadStatus(f({
      agentWait: { waiterId: 'lead', blockedById: 'bot' }, openWake: { accountId: 'bot', wakeAt: 't' },
    }), live);
    expect(d).toEqual({ status: 'waiting', accountId: 'lead', reason: 'bot' });
  });
  // 보고처 깨움(2026-10-06): 다른 스레드에서 확인하고 여기 보고할 것이 있으면 ⏳. 사유는 시각뿐(security n1).
  it('이 스레드를 보고처로 둔 열린 깨움은 ⏳ — 열린 깨움·에이전트 대기 뒤, 진행 중보다 앞이다', () => {
    const rw = { accountId: 'tm', wakeAt: '2026-10-06T04:21:57.000Z' };
    expect(decideThreadStatus(f({ openReportWake: rw }), live)).toEqual({ status: 'waiting', accountId: 'tm', reason: rw.wakeAt });
    expect(decideThreadStatus(f({ openReportWake: rw, openWake: { accountId: 'bot', wakeAt: 'w' } }), live))
      .toEqual({ status: 'waiting', accountId: 'bot', reason: 'w' });
    expect(decideThreadStatus(f({ openReportWake: rw, last: { kind: 'progress', authorId: 'bot', authorIsAgent: true } }), live)?.status)
      .toBe('waiting');
    expect(decideThreadStatus(f({ openReportWake: rw, humanAsk: { askerId: 'bot', prompt: 'p' } }), live)?.status).toBe('my-turn');
    // 옛 서버(키 없음)는 지금처럼 끝남이다.
    expect(decideThreadStatus(f({}), live)?.status).toBe('done');
  });
  it('다른 스레드로 넘기고 보고처만 여기인 열린 위임은 ⏳ — 이 스레드 안의 대기 뒤, 깨움보다 앞이다', () => {
    const rd = { waiterId: 'lead', blockedById: 'worker' };
    expect(decideThreadStatus(f({ openReportDelegation: rd }), live)).toEqual({ status: 'waiting', accountId: 'lead', reason: 'worker' });
    expect(decideThreadStatus(f({ openReportDelegation: rd, openWake: { accountId: 'bot', wakeAt: 'w' } }), live)?.accountId).toBe('lead');
    expect(decideThreadStatus(f({ openReportDelegation: rd, agentWait: { waiterId: 'in', blockedById: 'b' } }), live)?.accountId).toBe('in');
    // 마지막 말이 죽은 에이전트의 진행이어도 막힘이 아니라 기다림이다.
    expect(decideThreadStatus(f({ openReportDelegation: rd, last: { kind: 'progress', authorId: 'gone', authorIsAgent: true } }), live)?.status)
      .toBe('waiting');
    expect(decideThreadStatus(f({ openReportDelegation: rd, humanAsk: { askerId: 'bot', prompt: 'p' } }), live)?.status).toBe('my-turn');
    // 닫히면(null) 또는 옛 서버(키 없음)는 지금처럼 끝남이다.
    expect(decideThreadStatus(f({ openReportDelegation: null }), live)?.status).toBe('done');
  });

  it('배달됐지만 말이 없으면 받음, 아무것도 안 열려 있으면 끝남', () => {
    expect(decideThreadStatus(f({
      pendingMention: { agentId: 'bot' }, last: { kind: 'user', authorId: 'h', authorIsAgent: false },
    }), live)).toEqual({ status: 'received', accountId: 'bot', reason: null });
    expect(decideThreadStatus(base, live)).toEqual({ status: 'done', accountId: 'bot', reason: null });
  });
  it('이모지는 여섯 상태에 하나씩, 서로 다르다', () => {
    const all = Object.values(THREAD_STATUS_EMOJI);
    expect(new Set(all).size).toBe(6);
    expect(THREAD_STATUS_EMOJI).toMatchObject({ received: '👀', running: '💬', waiting: '⏳', 'my-turn': '🙋', stuck: '🚨', done: '✅' });
  });
});

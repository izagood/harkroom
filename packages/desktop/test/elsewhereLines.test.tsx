/** 처음 요청한 스레드에서 보는, 다른 스레드의 일과 기다림. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { ElsewhereLines } from '../src/components/ElsewhereLines';
import { ThreadPanel } from '../src/components/ThreadPanel';
import { readElsewhereWork } from '../src/lib/elsewhereWork';
import { useActiveStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, msg } from './helpers/fakeApi';

const REVIEWER = '00000000-0000-4000-8000-0000000000a2';
const ago = (min: number) => new Date(Date.now() - min * 60_000 - 5_000).toISOString();
const turn = { agentAccountId: 'a1', startedAt: ago(3), doing: '시험 고치는 중', channelId: 'c2', threadRootId: 'w1' };
const pr = (kind: string, more: Record<string, unknown> = {}) => ({
  kind, repo: 'o/app', number: 7, checks: 'running', since: ago(12), blocked: null, channelId: 'c2', threadRootId: 'w2', ...more,
});
const show = (raw: unknown) => {
  const onOpen = vi.fn();
  render(<ElsewhereLines work={readElsewhereWork(raw)} onOpen={onOpen} />);
  return onOpen;
};
const lines = () => screen.getAllByRole('listitem').map((x) => x.textContent!.replace('스레드 열기', ''));

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().reset();
  useActiveStore.getState().set({ accounts: { a1: acc('a1', 'builder', 'agent'), [REVIEWER]: acc(REVIEWER, 'reviewer', 'agent'), u1: acc('u1', 'me') } });
});
afterEach(() => { cleanup(); localStorage.clear(); });

describe('다른 스레드에서 하는 일', () => {
  it('누가 무엇을 하는지, 무엇을 기다리는지 적고 그 스레드로 간다', () => {
    const onOpen = show({ turns: [turn], waits: [pr('checks')], elsewhere: false });
    expect(lines()).toEqual([
      expect.stringMatching(/^builder 다른 스레드에서 일하는 중 · 3분.* — 시험 고치는 중$/),
      expect.stringMatching(/^app #7 CI를 기다리는 중 · 12분/),
    ]);
    fireEvent.click(screen.getAllByTestId('thread-elsewhere-open')[1]!);
    expect(onOpen).toHaveBeenCalledWith('w2', 'c2');
  });

  it('막힌 것이 맨 위에 서고, 낱말로도 「막힘」이라 말한다', () => {
    show({ turns: [turn, turn, turn], waits: [pr('merge'), pr('checks', { number: 8, checks: 'failed', blocked: { stage: 'checks', why: null, since: ago(40) } })], elsewhere: false });
    expect(lines()).toEqual([
      expect.stringMatching(/^app #8 막힘: CI 실패 · 40분/),
      expect.stringMatching(/^builder /),
      expect.stringMatching(/^builder /),
    ]);
    fireEvent.click(screen.getByTestId('thread-elsewhere-more'));
    expect(screen.getAllByRole('listitem').map((x) => x.dataset.kind)).toEqual(['blocked', 'turn', 'turn', 'turn', 'wait']);
  });

  it('하는 일의 멘션은 이름으로, 굵은 글씨 표는 걷고 적는다', () => {
    const doing = (text: string) => { show({ turns: [{ ...turn, doing: text }], waits: [], elsewhere: false }); const said = lines()[0]; cleanup(); return said; };
    expect(doing(`**화면** 고치고 <@${REVIEWER}>에게 보냄`)).toMatch(/ — 화면 고치고 @reviewer에게 보냄$/);
    expect(doing('검토 맡김 <@0a1b2c')).toMatch(/ — 검토 맡김$/);
    expect(doing(`화면을 \`<@${REVIEWER}>\`에게 \`검토\` 맡김`)).toMatch(/ — 화면을 @reviewer에게 검토 맡김$/);
    expect(doing('**')).not.toContain('—');
  });

  it('같은 작업 스레드에 PR 줄이 있으면 쉬는 담당 줄은 빼고, 막힌 담당과 다른 스레드의 담당은 남긴다', () => {
    const idle = (threadRootId: string, blocked: unknown = null) => ({ kind: 'agent', agentAccountId: 'a1', title: null, since: ago(5), blocked, channelId: 'c2', threadRootId });
    show({ turns: [], waits: [idle('w2'), idle('w3'), pr('checks')], elsewhere: false });
    expect(lines()).toEqual([expect.stringMatching(/^builder 맡은 일이 남음/), expect.stringMatching(/^app #7 /)]);
    cleanup();
    show({ turns: [], waits: [idle('w2', { stage: 'agent', why: 'silent', since: ago(40) }), pr('checks')], elsewhere: false });
    expect(lines()).toEqual([expect.stringMatching(/^builder 막힘: 담당이 멈춰 있음/), expect.stringMatching(/^app #7 /)]);
  });

  it('막힘으로 적히기 전의 CI 실패는 고치기를 기다린다고 말한다', () => {
    show({ turns: [], waits: [pr('checks', { checks: 'failed' })], elsewhere: false });
    expect(lines()[0]).toMatch(/^app #7 CI 실패, 고치기를 기다리는 중 · 12분/);
  });

  it('못 보는 채널의 일은 있다는 것만 말하고 갈 길도 없다', () => {
    show({ turns: [], waits: [], elsewhere: true });
    expect(lines()).toEqual(['볼 수 없는 채널에 끝나지 않은 일이 있음']);
    expect(screen.queryByTestId('thread-elsewhere-open')).toBeNull();
  });

  it('머지된 뒤에는 어디까지 왔는지, 모르면 모른다고 말한다', () => {
    show({ turns: [], waits: [pr('deploy', { known: true }), pr('release', { known: false })], elsewhere: false });
    expect(lines()[0]).toContain('머지됨, 서버 반영을 기다리는 중');
    expect(lines()[1]).toContain('머지됨, 새 버전을 확인하는 중');
  });

  it('넷부터는 셋만 보이고, 편 뒤에는 같은 단추로 다시 접는다', () => {
    show({ turns: [turn, turn], waits: [pr('queue')], elsewhere: true });
    expect(lines()).toHaveLength(3);
    fireEvent.click(screen.getByTestId('thread-elsewhere-more'));
    expect(lines()).toHaveLength(4);
    expect(screen.getByTestId('thread-elsewhere-more').textContent).toBe('접기');
    fireEvent.click(screen.getByTestId('thread-elsewhere-more'));
    expect(lines()).toHaveLength(3);
  });

  it('모르는 갈래와 칸이 빠진 줄은 버리고, 아무것도 없으면 서지 않는다', () => {
    show({ turns: [{ startedAt: null }], waits: [pr('someday'), { kind: 'merge' }, null], elsewhere: 'yes' });
    expect(screen.queryByTestId('thread-elsewhere')).toBeNull();
    expect(readElsewhereWork(null)).toEqual({ turns: [], waits: [], hidden: false });
  });
});

describe('스레드 머리와 함께', () => {
  const openThread = vi.fn(async () => undefined);
  const open = (threadElsewhere: () => Promise<unknown>) => {
    const ask = vi.fn(threadElsewhere);
    setController({
      api: { threadTurns: vi.fn(async () => []), agentWakes: vi.fn(async () => []), threadWork: vi.fn(async () => []), threadWorkAll: vi.fn(async () => []), threadElsewhere: ask },
      openMessage: vi.fn(async () => undefined), reply: vi.fn(async () => undefined), closeThread: vi.fn(), openThread, retryThread: vi.fn(async () => undefined),
    } as unknown as Controller);
    useActiveStore.getState().set({
      me: acc('u1', 'me'), activeChannelId: 'c1', threadRootId: 'm1', connected: true,
      messages: { c1: [msg('m1', 'c1', 1, 'ask', 'u1'), msg('m2', 'c1', 2, 'on it', 'a1', { threadRootId: 'm1' })] },
    });
    render(<ThreadPanel />);
    return ask;
  };
  const chip = () => screen.getByTestId('thread-state').getAttribute('data-state');

  it('맡긴 일이 다른 스레드에서 돌면 「일하는 중」, 기다리면 「기다리는 중」이고 「끝남」이 아니다', async () => {
    open(async () => ({ turns: [turn], waits: [], elsewhere: false }));
    await waitFor(() => expect(chip()).toBe('working'));
    cleanup();
    open(async () => ({ turns: [], waits: [], elsewhere: true }));
    await waitFor(() => expect(chip()).toBe('waiting'));
  });

  it('「스레드 열기」는 채널의 글이 아니라 그 스레드를 연다', async () => {
    open(async () => ({ turns: [turn], waits: [], elsewhere: false }));
    fireEvent.click(await screen.findByTestId('thread-elsewhere-open'));
    expect(openThread).toHaveBeenCalledWith('w1', { channelId: 'c2' });
  });

  it('다른 스레드에 막힌 일이 있으면 도는 일이 있어도 「막힘」이다', async () => {
    open(async () => ({ turns: [turn], waits: [pr('checks', { blocked: { stage: 'checks', why: null, since: ago(40) } })], elsewhere: false }));
    await waitFor(() => expect(chip()).toBe('stuck'));
  });

  it('꺼진 서버(404)와 못 읽은 때에는 줄이 없고 칩도 그대로다', async () => {
    for (const status of [404, 500]) {
      const ask = open(async () => { throw Object.assign(new Error('x'), { status }); });
      await waitFor(() => expect(ask).toHaveBeenCalled());
      expect(chip()).toBe('done');
      expect(screen.queryByTestId('thread-elsewhere')).toBeNull();
      cleanup();
    }
  });
});

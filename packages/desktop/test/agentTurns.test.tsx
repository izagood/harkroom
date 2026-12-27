/**
 * 「에이전트」 화면의 **지금 일하는 중**. 지키는 것: 묶음은 스레드이고 · 할 수 있는 사람에게만 단추가 서고 ·
 * 사람이 조종 중인 일은 여럿을 멈출 때 빠지고 · 「없다」와 「못 받았다」는 다른 화면이다.
 */
import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import type { AgentActivityView } from '@harkroom/shared';
import { AgentTurns } from '../src/components/AgentTurns';
import { groupTurnsByThread, type VisibleTurnsSnapshot } from '../src/lib/agentTurns';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const NOW = Date.parse('2026-09-09T00:18:00.000Z');
const turn = (over: Partial<AgentActivityView> = {}): AgentActivityView => ({
  agentAccountId: 'a1', channelId: 'c1', threadRootId: 't1', harness: 'claude-code',
  startedAt: '2026-09-09T00:00:00.000Z', owned: true, ...over,
});
const me = acc('me', 'mina');
const accounts = {
  me, boss: acc('boss', '민준'),
  a1: acc('a1', 'planner', 'agent', false, { ownerAccountId: 'me' }),
  a2: acc('a2', 'writer', 'agent', false, { ownerAccountId: 'boss' }),
};

const show = (snapshot: VisibleTurnsSnapshot | AgentActivityView[], viewer = me, titleOf: (id: string) => string | null = (id) => `제목 ${id}`) => {
  const spies = { onOpenThread: vi.fn(), onStop: vi.fn(async () => true), onOpenTerminal: vi.fn(), onRetry: vi.fn() };
  render(
    <AgentTurns snapshot={Array.isArray(snapshot) ? { kind: 'known', turns: snapshot } : snapshot} accounts={accounts} me={viewer}
      placeOf={(id) => (id === 'c1' ? '#general' : null)} titleOf={titleOf} now={NOW} {...spies} />,
  );
  return spies;
};
const click = (id: string) => act(async () => { fireEvent.click(screen.getByTestId(id)); });

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('묶음', () => {
  it('스레드로 모으고, 오래된 일이 있는 스레드가 먼저다', () => {
    const groups = groupTurnsByThread([
      turn({ threadRootId: 't2', startedAt: '2026-09-09T00:10:00.000Z' }), turn({ agentAccountId: 'a2' }), turn(), turn({ threadRootId: null, startedAt: '2026-09-09T00:12:00.000Z' }),
    ]);
    expect(groups.map((g) => [g.threadRootId, g.turns.length])).toEqual([['t1', 2], ['t2', 1], [null, 1]]);
  });

  it('머리에 건수 · 스레드 수 · 가장 오래된 것을 적고, 제목을 누르면 스레드가 열린다', async () => {
    const { onOpenThread } = show([turn({ sessionId: 's1' }), turn({ sessionId: 's2', threadRootId: 't2' })]);
    expect(screen.getByTestId('agent-turns-subline').textContent).toBe('2건 · 스레드 2개 · 가장 오래된 것 18분째');
    expect(screen.getByTestId('agent-turns-group-c1-t1').textContent).toContain('#general · 1건');
    await click('agent-turns-open-t1');
    expect(onOpenThread).toHaveBeenCalledWith('t1');
  });

  it('스레드를 모르는 일에는 이동도 [진행 보기] 도 없다', () => {
    show([turn({ sessionId: 's1', threadRootId: null })]);
    expect(within(screen.getByTestId('agent-turns-group-c1-root')).queryByRole('button', { name: /→/ })).toBeNull();
    expect(screen.queryByTestId('agent-turn-terminal-s1')).toBeNull();
  });
});

describe('단추는 할 수 있는 사람에게만', () => {
  it('책임자는 보고 멈춘다', () => {
    show([turn({ sessionId: 's1' })]);
    expect(screen.getByTestId('agent-turn-terminal-s1')).toBeTruthy();
    expect(screen.getByTestId('agent-turn-cancel-s1')).toBeTruthy();
  });

  it('관리자는 남의 에이전트를 멈출 수 있지만 [진행 보기] 는 없다', () => {
    show([turn({ sessionId: 's1', agentAccountId: 'a2' })], { ...me, isAdmin: true });
    expect(screen.queryByTestId('agent-turn-terminal-s1')).toBeNull();
    expect(screen.getByTestId('agent-turn-cancel-s1')).toBeTruthy();
  });

  it('남의 일은 볼 수만 있다', () => {
    show([turn({ agentAccountId: 'a2', owned: false })]);
    const row = screen.getByTestId(/^agent-turn-a2/);
    expect(row.textContent).toContain('볼 수만 있다');
    expect(within(row).queryByRole('button')).toBeNull();
  });

  it('남의 에이전트라도 내가 시켰고 따로 멈출 수 있으면 멈춘다 — 「모두」에는 들지 않는다', () => {
    show([turn({ sessionId: 's1' }), turn({ sessionId: 's9', agentAccountId: 'a2', owned: false, requested: true, canStop: true })]);
    expect(screen.getByTestId('agent-turn-cancel-s9')).toBeTruthy();
    expect(screen.queryByTestId('agent-turns-cancel-all')).toBeNull();
  });
});

describe('사람이 조종 중', () => {
  it('누가 조종하는지 이름을 적고 [조종 끝내기] 만 둔다', () => {
    show([turn({ sessionId: 's1', mode: 'interactive' }), turn({ sessionId: 's2', agentAccountId: 'a2', mode: 'interactive' })], { ...me, isAdmin: true });
    expect(screen.getByTestId('agent-turn-human-s1').textContent).toBe('내가 조종 중');
    expect(screen.getByTestId('agent-turn-human-s2').textContent).toBe('민준이 조종 중');
    for (const id of ['s1', 's2']) {
      expect(within(screen.getByTestId(`agent-turn-${id}`)).getAllByRole('button').map((b) => b.textContent)).toEqual(['조종 끝내기']);
    }
  });

  it('권한이 없으면 이름만 보인다', () => {
    show([turn({ agentAccountId: 'a2', owned: false, mode: 'interactive' })]);
    const row = screen.getByTestId(/^agent-turn-a2/);
    expect(row.textContent).toContain('민준이 조종 중');
    expect(row.textContent).toContain('볼 수만 있다');
  });

  it('확인을 받고서야 끝낸다', async () => {
    const { onStop } = show([turn({ sessionId: 's1', mode: 'interactive' })]);
    await click('agent-turn-end-control-s1');
    expect(onStop).not.toHaveBeenCalled();
    await click('confirm-ok');
    expect(onStop).toHaveBeenCalledWith([expect.objectContaining({ sessionId: 's1' })]);
  });
});

describe('멈추기', () => {
  const many = () => [
    turn({ sessionId: 's1' }), turn({ sessionId: 's2' }), turn({ sessionId: 's3', mode: 'interactive' }), turn({ sessionId: 's4', threadRootId: 't2' }),
  ];
  const sent = (spy: ReturnType<typeof vi.fn>) => (spy.mock.calls[0]![0] as AgentActivityView[]).map((x) => x.sessionId);

  it('이 일만', async () => {
    const { onStop } = show(many());
    await click('agent-turn-cancel-s1');
    await click('agent-turn-cancel-one-s1');
    expect(sent(onStop)).toEqual(['s1']);
    expect(screen.getByTestId('agent-turn-s1').textContent).toContain('멈추는 중');
    expect(screen.queryByTestId('agent-turn-cancel-s1')).toBeNull();
  });

  it('이 스레드의 일 모두 — 다른 스레드와 조종 중인 것은 뺀다', async () => {
    const { onStop } = show(many());
    await click('agent-turn-cancel-s1');
    expect(screen.getByTestId('agent-turn-choices-s1').textContent).toContain('조종 중인 1건은 뺀다');
    await click('agent-turn-cancel-thread-s1');
    expect(sent(onStop)).toEqual(['s1', 's2']);
  });

  it('스레드에 하나뿐이면 「모두」를 두지 않는다', async () => {
    show(many());
    await click('agent-turn-cancel-s4');
    expect(screen.queryByTestId('agent-turn-cancel-thread-s4')).toBeNull();
  });

  it('모두 멈추기는 확인을 받고, 조종 중인 것은 빼고 보낸다', async () => {
    const { onStop } = show(many());
    expect(screen.getByTestId('agent-turns-cancel-all').textContent).toBe('내 에이전트 모두 멈추기…');
    await click('agent-turns-cancel-all');
    const box = screen.getByRole('alertdialog');
    expect(box.textContent).toContain('하는 일 3건을 멈출까?');
    expect(box.textContent).toContain('조종 중인 1건은 빼고');
    // 열리면 안전한 쪽에 초점이 가고, 취소하면 연 단추로 돌아간다.
    expect(document.activeElement).toBe(screen.getByTestId('agent-turns-confirm-cancel'));
    expect(onStop).not.toHaveBeenCalled();
    await click('agent-turns-confirm-ok');
    expect(sent(onStop)).toEqual(['s1', 's2', 's4']);
  });

  it('Escape 로 닫으면 아무것도 멈추지 않고 연 단추로 초점이 돌아간다', async () => {
    const { onStop } = show(many());
    screen.getByTestId('agent-turns-cancel-all').focus();
    await click('agent-turns-cancel-all');
    fireEvent.keyDown(screen.getByRole('alertdialog'), { key: 'Escape' });
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(onStop).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(screen.getByTestId('agent-turns-cancel-all'));
  });

  it('못 전했으면 단추가 돌아온다', async () => {
    const { onStop } = show(many());
    onStop.mockResolvedValueOnce(false);
    await click('agent-turn-cancel-s1');
    await click('agent-turn-cancel-one-s1');
    expect(screen.getByTestId('agent-turn-cancel-s1')).toBeTruthy();
  });
});

describe('없다 · 못 받았다 · 읽는 중', () => {
  it('없으면 언제 채워지는지 말한다', () => {
    show([]);
    expect(screen.getByTestId('agent-turns-none').textContent).toContain('에이전트를 부르면');
  });

  it('못 받으면 「없다」고 하지 않고, 원문은 접어 두고, 다시 시도할 수 있다', async () => {
    const { onRetry } = show({ kind: 'unknown', reason: 'relay down' });
    expect(screen.queryByTestId('agent-turns-none')).toBeNull();
    expect(screen.getByTestId('agent-turns-unknown').textContent).not.toContain('relay down');
    await click('agent-turns-retry');
    expect(onRetry).toHaveBeenCalled();
  });

  it('첫 답이 오기 전에는 「없다」를 말하지 않는다', () => {
    show({ kind: 'checking' });
    expect(screen.getByTestId('agent-turns-checking')).toBeTruthy();
    expect(screen.queryByTestId('agent-turns-none')).toBeNull();
  });
});

it('볼 수 없는 채널의 스레드는 그렇게 적고 누를 수 없다. 멈추기는 남는다', () => {
  show([
    { agentAccountId: 'a1', channelId: 'secret', threadRootId: 'rx', harness: 'claude-code', startedAt: new Date(NOW - 60_000).toISOString(), owned: true, sessionId: 'sx' } as AgentActivityView,
  ], me, () => null);
  expect(screen.getByTestId('agent-turns-group-secret-rx').textContent).toContain('볼 수 없는 채널의 스레드');
  expect(screen.queryByTestId('agent-turns-open-rx')).toBeNull();
  expect(screen.getByTestId('agent-turn-cancel-sx')).toBeTruthy();
});

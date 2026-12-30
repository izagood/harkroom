/** 왼쪽 메뉴 「에이전트」 칸의 돌고 있는 일의 수 — 세는 법·모름·신호·커뮤니티 전환·마우스 올림 창. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { AgentActivityView } from '@harkroom/shared';
import { Rail } from '../src/components/Rail';
import { AgentTower } from '../src/components/AgentTower';
import { RAIL_AGENTS_SHOWN } from '../src/components/RailAgents';
import { HOVER_OPEN_MS } from '../src/components/CommunitySwitcher';
import { VISIBLE_TURNS_SIGNAL_MS, WORKING_AGENTS_POLL_MS, notifyVisibleTurnsChanged, workingAgents } from '../src/lib/agentTurns';
import { resetCommunityRegistry, useActiveStore, useCommunityRegistry } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, fakeApi } from './helpers/fakeApi';

const NOW = Date.parse('2026-01-01T12:00:00Z');
const turn = (agent: string, root: string | null, minutes = 1): AgentActivityView => ({
  agentAccountId: agent, channelId: 'c1', threadRootId: root, harness: 'claude-code',
  startedAt: new Date(NOW - minutes * 60_000).toISOString(), owned: false,
});

let turns: AgentActivityView[] = [];
let ask = vi.fn(async () => turns);
let controller: Controller;
const makeController = (visibleTurns: () => Promise<AgentActivityView[]>): Controller =>
  ({ api: fakeApi({ visibleTurns } as never), logout: vi.fn() }) as unknown as Controller;

const tick = (ms = 0) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const chip = () => screen.getByTestId('rail-agents-working');
const cell = () => screen.getByTestId('rail-agents');
const mount = () => render(
  <Rail panel="home" onPanelChange={vi.fn()} onOpenSettings={vi.fn()} onManageCommunities={vi.fn()} onLogout={vi.fn()} />,
);

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetCommunityRegistry();
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().reset();
  useActiveStore.getState().set({
    me: acc('u1', 'alice'), connected: true,
    accounts: { a1: acc('a1', 'builder', 'agent'), a2: acc('a2', 'reviewer', 'agent') },
  });
  turns = [];
  ask = vi.fn(async () => turns);
  controller = makeController(() => ask());
  setController(controller);
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); vi.useRealTimers(); });

describe('세는 법', () => {
  it('한 에이전트가 여러 일을 돌리면 그 수만큼 센다 — 채널 최상위의 일도 세고, 메뉴·창·화면의 수가 같다', async () => {
    turns = [turn('a1', 'r1', 14), turn('a1', 'r2', 3), turn('a1', null, 2), turn('a1', null, 1), turn('a2', 'r1', 6)];
    mount();
    render(<AgentTower onOpenThread={vi.fn()} />);
    await tick();
    expect(chip().textContent).toBe('5');
    expect(cell().getAttribute('aria-label')).toBe('에이전트 — 5건 일하는 중');
    expect(screen.getByTestId('agent-turns-subline').textContent).toContain('에이전트 2개 · 5건');
    fireEvent.mouseEnter(cell().parentElement!);
    await tick(HOVER_OPEN_MS);
    expect(screen.getByTestId('rail-agents-tip').textContent).toContain('에이전트 2개 · 5건 일하는 중');
    expect(screen.getAllByTestId('rail-agents-row').map((r) => r.textContent)).toEqual([
      expect.stringContaining('builder4건 · 14분째'), expect.stringContaining('reviewer1건 · 6분째'),
    ]);
  });

  it('오래 일한 순서이고, 시작 시각을 모르는 것은 맨 뒤다', () => {
    const got = workingAgents([{ ...turn('x', 'r1'), startedAt: '' }, turn('a2', 'r1', 1), turn('a1', 'r1', 9)]);
    expect(got.map((a) => [a.agentAccountId, a.since === null])).toEqual([['a1', false], ['a2', false], ['x', true]]);
  });

  it.each([[99, '99'], [100, '99+']])('%i건은 %s', async (n, text) => {
    turns = Array.from({ length: n }, (_, i) => turn('a1', `r${i}`));
    mount();
    await tick();
    expect(chip().textContent).toBe(text);
    expect(cell().getAttribute('aria-label')).toContain(`${n}건`);
  });

  it.each([
    [1, 'Agents — 1 task running', 'Agents: 1 · Tasks: 1', '1 task · '],
    [3, 'Agents — 3 tasks running', 'Agents: 1 · Tasks: 3', '3 tasks · '],
  ])('영어도 에이전트 수와 일의 수를 가른다 — %i', async (n, name, head, row) => {
    usePrefsStore.getState().setLocale('en');
    turns = Array.from({ length: n }, (_, i) => turn('a1', `r${i}`));
    mount();
    await tick();
    expect(cell().getAttribute('aria-label')).toBe(name);
    act(() => cell().focus());
    expect(screen.getByTestId('rail-agents-tip').textContent).toContain(head);
    expect(screen.getByTestId('rail-agents-row').textContent).toContain(row);
  });
});

describe('0 과 모름', () => {
  it('첫 답 전에는 자리만 비우고, 0 은 「0」, 못 읽으면 「?」다 — 높이는 늘 같다', async () => {
    let answer: (v: AgentActivityView[]) => void = () => {};
    ask.mockImplementationOnce(() => new Promise((ok) => { answer = ok; }));
    mount();
    await tick();
    const seen: [string | undefined, string | null, boolean][] = [];
    const look = () => seen.push([chip().dataset.state, chip().textContent, chip().classList.contains('h-4')]);
    look();
    answer([]);
    await tick();
    look();
    ask.mockRejectedValueOnce(new Error('down'));
    await tick(WORKING_AGENTS_POLL_MS);
    look();
    expect(seen).toEqual([['checking', '', true], ['zero', '0', true], ['unknown', '?', true]]);
    expect(cell().getAttribute('aria-label')).toBe('에이전트 — 일하는 수 확인 안 됨');
  });

  it('목록이 아닌 답이 와도 메뉴가 깨지지 않고 「?」다', async () => {
    ask.mockResolvedValueOnce(undefined as never);
    mount();
    await tick();
    expect(chip().textContent).toBe('?');
  });

  it('서버와 끊기면 「?」이고, 다시 붙으면 바로 다시 읽는다', async () => {
    turns = [turn('a1', 'r1')];
    mount();
    await tick();
    act(() => useActiveStore.getState().set({ connected: false, link: 'offline' }));
    expect(chip().textContent).toBe('?');
    turns = [turn('a1', 'r1'), turn('a2', 'r1')];
    act(() => useActiveStore.getState().set({ connected: true, link: 'resyncing' }));
    await tick();
    expect(chip().textContent).toBe('2');
  });

  it('안 읽음 주황을 쓰지 않는다', async () => {
    turns = [turn('a1', 'r1')];
    mount();
    await tick();
    expect(cell().innerHTML).not.toMatch(/accent/);
    expect(chip().innerHTML).toContain('motion-reduce:animate-none');
  });
});

describe('바뀌는 때', () => {
  it('신호를 받으면 2초 안에 바뀌고, 줄지은 신호는 한 번만 읽는다', async () => {
    mount();
    await tick();
    expect(ask).toHaveBeenCalledTimes(1);
    turns = [turn('a1', 'r1')];
    for (let i = 0; i < 5; i += 1) notifyVisibleTurnsChanged(controller);
    await tick(VISIBLE_TURNS_SIGNAL_MS);
    expect(VISIBLE_TURNS_SIGNAL_MS).toBeLessThan(2_000);
    expect(ask).toHaveBeenCalledTimes(2);
    expect(chip().textContent).toBe('1');
  });

  it('신호가 없어도 30초 안에 맞춘다', async () => {
    mount();
    await tick();
    turns = [turn('a1', null)];
    await tick(30_000);
    expect(chip().textContent).toBe('1');
  });

  it('늦게 온 앞 답이 새 답을 덮지 않는다', async () => {
    mount();
    await tick();
    let late: (v: AgentActivityView[]) => void = () => {};
    ask.mockImplementationOnce(() => new Promise((ok) => { late = ok; }));
    notifyVisibleTurnsChanged(controller);
    await tick(VISIBLE_TURNS_SIGNAL_MS);
    turns = [turn('a1', 'r1')];
    notifyVisibleTurnsChanged(controller);
    await tick(VISIBLE_TURNS_SIGNAL_MS);
    late([]);
    await tick();
    expect(chip().textContent).toBe('1');
  });

  it('커뮤니티를 바꾸면 앞 커뮤니티의 수가 남지 않는다', async () => {
    turns = [turn('a1', 'r1')];
    mount();
    await tick();
    expect(chip().textContent).toBe('1');
    const other = useCommunityRegistry.getState().register({ baseUrl: 'https://b.example.com' });
    useCommunityRegistry.getState().attachController(other.id, makeController(() => new Promise(() => {})));
    act(() => useCommunityRegistry.getState().setActive(other.id));
    expect(chip().textContent).toBe('');
    // 앞 커뮤니티의 신호는 이제 아무것도 바꾸지 않는다.
    notifyVisibleTurnsChanged(controller);
    await tick(VISIBLE_TURNS_SIGNAL_MS);
    expect(chip().textContent).toBe('');
  });
});

describe('마우스 올림 창', () => {
  it('`title` 이 없고, 키보드 초점으로도 열리며, Esc 와 누르기로 닫힌다', async () => {
    turns = [turn('a1', 'r1')];
    mount();
    await tick();
    expect(cell().hasAttribute('title')).toBe(false);
    expect(screen.getByTestId('rail-home').hasAttribute('title')).toBe(true);
    act(() => cell().focus());
    const tip = screen.getByTestId('rail-agents-tip');
    expect(cell().getAttribute('aria-describedby')).toBe(tip.id);
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByTestId('rail-agents-tip')).toBeNull();
    fireEvent.mouseEnter(cell().parentElement!);
    await tick(HOVER_OPEN_MS);
    expect(screen.queryByTestId('rail-agents-tip')).not.toBeNull();
    fireEvent.click(cell());
    expect(screen.queryByTestId('rail-agents-tip')).toBeNull();
  });

  it('에이전트 여덟까지 적고 나머지는 「외 에이전트 N개」와 그 건수다', async () => {
    turns = [...Array.from({ length: 11 }, (_, i) => turn(`x${i}`, 'r1', 20 - i)), turn('x10', 'r2', 1)];
    mount();
    await tick();
    act(() => cell().focus());
    expect(screen.getAllByTestId('rail-agents-row')).toHaveLength(RAIL_AGENTS_SHOWN);
    expect(screen.getByTestId('rail-agents-more').textContent).toBe('외 에이전트 3개 · 4건');
  });

  describe('낮은 창', () => {
    // jsdom 은 배치를 하지 않는다 — 줄마다 높이를 정해 창의 높이를 내용에서 계산한다.
    const ROW = 32;
    const MORE = 28;
    const REST = 76;
    const heightNow = window.innerHeight;
    let spy: { mockRestore: () => void };
    beforeEach(() => {
      spy = vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockImplementation(function (this: HTMLElement) {
        if (this.dataset.testid === 'rail-agents-row') return ROW;
        if (this.dataset.testid !== 'rail-agents-tip') return 0;
        return REST + this.querySelectorAll('li').length * ROW
          + (this.querySelector('[data-testid="rail-agents-more"]') ? MORE : 0);
      });
    });
    afterEach(() => {
      spy.mockRestore();
      window.innerHeight = heightNow;
    });

    const resize = (height: number): void => act(() => {
      window.innerHeight = height;
      window.dispatchEvent(new Event('resize'));
    });
    const seen = (): { names: number; more: number; bottom: number } => {
      const tip = screen.getByTestId('rail-agents-tip');
      return {
        names: screen.queryAllByTestId('rail-agents-row').length,
        more: Number(/\d+/.exec(screen.queryByTestId('rail-agents-more')?.textContent ?? '0')![0]),
        bottom: parseFloat(tip.style.top) + tip.offsetHeight,
      };
    };

    it.each([
      [330, 5, 5], [330, 12, 6], [420, 5, 5], [420, 12, 8], [200, 5, 2], [100, 12, 0],
    ])('높이 %i 에 %i 개면 이름 %i 개를 적고, 나머지는 모두 「외 에이전트 N개」에 든다', async (height, count, names) => {
      window.innerHeight = height;
      turns = Array.from({ length: count }, (_, i) => turn(`x${i}`, 'r1', i + 1));
      mount();
      await tick();
      act(() => cell().focus());
      const got = seen();
      expect(got.names).toBe(names);
      expect(got.names + got.more).toBe(count);
      expect(screen.getByTestId('rail-agents-tip').textContent).toContain('누르면 에이전트 화면이 열린다');
      // 100 은 이름이 하나도 없어도 안 들어가는 높이다.
      if (height > 100) expect(got.bottom).toBeLessThanOrEqual(height);
    });

    it('열린 채로 창 높이가 바뀌면 이름 수를 다시 맞춘다', async () => {
      window.innerHeight = 800;
      turns = Array.from({ length: 12 }, (_, i) => turn(`x${i}`, 'r1', i + 1));
      mount();
      await tick();
      act(() => cell().focus());
      expect(seen()).toMatchObject({ names: 8, more: 4 });
      resize(330);
      expect(seen()).toMatchObject({ names: 6, more: 6 });
      resize(800);
      expect(seen()).toMatchObject({ names: 8, more: 4 });
    });
  });
});

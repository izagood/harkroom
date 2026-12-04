// 스레드 머리 — 에이전트가 많을 때 접기(시안 v1 안 B, 2026-12-04 승인).
// 4명 이상이면 모델·자격 칩 줄 대신 요약 칩 한 줄 + 에이전트 표 패널, 아바타는 앞 8개(좁으면 5개) + `+N`.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, within, act } from '@testing-library/react';
import type { ThreadAgentModelView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { ThreadModelRow } from '../src/components/ThreadModelRow';
import { ThreadParticipants } from '../src/components/ThreadParticipants';
import type { ThreadAgentCredentialRow } from '../src/lib/api';
import { Controller, setController } from '../src/state/controller';
import { acc, fakeApi, msg } from './helpers/fakeApi';

const ids = (n: number) => Array.from({ length: n }, (_, i) => `a${i}`);
const modelRow = (agentId: string, model: string | null, effort: string | null): ThreadAgentModelView => ({
  threadRootId: 'r1', agentId, harness: 'claude-code', model, effort,
  setBy: 'u1', setAt: '2026-12-01T00:00:00.000Z', stale: false, setByKind: 'human', currentHarness: 'claude-code',
});
const credRow = (agentId: string, name: string) => ({ agentId, credentialId: 'c-local', name } as unknown as ThreadAgentCredentialRow);
const threadOf = (agents: string[]) => agents.map((a, i) => msg(`m${i}`, 'c1', i + 1, 'hi', a));

const seed = (agents: string[], rows: ThreadAgentModelView[] = []) => {
  useAppStore.getState().reset();
  const accounts: Record<string, ReturnType<typeof acc>> = { u1: acc('u1', 'me') };
  for (const a of agents) accounts[a] = acc(a, `agent-${a}`, 'agent');
  useAppStore.getState().set({ me: acc('u1', 'me'), accounts, threadAgentModels: { r1: rows } });
};

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  setController(new Controller(fakeApi({})));
});
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
  setController(null as unknown as Controller);
});

describe('ThreadModelRow — 4명 이상이면 요약 칩 한 줄', () => {
  it('고정이 있어도 칩을 펴지 않고 값별로 센 요약 한 줄을 세운다', () => {
    const agents = ids(38);
    seed(agents, [modelRow('a0', 'opus', 'high'), modelRow('a1', 'opus', 'high')]);
    const creds = agents.slice(0, 14).map((a) => credRow(a, 'local'));
    render(<ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)} expanded={false} credentials={creds} />);
    const sum = screen.getByTestId('thread-models-summary');
    expect(sum.textContent).toBe('모델 opus·high 2 · 기본 36 · 자격 local 고정 14 · 기본 24▾');
    expect(screen.queryByTestId('thread-credential-chip-a0')).toBeNull();
    expect(screen.queryByTestId('thread-agents-panel')).toBeNull();
  });

  it('지정이 없으면 「모두 기본」, 값 종류가 넷 이상이면 「지정 N종」', () => {
    const agents = ids(6);
    seed(agents, [modelRow('a0', 'opus', null), modelRow('a1', 'sonnet', null), modelRow('a2', 'haiku', null), modelRow('a3', 'opus', 'high')]);
    render(<ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)} expanded={false} credentials={[]} />);
    expect(screen.getByTestId('thread-models-summary').textContent).toBe('모델 지정 4종 4 · 기본 2 · 자격 모두 기본▾');
  });

  it('누르면 표 패널 — 지정·고정 먼저, [지정만]이 기본이고 [전체]·검색으로 거른다', () => {
    const agents = ids(5);
    seed(agents, [modelRow('a3', 'opus', null)]);
    const onOpen = vi.fn();
    const { rerender } = render(<ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)} expanded={false}
      credentials={[credRow('a4', 'local')]} onPanelOpenChange={onOpen} />);
    fireEvent.click(screen.getByTestId('thread-models-summary'));
    expect(onOpen).toHaveBeenCalledWith(true);
    rerender(<ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)} expanded={false}
      credentials={[credRow('a4', 'local')]} panelOpen onPanelOpenChange={onOpen} />);
    const panel = screen.getByTestId('thread-agents-panel');
    expect(panel.getAttribute('aria-label')).toBe('에이전트 5 · 지정·고정 2');
    const rowsShown = () => within(panel).queryAllByTestId(/^thread-agents-row-/).map((e) => e.getAttribute('data-testid'));
    expect(rowsShown()).toEqual(['thread-agents-row-agent-a3', 'thread-agents-row-agent-a4']);
    fireEvent.click(screen.getByTestId('thread-agents-filter-all'));
    expect(rowsShown()).toEqual(['a3', 'a4', 'a0', 'a1', 'a2'].map((a) => `thread-agents-row-agent-${a}`));
    fireEvent.change(screen.getByTestId('thread-agents-search'), { target: { value: 'A1' } });
    expect(rowsShown()).toEqual(['thread-agents-row-agent-a1']);
    // 행에는 기존 모델·자격 고르개가 그대로 선다.
    expect(within(panel).getByTestId('thread-credential-chip-a1')).toBeTruthy();
  });

  it('패널 행 칩은 이름을 빼고, 고르개를 행 아래 흐름 안에 편다(목록 스크롤에 잘리지 않게)', () => {
    const agents = ids(5);
    seed(agents, [modelRow('a3', 'opus', null)]);
    render(<ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)} expanded={false}
      credentials={[credRow('a4', 'local')]} panelOpen />);
    const panel = screen.getByTestId('thread-agents-panel');
    const chip = within(panel).getByTestId('model-chip-agent-a3');
    expect(chip.textContent).not.toContain('@agent-a3');
    // 「스레드 지정」 꼬리도 뺀다 — 지정 행 이름이 먼저 잘리지 않게(designer F#1). 누가 정했는지는 title 로.
    expect(chip.textContent).toBe('opus▾');
    expect(chip.getAttribute('title')).toBe('스레드 지정');
    // 칩에서 뺀 꼬리는 스크린리더 이름 끝에 남긴다(designer F 접근성 메모).
    expect(chip.getAttribute('aria-label')).toMatch(/ · 스레드 지정$/);
    expect(within(panel).getByTestId('thread-credential-chip-a4').textContent).not.toContain('@agent-a4');
    fireEvent.click(chip);
    const picker = within(panel).getByTestId('model-picker');
    expect(picker.className).not.toContain('absolute');
    expect(picker.className).toContain('basis-full');
    expect(within(picker).queryByText('다음 턴부터 적용 — 도는 턴은 그대로다.')).toBeNull();
    fireEvent.click(within(panel).getByTestId('thread-credential-chip-a4'));
    const credPicker = within(panel).getByTestId('thread-credential-picker-a4');
    expect(credPicker.className).not.toContain('absolute');
  });

  it('열면 검색칸에 포커스, 바깥 mousedown 은 닫고 안쪽·요약 칩은 닫지 않는다, Esc 는 요약 칩으로 포커스를 돌린다', () => {
    const agents = ids(5);
    seed(agents);
    const onOpen = vi.fn();
    const { rerender } = render(<div><p data-testid="outside">x</p><ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)}
      expanded={false} credentials={[]} panelOpen onPanelOpenChange={onOpen} /></div>);
    expect(document.activeElement).toBe(screen.getByTestId('thread-agents-search'));
    fireEvent.mouseDown(screen.getByTestId('thread-agents-search'));
    fireEvent.mouseDown(screen.getByTestId('thread-models-summary'));
    expect(onOpen).not.toHaveBeenCalled();
    fireEvent.mouseDown(screen.getByTestId('outside'));
    expect(onOpen).toHaveBeenCalledWith(false);
    onOpen.mockClear();
    rerender(<div><p data-testid="outside">x</p><ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)}
      expanded={false} credentials={[]} panelOpen onPanelOpenChange={onOpen} /></div>);
    fireEvent.keyDown(screen.getByTestId('thread-agents-search'), { key: 'Escape' });
    expect(onOpen).toHaveBeenCalledWith(false);
    expect(document.activeElement).toBe(screen.getByTestId('thread-models-summary'));
  });

  it('[지정만]에서 기본으로 되돌린 행은 패널을 닫을 때까지 남는다', () => {
    const agents = ids(5);
    seed(agents, [modelRow('a3', 'opus', null)]);
    render(<ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)} expanded={false} credentials={[]} panelOpen />);
    const rowsShown = () => screen.queryAllByTestId(/^thread-agents-row-/).map((e) => e.getAttribute('data-testid'));
    expect(rowsShown()).toEqual(['thread-agents-row-agent-a3']);
    act(() => { useAppStore.getState().set({ threadAgentModels: { r1: [] } }); });
    expect(rowsShown()).toEqual(['thread-agents-row-agent-a3']);
  });

  it('요약은 많은 값부터 센다', () => {
    const agents = ids(5);
    seed(agents, [modelRow('a0', 'sonnet', null), modelRow('a1', 'opus', null), modelRow('a2', 'opus', null)]);
    render(<ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)} expanded={false} credentials={[]} />);
    expect(screen.getByTestId('thread-models-summary').textContent).toMatch(/^모델 opus 2 · sonnet 1 · /);
  });

  it('3명 이하는 지금처럼 칩을 편다', () => {
    const agents = ids(3);
    seed(agents, [modelRow('a0', 'opus', null)]);
    render(<ThreadModelRow channelId="c1" rootId="r1" thread={threadOf(agents)} expanded={false} credentials={[]} />);
    expect(screen.queryByTestId('thread-models-summary')).toBeNull();
    expect(screen.getByTestId('thread-credential-chip-a2')).toBeTruthy();
  });
});

describe('ThreadParticipants — 아바타 앞 8개 + `+N`', () => {
  it('38명이면 8개만 그리고 +30(좁으면 +33), 누르면 패널을 연다', () => {
    const agents = ids(38);
    seed(agents);
    const onMore = vi.fn();
    render(<ThreadParticipants messages={threadOf(agents)} live={null} onMore={onMore} />);
    const avatars = screen.getAllByTestId(/^participant-/);
    expect(avatars).toHaveLength(8);
    // 6~8번째는 좁은 패널(<560px)에서 숨는다.
    expect(avatars.filter((a) => a.className.includes('@max-[560px]:hidden'))).toHaveLength(3);
    expect(screen.getByTestId('participants-more-wide').textContent).toBe('+30');
    expect(screen.getByTestId('participants-more-narrow').textContent).toBe('+33');
    fireEvent.click(screen.getByTestId('participants-more'));
    expect(onMore).toHaveBeenCalled();
  });
  it('도는 에이전트를 앞으로 당긴다', () => {
    const agents = ids(10);
    seed(agents);
    render(<ThreadParticipants messages={threadOf(agents)} live={new Set(['a9'])} />);
    expect(screen.getAllByTestId(/^participant-/)[0]!.getAttribute('data-testid')).toBe('participant-agent-a9');
  });
  it('5명 이하면 +N 이 없다', () => {
    const agents = ids(5);
    seed(agents);
    render(<ThreadParticipants messages={threadOf(agents)} live={null} />);
    expect(screen.queryByTestId('participants-more')).toBeNull();
  });
});

/** 스레드의 옆 칸 — 계획·터미널·미리보기 탭이 언제 앞에 서고 언제 닫히나. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { AttachmentRow, ThreadPlanView } from '@harkroom/shared';

let plans: Record<string, ThreadPlanView | null> = {};
vi.mock('../src/state/controller', () => ({ getController: () => ({ loadThreadPlan: async () => {} }) }));
vi.mock('../src/state/communities', () => {
  const state = () => ({ threadPlans: plans, accounts: {}, gates: [], openedGates: [], set: () => {}, me: { id: 'me', kind: 'human', handle: 'me' } });
  return { useActiveStore: Object.assign((sel: (s: unknown) => unknown) => sel(state()), { getState: state }) };
});
vi.mock('../src/components/TerminalPanel', () => ({ TerminalPanel: () => <div data-testid="terminal-panel"><div data-testid="terminal-host" /></div> }));
vi.mock('../src/components/ArtifactPreview', () => ({ ArtifactPanel: ({ shown }: { shown: boolean }) => <div data-testid="artifact" data-shown={shown} /> }));

import { ThreadPlanButton } from '../src/components/ThreadPlanButton';
import { ThreadSide, useThreadSide, type SideTerminal } from '../src/components/ThreadSide';
import { useLocalPreview, useLocalTerminal, WindowViewProvider, type WindowPreview, type WindowTerminal, type WindowView } from '../src/state/windowView';
import { previewLayout, terminalInThread } from '../src/lib/previewLayout';
import rules from './fixtures/planRules.json';

const row = { done: 2, total: 10, active: 2, blocked: 2, waiting: 2, rev: 3 };
const page = { id: 'p1', filename: 'a.html', artifact: { artifactId: 'a1', version: 1, title: 'A' } } as unknown as AttachmentRow;
let terminal: WindowTerminal;
let preview: WindowPreview;

function Inner({ width, agents, latest }: { width: number; agents: string[]; latest: AttachmentRow | null }) {
  const terminals: SideTerminal[] = agents.map((id) => ({
    id, handle: id, blocked: false, current: terminal.target?.agentAccountId === id,
    open: () => terminal.open({ agentAccountId: id, channelId: 'c1', threadRootId: 'r1' }),
  }));
  const side = useThreadSide({ rootId: 'r1', progress: row, paneWidth: width, terminals, latestPreview: latest });
  return <><ThreadPlanButton panel={side.plan} visible={side.active === 'plan'} onToggle={side.togglePlan} /><ThreadSide side={side} /></>;
}
function Pane({ width = 1200, agents = ['bot'], latest = null }: { width?: number; agents?: string[]; latest?: AttachmentRow | null }) {
  terminal = useLocalTerminal();
  preview = useLocalPreview();
  const view = { kind: 'thread', windowKey: 'w', channelId: 'c1', threadRootId: 'r1', terminal, preview } as unknown as WindowView;
  return <WindowViewProvider value={view}><Inner width={width} agents={agents} latest={latest} /></WindowViewProvider>;
}
const selected = () => ['plan', 'terminal', 'preview'].find((x) => screen.getByTestId(`thread-side-tab-${x}`).getAttribute('aria-selected') === 'true') ?? null;
const tab = (x: string) => screen.getByTestId(`thread-side-tab-${x}`) as HTMLButtonElement;
const isShown = () => !screen.getByTestId('thread-side').hidden;

beforeEach(() => {
  localStorage.clear();
  Element.prototype.scrollIntoView = vi.fn();
  plans = { r1: { ...(rules.cases[0]!.plan as unknown as ThreadPlanView), rootId: 'r1', channelId: 'c1', rev: 3, updatedAt: new Date().toISOString() } };
});
afterEach(cleanup);

describe('스레드 옆 칸', () => {
  it('넓으면 계획이 곁에 서고, 연 터미널·미리보기가 앞에 온다. 닫으면 한꺼번에 닫힌다', () => {
    render(<Pane />);
    expect(selected()).toBe('plan');
    act(() => terminal.open({ agentAccountId: 'bot', channelId: 'c1', threadRootId: 'r1' }));
    expect(selected()).toBe('terminal');
    act(() => preview.open(page, 'thread'));
    expect(selected()).toBe('preview');
    // 다른 탭으로 가도 연 것은 닫히지 않는다.
    fireEvent.click(tab('terminal'));
    expect(screen.getByTestId('terminal-panel')).toBeTruthy();
    expect(screen.getByTestId('artifact').dataset.shown).toBe('false');
    expect(preview.attachment).not.toBeNull();
    fireEvent.click(screen.getByTestId('thread-side-close'));
    expect(isShown()).toBe(false);
    expect(terminal.target).toBeNull();
    expect(preview.attachment).toBeNull();
  });

  it('다른 탭을 보는 동안 계획 버튼을 누르면 닫지 않고 계획으로 바꾼다', () => {
    render(<Pane />);
    act(() => terminal.open({ agentAccountId: 'bot', channelId: 'c1', threadRootId: 'r1' }));
    expect(screen.getByTestId('plan-button').getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(screen.getByTestId('plan-button'));
    expect(selected()).toBe('plan');
    expect(terminal.target).not.toBeNull();
  });

  it('다른 스레드의 터미널과 채널 카드의 미리보기는 여기 서지 않는다', () => {
    render(<Pane width={780} />);
    act(() => terminal.open({ agentAccountId: 'bot', channelId: 'c1', threadRootId: 'other' }));
    act(() => preview.open(page, 'channel'));
    expect(isShown()).toBe(false);
    expect(terminalInThread(terminal.target, 'r1')).toBe(false);
    expect(terminalInThread({ threadRootId: 'r1' }, 'r1')).toBe(true);
    expect(terminalInThread(null, null)).toBe(false);
    expect(previewLayout('channel').hideThread).toBe(true);
  });

  it('에이전트가 여럿이면 터미널 탭은 누구 것인지 먼저 묻는다 — 대신 골라 턴을 띄우지 않는다', () => {
    render(<Pane agents={['bot', 'ann']} />);
    fireEvent.click(tab('terminal'));
    expect(terminal.target).toBeNull();
    fireEvent.click(screen.getByText('@ann'));
    expect(terminal.target?.agentAccountId).toBe('ann');
    expect(screen.getByTestId('terminal-panel')).toBeTruthy();
  });

  it('열 것이 없는 탭은 눌리지 않고, 미리보기 탭은 최근 것을 연다', () => {
    const { unmount } = render(<Pane agents={[]} />);
    expect([tab('terminal').disabled, tab('preview').disabled]).toEqual([true, true]);
    unmount();
    render(<Pane latest={page} />);
    fireEvent.click(tab('preview'));
    expect(preview.attachment?.id).toBe('p1');
    expect(preview.from).toBe('thread');
  });

  it('좁아서 대화를 덮으면 포커스가 옆 칸으로 가고, Esc·✕로 닫으면 연 버튼으로 돌아온다', () => {
    render(<Pane width={780} />);
    const side = screen.getByTestId('thread-side');
    const button = screen.getByTestId('plan-button');
    for (const close of [() => fireEvent.keyDown(document.activeElement!, { key: 'Escape' }), () => fireEvent.click(screen.getByTestId('thread-side-close'))]) {
      button.focus();
      fireEvent.click(button);
      expect(side.contains(document.activeElement)).toBe(true);
      close();
      expect(isShown()).toBe(false);
      expect(document.activeElement).toBe(button);
    }
    // WebKit 은 마우스로 누른 버튼에 포커스를 주지 않는다 — 그래도 버튼으로 돌아온다.
    button.blur();
    fireEvent.click(button);
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(document.activeElement).toBe(button);
  });

  it('덮는 터미널은 누구 것인지 고르는 동안과 탭 줄에서 Esc 로 닫히고, 터미널 안의 Esc 는 터미널이 갖는다', () => {
    render(<Pane width={780} agents={['bot', 'ann']} />);
    fireEvent.click(screen.getByTestId('plan-button'));
    fireEvent.click(tab('terminal'));
    fireEvent.keyDown(tab('terminal'), { key: 'Escape' });
    expect(isShown()).toBe(false);
    act(() => terminal.open({ agentAccountId: 'bot', channelId: 'c1', threadRootId: 'r1' }));
    fireEvent.keyDown(screen.getByTestId('terminal-host'), { key: 'Escape' });
    expect(terminal.target).not.toBeNull();
    fireEvent.keyDown(tab('terminal'), { key: 'Escape' });
    expect(terminal.target).toBeNull();
    expect(isShown()).toBe(false);
  });

  it('곁에 서는 옆 칸은 포커스를 가져가지 않는다', () => {
    render(<Pane />);
    expect(isShown()).toBe(true);
    expect(document.activeElement).toBe(document.body);
  });

  describe('세로 선을 끌어 폭을 바꾼다', () => {
    const sep = () => screen.getByRole('separator');
    const width = () => screen.getByTestId('thread-side').style.width;
    const drag = (from: number, to: number) => {
      fireEvent.mouseDown(sep(), { clientX: from });
      fireEvent.mouseMove(document, { clientX: to });
      fireEvent.mouseUp(document);
    };

    it.each(['plan', 'terminal', 'preview'])('%s 탭에서 끌리고, 손을 떼면 멈춘다', (which) => {
      render(<Pane latest={page} />);
      fireEvent.click(tab(which));
      expect(selected()).toBe(which);
      expect(width()).toBe('380px');
      // 한 번 누른 채 여러 번 움직여도 끊기지 않는다.
      fireEvent.mouseDown(sep(), { clientX: 800 });
      fireEvent.mouseMove(document, { clientX: 760 });
      fireEvent.mouseMove(document, { clientX: 700 });
      expect(width()).toBe('480px');
      fireEvent.mouseUp(document);
      fireEvent.mouseMove(document, { clientX: 600 });
      expect(width()).toBe('480px');
      expect(document.body.dataset.paneDragging).toBeUndefined();
    });

    it('탭을 바꾸거나 다시 열어도 끈 폭 그대로다', () => {
      const first = render(<Pane latest={page} />);
      drag(800, 700);
      fireEvent.click(tab('preview'));
      expect(width()).toBe('480px');
      first.unmount();
      render(<Pane />);
      expect(width()).toBe('480px');
    });

    it('최소 폭 아래로 줄지 않고, 대화에 최소 폭을 남긴다', () => {
      render(<Pane width={1200} />);
      drag(800, 4000);
      expect(width()).toBe('320px');
      drag(800, -4000);
      expect(width()).toBe('800px');
    });

    it('저장한 폭보다 자리가 좁으면 줄어서 서고, 거기서 바로 끌린다', () => {
      localStorage.setItem('harkroom.threadSideWidth', '900');
      render(<Pane width={1000} />);
      expect(width()).toBe('600px');
      drag(400, 410);
      expect(width()).toBe('590px');
    });

    it('대화를 덮을 때는 나눌 선이 없어 손잡이도 없다', () => {
      render(<Pane width={780} />);
      fireEvent.click(screen.getByTestId('plan-button'));
      expect(isShown()).toBe(true);
      expect(screen.queryByRole('separator')).toBeNull();
    });
  });
});

// Task 16 — 워크스페이스 기본값은 에이전트 목록에서 여는 별도 화면이다(설정 10판에서 목차 줄을 뺐다).
//
// identity 문서 원칙 04: **개별 에이전트의 설정이 아니다.** 한 에이전트를 고치는 화면 안에
// 워크스페이스 전체에 걸리는 값이 앉아 있으면 지금 무엇을 고치고 있는지가 화면에서 사라진다
// ("이 화면 위계 혼란의 대부분이 여기서 나온다").
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import type { AgentDefaults } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { AgentDefaultsSettings } from '../src/components/settings/AgentDefaultsSettings';
import { SETTINGS_GROUPS, isSectionId, navSectionOf } from '../src/components/settings/sections';
import { acc } from './helpers/fakeApi';

const fakeController = () => {
  const c = {
    agentDefaults: vi.fn(async (): Promise<AgentDefaults> => (
      { harness: 'claude-code', model: 'sonnet-x', effort: 'high' }
    )),
    updateAgentDefaults: vi.fn(async (patch: Partial<AgentDefaults>): Promise<AgentDefaults> => (
      { harness: 'claude-code', model: null, effort: null, ...patch }
    )),
  };
  setController(c as unknown as Controller);
  return c;
};

const asAdmin = (isAdmin = true) => {
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'alice', 'human', isAdmin) });
};

// **언어를 고정한다.** 이 파일이 재는 것은 화면이 무엇을 보내고 무엇을 막는가이지
// 문구의 언어가 아니다 — 언어를 재는 자리는 `i18n.test.tsx` 하나이고, 두 곳에서 재면
// 문구를 고칠 때 한쪽만 고쳐진다.
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  asAdmin();
});
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
});

describe('새 에이전트 기본값 — 목차에 없고 에이전트 목록에서 연다', () => {
  it('목차에 줄이 없지만 옛 id 는 이 화면으로 열리고, 켜지는 줄은 「에이전트」다', () => {
    expect(SETTINGS_GROUPS.flatMap((g) => g.items.map((i) => i.id))).not.toContain('agent-defaults');
    expect(isSectionId('agent-defaults')).toBe(true);
    expect(navSectionOf('agent-defaults')).toBe('agents');
    // 객체에 원래 있는 이름이 화면으로 새지 않는다.
    expect(isSectionId('toString')).toBe(false);
  });
});

describe('AgentDefaultsSettings', () => {
  const openModels = async () => { fireEvent.click(await screen.findByTestId('default-model-open')); };

  it('서버가 준 값을 보이고, 하네스 칸은 없다', async () => {
    fakeController();
    render(<AgentDefaultsSettings />);
    expect((await screen.findByTestId('default-model-open')).textContent).toContain('sonnet-x (Claude)');
    expect((screen.getByLabelText('생각 깊이') as HTMLSelectElement).value).toBe('high');
    expect(document.body.textContent).not.toMatch(/harness|하네스|claude-code|codex/i);
  });

  /** 모델만 저장하면 새 에이전트가 다른 서비스의 모델 이름을 들고 일을 시작하지 못한다. */
  it('직접 적은 모델은 고른 서비스와 한 번에 저장한다', async () => {
    const c = fakeController();
    render(<AgentDefaultsSettings />);
    await openModels();
    fireEvent.change(screen.getByLabelText('모델 이름 직접 적기'), { target: { value: ' gpt-x ' } });
    fireEvent.change(screen.getByLabelText('어느 서비스의 모델인가'), { target: { value: 'codex' } });
    fireEvent.click(screen.getByRole('button', { name: '이 이름으로 정하기' }));
    await waitFor(() => expect(c.updateAgentDefaults).toHaveBeenCalledWith({ harness: 'codex', model: 'gpt-x' }));
    expect(await screen.findByText('✓ 저장됨')).toBeTruthy();
    expect(screen.queryByTestId('default-model-panel')).toBeNull();
    expect(screen.getByTestId('default-model-open').textContent).toContain('gpt-x (ChatGPT)');
  });

  it('「기본값」은 명시적 null 을 보낸다 — 키를 빼면 서버가 손대지 않는다', async () => {
    const c = fakeController();
    render(<AgentDefaultsSettings />);
    await openModels();
    fireEvent.click(screen.getByRole('button', { name: /그때 쓰는 AI 연결이 정한 모델/ }));
    await waitFor(() => expect(c.updateAgentDefaults).toHaveBeenCalledWith({ harness: 'claude-code', model: null }));
  });

  it('생각 깊이만 바꾸면 모델·하네스를 건드리지 않는다', async () => {
    const c = fakeController();
    render(<AgentDefaultsSettings />);
    fireEvent.change(await screen.findByLabelText('생각 깊이'), { target: { value: 'low' } });
    await waitFor(() => expect(c.updateAgentDefaults).toHaveBeenCalledWith({ effort: 'low' }));
  });

  it('저장이 실패하면 고른 척하지 않는다', async () => {
    const c = fakeController();
    c.updateAgentDefaults.mockRejectedValue(new Error('boom'));
    render(<AgentDefaultsSettings />);
    await openModels();
    fireEvent.click(screen.getByRole('button', { name: /그때 쓰는 AI 연결이 정한 모델/ }));
    expect(await screen.findByText(/기본값을 저장하지 못했다/)).toBeTruthy();
    expect(screen.getByTestId('default-model-open').textContent).toContain('sonnet-x');
  });

  /** 모델 목록이 길면 페이지 맨 아래는 화면 밖이다 — 실패는 누른 칸 안에 서고 그리로 옮겨 간다. */
  it('모델 저장이 실패하면 펼친 칸 맨 위에 한 번만 말하고 그리로 옮긴다', async () => {
    const scrolled: Element[] = [];
    Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this); };
    try {
      const c = fakeController();
      c.updateAgentDefaults.mockRejectedValue(new Error('boom'));
      render(<AgentDefaultsSettings />);
      await openModels();
      const pick = () => fireEvent.click(screen.getByRole('button', { name: /그때 쓰는 AI 연결이 정한 모델/ }));
      pick();
      const alert = await screen.findByRole('alert');
      expect(screen.getByTestId('default-model-panel').firstElementChild!.contains(alert)).toBe(true);
      await waitFor(() => expect(scrolled).toHaveLength(1));
      expect(scrolled[0]!.contains(alert)).toBe(true);
      // 다시 눌러 또 실패해도 다시 보인다.
      pick();
      await waitFor(() => expect(scrolled).toHaveLength(2));
      // 칸을 접으면 실패는 원래 자리에 남는다.
      fireEvent.click(screen.getByTestId('default-model-open'));
      expect(screen.queryByTestId('default-model-panel')).toBeNull();
      expect(screen.getAllByRole('alert')).toHaveLength(1);
    } finally { delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView; }
  });

  it('생각 깊이 저장이 실패하면 펼친 모델 칸이 아니라 아래에 말한다', async () => {
    const c = fakeController();
    c.updateAgentDefaults.mockRejectedValue(new Error('boom'));
    render(<AgentDefaultsSettings />);
    await openModels();
    fireEvent.change(screen.getByLabelText('생각 깊이'), { target: { value: 'low' } });
    const alert = await screen.findByRole('alert');
    expect(screen.getByTestId('default-model-panel').contains(alert)).toBe(false);
  });

  it('이 기기가 알려 준 목록에서 고르면 그 서비스와 함께 저장한다', async () => {
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      invoke: vi.fn(async (cmd: string) => (cmd === 'operator_agents_list'
        ? { communities: [{ baseUrl: 'https://c.example.com', registered: true, operatorId: 'op-1', agents: {} }] } : {})),
    });
    try {
      const c = fakeController();
      const operatorCapabilities = vi.fn(async () => ({ agentIds: [], harnesses: {
        'claude-code': { installed: true, loggedIn: true, models: [{ id: 'sonnet-x', label: 'Sonnet X' }] },
        codex: { installed: true, loggedIn: true, models: [{ id: 'gpt-x' }] },
      } }));
      setController({ ...c, api: { baseUrl: 'https://c.example.com' }, operatorCapabilities } as unknown as Controller);
      render(<AgentDefaultsSettings />);
      await openModels();
      const chatgpt = await screen.findByRole('group', { name: 'ChatGPT' });
      expect(operatorCapabilities).toHaveBeenCalledWith('op-1');
      expect(screen.queryByTestId('default-model-unread')).toBeNull();
      expect(screen.getByRole('button', { name: /Sonnet X/ }).getAttribute('aria-pressed')).toBe('true');
      fireEvent.click(chatgpt.querySelector('button')!);
      await waitFor(() => expect(c.updateAgentDefaults).toHaveBeenCalledWith({ harness: 'codex', model: 'gpt-x' }));
    } finally { vi.unstubAllGlobals(); }
  });

  it('이 기기에서 목록을 못 읽으면 그렇게 말하고 직접 적기는 남는다', async () => {
    fakeController();
    render(<AgentDefaultsSettings />);
    await openModels();
    expect(await screen.findByTestId('default-model-unread')).toBeTruthy();
    expect(screen.getByLabelText('모델 이름 직접 적기')).toBeTruthy();
  });

  it('지금 안 쓰는 서비스는 고르기에 없고, 켠 서버에는 있다', async () => {
    fakeController();
    const services = () => [...(screen.getByLabelText('어느 서비스의 모델인가') as HTMLSelectElement).options].map((o) => o.text);
    const first = render(<AgentDefaultsSettings />);
    await openModels();
    expect(services()).toEqual(['Claude', 'ChatGPT']);
    first.unmount();
    useAppStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
    render(<AgentDefaultsSettings />);
    await openModels();
    expect(services()).toEqual(['Claude', 'ChatGPT', 'opencode', 'kilo', 'pi', 'omp', 'Grok']);
  });

  it('조회가 실패하면 오류를 보인다', async () => {
    const c = fakeController();
    c.agentDefaults.mockRejectedValue(new Error('boom'));
    render(<AgentDefaultsSettings />);
    expect((await screen.findByRole('alert')).textContent).toContain('기본값을 불러오지 못했다');
  });

  it('admin 이 아니면 폼이 없다 — 권한 없음은 오류가 아니다', async () => {
    asAdmin(false);
    const c = fakeController();
    render(<AgentDefaultsSettings />);

    expect(await screen.findByText(/관리자만 보고 바꿀 수 있다/)).toBeTruthy();
    expect(screen.queryByTestId('default-model-open')).toBeNull();
    // 403 이 날 것을 알면서 부르지 않는다 — 붉은 글이 아무 잘못 없이 뜬다.
    expect(c.agentDefaults).not.toHaveBeenCalled();
    expect(screen.queryByRole('alert')).toBeNull();
  });
});

/**
 * 멘션 연쇄 상한 칸은 없다 — 홉 수로 에이전트 부름을 막던 검사를 서버에서 걷었다. 칸이 남으면 듣지 않는 값을 고치게 된다.
 */
describe('AgentDefaultsSettings — 멘션 연쇄 상한 칸은 없다', () => {
  it('admin 에게도 상한 칸·제목이 서지 않는다', async () => {
    fakeController();
    render(<AgentDefaultsSettings />);
    expect(await screen.findByTestId('default-model-open')).toBeTruthy();
    expect(screen.queryByText('멘션 연쇄 상한')).toBeNull();
    expect(screen.queryByLabelText('에이전트끼리 이어 부를 수 있는 홉 수')).toBeNull();
  });
});

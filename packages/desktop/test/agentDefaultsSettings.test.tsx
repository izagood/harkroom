// Task 16 — 워크스페이스 기본값을 설정 목차의 별도 항목으로 분리한다.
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
import { SETTINGS_GROUPS } from '../src/components/settings/sections';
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

describe('Agent defaults — 목차의 별도 항목이다', () => {
  it('설정 목차에서 Agents·공통 지시문 다음이다', () => {
    const app = SETTINGS_GROUPS.find((g) => g.id === 'agents')!;
    const ids = app.items.map((i) => i.id);
    expect(ids).toContain('agent-defaults');
    // 개별 → 이미 있는 에이전트가 함께 받는 글 → 새로 만들 때만 쓰는 값 순서다.
    expect(ids.slice(0, 3)).toEqual(['agents', 'shared-instructions', 'agent-defaults']);
  });
});

describe('AgentDefaultsSettings', () => {
  it('서버가 준 값으로 폼을 채운다', async () => {
    fakeController();
    render(<AgentDefaultsSettings />);
    expect((await screen.findByLabelText('기본 model') as HTMLInputElement).value).toBe('sonnet-x');
    expect((screen.getByLabelText('기본 effort') as HTMLSelectElement).value).toBe('high');
  });

  /**
   * **이 계약이 이 화면의 실질이다**(#171). `AgentsSettings` 에서 옮겨 온 회귀선이다.
   */
  it('지금 안 쓰는 하네스는 선택지에 없다 — 이미 기본값이면 「꺼짐」으로 남는다', async () => {
    const c = fakeController();
    const labelsOf = () => [...screen.getByRole('radiogroup', { name: '기본 harness' }).querySelectorAll('[role="radio"]')]
      .map((b) => b.textContent);
    const first = render(<AgentDefaultsSettings />);
    await screen.findByLabelText('기본 model');
    expect(labelsOf()).toEqual(['claude-code', 'codex']);
    first.unmount();

    c.agentDefaults.mockResolvedValue({ harness: 'pi', model: null, effort: null });
    render(<AgentDefaultsSettings />);
    await screen.findByLabelText('기본 model');
    expect(labelsOf()).toEqual(['claude-code', 'codex', 'pi (꺼짐)']);
  });

  it('플래그를 켠 서버면 기본 하네스 선택지는 러너가 돌릴 수 있는 전부다 — 따로 적은 목록이 뒤처지지 않는다', async () => {
    useAppStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
    fakeController();
    render(<AgentDefaultsSettings />);
    await screen.findByLabelText('기본 model');
    const group = screen.getByRole('radiogroup', { name: '기본 harness' });
    const labels = [...group.querySelectorAll('[role="radio"]')].map((b) => b.textContent);
    expect(labels).toEqual(['claude-code', 'codex', 'opencode', 'kilo', 'pi', 'omp']);
  });

  it('기본 model 을 비우면 명시적 null 을 보낸다 — 키를 빼면 서버가 손대지 않는다', async () => {
    const c = fakeController();
    render(<AgentDefaultsSettings />);

    // 저장 버튼이 없다(UX ⑤) — 모델 칸은 **떠날 때** 저장한다.
    const model = await screen.findByLabelText('기본 model');
    fireEvent.change(model, { target: { value: '' } });
    fireEvent.blur(model);

    await waitFor(() => expect(c.updateAgentDefaults).toHaveBeenCalled());
    const patch = c.updateAgentDefaults.mock.calls[0]![0];
    // undefined 로 보내면 JSON.stringify 가 키를 통째로 버려 '손대지 않음'이 된다.
    expect(patch.model).toBeNull();
    expect('model' in patch).toBe(true);
  });

  /**
   * **바꾸면 바로 저장하고, 저장했다고 말한다**(UX ⑤ M1). 저장 버튼이 없으니 "들어갔나" 를
   * 말할 자리는 상태 줄 하나다. 하네스는 고르는 순간 저장된다 — opencode 도 고를 수 있다.
   */
  it('하네스를 고르면 바로 저장하고 저장됐다고 말한다 — 켠 서버에는 opencode 도 있다', async () => {
    useAppStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
    const c = fakeController();
    render(<AgentDefaultsSettings />);
    fireEvent.click(await screen.findByRole('radio', { name: 'opencode' }));
    await waitFor(() => expect(c.updateAgentDefaults).toHaveBeenCalled());
    expect(c.updateAgentDefaults.mock.calls[0]![0].harness).toBe('opencode');
    expect(await screen.findByText('✓ 저장됨')).toBeTruthy();
    expect(screen.queryByRole('button', { name: '기본값 저장' })).toBeNull();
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

    expect(await screen.findByText(/admin 뿐이다/)).toBeTruthy();
    expect(screen.queryByLabelText('기본 harness')).toBeNull();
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
    expect(await screen.findByRole('radiogroup', { name: '기본 harness' })).toBeTruthy();
    expect(screen.queryByText('멘션 연쇄 상한')).toBeNull();
    expect(screen.queryByLabelText('에이전트끼리 이어 부를 수 있는 홉 수')).toBeNull();
  });
});

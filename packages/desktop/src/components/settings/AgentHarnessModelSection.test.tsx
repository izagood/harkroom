import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AgentView } from '@harkroom/shared';
import { AgentHarnessModelSection } from './AgentHarnessModelSection';
import { setController, type Controller } from '../../state/controller';
import { ApiError, type AgentHarnessModels } from '../../lib/api';
import { usePrefsStore } from '../../state/prefsStore';

/**
 * H8 — 「하네스별 기본 모델」. 지키는 것:
 * 1) 읽기가 실패하면(옛 서버·권한 없음 404) **아무것도 그리지 않고**, 저장도 부르지 않는다.
 * 2) 집합이 기본 하네스 하나뿐이면 그리지 않는다(고칠 줄이 없다).
 * 3) 기본 하네스 줄은 고르는 칸이 없다(위 모델 칸이 그 줄) — 지금 값만 보이고, 저장은 다른 하네스 줄만 부른다.
 * 4) 고친 것이 없으면 저장 단추는 꺼져 있다. 비우면 null(하네스 기본)로 보낸다.
 */
beforeEach(() => { usePrefsStore.getState().setLocale('ko'); });
afterEach(() => { cleanup(); setController(null); usePrefsStore.getState().setLocale('system'); });

const AGENT = { id: 'ag', harness: 'claude-code' } as unknown as AgentView;
const CAPS = { codex: { models: [{ id: 'gpt-5', efforts: ['low', 'high'] }, { id: 'gpt-5-mini' }] } } as never;

function mount(read: AgentHarnessModels | Error) {
  const agentHarnessModels = vi.fn(async () => { if (read instanceof Error) throw read; return read; });
  const setAgentHarnessModel = vi.fn(async (_id: string, harness: string, model: string | null, effort: string | null) =>
    ({ harness, model, effort }));
  setController({ agentHarnessModels, setAgentHarnessModel } as unknown as Controller);
  render(<AgentHarnessModelSection agent={AGENT} caps={CAPS} />);
  return { agentHarnessModels, setAgentHarnessModel };
}

describe('AgentHarnessModelSection', () => {
  it('renders nothing when the read fails (old server)', async () => {
    const { agentHarnessModels, setAgentHarnessModel } = mount(new ApiError(404, 'not_found', 'not found'));
    await waitFor(() => expect(agentHarnessModels).toHaveBeenCalledWith('ag'));
    await Promise.resolve();
    expect(screen.queryByTestId('agent-harness-models')).toBeNull();
    expect(setAgentHarnessModel).not.toHaveBeenCalled();
  });

  it('renders nothing when only the default harness is in the set', async () => {
    const { agentHarnessModels } = mount({ primary: 'claude-code', harnesses: [{ harness: 'claude-code', model: null, effort: null }] });
    await waitFor(() => expect(agentHarnessModels).toHaveBeenCalled());
    await Promise.resolve();
    expect(screen.queryByTestId('agent-harness-models')).toBeNull();
  });

  it('keeps the default harness line read-only and saves another harness line', async () => {
    const { setAgentHarnessModel } = mount({
      primary: 'claude-code',
      harnesses: [{ harness: 'claude-code', model: null, effort: null }, { harness: 'codex', model: null, effort: null }],
    });
    await screen.findByTestId('agent-harness-models');
    const primaryLine = screen.getByTestId('harness-model-primary').textContent ?? '';
    expect(primaryLine).toContain('claude-code');
    // designer block 2 — 다른 탭 칸을 가리키지 않고 지금 값을 보인다(비면 「하네스 기본」).
    // designer m1 — 둘 다 비면 「하네스 기본」을 한 번만.
    expect(primaryLine).toContain('하네스 기본 — 위에서 바꾼다');
    expect(primaryLine).not.toContain('하네스 기본 · 하네스 기본');
    // designer m3 — 칩 앞 숨은 글로 「기본 하네스」를 읽힌다.
    expect(screen.getByTestId('harness-model-primary').querySelector('.sr-only')?.textContent).toBe('기본 하네스');
    expect(screen.queryByTestId('harness-model-save-claude-code')).toBeNull();
    // designer n2 — 줄마다 고르개 이름이 하네스를 말한다.
    expect(screen.getByLabelText('codex 기본 모델')).toBeTruthy();
    const save = screen.getByTestId('harness-model-save-codex') as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText('codex 기본 effort'), { target: { value: 'high' } });
    expect(save.disabled).toBe(false);
    fireEvent.click(save);
    await waitFor(() => expect(setAgentHarnessModel).toHaveBeenCalledWith('ag', 'codex', null, 'high'));
    await waitFor(() => expect(save.disabled).toBe(true));
    // designer n3 — 저장되면 「저장됨」이 보인다.
    expect((await screen.findByTestId('harness-model-saved-codex')).textContent).toBe('저장됨');
  });

  it('shows the saved model and effort on the default harness line', async () => {
    const agentHarnessModels = vi.fn(async () => ({
      primary: 'claude-code',
      harnesses: [{ harness: 'claude-code', model: null, effort: null }, { harness: 'codex', model: null, effort: null }],
    }));
    setController({ agentHarnessModels, setAgentHarnessModel: vi.fn() } as unknown as Controller);
    render(<AgentHarnessModelSection agent={{ ...AGENT, model: 'opus', effort: 'high' } as AgentView} caps={CAPS} />);
    await screen.findByTestId('agent-harness-models');
    expect(screen.getByTestId('harness-model-primary').textContent).toContain('opus · high — 위에서 바꾼다');
  });

  it('locks the model picker while the section is disabled', async () => {
    const agentHarnessModels = vi.fn(async () => ({
      primary: 'claude-code',
      harnesses: [{ harness: 'claude-code', model: null, effort: null }, { harness: 'codex', model: null, effort: null }],
    }));
    setController({ agentHarnessModels, setAgentHarnessModel: vi.fn() } as unknown as Controller);
    render(<AgentHarnessModelSection agent={AGENT} caps={CAPS} disabled />);
    await screen.findByTestId('agent-harness-models');
    expect((screen.getByLabelText('codex 기본 모델') as HTMLSelectElement).disabled).toBe(true);
  });

  it('shows the save error inline', async () => {
    const { setAgentHarnessModel } = mount({
      primary: 'claude-code',
      harnesses: [{ harness: 'claude-code', model: null, effort: null }, { harness: 'codex', model: 'gpt-5', effort: null }],
    });
    setAgentHarnessModel.mockRejectedValueOnce(new ApiError(400, 'model_not_offered', 'nope'));
    await screen.findByTestId('agent-harness-models');
    fireEvent.change(screen.getByLabelText('codex 기본 effort'), { target: { value: 'low' } });
    fireEvent.click(screen.getByTestId('harness-model-save-codex'));
    expect((await screen.findByRole('alert')).textContent).toContain('저장하지 못했다');
  });

  it('shows the unsaved draft of the fields above on the default line (designer m2)', async () => {
    const agentHarnessModels = vi.fn(async () => ({
      primary: 'claude-code',
      harnesses: [{ harness: 'claude-code', model: null, effort: null }, { harness: 'codex', model: null, effort: null }],
    }));
    setController({ agentHarnessModels, setAgentHarnessModel: vi.fn() } as unknown as Controller);
    render(<AgentHarnessModelSection agent={{ ...AGENT, model: 'opus', effort: 'high' } as AgentView} caps={CAPS}
      draft={{ harness: 'claude-code', model: 'sonnet', effort: null }} />);
    await screen.findByTestId('agent-harness-models');
    const line = screen.getByTestId('harness-model-primary').textContent ?? '';
    expect(line).toContain('sonnet · 하네스 기본 — 위에서 바꾼다');
    expect(line).not.toContain('opus');
  });
});

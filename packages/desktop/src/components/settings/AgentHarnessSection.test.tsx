import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AgentView } from '@harkroom/shared';
import { AgentHarnessSection } from './AgentHarnessSection';
import { setController, type Controller } from '../../state/controller';
import { ApiError } from '../../lib/api';
import { usePrefsStore } from '../../state/prefsStore';

/**
 * X5a — 「더 돌릴 수 있는 하네스」. 지키는 것:
 * 1) 읽기가 실패하면(옛 서버 404) **아무것도 그리지 않고**, 저장도 부르지 않는다.
 * 2) 첫 하네스는 고를 수 없다(체크 칸 없음) — 저장 본문의 첫 칸은 언제나 서버가 준 첫 하네스다.
 * 3) 고친 것이 없으면 저장 단추는 꺼져 있다.
 */
beforeEach(() => { usePrefsStore.getState().setLocale('ko'); });
afterEach(() => { cleanup(); setController(null); usePrefsStore.getState().setLocale('system'); });

const AGENT = { id: 'ag', harness: 'claude-code' } as unknown as AgentView;

function mount(read: string[] | Error) {
  const agentHarnesses = vi.fn(async () => { if (read instanceof Error) throw read; return read; });
  const setAgentHarnesses = vi.fn(async (_id: string, l: string[]) => l);
  setController({ agentHarnesses, setAgentHarnesses } as unknown as Controller);
  render(<AgentHarnessSection agent={AGENT} />);
  return { agentHarnesses, setAgentHarnesses };
}

describe('AgentHarnessSection', () => {
  it('renders nothing when the read fails (old server)', async () => {
    const { agentHarnesses, setAgentHarnesses } = mount(new ApiError(404, 'not_found', 'not found'));
    await waitFor(() => expect(agentHarnesses).toHaveBeenCalledWith('ag'));
    await Promise.resolve();
    expect(screen.queryByTestId('agent-harness-set')).toBeNull();
    expect(setAgentHarnesses).not.toHaveBeenCalled();
  });

  it('keeps the first harness fixed and saves the rest after it', async () => {
    const { setAgentHarnesses } = mount(['claude-code', 'codex']);
    await screen.findByTestId('agent-harness-set');
    expect(screen.queryByLabelText('claude-code 로도 돌리기')).toBeNull();
    const save = screen.getByTestId('harness-set-save') as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    expect((screen.getByLabelText('codex 로도 돌리기') as HTMLInputElement).checked).toBe(true);

    fireEvent.click(screen.getByLabelText('opencode 로도 돌리기'));
    fireEvent.click(screen.getByLabelText('codex 로도 돌리기'));
    expect(save.disabled).toBe(false);
    fireEvent.click(save);
    await waitFor(() => expect(setAgentHarnesses).toHaveBeenCalledWith('ag', ['claude-code', 'opencode']));
    await waitFor(() => expect(save.disabled).toBe(true));
  });
});

/** 연결마다 모델 고르기 — 연결 줄 · 키 등록 · 스레드 고르개 · 옛 서버. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

import { AgentModelChip } from '../src/components/AgentModelChip';
import { LineModelRow } from '../src/components/settings/LineModel';
import { AddKeyPanel } from '../src/components/settings/ConnectionKeys';
import { ApiClient, ApiError, type ExecCredentialRow, type ThreadCredentialOption } from '../src/lib/api';
import * as operatorLocal from '../src/lib/operatorLocal';
import type { Controller } from '../src/state/controller';
import { setController } from '../src/state/controller';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import type { ModelValue } from '../src/lib/threadModels';
import { acc } from './helpers/fakeApi';

beforeEach(() => { usePrefsStore.setState({ locale: 'ko' } as never); });
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const row = (extra: Partial<ExecCredentialRow> = {}): ExecCredentialRow => ({
  id: 'k1', name: 'team key', kind: 'key', harnesses: ['claude-code'], keyLinkId: 'l1', operatorId: null, poolName: null, usable: true,
  model: null, effort: null, needsModel: false, ...extra,
});
const OPTIONS = { harness: 'claude-code' as const, model: 'opus', effort: null, models: [{ id: 'opus', efforts: ['low', 'high'] }, { id: 'sonnet' }] };

describe('연결 줄의 모델', () => {
  const setup = (r: ExecCredentialRow, over: Record<string, unknown> = {}, canEdit = true) => {
    const api = { execKeyModels: vi.fn(async () => ({ custom: true, models: ['glm-4.6'], fetchedAt: '2026-12-30T05:20:00Z', failed: null, failedAt: null })), setLineModel: vi.fn(async () => undefined), ...over };
    setController({ api } as unknown as Controller);
    const onSaved = vi.fn(async () => undefined);
    render(<LineModelRow agentId="a1" row={r} name="team key" harness="claude-code" options={OPTIONS} agentDefault="opus" canEdit={canEdit} onSaved={onSaved} />);
    return { api, onSaved };
  };

  it('모델을 골라야 하는 줄은 까닭을 적고, 저장을 눌러야 적는다', async () => {
    const { api, onSaved } = setup(row({ needsModel: true }));
    expect(screen.getByTestId('line-model-needs-k1').textContent).toContain('! 모델을 골라야 함');
    const select = await screen.findByLabelText('team key · 모델');
    await waitFor(() => expect((select as HTMLSelectElement).disabled).toBe(false));
    fireEvent.change(select, { target: { value: 'glm-4.6' } });
    expect(api.setLineModel).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('line-model-save-k1'));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(api.setLineModel).toHaveBeenCalledWith('a1', 'k1', 'glm-4.6', null);
  });

  it('비운 줄은 에이전트 기본이라고 적고, 거절되면 저장됐다고 하지 않는다', async () => {
    const { onSaved } = setup(row({ id: 'p1', kind: 'pool' }), { setLineModel: vi.fn(async () => { throw new ApiError(400, 'model_not_offered', 'x'); }) });
    const select = screen.getByLabelText('team key · 모델') as HTMLSelectElement;
    expect(select.selectedOptions[0]!.textContent).toBe('에이전트 기본 (opus)');
    fireEvent.change(select, { target: { value: 'sonnet' } });
    fireEvent.click(screen.getByTestId('line-model-save-p1'));
    expect((await screen.findByRole('alert')).textContent).toContain('이 연결에서 못 쓰는 모델이다');
    expect(onSaved).not.toHaveBeenCalled();
  });

  it('옮겨 온 빈 줄은 지금 도는 에이전트 기본으로 보이고, 골라야 하는 줄은 「모델을 고른다」다', async () => {
    setup(row());
    const label = async () => {
      const el = await screen.findByLabelText('team key · 모델') as HTMLSelectElement;
      await waitFor(() => expect(el.disabled).toBe(false));
      return el.selectedOptions[0]!.textContent;
    };
    expect(await label()).toBe('에이전트 기본 (opus)');
    // 다시 비워 저장하지는 못한다.
    fireEvent.change(screen.getByPlaceholderText('effort 기본'), { target: { value: 'high' } });
    expect((screen.getByTestId('line-model-save-k1') as HTMLButtonElement).disabled).toBe(true);
    cleanup();
    setup(row({ needsModel: true }));
    expect(await label()).toBe('모델을 고른다');
  });

  it('책임자가 아니면 고를 수 없고 지금 값만 보인다', () => {
    setup(row({ model: 'glm-4.6', effort: 'high' }), {}, false);
    expect(screen.getByTestId('line-model-k1').textContent).toBe('모델: glm-4.6 · high');
    expect(screen.queryByRole('combobox')).toBeNull();
  });
});

describe('키 등록', () => {
  const setup = (lineModels: boolean) => {
    const api = {
      execKeyImpactOfProvider: vi.fn(async () => [{ agentId: 'a1', has: false, newHarness: null, grantsToSuspend: 0, secretsToSuspend: 0, ...(lineModels && { lineModels }) }]),
      enterExecKey: vi.fn(async () => ({ id: 'k9', agents: [{ agentId: 'a1', already: false, newHarness: null, grantsSuspended: 0 }] })),
      saveExecKeyModels: vi.fn(async () => true), setLineModel: vi.fn(async (): Promise<void> => undefined),
    };
    setController({ api, operators: vi.fn(async () => []), listAgents: vi.fn(async () => []) } as unknown as Controller);
    useActiveStore.getState().set({ me: { ...acc('u1', 'hana'), isAdmin: true }, accounts: { u1: acc('u1', 'hana'), a1: acc('a1', 'planner') } } as never);
    const onAdded = vi.fn();
    render(<AddKeyPanel central onClose={() => {}} onUnsure={() => {}} onAdded={onAdded} />);
    fireEvent.click(screen.getByRole('radio', { name: '직접 정한 주소' }));
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'https://gw.example.com' } });
    fireEvent.change(screen.getByLabelText('키'), { target: { value: 'test-key-value-000' } });
    return { api, onAdded };
  };

  it('새 서버: 키에는 모델 칸이 없고, 고른 에이전트마다 모델이 있어야 넣는다', async () => {
    const fetched = vi.spyOn(operatorLocal, 'fetchKeyModels').mockResolvedValue({ models: ['glm-4.6', 'glm-4.5-air'] });
    const { api, onAdded } = setup(true);
    fireEvent.click(await screen.findByRole('checkbox', { name: /planner/ }));
    expect(screen.queryByLabelText('모델 (선택)')).toBeNull();
    expect((screen.getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(true);
    // 목록은 누를 때만 받는다.
    expect(fetched).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('key-models-fetch'));
    expect((screen.getByTestId('key-models-fetch') as HTMLButtonElement).disabled).toBe(true);
    await waitFor(() => expect(screen.getByTestId('key-models-state').textContent).toContain('모델 2개'));
    fireEvent.change(screen.getByLabelText('planner · 모델'), { target: { value: 'glm-4.6' } });
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(api.enterExecKey).toHaveBeenCalledWith({ baseUrl: 'https://gw.example.com', model: undefined, env: {} }, 'test-key-value-000', ['a1'], undefined);
    expect(api.saveExecKeyModels).toHaveBeenCalledWith('k9', 'https://gw.example.com', ['glm-4.6', 'glm-4.5-air']);
    expect(api.setLineModel).toHaveBeenCalledWith('a1', 'k9', 'glm-4.6', null);
    expect(onAdded.mock.calls[0]![0]).not.toHaveProperty('modelMissed');
  });

  it('목록을 못 받으면 까닭을 적고 직접 적을 수 있다. 모델을 못 적으면 그렇게 알린다', async () => {
    vi.spyOn(operatorLocal, 'fetchKeyModels').mockResolvedValue({ failed: 'unauthorized' });
    const { api, onAdded } = setup(true);
    api.setLineModel.mockRejectedValue(new ApiError(500, 'x', 'x'));
    fireEvent.click(await screen.findByRole('checkbox', { name: /planner/ }));
    fireEvent.click(screen.getByTestId('key-models-fetch'));
    await waitFor(() => expect(screen.getByTestId('key-models-state').textContent).toContain('키를 거절함 (401)'));
    fireEvent.change(screen.getByLabelText('planner · 모델'), { target: { value: 'glm-4.6' } });
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(onAdded.mock.calls[0]![0]).toMatchObject({ modelMissed: 'planner' });
  });

  it('옛 서버: 지금처럼 키에 모델을 적고 연결 줄을 부르지 않는다', async () => {
    const { api, onAdded } = setup(false);
    fireEvent.change(await screen.findByLabelText('모델 (선택)'), { target: { value: 'glm-4.6' } });
    fireEvent.click(screen.getByRole('checkbox', { name: /planner/ }));
    expect(screen.queryByTestId('key-models-fetch')).toBeNull();
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(api.enterExecKey).toHaveBeenCalledWith({ baseUrl: 'https://gw.example.com', model: 'glm-4.6', env: {} }, 'test-key-value-000', ['a1'], undefined);
    expect(api.setLineModel).not.toHaveBeenCalled();
  });
});

describe('스레드 고르개', () => {
  const NEW: ThreadCredentialOption[] = [
    { id: 'p1', name: 'main pool', kind: 'pool', isDefault: true, harness: 'claude-code', tier: 1, pickable: true, model: null, effort: null, needsModel: false, custom: false },
    { id: 'k1', name: 'team key', kind: 'key', isDefault: false, harness: 'claude-code', tier: 1, pickable: true, model: 'glm-4.6', effort: null, needsModel: false, custom: true },
    { id: 'k2', name: 'spare key', kind: 'key', isDefault: false, harness: 'claude-code', tier: 2, pickable: false },
  ];
  const open = async (options: ThreadCredentialOption[], connectionId: string | null = null, over: { value?: ModelValue; first?: string; onApply?: () => Promise<undefined> } = {}) => {
    setController({ api: { threadAgentCredentialOptions: vi.fn(async () => options), ...(over.first && { threadAgentCredentials: vi.fn(async () => [{ agentId: 'a1', credentialId: over.first }]) }), execKeyModels: vi.fn(async () => null) }, agentModelOptions: vi.fn(async () => OPTIONS) } as unknown as Controller);
    const onApply = vi.fn(over.onApply ?? (async () => undefined));
    render(<AgentModelChip agentId="a1" handle="coder" value={over.value ?? null} mode="thread" thread={{ channelId: 'c1', rootId: 'r1' }} connectionId={connectionId} onApply={onApply} onReset={vi.fn()} />);
    fireEvent.click(screen.getByTestId('model-chip-coder'));
    await screen.findByTestId('model-select');
    return onApply;
  };

  it('다른 연결의 모델을 고르면 그 연결을 싣고, 못 고르는 연결은 까닭만 적는다', async () => {
    const onApply = await open(NEW);
    fireEvent.click(await screen.findByTestId('model-connection-k1'));
    expect(screen.queryByTestId('model-connection-k2')).toBeNull();
    expect(screen.getByTestId('model-connection-owner-only').textContent).toContain('에이전트 책임자만');
    expect(screen.getByTestId('model-connection-first').textContent).toContain('먼저 쓴다');
    fireEvent.click(screen.getByTestId('model-apply'));
    await waitFor(() => expect(onApply).toHaveBeenCalledWith({ model: 'glm-4.6', effort: null, harness: null, credentialId: 'k1' }));
  });

  it('실패 카드가 가리킨 연결을 골라 둔 채 열고, 모델 없이는 적용하지 못한다', async () => {
    await open(NEW, 'p1');
    await waitFor(() => expect(screen.getByTestId('model-connection-p1').getAttribute('aria-checked')).toBe('true'));
    expect(screen.getByTestId('model-connection-p1').textContent).toContain('지금 연결');
    expect((screen.getByTestId('model-apply') as HTMLButtonElement).disabled).toBe(true);
  });

  const checked = (id: string) => screen.getByTestId(`model-connection-${id}`).getAttribute('aria-checked');

  it('먼저 쓸 연결을 안 정했으면 지금 연결(기본)을 골라 둔 채 열고, 그 연결에 저장한다', async () => {
    const onApply = await open(NEW);
    await waitFor(() => expect(checked('p1')).toBe('true'));
    fireEvent.change(screen.getByTestId('model-select'), { target: { value: 'sonnet' } });
    fireEvent.click(screen.getByTestId('model-apply'));
    await waitFor(() => expect(onApply).toHaveBeenCalledWith({ model: 'sonnet', effort: null, harness: null, credentialId: 'p1' }));
    expect(screen.queryByTestId('model-reset-keeps')).toBeNull();
  });

  it('연결을 모르는 옛 지정보다 연결의 모델을 보인다. 연결을 정하지 않으면 그 한계를 적는다', async () => {
    await open([{ ...NEW[0]!, model: 'opus' }], null, { value: { model: 'sonnet', effort: null } });
    await waitFor(() => expect(checked('p1')).toBe('true'));
    expect((screen.getByTestId('model-select') as HTMLSelectElement).value).toBe('opus');
    fireEvent.click(screen.getByTestId('model-connection-any'));
    expect((screen.getByTestId('model-select') as HTMLSelectElement).value).toBe('sonnet');
    expect(screen.getByTestId('model-connection-any-note').textContent).toContain('모델을 비운 연결에만 쓴다');
  });

  it('먼저 쓰는 연결이 있으면 되돌리기는 모델만이라고 적는다. 고를 수 없는 연결이어도 다른 연결을 지금 연결로 보이지 않는다', async () => {
    await open(NEW, null, { first: 'k1' });
    await waitFor(() => expect(checked('k1')).toBe('true'));
    expect(screen.getByTestId('model-reset').textContent).toBe('모델만 되돌리기');
    expect(screen.getByTestId('model-reset-keeps').textContent).toContain('team key 그대로다');
    cleanup();
    await open(NEW, null, { first: 'k2' });
    expect((await screen.findByTestId('model-reset-keeps')).textContent).toContain('spare key 그대로다');
    expect(checked('any')).toBe('true');
    expect(screen.getByTestId('model-connection-p1').textContent).not.toContain('지금 연결');
  });

  it('거절된 까닭은 고정된 단추 줄 안, 단추 위에 선다', async () => {
    await open(NEW, 'k1', { onApply: async () => { throw new ApiError(400, 'model_not_offered', 'x'); } });
    await waitFor(() => expect(checked('k1')).toBe('true'));
    fireEvent.click(screen.getByTestId('model-apply'));
    const alert = await screen.findByRole('alert');
    expect(screen.getByTestId('model-actions').contains(alert)).toBe(true);
    expect(alert.compareDocumentPosition(screen.getByTestId('model-apply')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('옛 서버면 연결 칸을 그리지 않는다', async () => {
    const onApply = await open([{ id: 'p1', name: 'main pool', kind: 'pool', isDefault: true }], 'p1');
    expect(screen.queryByTestId('model-connection-group')).toBeNull();
    fireEvent.click(screen.getByTestId('model-apply'));
    await waitFor(() => expect(onApply).toHaveBeenCalledWith({ model: null, effort: null, harness: null }));
  });

  it('옛 서버가 연결을 버리고 모델만 적으면 실패로 알린다', async () => {
    const client = new ApiClient('https://example.com');
    vi.spyOn(client as unknown as { req: () => Promise<unknown> }, 'req').mockResolvedValue({ row: { agentId: 'a1', model: 'glm-4.6' } });
    await expect(client.setThreadAgentModel('c1', 'r1', 'a1', 'glm-4.6', null, null, 'k1')).rejects.toMatchObject({ code: 'line_not_saved' });
  });
});

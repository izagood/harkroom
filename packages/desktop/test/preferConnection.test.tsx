/** 선호 연결 — 실제로 쓰는 순서 · 고르기와 저장 실패 · 기능이 꺼진 서버. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';

import { AgentExecCredentials } from '../src/components/settings/AgentExecCredentials';
import { ApiClient, ApiError, type CredentialPreferenceKind, type ExecCredentialRow, type ExecLinesView } from '../src/lib/api';
import { orderSteps } from '../src/lib/prefOrder';
import { Controller, setController } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { fakeApi } from './helpers/fakeApi';

describe('실제로 쓰는 순서', () => {
  const rows = new Map(Object.entries({ p1: 'pool', p2: 'pool', l1: 'local', k1: 'key', k2: 'key' }).map(([id, kind]) => [id, { kind: kind as ExecCredentialRow['kind'] }]));
  const shown = (groups: string[][], pref: CredentialPreferenceKind | null) => orderSteps(groups, rows, pref).map((s) => `${s.preferred ? '★' : ''}${s.ids.join('+')}`);

  it('선호한 종류를 단계 순서대로 먼저, 나머지를 그 뒤에 — 기기 로그인은 구독이다', () => {
    expect(shown([['p1', 'k1'], ['l1'], ['k2']], 'api_key')).toEqual(['★k1', '★k2', 'p1', 'l1']);
    expect(shown([['k1'], ['p1', 'l1']], 'subscription')).toEqual(['★p1+l1', 'k1']);
  });
  it('정하지 않았거나 그 종류가 없으면 단계 순서대로, 같은 단계에서는 구독 먼저', () => {
    expect(shown([['k1', 'p1'], ['p2']], null)).toEqual(['p1', 'k1', 'p2']);
    expect(shown([['p1'], ['p2']], 'api_key')).toEqual(['p1', 'p2']);
  });
});

describe('선호 연결 칸', () => {
  beforeEach(() => usePrefsStore.getState().setLocale('ko'));
  afterEach(() => { usePrefsStore.getState().setLocale('system'); cleanup(); setController(null as unknown as Controller); });

  type L = { kind: ExecCredentialRow['kind']; limited?: boolean };
  const setup = (tiers: Record<string, L>[], o: { pref?: CredentialPreferenceKind | null | 'off'; canEdit?: boolean; save?: () => Promise<void> } = {}) => {
    let kind = o.pref === 'off' ? null : o.pref ?? null;
    const all = tiers.flatMap((g) => Object.entries(g));
    const rows = all.map(([id, l], i): ExecCredentialRow => ({
      id, name: id, kind: l.kind, harnesses: ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, position: i, model: null, effort: null, needsModel: false }));
    const until = new Date(Date.now() + 3_600_000).toISOString();
    const save = vi.fn(async (_: string, next: CredentialPreferenceKind | null) => { await o.save?.(); kind = next; });
    const api = fakeApi({
      execCredentials: vi.fn(async () => rows), agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: rows, lineModels: true })),
      agentExecCredentialTierGroups: vi.fn(async () => tiers.map((g) => Object.keys(g))),
      agentCredentialPreference: vi.fn(async () => (o.pref === 'off' ? null : { kind })), setAgentCredentialPreference: save,
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({ configured: true, harness: 'claude-code', deviceGate: false, limits: true, devices: [],
        lines: all.map(([id, l], i) => ({ id, kind: l.kind, position: i, isDefault: i === 0, humanPins: 0, ...(l.limited ? { limit: { reason: 'quota', until } } : {}), devices: [{ operatorId: 'a', usable: true }] })) } as ExecLinesView)),
      operators: vi.fn(async () => [{ id: 'a', name: 'a', label: null, ownerAccountId: 'u1', online: true, lastSeenAt: null }] as unknown as OperatorView[]),
    } as never);
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit={o.canEdit ?? true} />);
    return { save };
  };
  const ready = () => screen.findByTestId('exec-credentials-tiers');
  const order = () => [...screen.getByTestId('prefer-connection-order').children].map((li) => li.textContent);
  const SUB_KEY: Record<string, L>[] = [{ main: { kind: 'pool' } }, { team: { kind: 'key' } }];

  it('고르면 저장하고, 순서·★·문구가 함께 바뀐다', async () => {
    const { save } = setup(SUB_KEY);
    await ready();
    expect(order()).toEqual(['1구독main', '→2API 키team']);
    expect(screen.queryByText(/먼저 씀/)).toBeNull();
    expect(screen.getByText(/한도가 차면 모델도/)).toBeTruthy();
    fireEvent.click(screen.getByRole('radio', { name: 'API 키' }));
    await waitFor(() => expect(order()).toEqual(['1★ API 키team', '→2구독main']));
    expect(save).toHaveBeenCalledWith('a1', 'api_key');
    expect(screen.getByRole('radio', { name: /API 키/ }).getAttribute('aria-checked')).toBe('true');
    expect(screen.getByTestId('exec-credential-preferred-team').textContent).toBe('★ 먼저 씀');
    expect(screen.queryByTestId('exec-credential-preferred-main')).toBeNull();
    expect(screen.queryByText(/한도가 차면 모델도/)).toBeNull();
    expect(screen.getByTestId('line-model-cost').textContent).toContain('1단계가 아니면 먼저 쓰는 연결이라도 바꿀 수 없다');
  });

  it('선호가 있으면 「지금 쓰는」 알림은 단계가 아니라 순서로 말한다', async () => {
    setup(SUB_KEY, { pref: 'api_key' });
    await ready();
    // 2단계의 키를 먼저 쓰는 것이 정상이다 — 넘어갔다고 하지 않는다.
    expect(screen.queryByTestId('exec-tier-notice')).toBeNull();
    cleanup();
    setup([{ main: { kind: 'pool' } }, { team: { kind: 'key', limited: true } }], { pref: 'api_key' });
    await ready();
    expect(screen.getByTestId('exec-tier-notice').textContent).toContain('지금은 「실제로 쓰는 순서」의 2번을 쓴다 · 연결 「main」1번 연결이 모두 한도를 다 썼다.');
    expect(screen.queryByText(/지금 쓰는 단계/)).toBeNull();
  });

  it('고른 종류의 연결이 없으면 주황 칸이 말하고, [API 키 추가]가 넣는 칸을 연다', async () => {
    setup([{ main: { kind: 'pool' } }], { pref: 'api_key' });
    await ready();
    expect(screen.getByTestId('prefer-connection-missing').textContent).toContain('! 이 에이전트에 허용된 API 키가 없다지금은 「쓰는 차례」대로 구독으로 일한다.');
    expect(order()).toEqual(['1구독main']);
    expect(screen.queryByText(/선호한 API 키를 먼저 쓴다/)).toBeNull();
    fireEvent.click(screen.getByTestId('prefer-connection-add-key'));
    expect(screen.queryByTestId('exec-key-add-open')).toBeNull();
  });

  it('저장하지 못하면 값은 그대로고 고르는 칸 아래에 까닭과 [다시 시도]가 선다', async () => {
    let fail = true;
    const { save } = setup(SUB_KEY, { save: async () => { if (fail) throw new ApiError(500, 'x', 'x'); } });
    await ready();
    fireEvent.click(screen.getByRole('radio', { name: 'API 키' }));
    const note = await screen.findByTestId('prefer-connection-failed');
    expect(note.textContent).toContain('바꾸지 못함 · 서버 오류');
    expect(screen.queryByTestId('exec-credentials-save-failed')).toBeNull();
    expect(screen.getByRole('radio', { name: /정하지 않음/ }).getAttribute('aria-checked')).toBe('true');
    fail = false;
    fireEvent.click(screen.getByRole('button', { name: '다시 시도' }));
    await waitFor(() => expect(screen.queryByTestId('prefer-connection-failed')).toBeNull());
    expect(save).toHaveBeenCalledTimes(2);
    expect(order()[0]).toBe('1★ API 키team');
  });

  it('기능이 꺼진 서버면 칸이 없고, 책임자가 아니면 값만 보인다', async () => {
    setup(SUB_KEY, { pref: 'off' });
    await ready();
    expect(screen.queryByTestId('prefer-connection')).toBeNull();
    cleanup();
    setup(SUB_KEY, { pref: 'subscription', canEdit: false });
    await ready();
    expect(screen.getByTestId('prefer-connection-value').textContent).toBe('구독');
    expect(screen.queryByRole('radio')).toBeNull();
  });

  it('409·404·403 은 꺼진 것으로, 그 밖의 오류는 오류로 읽는다', async () => {
    const at = (status: number) => {
      const api = Object.create(ApiClient.prototype) as ApiClient;
      (api as unknown as { req: () => Promise<unknown> }).req = async () => { throw new ApiError(status, 'x', 'x'); };
      return api.agentCredentialPreference('a1');
    };
    for (const s of [403, 404, 409]) expect(await at(s)).toBeNull();
    await expect(at(500)).rejects.toBeInstanceOf(ApiError);
  });
});

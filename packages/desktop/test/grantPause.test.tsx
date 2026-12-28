// 비밀 허락 정지 카드와 [다시 허락] 창 — 버튼은 창을 열 뿐이고, 창은 보인 시각만 보내며, 묶음은 허락마다 따로 판정한다.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { ApiError, type AgentPausedGrants, type PausedGrantView } from '../src/lib/api';
import { MessageItem } from '../src/components/MessageItem';
import { acc, msg } from './helpers/fakeApi';

const ME = 'u-me';
const BOSS = 'u-boss';
const T0 = '2026-12-25T09:55:00.000Z';
const T1 = '2026-12-25T10:19:00.000Z';
const bots = Array.from({ length: 10 }, (_, i) => `a-${i}`);

const grant = (i: number, over: Partial<PausedGrantView> = {}): PausedGrantView => ({
  id: `g-${i}`, secretId: 's-1', secretName: 'TEAM_LLM_KEY', agentId: `a-${i}`, channelId: null, operatorId: null,
  grantedBy: ME, grantedAt: '2026-12-01T00:00:00.000Z', suspendedAt: T0, suspendReason: 'definition_changed', lastChangedAt: T0,
  changes: [{ actorId: BOSS, actorHandle: 'boss', at: T0, fields: ['instructions'] }], agentOwnerId: ME, assignedOperatorId: null,
  agentDisabled: false, agentDeleted: false, secretExpired: false, ...over,
});
const card = (n: number, over: Record<string, unknown> = {}): MessageRow => msg('m-p', 'c1', 1, '🔑 서버가 쓴 본문', 'a-0', {
  kind: 'system',
  meta: {
    grantPause: {
      v: 1, ownerId: ME, actorId: BOSS, cause: 'definition', token: false, firstAt: T0, lastAt: T0,
      items: bots.slice(0, n).map((agentId, i) => ({ agentId, fields: ['instructions'], grants: [{ id: `g-${i}`, at: T0 }] })), ...over,
    },
  },
});
const failure = (code = 'grant_suspended'): MessageRow => msg('m-f', 'c1', 2, '못 띄움', 'a-0', {
  createdAt: '2026-12-28T07:12:00.000Z',
  meta: { kind: 'failure', failure: { retryable: false, code: 'provider_lane', laneCode: code } } as unknown as Record<string, unknown>,
});
const setup = <C extends Record<string, unknown>>(c: C) => {
  const full = {
    mySecretGrants: vi.fn(async (ids: string[]) => ids.map((id) => grant(Number(id.slice(2))))),
    reapproveSecretGrant: vi.fn(async () => ({ grantId: 'g', operatorId: null })),
    operators: vi.fn(async () => []), listAgents: vi.fn(async () => []), ...c,
  };
  setController(full as unknown as Controller);
  return full;
};
const as = (id: string) => useAppStore.getState().set({ me: acc(id, id === ME ? 'me' : 'boss') });
const show = (m: MessageRow, onOpenSettings = vi.fn()) => { render(<MessageItem message={m} onOpenSettings={onOpenSettings} />); return onOpenSettings; };

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({
    accounts: {
      [ME]: acc(ME, 'me', 'human', false, { displayName: '산들' }), [BOSS]: acc(BOSS, 'boss', 'human', false, { displayName: '하늘' }),
      ...Object.fromEntries(bots.map((b, i) => [b, acc(b, `bot-${i}`, 'agent', false, { ownerAccountId: ME, displayName: `bot-${i}` })])),
    },
  });
  as(ME);
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('정지 알림 카드', () => {
  it('하나면 누가 무엇을 고쳤는지 보이고, 본문 글은 겹쳐 그리지 않는다', async () => {
    setup({});
    const open = show(card(1));
    const c = screen.getByTestId('grant-pause-card');
    expect(c.textContent).toContain('키 허락이 멈췄다');
    expect(screen.getByTestId('grant-pause-who').textContent).toContain('하늘이 내 에이전트의 설정을 고쳤다');
    expect(screen.getByTestId('grant-pause-agent').textContent).toContain('지시문');
    expect(screen.queryByText(/서버가 쓴 본문/)).toBeNull();
    // 비밀 이름은 카드에 없다.
    await waitFor(() => expect(c.textContent).not.toContain('TEAM_LLM_KEY'));
    fireEvent.click(screen.getByTestId('grant-pause-open-agent'));
    expect(open).toHaveBeenCalledWith('agents', 'a-0');
  });

  it('여덟 줄을 넘으면 접고, 남이 보거나 꼴을 모르면 본문 글을 그린다', () => {
    setup({});
    show(card(10));
    expect(screen.getAllByTestId('grant-pause-agent')).toHaveLength(8);
    fireEvent.click(screen.getByTestId('grant-pause-more'));
    expect(screen.getAllByTestId('grant-pause-agent')).toHaveLength(10);
    cleanup();
    as(BOSS);
    show(card(1));
    expect(screen.queryByTestId('grant-pause-card')).toBeNull();
    expect(screen.getByText(/서버가 쓴 본문/)).toBeTruthy();
    cleanup();
    as(ME);
    show(card(1, { v: 2 }));
    expect(screen.queryByTestId('grant-pause-card')).toBeNull();
  });

  it('소유자가 바뀐 카드에는 버튼이 없다', () => {
    const c = setup({});
    show(card(1, { cause: 'owner', items: [{ agentId: 'a-0', fields: ['ownerAccountId'], grants: [{ id: 'g-0', at: T0 }], owner: { from: ME, to: BOSS } }] }));
    const el = screen.getByTestId('grant-pause-card');
    expect(el.textContent).toContain('다시 허락할 수 없다');
    expect(el.textContent).toContain('소유자 산들 → 하늘');
    expect(within(el).queryAllByRole('button')).toHaveLength(0);
    expect(c.mySecretGrants).not.toHaveBeenCalled();
  });

  it('누르면 바로 풀지 않는다 — 읽는 동안 잠그고, 보인 시각만 보낸다', async () => {
    let give: (v: PausedGrantView[]) => void = () => undefined;
    const c = setup({});
    show(card(1));
    await waitFor(() => expect(c.mySecretGrants).toHaveBeenCalledTimes(1));
    c.mySecretGrants.mockImplementationOnce(() => new Promise((r) => { give = r; }));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(true);
    expect(c.reapproveSecretGrant).not.toHaveBeenCalled();
    give([grant(0, { lastChangedAt: T1 })]);
    expect((await screen.findByTestId('secret-reapprove-changes')).textContent).toContain('하늘지시문');
    c.mySecretGrants.mockResolvedValue([grant(0, { suspendedAt: null, grantedAt: T1 })]);
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await waitFor(() => expect(screen.getByTestId('grant-pause-card').dataset.state).toBe('done'));
    expect(c.reapproveSecretGrant).toHaveBeenCalledTimes(1);
    expect(c.reapproveSecretGrant).toHaveBeenCalledWith('s-1', 'g-0', T1);
  });

  it('연 사이 또 바뀌면 다시 보내지 않고 새 내용을 보여 준다', async () => {
    const c = setup({ reapproveSecretGrant: vi.fn(async () => { throw new ApiError(409, 'changed_since', 'x'); }) });
    show(card(1));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await screen.findByTestId('secret-reapprove-changes');
    c.mySecretGrants.mockResolvedValue([grant(0, { lastChangedAt: T1, changes: [
      { actorId: BOSS, actorHandle: 'boss', at: T1, fields: ['mcpServers'] }, { actorId: BOSS, actorHandle: 'boss', at: T0, fields: ['instructions'] }] })]);
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await screen.findByTestId('secret-reapprove-again');
    const rows = within(screen.getByTestId('secret-reapprove-changes')).getAllByRole('listitem');
    expect(rows[0]!.textContent).toContain('외부 도구');
    expect(rows[0]!.textContent).toContain('새로 바뀜');
    expect(rows[1]!.textContent).not.toContain('새로 바뀜');
    expect(c.reapproveSecretGrant).toHaveBeenCalledTimes(1);
  });

  it('묶음은 허락마다 따로 보내고, 남은 것과 까닭을 보여 준다', async () => {
    const c = setup({ reapproveSecretGrant: vi.fn(async (_s: string, id: string) => {
      if (id === 'g-1') throw new ApiError(409, 'changed_since', 'x');
      if (id === 'g-2') throw new ApiError(409, 'agent_disabled', 'x');
      return { grantId: id, operatorId: null };
    }) });
    show(card(4));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    fireEvent.click(await screen.findByTestId('reapprove-pick-g-3'));
    expect(screen.getByTestId('reapprove-bundle-ok').textContent).toBe('3개 다시 허락');
    fireEvent.click(screen.getByTestId('reapprove-bundle-ok'));
    const left = await screen.findByTestId('reapprove-left');
    expect(c.reapproveSecretGrant.mock.calls.map((x: unknown[]) => x[1])).toEqual(['g-0', 'g-1', 'g-2']);
    expect(left.textContent).toContain('설정이 또 바뀜');
    expect(left.textContent).toContain('꺼져 있음');
    expect(screen.getByTestId('reapprove-done').textContent).toContain('bot-0');
    c.mySecretGrants.mockResolvedValue([grant(0, { suspendedAt: null }), grant(1, { lastChangedAt: T1 }), grant(2, { agentDisabled: true }), grant(3)]);
    fireEvent.click(screen.getByTestId('reapprove-result-close'));
    await waitFor(() => expect(screen.getByTestId('grant-pause-title').textContent).toContain('3개가 아직 멈춰 있다'));
    expect(screen.getByTestId('grant-pause-reapprove').textContent).toBe('2개 다시 허락');
  });

  it('카드가 센 정지가 아닌 것(풀린 뒤 또 멈춤)은 이 카드가 풀지 않는다', async () => {
    setup({ mySecretGrants: vi.fn(async () => [grant(0, { suspendedAt: T1 }), grant(1)]) });
    show(card(2));
    await waitFor(() => expect(screen.getByTestId('grant-pause-card').dataset.state).toBe('partial'));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('bot-1에게'));
  });

  it('창을 연 사이 카드에 더해진 허락은 그 창에 섞이지 않는다', async () => {
    const c = setup({});
    const view = render(<MessageItem message={card(2)} />);
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await screen.findByTestId('reapprove-bundle');
    view.rerender(<MessageItem message={card(3)} />);
    await waitFor(() => expect(screen.getAllByTestId('grant-pause-agent')).toHaveLength(3));
    fireEvent.click(screen.getByTestId('reapprove-bundle-ok'));
    await screen.findByTestId('reapprove-done');
    expect(c.reapproveSecretGrant.mock.calls.map((x: unknown[]) => x[1])).toEqual(['g-0', 'g-1']);
  });
});

describe('실패 카드', () => {
  const paused = (over: Partial<AgentPausedGrants> = {}) => ({ agentPausedGrants: vi.fn(async (): Promise<AgentPausedGrants> => ({ grants: [grant(0)], owners: [ME], agentOwnerId: ME, given: null, ...over })) });
  const kind = async (k: string) => waitFor(() => expect(screen.getByTestId('failure-card').dataset.pause).toBe(k));

  it('비밀 주인에게는 까닭과 [다시 허락]이 선다', async () => {
    setup(paused());
    show(failure());
    await kind('mine');
    expect(screen.getByTestId('grant-failure-line').textContent).toMatch(/^하늘이 12월 25일에 이 에이전트의 설정을 고쳤다\.지시문$/);
    fireEvent.click(screen.getByTestId('grant-failure-reapprove'));
    await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('TEAM_LLM_KEY'));
  });

  it('남에게는 누가 풀 수 있는지만, 소유자가 바뀌었으면 누구에게나 같은 글이 선다', async () => {
    as(BOSS);
    setup(paused({ grants: [] }));
    show(failure());
    await kind('other');
    const card = screen.getByTestId('failure-card');
    expect(card.textContent).toContain('비밀 주인 산들만 다시 허락할 수 있다');
    expect(card.textContent).not.toContain('하늘');
    expect(within(card).queryAllByRole('button')).toHaveLength(0);
    cleanup();
    as(ME);
    setup(paused({ agentOwnerId: BOSS }));
    show(failure());
    await kind('cannot');
    expect(screen.getByTestId('failure-card').textContent).toContain('지금 소유자 하늘이 자기 비밀을 주면');
  });

  it('푼 뒤에는 다시 부르기를 두고 저절로 부르지 않는다', async () => {
    setup(paused({ grants: [], owners: [], given: { by: ME, at: '2026-12-28T07:20:00.000Z' } }));
    show(failure());
    await kind('done');
    expect(screen.getByTestId('failure-card').textContent).toContain('저절로 다시 돌지 않는다');
    fireEvent.click(screen.getByTestId('failure-retry'));
    expect(Object.values(useAppStore.getState().drafts ?? {}).join('')).toContain('bot-0');
  });

  it('옛 서버이거나 까닭이 다르면 지금 카드 그대로다', async () => {
    const c = setup({ agentPausedGrants: vi.fn(async () => { throw new ApiError(404, 'not_found', 'x'); }) });
    show(failure());
    await waitFor(() => expect(c.agentPausedGrants).toHaveBeenCalled());
    expect(screen.getByTestId('lane-failure-line')).toBeTruthy();
    cleanup();
    const d = setup(paused({ grants: [], owners: [] }));
    show(failure('credential_blocked'));
    await waitFor(() => expect(d.agentPausedGrants).toHaveBeenCalled());
    expect(screen.getByTestId('lane-failure-line')).toBeTruthy();
    cleanup();
    const e = setup(paused());
    show(failure('secret_expired'));
    await Promise.resolve();
    expect(e.agentPausedGrants).not.toHaveBeenCalled();
  });
});

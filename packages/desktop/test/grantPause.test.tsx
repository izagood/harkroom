// 비밀 허락 정지 카드와 [다시 허락] 창 — 버튼은 창을 열 뿐이고, 창은 보인 시각만 보내며, 묶음은 허락마다 따로 판정한다.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { ApiError, type AgentPausedGrants, type PausedGrantView } from '../src/lib/api';
import { clockRange } from '../src/lib/grantPause';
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

  it('연 사이 기본 기기가 바뀌면 허락의 기기를 다시 읽어 보이고, 기본 기기에서는 못 받는다고 말한 뒤에 풀린다', async () => {
    const on = (operatorId: string) => [{ id: 'a-0', assignment: { agentId: 'a-0', operatorId } }];
    const listAgents = vi.fn(async () => on('op-1'));
    const bound = (o: Partial<PausedGrantView> = {}) => grant(0, { operatorId: 'op-1', assignedOperatorId: 'op-1', ...o });
    const c = setup({
      operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }, { id: 'op-2', name: 'new-mini' }]),
      listAgents, mySecretGrants: vi.fn(async () => [bound()]),
      reapproveSecretGrant: vi.fn(async () => { throw new ApiError(409, 'changed_since', 'x'); }),
    });
    show(card(1));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await waitFor(() => expect(screen.getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · old-mbp에서만'));
    let give: () => void = () => undefined;
    listAgents.mockImplementation(() => new Promise<ReturnType<typeof on>>((r) => { give = () => r(on('op-2')); }));
    c.mySecretGrants.mockResolvedValue([bound({ assignedOperatorId: 'op-2', lastChangedAt: T1 })]);
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await screen.findByTestId('secret-reapprove-again');
    expect(screen.getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · …에서만');
    expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(true);
    // 창이 다시 읽기를 부른 뒤에 답한다 — 먼저 답하면 빈 give 가 불려 영영 잠긴다.
    await waitFor(() => expect(listAgents).toHaveBeenCalledTimes(2));
    give();
    await waitFor(() => expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(false));
    expect(screen.getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · old-mbp에서만');
    expect(screen.getByTestId('secret-reapprove-default-differs').textContent).toContain('지금 기본 기기는 new-mini다.');
  });

  it('기록이 하나면 정지보다 몇 ms 늦어도 또 바뀐 것이 아니고, 둘이면 또 바뀐 것이다', async () => {
    const late = '2026-12-25T09:55:00.004Z';
    const rec = (at: string) => ({ actorId: BOSS, actorHandle: 'boss', at, fields: ['instructions'] });
    const c = setup({ mySecretGrants: vi.fn(async () => [grant(0, { lastChangedAt: late, changes: [rec(late)] })]) });
    show(card(1));
    await waitFor(() => expect(c.mySecretGrants).toHaveBeenCalled());
    await c.mySecretGrants.mock.results[0]!.value;
    await waitFor(() => expect(screen.getByTestId('grant-pause-card')).toBeTruthy());
    expect(screen.getByTestId('grant-pause-agent').textContent).not.toContain('설정이 또 바뀜');
    cleanup();
    setup({ mySecretGrants: vi.fn(async () => [grant(0, { lastChangedAt: T1, changes: [rec(T1), rec(late)] })]) });
    show(card(1));
    await waitFor(() => expect(screen.getByTestId('grant-pause-agent').textContent).toContain('설정이 또 바뀜'));
  });

  it('기록이 많으면 목록만 스크롤되고, 또 바뀐 뒤에도 제목·경고·범위·버튼은 목록 밖에 있다', async () => {
    const many = (n: number) => Array.from({ length: n }, (_, i) => ({ actorId: BOSS, actorHandle: 'boss', at: new Date(Date.parse(T0) + (n - i) * 1000).toISOString(), fields: ['instructions'] }));
    const c = setup({ reapproveSecretGrant: vi.fn(async () => { throw new ApiError(409, 'changed_since', 'x'); }) });
    show(card(1));
    const outside = () => {
      const list = screen.getByTestId('secret-reapprove-changes');
      expect(list.className).toContain('overflow-y-auto');
      expect(list.tabIndex).toBe(0);
      const dlg = screen.getByRole('dialog');
      for (const el of [within(dlg).getByText(/bot-0에게/), screen.getByTestId('secret-reapprove-scope'), within(dlg).getByText(/바뀐 내용은 에이전트 설정에서/), screen.getByTestId('confirm-cancel'), screen.getByTestId('confirm-ok')]) {
        expect(list.contains(el)).toBe(false);
      }
      return list;
    };
    c.mySecretGrants.mockResolvedValue([grant(0, { lastChangedAt: many(30)[0]!.at, changes: many(30) })]);
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await screen.findByTestId('secret-reapprove-changes');
    expect(within(outside()).getAllByRole('listitem')).toHaveLength(30);
    c.mySecretGrants.mockResolvedValue([grant(0, { lastChangedAt: many(31)[0]!.at, changes: many(31) })]);
    fireEvent.click(screen.getByTestId('confirm-ok'));
    const again = await screen.findByTestId('secret-reapprove-again');
    const list = outside();
    expect(list.contains(again)).toBe(false);
    expect(within(list).getAllByRole('listitem')[0]!.textContent).toContain('새로 바뀜');
    expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(false);
  });

  it('여럿 가운데 하나만 풀 수 있으면 버튼에 그 이름이 선다', async () => {
    setup({ mySecretGrants: vi.fn(async () => [grant(0, { suspendedAt: null }), grant(1), grant(2, { agentDisabled: true })]) });
    show(card(3));
    await waitFor(() => expect(screen.getByTestId('grant-pause-reapprove').textContent).toBe('bot-1 다시 허락'));
    cleanup();
    setup({});
    show(card(1));
    expect(screen.getByTestId('grant-pause-reapprove').textContent).toBe('다시 허락');
  });

  it('시각 범위는 오전·오후가 같으면 한 번만 쓴다', () => {
    const at = (h: number, m: number) => new Date(2026, 11, 25, h, m).toISOString();
    // 오전·오후의 글자는 실행 환경의 언어 자료를 따른다(자료가 적은 Node 는 AM·PM).
    const word = (locale: string, h: number) => new Intl.DateTimeFormat(locale, { hour: 'numeric' }).formatToParts(new Date(at(h, 0))).find((p) => p.type === 'dayPeriod')!.value;
    expect(clockRange('ko', at(18, 55), at(18, 57))).toBe(`${word('ko', 18)} 6:55~6:57`);
    expect(clockRange('ko', at(11, 55), at(12, 3))).toBe(`${word('ko', 11)} 11:55~${word('ko', 12)} 12:03`);
    expect(clockRange('ko', at(18, 55), at(18, 55))).toBe(`${word('ko', 18)} 6:55`);
    expect(clockRange('en', at(18, 55), at(18, 57)).replace(/\s/g, ' ')).toBe('6:55~6:57 PM');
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

  /** g-0 은 `bound` 에 묶여 있고 지금 배정은 `now`, g-1 은 어느 기기든. */
  const mixed = (now: string, bound = 'op-1') => vi.fn(async () => [grant(0, { operatorId: bound, assignedOperatorId: now }), grant(1)]);
  const bundleOk = () => screen.getByTestId('reapprove-bundle-ok') as HTMLButtonElement;
  const sent = (c: { reapproveSecretGrant: unknown }) => (c.reapproveSecretGrant as ReturnType<typeof vi.fn>).mock.calls.map((x: unknown[]) => x[1]);

  it('묶음은 기기 이름을 다 읽을 때까지 잠그고, 읽은 이름을 보인 뒤에 풀린다', async () => {
    let give: (v: { id: string; name: string }[]) => void = () => undefined;
    const c = setup({ mySecretGrants: mixed('op-2'), operators: vi.fn(() => new Promise<{ id: string; name: string }[]>((r) => { give = r; })) });
    show(card(2));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    expect((await screen.findByTestId('reapprove-bundle')).textContent).toContain('모든 채널 · …에서만');
    expect(bundleOk().disabled).toBe(true);
    fireEvent.click(bundleOk());
    expect(c.reapproveSecretGrant).not.toHaveBeenCalled();
    give([{ id: 'op-1', name: 'old-mbp' }, { id: 'op-2', name: 'new-mini' }]);
    await waitFor(() => expect(bundleOk().disabled).toBe(false));
    expect(screen.getByTestId('reapprove-bundle').textContent).toContain('모든 채널 · old-mbp에서만');
    expect(screen.getByTestId('reapprove-default-differs-g-0').textContent).toContain('지금 기본 기기는 new-mini다.');
    expect(screen.queryByTestId('reapprove-default-differs-g-1')).toBeNull();
    fireEvent.click(bundleOk());
    await screen.findByTestId('reapprove-done');
    expect(sent(c)).toEqual(['g-0', 'g-1']);
  });

  it('묶음에서 기기를 못 읽으면 말하고 잠가 둔다 — 기기에 묶인 줄을 빼면 나머지는 풀 수 있다', async () => {
    const c = setup({ mySecretGrants: mixed('op-2'), operators: vi.fn(async () => { throw new Error('offline'); }) });
    show(card(2));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    expect((await screen.findByTestId('reapprove-machine-error')).textContent).toContain('지금 상태를 읽지 못했다. 이 창을 닫고 다시 연다.');
    expect(screen.getByTestId('reapprove-bundle').textContent).toContain('모든 채널 · 처음에 준 기기에서만');
    expect(bundleOk().disabled).toBe(true);
    fireEvent.click(bundleOk());
    expect(c.reapproveSecretGrant).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('reapprove-pick-g-0'));
    expect(bundleOk().disabled).toBe(false);
    fireEvent.click(bundleOk());
    await screen.findByTestId('reapprove-done');
    expect(sent(c)).toEqual(['g-1']);
  });

  it('묶음에서 허락의 기기가 목록에 없는 줄만 고를 수 없고, 나머지는 풀 수 있다', async () => {
    const c = setup({ mySecretGrants: mixed('op-1', 'op-9'), operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }]) });
    show(card(2));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    expect((await screen.findByTestId('reapprove-hidden-g-0')).textContent).toContain('내 목록에 없어');
    expect(screen.getByTestId('reapprove-bundle').textContent).toContain('모든 채널 · 이름을 볼 수 없는 기기에서만');
    const pick = screen.getByTestId('reapprove-pick-g-0') as HTMLInputElement;
    expect([pick.disabled, pick.checked]).toEqual([true, false]);
    expect(bundleOk().textContent).toBe('1개 다시 허락');
    fireEvent.click(bundleOk());
    await screen.findByTestId('reapprove-done');
    expect(sent(c)).toEqual(['g-1']);
  });

  it('카드에서 연 한 개짜리 창도 허락의 기기가 목록에 없으면 잠근다', async () => {
    const c = setup({
      mySecretGrants: vi.fn(async () => [grant(0, { operatorId: 'op-9', assignedOperatorId: 'op-1' })]),
      operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }]),
      listAgents: vi.fn(async () => [{ id: 'a-0', assignment: { agentId: 'a-0', operatorId: 'op-1' } }]),
    });
    show(card(1));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await waitFor(() => expect(screen.getByTestId('secret-reapprove-scope').textContent).toContain('이름을 볼 수 없는 기기에서만'));
    const ok = screen.getByTestId('confirm-ok') as HTMLButtonElement;
    expect(ok.disabled).toBe(true);
    fireEvent.click(ok);
    expect(c.reapproveSecretGrant).not.toHaveBeenCalled();
  });

  it('기본 기기를 이름 모르는 기기로 바꿨어도 허락의 기기 이름을 알면 풀 수 있고, 다른 기기라고 말한다', async () => {
    setup({ mySecretGrants: mixed('op-9'), operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }, { id: 'op-2', name: 'new-mini' }]) });
    show(card(2));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    expect((await screen.findByTestId('reapprove-default-differs-g-0')).textContent).toContain('지금 기본 기기는 다른 기기다.');
    expect(screen.queryByTestId('reapprove-hidden-g-0')).toBeNull();
    expect(bundleOk().textContent).toBe('2개 다시 허락');
  });

  it.each([
    ['runs', null], ['unknown', null], ['signed_out', '로그인이 풀림 · 다시 로그인한 뒤 다시 허락'],
    ['elsewhere', '처음에 준 기기에서 돌지 않음'], ['unassigned', '정해진 실행 기기가 없음'],
  ] as const)('배정이 없어도 서버가 준 기기 상태(%s)로 카드를 잠그거나 연다', async (deviceState, why) => {
    const c = setup({ mySecretGrants: vi.fn(async () => [grant(0, { operatorId: 'op-1', deviceState })]), operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }]) });
    show(card(1));
    if (why) {
      await waitFor(() => expect(screen.getByTestId('grant-pause-agent').textContent).toContain(why));
      expect(screen.queryByTestId('grant-pause-reapprove')).toBeNull();
      return;
    }
    await waitFor(() => expect(c.mySecretGrants).toHaveBeenCalled());
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await waitFor(() => expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await waitFor(() => expect(c.reapproveSecretGrant).toHaveBeenCalledWith('s-1', 'g-0', T0));
  });

  it('누르는 사이 그 기기의 로그인이 풀렸으면 거두라고 하지 않고 다시 로그인하라고 말한다', async () => {
    const c = setup({ mySecretGrants: vi.fn(async () => [grant(0, { operatorId: 'op-1', deviceState: 'runs' }), grant(1)]), operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }]),
      reapproveSecretGrant: vi.fn(async (_s: string, id: string) => { if (id === 'g-0') throw new ApiError(409, 'device_signed_out', 'x'); return { grantId: id, operatorId: null }; }) });
    show(card(2));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await waitFor(() => expect(bundleOk().disabled).toBe(false));
    fireEvent.click(bundleOk());
    expect((await screen.findByTestId('reapprove-left')).textContent).toContain('다시 로그인한 뒤 다시 허락');
    cleanup();
    c.mySecretGrants.mockResolvedValue([grant(0, { operatorId: 'op-1', deviceState: 'runs' })]);
    show(card(1));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await waitFor(() => expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByTestId('confirm-ok'));
    expect((await screen.findByText(/로그인이 풀려 있다/)).textContent).not.toContain('거두기');
  });

  const pick = (deviceId: string | null) => vi.fn(async () => ({
    agentDevice: deviceId ? { deviceId, only: false } : null, threadDevice: null,
    devices: [{ id: 'd-1', operatorId: 'op-1', name: 'old-mbp', live: true }, { id: 'd-2', operatorId: 'op-2', name: 'new-mini', live: true }],
  }));
  // 배정은 늘 op-2 다 — 기기 고르기가 켜진 서버에서는 그것을 기본 기기라고 말하지 않는다.
  it.each([
    ['정해 둔 기기가 다르면 그 이름을 말한다', pick('d-2'), 'new-mini'],
    ['정해 둔 기기가 허락의 기기면 말하지 않는다', pick('d-1'), null],
    ['정하지 않았으면 말하지 않는다', pick(null), null],
    ['정해 둔 기기가 목록에 없으면 말하지 않는다', pick('d-9'), null],
    ['읽지 못하면 말하지 않는다', vi.fn(async () => { throw new Error('offline'); }), null],
    ['기기 고르기가 꺼진 서버면 배정을 말한다', vi.fn(async () => null), 'new-mini'],
  ])('기본 기기 안내 — %s', async (_label, agentDevice, name) => {
    const world = (n: number) => setup({
      agentDevice, mySecretGrants: vi.fn(async () => [grant(0, { operatorId: 'op-1', assignedOperatorId: 'op-2' }), grant(1)].slice(0, n)),
      operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }, { id: 'op-2', name: 'new-mini' }]),
      listAgents: vi.fn(async () => [{ id: 'a-0', assignment: { agentId: 'a-0', operatorId: 'op-2' } }]),
    });
    for (const [n, ok, hint] of [[1, 'confirm-ok', 'secret-reapprove-default-differs'], [2, 'reapprove-bundle-ok', 'reapprove-default-differs-g-0']] as const) {
      agentDevice.mockClear();
      world(n);
      show(card(n));
      fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
      await waitFor(() => expect((screen.getByTestId(ok) as HTMLButtonElement).disabled).toBe(false));
      await waitFor(() => expect(agentDevice).toHaveBeenCalledWith('a-0'));
      if (name) expect((await screen.findByTestId(hint)).textContent).toContain(`지금 기본 기기는 ${name}다.`);
      else {
        await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
        expect(screen.queryByTestId(hint)).toBeNull();
      }
      cleanup();
    }
  });

  it('묶음에서 허락의 기기에서 돌지 않는 것은 까닭과 함께 남는다', async () => {
    setup({ mySecretGrants: mixed('op-2'), operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }, { id: 'op-2', name: 'new-mini' }]),
      reapproveSecretGrant: vi.fn(async (_s: string, id: string) => {
        if (id === 'g-0') throw new ApiError(409, 'operator_not_allowed', 'x');
        return { grantId: id, operatorId: null };
      }) });
    show(card(2));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await waitFor(() => expect(bundleOk().disabled).toBe(false));
    fireEvent.click(bundleOk());
    expect((await screen.findByTestId('reapprove-left')).textContent).toContain('처음에 준 기기에서 돌지 않음 · 거두고 다시 주기');
    expect(screen.getByTestId('reapprove-done').textContent).toContain('bot-1');
  });

  it.each([[1, 'confirm-ok'], [2, 'reapprove-bundle-ok']])('서버가 다른 기기로 묶었으면 닫지 않고 알린다(허락 %i개)', async (n, ok) => {
    setup({ mySecretGrants: vi.fn(async () => [grant(0, { operatorId: 'op-1', assignedOperatorId: 'op-2' }), grant(1)].slice(0, n)), operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }, { id: 'op-2', name: 'new-mini' }]),
      reapproveSecretGrant: vi.fn(async (_s: string, id: string) => ({ grantId: id, operatorId: id === 'g-0' ? 'op-2' : null })) });
    show(card(n));
    fireEvent.click(screen.getByTestId('grant-pause-reapprove'));
    await waitFor(() => expect((screen.getByTestId(ok) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByTestId(ok));
    expect((await screen.findByTestId('reapprove-moved-g-0')).textContent).toContain('이제 new-mini에서만 받는다');
    expect(screen.queryByTestId('reapprove-moved-g-1')).toBeNull();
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

  it('실패 카드에서 연 창도 허락의 기기를 보이고, 그 기기에서 돌지 않으면 거두고 다시 주라고 말한다', async () => {
    const g = grant(0, { operatorId: 'op-1', assignedOperatorId: 'op-2' });
    setup({ ...paused({ grants: [g] }), mySecretGrants: vi.fn(async () => [g]), operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }, { id: 'op-2', name: 'new-mini' }]),
      listAgents: vi.fn(async () => [{ id: 'a-0', assignment: { agentId: 'a-0', operatorId: 'op-2' } }]),
      reapproveSecretGrant: vi.fn(async () => { throw new ApiError(409, 'operator_not_allowed', 'x'); }) });
    show(failure());
    await kind('mine');
    fireEvent.click(screen.getByTestId('grant-failure-reapprove'));
    await waitFor(() => expect(screen.getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · old-mbp에서만'));
    expect(screen.getByTestId('secret-reapprove-default-differs').textContent).toContain('지금 기본 기기는 new-mini다.');
    fireEvent.click(screen.getByTestId('confirm-ok'));
    expect(await screen.findByText(/이 비밀을 받은 기기에서 돌지 않는다/)).toBeTruthy();
  });

  it('남에게는 누가 풀 수 있는지만, 소유자가 바뀌었으면 누구에게나 같은 글이 선다', async () => {
    as(BOSS);
    setup(paused({ grants: [] }));
    show(failure());
    await kind('other');
    const card = screen.getByTestId('failure-card');
    expect(card.textContent).toContain('비밀 주인 산들만 다시 허락할 수 있다');
    expect(card.textContent).not.toContain('하늘');
    const glyph = () => screen.getByTestId('failure-card').querySelector('path')!.getAttribute('d');
    expect(glyph()).toBe('M8.5 5.5v13M15.5 5.5v13');
    expect(within(card).queryAllByRole('button')).toHaveLength(0);
    cleanup();
    as(ME);
    setup(paused({ agentOwnerId: BOSS }));
    show(failure());
    await kind('cannot');
    expect(screen.getByTestId('failure-card').textContent).toContain('지금 소유자 하늘이 자기 비밀을 주면');
    expect(glyph()).toBe('M6 6l12 12M18 6L6 18');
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

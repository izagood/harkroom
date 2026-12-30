/**
 * 「설정 변경」 화면 — 재는 것: 목차 줄은 기능이 켜졌거나 맡은 에이전트가 있을 때만 · 내 에이전트만 고를 수 있고 일부만 맡겨지면 남은 것만 고른 채다 ·
 * 가린 값과 지운 것은 되돌리기가 없다 · 또 바뀐 칸은 아무것도 고르지 않은 채 묻는다 · 그 사이 바뀌면 다시 읽고 다시 고르게 한다 ·
 * 가리기는 몇 곳인지 먼저 보이고, 관리자가 아니면 스킬을 찾지 않았다고 말한다 · 못 읽은 것은 「없다」가 아니다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import { SettingsScreen } from '../src/screens/SettingsScreen';
import { SettingChangesSettings } from '../src/components/settings/SettingChangesSettings';
import { MessageItem } from '../src/components/MessageItem';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { ApiError, type SettingChangePage, type SettingChangeRow } from '../src/lib/api';
import { acc, msg } from './helpers/fakeApi';

const row = (over: Partial<SettingChangeRow>): SettingChangeRow => ({
  id: 'c1', batchId: 'b1', createdAt: '2026-12-29T05:10:00.000Z', how: 'direct', agentId: 'helper', decidedBy: null, action: 'agent.updated',
  kind: 'agent', targetId: 'worker', targetName: 'worker', fields: { model: { before: 'm1', after: 'm2' } },
  channelId: 'ch', threadRootId: 'root', reverts: null, revertedBy: null, ...over,
});
const page = (changes: SettingChangeRow[], over: Partial<SettingChangePage> = {}): SettingChangePage => ({
  changes, next: null, counts: { agent: changes.length }, agents: { helper: { total: 3, last7Days: 2, lastAt: '2026-12-29T05:10:00.000Z' } }, canWithhold: true, ...over,
});
const GIVEN = { agentId: 'helper', grantedBy: 'me', grantedAt: '2026-12-29T00:00:00.000Z', live: true };
const FOUND = { applied: false, changes: 2, cards: 1, waitingCards: 1, skillVersions: 0, confirmedSkills: 0 };

function setup(over: Record<string, unknown> = {}) {
  const c = {
    settingDelegates: vi.fn(async () => ({ enabled: true, delegates: [GIVEN] })),
    settingChanges: vi.fn(async (_q?: unknown) => page([row({})])),
    giveSettingDelegate: vi.fn(async (_id: string) => ({})), revokeSettingDelegate: vi.fn(async () => ({})),
    previewSettingRevert: vi.fn(async () => ({ id: 'c1', digest: 'd1', fields: { model: { state: 'same', before: 'm1', after: 'm2' } }, pausedGrants: 0 }) as unknown),
    applySettingRevert: vi.fn(async () => ({ changeId: 'x', batchId: 'y', pausedNow: 0 })),
    withholdSettingValue: vi.fn(async (_v: string, apply: boolean) => ({ ...FOUND, applied: apply })),
    ...over,
  };
  setController(c as unknown as Controller);
  return c;
}
const show = (batchId?: string) => {
  const on = { onOpenSection: vi.fn(), onOpenAgent: vi.fn(), onOpenThread: vi.fn() };
  render(<SettingChangesSettings batchId={batchId} {...on} />);
  return on;
};
const openLog = () => fireEvent.click(screen.getByRole('radio', { name: '변경 기록' }));
const button = (id: string) => screen.getByTestId(id) as HTMLButtonElement;

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  const mine = (id: string) => ({ ...acc(id, id, 'agent'), ownerAccountId: 'me' });
  useActiveStore.getState().set({
    me: { ...acc('me', 'jo'), isAdmin: false },
    accounts: { me: acc('me', 'jo'), helper: mine('helper'), worker: mine('worker'), other: mine('other'), theirs: { ...acc('theirs', 'theirs', 'agent'), ownerAccountId: 'x' } },
  });
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); cleanup(); });

describe('목차', () => {
  const screenOf = () => render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
  it('기능이 켜진 서버에서 보인다', async () => {
    setup(); screenOf();
    expect(await screen.findByTestId('settings-nav-setting-changes')).toBeTruthy();
  });
  it.each([
    ['꺼졌고 맡은 에이전트도 내 기록도 없으면', async () => ({ enabled: false, delegates: [] })],
    ['옛 서버라 길이 없으면', async () => { throw new ApiError(404, 'not_found', 'x'); }],
  ])('%s 보이지 않는다', async (_, settingDelegates) => {
    const c = setup({ settingDelegates: vi.fn(settingDelegates), settingChanges: vi.fn(async () => page([])) }); screenOf();
    await waitFor(() => expect(c.settingDelegates).toHaveBeenCalled());
    await Promise.resolve();
    expect(screen.queryByTestId('settings-nav-setting-changes')).toBeNull();
  });
  it('꺼졌고 모두 거뒀어도 내 기록이 남아 있으면 보인다', async () => {
    setup({ settingDelegates: vi.fn(async () => ({ enabled: false, delegates: [] })) }); screenOf();
    expect(await screen.findByTestId('settings-nav-setting-changes')).toBeTruthy();
  });
});

describe('맡은 에이전트', () => {
  it('내 에이전트 가운데 아직 안 맡은 것만 고르고, 중간에 실패하면 남은 것만 고른 채다', async () => {
    const c = setup({ giveSettingDelegate: vi.fn(async (id: string) => { if (id === 'worker') throw new ApiError(500, 'internal', 'x'); return {}; }) });
    show();
    fireEvent.click(await screen.findByTestId('setting-pick-open'));
    const dialog = within(screen.getByTestId('setting-pick-dialog'));
    expect(dialog.getAllByRole('checkbox')).toHaveLength(2);
    expect(dialog.queryByText('@theirs')).toBeNull();
    expect(button('setting-pick-confirm').disabled).toBe(true);
    for (const b of dialog.getAllByRole('checkbox')) fireEvent.click(b);
    fireEvent.click(button('setting-pick-confirm'));
    expect(await dialog.findByRole('alert')).toBeTruthy();
    expect(c.giveSettingDelegate.mock.calls.map((x) => x[0])).toEqual(['other', 'worker']);
    await waitFor(() => expect(button('setting-pick-confirm').textContent).toBe('1명에게 맡기기'));
    await waitFor(() => expect(c.settingDelegates).toHaveBeenCalledTimes(2));
  });

  it('거두면 목록을 다시 읽는다', async () => {
    const c = setup(); show();
    fireEvent.click(await screen.findByTestId('setting-revoke-helper'));
    await waitFor(() => expect(screen.getByTestId('setting-revoke-dialog').textContent).toContain('이미 바꾼 3건'));
    fireEvent.click(button('setting-revoke-confirm'));
    await waitFor(() => expect(c.settingDelegates).toHaveBeenCalledTimes(2));
    expect(c.revokeSettingDelegate).toHaveBeenCalledWith('helper');
  });

  it('못 읽으면 없다고 하지 않고 다시 읽게 한다', async () => {
    setup({ settingDelegates: vi.fn(async () => { throw new Error('x'); }) }); show();
    expect(await screen.findByTestId('setting-delegates-failed')).toBeTruthy();
    expect(screen.queryByTestId('setting-delegates-empty')).toBeNull();
  });

  it('꺼진 서버면 그렇게 말하고 고르는 버튼이 없다', async () => {
    setup({ settingDelegates: vi.fn(async () => ({ enabled: false, delegates: [] })) }); show();
    expect(await screen.findByTestId('setting-changes-off')).toBeTruthy();
    expect(screen.queryByTestId('setting-pick-open')).toBeNull();
  });
});

describe('변경 기록', () => {
  it('지운 것과 가린 값에는 되돌리기가 없다', async () => {
    setup({ settingChanges: vi.fn(async () => page([
      row({ id: 'gone', action: 'agent.deleted', targetName: null, fields: { deleted: { before: false, after: true } } }),
      row({ id: 'hid', fields: { instructions: { withheld: true, by: 'me' } } }),
      row({ id: 'ok' }),
    ])) });
    show(); openLog();
    expect((await screen.findByTestId('setting-change-gone')).textContent).toContain('되돌릴 수 없음');
    expect(screen.getByTestId('setting-change-hid').textContent).toMatch(/jo ?가 값을 가렸다/);
    expect(screen.queryByTestId('setting-undo-gone')).toBeNull();
    expect(screen.queryByTestId('setting-undo-hid')).toBeNull();
    expect(screen.getByTestId('setting-undo-ok')).toBeTruthy();
  });

  it('스레드에서 오면 그 묶음만 묻고, 모두 보기로 푼다', async () => {
    const c = setup(); show('b1');
    await screen.findByTestId('setting-log-batch');
    expect(c.settingChanges).toHaveBeenLastCalledWith({ batchId: 'b1' });
    fireEvent.click(screen.getByRole('button', { name: '모두 보기' }));
    await waitFor(() => expect(c.settingChanges).toHaveBeenLastCalledWith({}));
    // 탭을 오가도 풀린 채다.
    fireEvent.click(screen.getByRole('radio', { name: /맡은 에이전트/ }));
    openLog();
    await screen.findByTestId('setting-change-c1');
    expect(screen.queryByTestId('setting-log-batch')).toBeNull();
  });

  it('이어 읽기가 실패해도 읽은 것은 남는다', async () => {
    const c = setup({ settingChanges: vi.fn(async (q?: { before?: string }) => { if (q?.before) throw new Error('x'); return page([row({})], { next: 'c1' }); }) });
    show(); openLog();
    fireEvent.click(await screen.findByTestId('setting-log-more'));
    expect(await screen.findByRole('alert')).toBeTruthy();
    expect(c.settingChanges).toHaveBeenLastCalledWith({ before: 'c1' });
    expect(screen.getByTestId('setting-change-c1')).toBeTruthy();
  });
});

describe('되돌리기', () => {
  const open = async () => { show(); openLog(); fireEvent.click(await screen.findByTestId('setting-undo-c1')); await screen.findByTestId('setting-undo-field-model'); };

  it('그대로인 칸은 바로 되돌리고, 본 것의 해시를 보낸다', async () => {
    const c = setup(); await open();
    fireEvent.click(button('setting-undo-confirm'));
    await screen.findByTestId('setting-log-done');
    expect(c.applySettingRevert).toHaveBeenCalledWith('c1', ['model'], 'd1');
  });

  it('또 바뀐 칸은 고르기 전에는 누를 수 없고, 누가 바꿨는지 모르면 모른다고 적는다', async () => {
    const c = setup({ previewSettingRevert: vi.fn(async () => ({ id: 'c1', digest: 'd2', fields: { model: { state: 'changed', before: 'm1', after: 'm2', now: 'm3' } } })) });
    await open();
    expect(button('setting-undo-confirm').disabled).toBe(true);
    expect((screen.getByTestId('setting-undo-model-before') as HTMLInputElement).checked).toBe(false);
    expect((screen.getByTestId('setting-undo-model-now') as HTMLInputElement).checked).toBe(false);
    expect(screen.getByTestId('setting-undo-field-model').textContent).toContain('누가 바꿨는지 모른다');
    fireEvent.click(screen.getByTestId('setting-undo-model-now'));
    expect(button('setting-undo-confirm').textContent).toBe('그대로 두기');
    fireEvent.click(screen.getByTestId('setting-undo-model-before'));
    fireEvent.click(button('setting-undo-confirm'));
    await waitFor(() => expect(c.applySettingRevert).toHaveBeenCalledWith('c1', ['model'], 'd2'));
  });

  it('지금 값으로 두기로 하면 아무것도 보내지 않고 닫는다', async () => {
    const c = setup({ previewSettingRevert: vi.fn(async () => ({ id: 'c1', digest: 'd2', fields: { model: { state: 'changed', before: 'm1', after: 'm2', now: 'm3' } } })) });
    await open();
    fireEvent.click(screen.getByTestId('setting-undo-model-now'));
    fireEvent.click(button('setting-undo-confirm'));
    expect(screen.queryByTestId('setting-undo-dialog')).toBeNull();
    expect(c.applySettingRevert).not.toHaveBeenCalled();
  });

  it('승인 안 된 자동화라 못 켰으면 그 까닭을 적는다', async () => {
    setup({ applySettingRevert: vi.fn(async () => { throw new ApiError(409, 'not_approved', 'not_approved'); }) });
    await open();
    fireEvent.click(button('setting-undo-confirm'));
    expect((await screen.findByTestId('setting-undo-error')).textContent).toContain('승인되지 않은 자동화');
  });

  it('보낸 사이 값이 바뀌었으면 다시 읽고 다시 고르게 한다', async () => {
    const views = [
      { id: 'c1', digest: 'd1', fields: { model: { state: 'same', before: 'm1', after: 'm2' } } },
      { id: 'c1', digest: 'd2', fields: { model: { state: 'changed', before: 'm1', after: 'm2', now: 'm3' } } },
    ];
    setup({ previewSettingRevert: vi.fn(async () => views.shift()), applySettingRevert: vi.fn(async () => { throw new ApiError(409, 'settings_changed', 'x'); }) });
    await open();
    fireEvent.click(button('setting-undo-confirm'));
    expect((await screen.findByTestId('setting-undo-error')).textContent).toContain('그 사이 값이 또 바뀌어');
    await screen.findByTestId('setting-undo-model-before');
    expect(button('setting-undo-confirm').disabled).toBe(true);
  });

  it('자동화 글이 내 이름으로 나가게 되면 보낼 글 전부를 보이고, 잃는 수신 키를 적는다', async () => {
    const f = { body: { before: '첫 줄\n둘째 줄', after: '첫 줄\n바뀐 줄' }, trigger: { before: { kind: 'webhook' }, after: { kind: 'webhook' } } };
    setup({
      settingChanges: vi.fn(async () => page([row({ kind: 'automation', action: 'automation.updated', targetId: 'a', targetName: '아침', fields: f })])),
      previewSettingRevert: vi.fn(async () => ({ id: 'c1', digest: 'd', speaksAsOwner: true, fields: { body: { state: 'same', ...f.body }, trigger: { state: 'same', ...f.trigger } } })),
    });
    show(); openLog();
    fireEvent.click(await screen.findByTestId('setting-undo-c1'));
    const speaks = await screen.findByTestId('setting-undo-speaks');
    expect(speaks.querySelector('pre')!.textContent).toBe('첫 줄\n둘째 줄');
    expect(screen.getByTestId('setting-undo-stays').textContent).toContain('수신 키');
    fireEvent.click(within(screen.getByTestId('setting-undo-field-body')).getByRole('checkbox'));
    expect(screen.queryByTestId('setting-undo-speaks')).toBeNull();
  });

  const openWith = async (kind: 'automation' | 'skill', view: Record<string, unknown>) => {
    setup({
      settingChanges: vi.fn(async () => page([row({ kind, action: `${kind}.updated`, targetId: 'a', targetName: '아침', fields: { enabled: { before: true, after: false } } })])),
      previewSettingRevert: vi.fn(async () => ({ id: 'c1', digest: 'd', ...view })),
    });
    show(); openLog();
    fireEvent.click(await screen.findByTestId('setting-undo-c1'));
    await screen.findByTestId('setting-undo-confirm');
  };

  it('지금 본문이 가려졌으면 서버의 표시와 관계없이 되돌릴 본문 전부를 보인다', async () => {
    const body = { state: 'changed', before: '첫 줄\n둘째 줄', after: '첫 줄\n그때 줄', nowWithheld: true };
    await openWith('automation', { speaksAsOwner: false, fields: { body } });
    fireEvent.click(await screen.findByTestId('setting-undo-body-before'));
    expect(screen.getByTestId('setting-undo-speaks').querySelector('pre')!.textContent).toBe('첫 줄\n둘째 줄');
    cleanup();
    await openWith('skill', { confirmsSkill: true, fields: { body } });
    const field = await screen.findByTestId('setting-undo-field-body');
    expect(field.textContent).toContain('첫 줄');
    expect(field.textContent).toContain('둘째 줄');
    expect(screen.queryByTestId('setting-undo-speaks')).toBeNull();
  });

  it('또 바뀐 본문은 그때가 아니라 지금과 견준 줄을 보인다', async () => {
    await openWith('automation', { speaksAsOwner: false, fields: { body: { state: 'changed', before: '가\n옛 줄', after: '가\n그때 줄', now: '가\n지금 줄' } } });
    const label = (await screen.findByTestId('setting-undo-body-before')).closest('label')!;
    expect(label.textContent).toContain('지금 줄');
    expect(label.textContent).not.toContain('그때 줄');
  });

  it('켜짐만 되돌려 다시 켜면 지금 본문으로 돈다고 알린다', async () => {
    const enabled = { state: 'same', before: true, after: false };
    await openWith('automation', { speaksAsOwner: false, fields: { enabled } });
    expect((await screen.findByTestId('setting-undo-on')).textContent).toContain('지금 저장된 그대로');
    cleanup();
    await openWith('automation', { speaksAsOwner: false, fields: { enabled, body: { state: 'same', before: '옛', after: '새' } } });
    await screen.findByTestId('setting-undo-field-body');
    expect(screen.queryByTestId('setting-undo-on')).toBeNull();
    fireEvent.click(within(screen.getByTestId('setting-undo-field-body')).getByRole('checkbox'));
    expect(screen.getByTestId('setting-undo-on')).toBeTruthy();
    cleanup();
    await openWith('automation', { speaksAsOwner: false, fields: { enabled: { state: 'same', before: false, after: true } } });
    await screen.findByTestId('setting-undo-field-enabled');
    expect(screen.queryByTestId('setting-undo-on')).toBeNull();
  });
});

describe('값 가리기', () => {
  it('여러 줄 값을 줄바꿈까지 그대로 보낸다', async () => {
    const c = setup(); show(); openLog();
    fireEvent.click(await screen.findByTestId('setting-withhold-open'));
    fireEvent.change(screen.getByTestId('setting-withhold-value'), { target: { value: 'line-one\nline-two' } });
    expect(screen.getByTestId('setting-withhold-lines')).toBeTruthy();
    fireEvent.click(button('setting-withhold-find'));
    await waitFor(() => expect(c.withholdSettingValue).toHaveBeenCalledWith('line-one\nline-two', false));
  });

  const start = async () => { show(); openLog(); fireEvent.click(await screen.findByTestId('setting-withhold-open')); };
  const type = (v: string) => fireEvent.change(screen.getByTestId('setting-withhold-value'), { target: { value: v } });

  it('8자부터 찾고, 몇 곳인지 보인 뒤에 가리며, 안내 둘이 있다', async () => {
    const c = setup(); await start();
    expect(screen.getByTestId('setting-withhold-no-skills')).toBeTruthy();
    expect(screen.getByTestId('setting-withhold-live').textContent).toContain('먼저 지운다');
    expect(screen.getByTestId('setting-withhold-value').getAttribute('data-masked')).toBe('true');
    type('short'); expect(button('setting-withhold-find').disabled).toBe(true);
    type('long-enough'); fireEvent.click(button('setting-withhold-find'));
    const apply = await screen.findByTestId('setting-withhold-apply');
    expect(apply.textContent).toBe('3곳에서 가리기');
    expect(c.withholdSettingValue.mock.calls).toEqual([['long-enough', false]]);
    fireEvent.click(apply);
    expect((await screen.findByRole('status')).textContent).toContain('3곳에서 가렸다');
    expect(c.withholdSettingValue).toHaveBeenLastCalledWith('long-enough', true);
  });

  it('없으면 창을 두고 없다고 말한다', async () => {
    setup({ withholdSettingValue: vi.fn(async () => ({ ...FOUND, changes: 0, cards: 0, waitingCards: 0 })) }); await start();
    type('long-enough'); fireEvent.click(button('setting-withhold-find'));
    expect((await screen.findByTestId('setting-withhold-error')).textContent).toContain('이 값이 없다');
  });

  it('관리자에게는 스킬 안내가 없고, 서버가 못 가리면 버튼이 없다', async () => {
    useActiveStore.getState().set({ me: { ...acc('me', 'jo'), isAdmin: true } });
    setup(); await start();
    expect(screen.queryByTestId('setting-withhold-no-skills')).toBeNull();
    cleanup();
    setup({ settingChanges: vi.fn(async () => page([row({})], { canWithhold: false })) }); show(); openLog();
    await screen.findByTestId('setting-change-c1');
    expect(screen.queryByTestId('setting-withhold-open')).toBeNull();
  });
});

it('스레드 줄의 「기록」이 그 묶음을 연다', () => {
  setup();
  const onOpenSettings = vi.fn();
  render(<MessageItem onOpenSettings={onOpenSettings} message={msg('m1', 'c1', 1, 'x', 'helper', {
    kind: 'system', threadRootId: 't1', meta: { settingChange: { batchId: 'b1' }, i18n: { key: 'system.setting.changed', args: { agentId: 'helper', n: 1, names: 'worker' } } },
  })} />);
  // 시안은 이름줄 없는 한 줄이다.
  expect(screen.getByTestId('author-gutter').getAttribute('data-system')).toBe('record');
  fireEvent.click(screen.getByTestId('setting-change-open'));
  expect(onOpenSettings).toHaveBeenCalledWith('setting-changes', 'b1');
});

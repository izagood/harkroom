/**
 * 설정 변경 승인 카드 — 재는 것: 정하는 사람이 아니면 내용도 버튼도 없고 서버에 묻지도 않는다 · 내용이 보인 뒤에만 승인이 풀린다 ·
 * 보인 내용의 해시를 보낸다 · 긴 글은 바뀐 줄만 · 세지 못한 수는 0 이 아니다 · 저장 실패는 다시 누를 수 있다 · 끝난 카드의 결과.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, act, waitFor } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { SettingAskCard, changedLines, readSettingAsk } from '../src/components/SettingAskCard';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { ApiError } from '../src/lib/api';
import { acc } from './helpers/fakeApi';

const card = (over: Record<string, unknown> = {}): MessageRow => ({
  id: 'm1', seq: 1, channelId: 'c1', threadRootId: 't1', authorId: 'agent-1', body: 'server text',
  kind: 'user', createdAt: '', editedAt: null, reactions: [], attachments: [],
  meta: {
    kind: 'ask', ask: { options: [{ id: 'approve_once', label: 'a' }, { id: 'deny', label: 'b' }], to: { kind: 'human' } },
    permissionRequest: { requestId: 'r1', agentId: 'agent-1', ownerAccountId: 'own', kind: 'setting', ...over },
  },
} as unknown as MessageRow);
const EDIT = {
  requestId: 'r1', digest: 'd1', why: ['self_change'], losses: null, pausedSecretGrants: 0,
  changes: [{ action: 'agent.updated', agentId: 'agent-1', name: 'builder', fields: { instructions: { before: 'one\ntwo\nthree', after: 'one\n2\nthree' }, model: { beforeWithheld: true, after: 'm2' } } }],
};
const DELETE = {
  requestId: 'r1', digest: 'd2', why: ['delete'], pausedSecretGrants: 0,
  changes: [{ action: 'agent.deleted', agentId: 'x', name: 'old-bot', fields: { deleted: { before: false, after: true } } }],
  losses: { memories: 3, tokens: null, secretGrants: 0, reservations: 1, automations: { names: ['weekly'], others: 2 } },
};

function setup(over: Record<string, unknown> = {}) {
  const c = { settingApproval: vi.fn(async () => EDIT as unknown), approveSettingApproval: vi.fn(async () => null as unknown), answerAsk: vi.fn(async () => null), ...over };
  setController(c as unknown as Controller);
  return c;
}
const show = (m: MessageRow) => render(<SettingAskCard message={m} ask={readSettingAsk(m.meta)!} />);
const approve = () => screen.getByTestId('setting-ask-approve') as HTMLButtonElement;
const me = (id: string) => useActiveStore.getState().set({
  me: acc(id, id), accounts: { own: acc('own', 'jo'), 'agent-1': acc('agent-1', 'builder', 'agent') },
});

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  me('own');
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); vi.useRealTimers(); cleanup(); });

describe('SettingAskCard', () => {
  it('설정 변경 카드만 읽는다', () => {
    expect(readSettingAsk(card({ kind: 'secret' }).meta)).toBeNull();
    expect(readSettingAsk({})).toBeNull();
    expect(readSettingAsk(card().meta)?.status).toBe('pending');
  });

  it('정하는 사람이 아니면 내용을 묻지 않고 버튼도 없다', () => {
    me('else');
    const c = setup();
    show(card());
    expect(c.settingApproval).not.toHaveBeenCalled();
    expect(screen.queryByTestId('setting-ask-approve')).toBeNull();
    expect(screen.queryByTestId('setting-ask-deny')).toBeNull();
    expect(screen.getByTestId('setting-ask-waiting').textContent).toContain('jo의 결정을 기다린다');
  });

  it('바뀐 줄과 까닭이 보이고 0.5초 뒤에 풀리며, 보인 내용의 해시를 보낸다', async () => {
    vi.useFakeTimers();
    const c = setup();
    show(card());
    expect(approve().disabled).toBe(true);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(screen.getByTestId('setting-ask-why').textContent).toContain('자기 자신의 설정을 바꾼다');
    const text = screen.getByTestId('setting-ask-field-instructions').textContent!;
    expect(text).toContain('− two');
    expect(text).toContain('+ 2');
    expect(text).not.toContain('three');
    expect(text).toContain('… 1줄은 그대로다');
    expect(text).toContain('3줄 가운데 1줄 추가, 1줄 삭제');
    expect(screen.getByTestId('setting-ask-field-model').textContent).toContain('가린 값');
    await act(async () => { await vi.advanceTimersByTimeAsync(400); });
    expect(approve().disabled).toBe(true);
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    await act(async () => { fireEvent.click(approve()); });
    expect(c.approveSettingApproval).toHaveBeenCalledWith('m1', 'c1', 'd1');
  });

  it('채널은 이름으로 적고, 못 보는 채널은 그렇게 말한다', async () => {
    const move = { action: 'channel.member.added', agentId: 'x', name: 'old-bot', fields: { channels: { before: [], after: ['gone'] } } };
    setup({ settingApproval: vi.fn(async () => ({ ...EDIT, changes: [move] })) });
    show(card());
    expect((await screen.findByTestId('setting-ask-change')).textContent).toContain('old-bot · 채널에 넣는다');
    expect(screen.getByTestId('setting-ask-field-channels').textContent).toContain('(없음) → 에서내가 볼 수 없는 채널');
  });

  it('쓰는 차례는 지금과 바꾼 뒤를 줄마다 회사·개인과 함께 적는다', async () => {
    const pool = {
      before: [{ id: 'a', name: 'pool a1', kind: 'pool', pool: 'main', side: 'company', order: 1 }],
      after: [{ id: 'b', name: 'pool b2', kind: 'pool', pool: 'home', side: 'personal', order: 1 }, { id: 'c', name: 'local', kind: 'local', anyDevice: true, order: 2 }, { id: 'd', name: 'claude-code login 11e413', kind: 'local', side: 'company', order: 3 }, { id: 'e', name: 'theirs', kind: 'pool', order: 4 }],
    };
    setup({ settingApproval: vi.fn(async () => ({ ...EDIT, why: ['pool_crosses'], changes: [{ action: 'agent.updated', agentId: 'x', name: 'old-bot', fields: { pool } }] })) });
    show(card());
    const text = (await screen.findByTestId('setting-ask-field-pool')).textContent;
    expect(text).toBe('쓰는 차례지금1. main (pool a1) · 회사바꾼 뒤1. home (pool b2) · 개인2. 돌릴 기기에 로그인한 계정 · 회사/개인 표시 없음3. 기기 로그인 (claude-code login 11e413) · 회사4. theirs · 회사/개인 모름');
  });

  it('한 묶음에 줄이 둘이면 지금과 바꾼 뒤를 모두 단계로 적는다', async () => {
    const line = (name: string, order: number) => ({ id: name, name, kind: 'pool', side: 'company', order });
    const pool = { before: [line('A', 1), line('B', 2)], after: [line('A', 1), line('B', 1)] };
    setup({ settingApproval: vi.fn(async () => ({ ...EDIT, why: ['pool_crosses'], changes: [{ action: 'agent.updated', agentId: 'x', name: 'old-bot', fields: { pool } }] })) });
    show(card());
    const text = (await screen.findByTestId('setting-ask-field-pool')).textContent;
    expect(text).toBe('쓰는 차례지금1단계 · A · 회사2단계 · B · 회사바꾼 뒤1단계 · A · 회사1단계 · B · 회사');
  });

  it('지우기는 함께 사라지는 것을 적고, 세지 못한 것은 모름이라고 한다', async () => {
    setup({ settingApproval: vi.fn(async () => DELETE) });
    show(card());
    const box = await screen.findByTestId('setting-ask-losses');
    expect(box.textContent).toContain('되돌릴 수 없다');
    expect(box.textContent).toContain('기억3개');
    expect(box.textContent).toContain('토큰모름');
    expect(box.textContent).toContain('지금까지 쓴 글은 남는다');
    expect(box.textContent).toContain('weekly, 다른 사람의 것 2개');
    expect(approve().textContent).toBe('승인하고 지우기');
    expect(screen.getByRole('heading').textContent).toBe('builder 가 「old-bot」 에이전트를 지우려 한다');
    cleanup();
    show(card({ status: 'granted', decidedBy: 'own' }));
    expect((await screen.findByTestId('setting-ask-losses')).textContent).not.toContain('거절하고');
    expect(screen.getByTestId('setting-ask-result').textContent).toContain('✓ 승인하고 지웠다');
  });

  it('스킬 카드는 내용을 보이고, 승인이 확인이 되는 때만 그렇게 알리며, 지우는 카드는 스킬이라고 말한다', async () => {
    const skill = { agentId: null, skillSlug: 'pr-recipe', name: 'pr-recipe' };
    const body = { before: null, after: 'run it' };
    setup({ settingApproval: vi.fn(async () => ({ ...EDIT, why: ['skill_tools'], changes: [{ ...skill, action: 'skill.created', confirmsSkill: true, fields: { body } }] })) });
    show(card());
    expect((await screen.findByTestId('setting-ask-change')).textContent).toContain('pr-recipe · 스킬을 새로 만든다');
    expect(screen.getByTestId('setting-ask-field-body').textContent).toContain('스킬 내용');
    expect(screen.getByTestId('setting-ask-why').textContent).toContain('도구를 허락하거나');
    expect(screen.getByTestId('setting-ask-confirms').textContent).toContain('확인한 것이 되어');
    cleanup();
    setup({ settingApproval: vi.fn(async () => ({ ...DELETE, losses: null, changes: [{ ...skill, action: 'skill.deleted', fields: {} }] })) });
    show(card());
    expect((await screen.findByTestId('setting-ask-change')).textContent).toContain('스킬을 지운다');
    expect(screen.getByRole('heading').textContent).toBe('builder 가 「pr-recipe」 스킬을 지우려 한다');
    expect(screen.getByTestId('setting-ask-change').textContent).toContain('지우지 말고 꺼 달라고 한다');
    expect(screen.queryByTestId('setting-ask-confirms')).toBeNull();
    expect(approve().textContent).toBe('승인하고 지우기');
  });

  it('자동화를 만드는 카드는 조건·채널을 말로 적고, 승인하면 내 이름으로 나간다고 알린다', async () => {
    useActiveStore.getState().set({ channels: [{ id: 'c1', name: 'task' }] as never });
    setup({ settingApproval: vi.fn(async () => ({ ...EDIT, why: ['not_asked'], changes: [{
      action: 'automation.created', agentId: null, automationId: null, name: 'morning', speaksAsOwner: true,
      fields: {
        body: { before: null, after: '@builder look' }, channelId: { before: null, after: 'c1' }, enabled: { before: null, after: true },
        trigger: { before: null, after: { kind: 'failure', channelIds: ['c1', 'c9'] } },
      },
    }] })) });
    show(card());
    expect((await screen.findByTestId('setting-ask-change')).textContent).toContain('morning · 자동화를 새로 만든다');
    expect(screen.getByTestId('setting-ask-field-channelId').textContent).toContain('#task');
    expect(screen.getByTestId('setting-ask-field-trigger').textContent).toContain('#task, ');
    expect(screen.getByTestId('setting-ask-field-enabled').textContent).toContain('켬');
    expect(screen.getByTestId('setting-ask-field-body').textContent).toContain('+ @builder look');
    expect(screen.getByTestId('setting-ask-speaks').textContent).toContain('내 이름으로');
  });

  it('에이전트가 쓴 본문을 고치는 카드는 내 이름으로 나간다고 하지 않는다', async () => {
    setup({ settingApproval: vi.fn(async () => ({ ...EDIT, changes: [{
      action: 'automation.updated', agentId: null, automationId: 'a1', name: 'morning', fields: { body: { before: 'one', after: 'two' } },
    }] })) });
    show(card());
    await screen.findByTestId('setting-ask-field-body');
    expect(screen.queryByTestId('setting-ask-speaks')).toBeNull();
  });

  it('자동화를 지우는 카드는 자동화라고 말한다', async () => {
    setup({ settingApproval: vi.fn(async () => ({ ...DELETE, losses: null, changes: [{ action: 'automation.deleted', agentId: null, automationId: 'a1', name: 'nightly', fields: { deleted: { before: false, after: true } } }] })) });
    show(card());
    await screen.findByTestId('setting-ask-change');
    expect(screen.getByRole('heading').textContent).toBe('builder 가 「nightly」 자동화를 지우려 한다');
    expect(approve().textContent).toBe('승인하고 지우기');
    expect(screen.queryByTestId('setting-ask-speaks')).toBeNull();
  });

  it('저장하지 못하면 까닭을 적고 다시 누를 수 있다', async () => {
    const c = setup({ approveSettingApproval: vi.fn(async () => ({ status: 503, code: 'x', message: '' })) });
    show(card());
    await waitFor(() => expect(approve().disabled).toBe(false), { timeout: 2000 });
    fireEvent.click(approve());
    expect((await screen.findByTestId('setting-ask-note')).textContent).toContain('저장됐는지 확인하지 못했다 · 서버가 답하지 않았다');
    expect(approve().disabled).toBe(false);
    expect(c.settingApproval).toHaveBeenCalledTimes(1);
  });

  it('서버가 거절했으면 저장하지 못했다고 말하고, 끝난 카드에는 그 안내가 남지 않는다', async () => {
    setup({
      settingApproval: vi.fn(async () => ({ ...EDIT, pausedSecretGrants: 2 })),
      approveSettingApproval: vi.fn(async () => ({ status: 409, code: 'setting_change_off', message: '' })),
    });
    const { rerender, container } = show(card());
    await waitFor(() => expect(approve().disabled).toBe(false), { timeout: 2000 });
    fireEvent.click(approve());
    expect((await screen.findByTestId('setting-ask-note')).textContent).toContain('저장하지 못했다 · 설정 변경 기능이 꺼져 있다');
    expect(container.textContent).toContain('비밀 허락 2건이 멈추고');
    const done = card({ status: 'granted', decidedBy: 'own' });
    rerender(<SettingAskCard message={done} ask={readSettingAsk(done.meta)!} />);
    expect(screen.queryByTestId('setting-ask-note')).toBeNull();
    expect(container.textContent).not.toContain('비밀 허락');
  });

  it('그 사이 설정이 바뀌었으면 적용하지 않았다고 말한다', async () => {
    setup({ approveSettingApproval: vi.fn(async () => ({ status: 409, code: 'settings_changed', message: '' })) });
    show(card());
    await waitFor(() => expect(approve().disabled).toBe(false), { timeout: 2000 });
    fireEvent.click(approve());
    expect((await screen.findByTestId('setting-ask-note')).textContent).toContain('적용하지 않았다');
  });

  it('내용을 못 받아도 거절은 된다', async () => {
    const c = setup({ settingApproval: vi.fn(async () => { throw new ApiError(503, 'x', 'x'); }) });
    show(card());
    expect(await screen.findByTestId('setting-ask-load-failed')).toBeTruthy();
    expect(approve().disabled).toBe(true);
    await act(async () => { fireEvent.click(screen.getByTestId('setting-ask-deny')); });
    expect(c.answerAsk).toHaveBeenCalledWith('m1', 'deny', 'c1');
  });

  it('끝난 카드의 결과', () => {
    setup();
    for (const [over, want] of [
      [{ status: 'granted', decidedBy: 'own' }, '✓ 승인하고 바꿨다'],
      [{ status: 'denied', decidedBy: 'own' }, '✗ 거절함'],
      [{ status: 'obsolete', obsoleteReason: 'revoked' }, '▲ 닫힘 · 설정 변경을 맡긴 것을 거뒀다'],
      [{ status: 'obsolete', obsoleteReason: 'changed' }, '▲ 닫힘 · 그 사이'],
      [{ status: 'expired' }, '▲ 만료됨'],
    ] as const) {
      show(card(over));
      expect(screen.getByTestId('setting-ask-result').textContent).toContain(want);
      expect(screen.queryByTestId('setting-ask-approve')).toBeNull();
      cleanup();
    }
  });

  it('바뀐 줄만 내고, 떨어진 두 곳 사이의 안 바뀐 줄은 수로 접는다', () => {
    expect(changedLines('', 'a')).toEqual({ lines: [{ mark: '+', text: 'a' }], total: 0, added: 1, removed: 0 });
    expect(changedLines('a\na', 'a').lines).toEqual([{ same: 1 }, { mark: '−', text: 'a' }]);
    const a = Array.from({ length: 40 }, (_, i) => `line ${i + 1}`);
    const b = a.map((l, i) => (i === 2 ? 'third' : i === 36 ? 'late' : l));
    expect(changedLines(a.join('\n'), b.join('\n'))).toEqual({
      lines: [
        { same: 2 }, { mark: '−', text: 'line 3' }, { mark: '+', text: 'third' },
        { same: 33 }, { mark: '−', text: 'line 37' }, { mark: '+', text: 'late' }, { same: 3 },
      ],
      total: 40, added: 2, removed: 2,
    });
    // 너무 크면 견주지 않고 통째로 적는다.
    const big = (p: string) => Array.from({ length: 1100 }, (_, i) => (i === 500 ? 'x' : `${p}${i}`)).join('\n');
    expect(changedLines(big('a'), big('b'))).toMatchObject({ added: 1100, removed: 1100 });
  });
});

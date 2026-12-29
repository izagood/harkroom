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
    expect(text).toContain('안 바뀐 2줄은 뺐다');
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

  it('지우기는 함께 사라지는 것을 적고, 세지 못한 것은 모름이라고 한다', async () => {
    setup({ settingApproval: vi.fn(async () => DELETE) });
    show(card());
    const box = await screen.findByTestId('setting-ask-losses');
    expect(box.textContent).toContain('되돌릴 수 없다');
    expect(box.textContent).toContain('기억3개');
    expect(box.textContent).toContain('토큰모름');
    expect(box.textContent).toContain('weekly, 다른 사람의 것 2개');
    expect(approve().textContent).toBe('승인하고 지우기');
  });

  it('저장하지 못하면 까닭을 적고 다시 누를 수 있다', async () => {
    const c = setup({ approveSettingApproval: vi.fn(async () => ({ status: 503, code: 'x', message: '' })) });
    show(card());
    await waitFor(() => expect(approve().disabled).toBe(false), { timeout: 2000 });
    fireEvent.click(approve());
    expect((await screen.findByTestId('setting-ask-note')).textContent).toContain('저장하지 못했다 · 서버가 답하지 않았다');
    expect(approve().disabled).toBe(false);
    expect(c.settingApproval).toHaveBeenCalledTimes(1);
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

  it('앞뒤로 같은 줄은 빼고 바뀐 줄만 낸다', () => {
    expect(changedLines('', 'a')).toEqual({ lines: [{ mark: '+', text: 'a' }], same: 0 });
    expect(changedLines('a\na', 'a').lines).toEqual([{ mark: '−', text: 'a' }]);
  });
});

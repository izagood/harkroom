/**
 * 소유자 확인 카드 — 재는 것: 소유자가 아니면 내용도 버튼도 없고 서버에 묻지도 않는다 · 내용이 보인 뒤에만 허락이 풀린다 ·
 * 보인 내용의 해시를 보낸다 · 내용이 바뀌었으면 다시 받는다 · 못 받아도 거절은 된다 · 끝난 카드의 결과.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, act, waitFor } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { OwnerAskCard, readOwnerAsk } from '../src/components/OwnerAskCard';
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
    permissionRequest: { requestId: 'r1', agentId: 'agent-1', ownerAccountId: 'own', askerAccountId: 'ask', kind: 'secret', ...over },
  },
} as unknown as MessageRow);
const SECRET = { requestId: 'r1', kind: 'secret', name: 'prod-db', digest: 'd1' };
const API = { requestId: 'r1', kind: 'api', name: 'billing', digest: 'd2', method: 'GET', url: 'https://api.example.com/v1/x', query: ['customer', null] };

function setup(over: Record<string, unknown> = {}) {
  const c = { ownerApproval: vi.fn(async () => SECRET as unknown), approveOwnerApproval: vi.fn(async () => null as unknown), answerAsk: vi.fn(async () => null), ...over };
  setController(c as unknown as Controller);
  return c;
}
const show = (m: MessageRow) => render(<OwnerAskCard message={m} ask={readOwnerAsk(m.meta)!} />);
const allow = () => screen.getByTestId('owner-ask-allow') as HTMLButtonElement;
const me = (id: string) => useActiveStore.getState().set({
  me: acc(id, id), accounts: { own: acc('own', 'jo'), ask: { ...acc('ask', 'minho'), displayName: '민호' }, 'agent-1': acc('agent-1', 'builder', 'agent') },
});

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  me('own');
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); vi.useRealTimers(); cleanup(); });

describe('OwnerAskCard', () => {
  it('비밀·외부 API 카드만 읽는다', () => {
    expect(readOwnerAsk(card({ kind: 'tool' }).meta)).toBeNull();
    expect(readOwnerAsk({})).toBeNull();
    expect(readOwnerAsk(card().meta)?.status).toBe('pending');
  });

  it('소유자가 아니면 내용을 묻지 않고 버튼도 없다', () => {
    me('ask');
    const c = setup();
    show(card());
    expect(c.ownerApproval).not.toHaveBeenCalled();
    expect(screen.queryByTestId('owner-ask-allow')).toBeNull();
    expect(screen.queryByTestId('owner-ask-deny')).toBeNull();
    expect(screen.getByTestId('owner-ask-waiting').textContent).toBe('소유자 jo의 결정을 기다린다');
  });

  it('내용이 보이고 0.5초 뒤에 풀리고, 보인 내용의 해시를 보낸다', async () => {
    vi.useFakeTimers();
    const c = setup();
    show(card());
    expect(allow().disabled).toBe(true);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(screen.getByText('prod-db')).toBeTruthy();
    await act(async () => { await vi.advanceTimersByTimeAsync(400); });
    expect(allow().disabled).toBe(true);
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(allow().disabled).toBe(false);
    await act(async () => { fireEvent.click(allow()); });
    expect(c.approveOwnerApproval).toHaveBeenCalledWith('m1', 'c1', 'd1');
  });

  it('주소는 칸 이름만 보인다', async () => {
    setup({ ownerApproval: vi.fn(async () => API) });
    show(card({ kind: 'api' }));
    await waitFor(() => expect(screen.getByTestId('owner-ask-address').textContent).toBe('GET https://api.example.com/v1/x?customer=•••&(이름 없는 칸)=•••'));
    expect(screen.getByText('가린 값이 있음 · 2개 · 질의는 칸 이름만 보인다')).toBeTruthy();
  });

  it('그 사이 내용이 바뀌었으면 허락하지 않고 다시 받는다', async () => {
    const c = setup({ approveOwnerApproval: vi.fn(async () => ({ status: 409, code: 'content_changed', message: '' })) });
    show(card());
    await waitFor(() => expect(allow().disabled).toBe(false), { timeout: 2000 });
    fireEvent.click(allow());
    await waitFor(() => expect(c.ownerApproval).toHaveBeenCalledTimes(2));
    expect(screen.getByTestId('owner-ask-note').textContent).toContain('허락하지 않았다');
    expect(allow().disabled).toBe(true);
  });

  it('못 받으면 허락은 잠기고 거절은 된다. 다시 시도할 수 있다', async () => {
    const c = setup({ ownerApproval: vi.fn(async () => { throw new ApiError(500, 'internal', 'x'); }) });
    show(card());
    await waitFor(() => screen.getByTestId('owner-ask-load-failed'));
    expect(screen.getByTestId('owner-ask-load-failed').textContent).toContain('까닭을 알 수 없다 (internal)');
    expect(allow().disabled).toBe(true);
    fireEvent.click(screen.getByTestId('owner-ask-deny'));
    await waitFor(() => expect(c.answerAsk).toHaveBeenCalledWith('m1', 'deny', 'c1'));
    fireEvent.click(screen.getByTestId('owner-ask-retry'));
    await waitFor(() => expect(c.ownerApproval).toHaveBeenCalledTimes(2));
  });

  it('소유자나 권한이 바뀌었으면 버튼을 거둔다', async () => {
    setup({ ownerApproval: vi.fn(async () => { throw new ApiError(403, 'forbidden', 'x'); }) });
    show(card());
    await waitFor(() => screen.getByTestId('owner-ask-gone'));
    expect(screen.queryByTestId('owner-ask-allow')).toBeNull();
    expect(screen.queryByTestId('owner-ask-waiting')).toBeNull();
    const text = screen.getByTestId('owner-ask-card').textContent ?? '';
    expect(text).toContain('jo의 비밀 하나를');
    expect(text).not.toContain('—');
  });

  it.each([
    [{ status: 'denied', decidedBy: 'own', decidedAt: '2026-12-25T13:31:00Z' }, /^✕ 거절함 · jo · .*\d+:31 · 값을 열지 않았다$/],
    [{ status: 'expired' }, /^⏱ 만료됨/],
    [{ status: 'granted', decidedBy: 'own', grantExpiresAt: '2000-01-01T00:00:00Z' }, /^⏱ 허락한 1시간이 지남/],
    [{ status: 'granted', decidedBy: 'own', grantExpiresAt: '2999-01-01T00:00:00Z' }, /^✓ .*한 번 쓸 수 있다$/],
    [{ status: 'granted', decidedBy: 'own', grantExpiresAt: '2000-01-01T00:00:00Z', usedAt: '2000-01-01T00:00:00Z' }, /^✓ .*값을 읽었다$/],
  ])('끝난 카드 %j', async (over, text) => {
    me('ask');
    setup();
    show(card(over));
    expect(screen.getByTestId('owner-ask-result').textContent).toMatch(text);
    expect(screen.queryByTestId('owner-ask-waiting')).toBeNull();
  });

  it('서버 승인 틀 안에 서고 시킨 사람의 핸들을 같이 보인다', () => {
    me('ask');
    setup();
    show(card());
    const frame = screen.getByTestId('card-frame');
    expect(frame.dataset.origin).toBe('server_grant');
    expect(screen.getByTestId('card-seal').textContent).toContain('서버 승인');
    expect(screen.getByTestId('card-caption').textContent).toContain('소유자 jo만');
    expect(screen.getByTestId('owner-ask-card').textContent).toContain('민호 @minho');
  });
});

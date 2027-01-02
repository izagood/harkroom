// s406 — 카드 「지금은 안 고름(보류)」 줄(시안 v1 안 B). 새 카드 틀(CardUi)과 controller.holdAsk 가 지키는 것:
// 줄은 보류할 수 있는 카드에만 선다 · 누른 뒤의 모습은 서버가 돌려준 `closedReason` 으로만 그린다(200 만 보고 「보류함」을 그리지 않는다).
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, act } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { HARKROOM_A2UI_CATALOG_ID } from '@harkroom/shared/a2ui';
import { CardUi } from '../src/components/CardUi';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { ApiError } from '../src/lib/api';
import { askHoldable } from '../src/lib/askHold';
import { serverCardClose } from '../src/lib/cardClose';
import { acc } from './helpers/fakeApi';

const ME = 'u-me';
const OTHER = 'u-other';
const askTree = [
  { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
  { version: '1.0', updateComponents: { surfaceId: 's1', components: [
    { id: 'root', component: 'Column', children: ['choice'] },
    { id: 'choice', component: 'ChoicePicker', options: [{ label: 'Yes', value: '0' }, { label: 'No', value: '1' }] },
  ] } },
];
const ask = (over: Record<string, unknown> = {}, meta: Record<string, unknown> = {}) => ({
  kind: 'ask', ask: { prompt: 'Which?', to: { kind: 'human' }, options: [{ id: 'opt-yes', label: 'Yes' }, { id: 'opt-no', label: 'No' }], ...over }, ...meta,
});
const msg = (meta: Record<string, unknown>): MessageRow => ({
  id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: '22222222-2222-4222-8222-222222222222', threadRootId: null,
  authorId: 'a1', body: 'hi', kind: 'user', meta, createdAt: '2026-01-01T00:00:00Z', editedAt: null, reactions: [], attachments: [],
} as unknown as MessageRow);
const card = (meta: Record<string, unknown>) =>
  render(<CardUi ui={askTree} origin="server_choice" message={msg(meta)} fallback={null} />);

let holdAsk: ReturnType<typeof vi.fn>;
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().reset();
  holdAsk = vi.fn().mockResolvedValue(null);
  setController({ holdAsk } as unknown as Controller);
  useActiveStore.getState().set({ me: acc(ME, 'alice'), accounts: { [ME]: acc(ME, 'alice'), [OTHER]: acc(OTHER, 'bob') } });
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('보류 줄 — 서는 카드', () => {
  it('사람 앞 열린 선택 카드의 맨 끝에 선다', () => {
    card(ask());
    const line = screen.getByTestId('card-hold');
    expect(line.textContent).toContain('지금은 안 고름(보류)');
    expect(line.textContent).toContain('카드는 남고 나중에 고를 수 있다');
    expect(line.className.split(/\s+/)).toEqual(expect.arrayContaining(['border-t', 'border-dashed', 'border-border-strong']));
  });

  it('권한·거울·머지 거절·사슬·멈춤 카드와 특정 계정 앞 카드에는 서지 않는다', () => {
    for (const k of ['permissionRequest', 'permissionMirror', 'mergeDenial', 'chainBackstop', 'loopStall', 'stuckCard', 'deviceWaitCard']) {
      expect(askHoldable({ meta: { [k]: {} } }, { kind: 'human' })).toBe(false);
    }
    expect(askHoldable({ meta: {} }, { kind: 'account' })).toBe(false);
    expect(askHoldable({ meta: {} }, { kind: 'human' })).toBe(true);
    card(ask({ to: { kind: 'account', accountId: ME } }));
    expect(screen.queryByTestId('card-hold')).toBeNull();
    cleanup();
    card(ask({}, { loopStall: { workId: 'w1' } }));
    expect(screen.queryByTestId('card-hold')).toBeNull();
  });

  it('에이전트 세션과 답한·닫힌 카드에는 서지 않는다', () => {
    useActiveStore.getState().set({ me: acc(ME, 'alice', 'agent') });
    card(ask());
    expect(screen.queryByTestId('card-hold')).toBeNull();
    cleanup();
    useActiveStore.getState().set({ me: acc(ME, 'alice') });
    for (const over of [{ answeredWith: 'opt-yes' }, { closedAt: '2026-12-05T12:58:00Z', closedReason: 'declined' }]) {
      card(ask(over));
      expect(screen.queryByTestId('card-hold')).toBeNull();
      cleanup();
    }
  });
});

describe('보류 줄 — 누름', () => {
  it('누르면 보류가 가고, 보내는 동안 줄이 「보류하는 중…」으로 바뀌며 선택지도 막힌다', async () => {
    let done!: (v: null) => void;
    holdAsk.mockReturnValue(new Promise((r) => { done = r; }));
    card(ask());
    fireEvent.click(screen.getByTestId('card-hold-button'));
    expect(holdAsk).toHaveBeenCalledWith('11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222');
    expect(screen.getByTestId('card-hold-busy').textContent).toBe('보류하는 중…');
    expect(screen.queryByTestId('card-hold-button')).toBeNull();
    expect(screen.getByTestId('card-holding').className).toContain('pointer-events-none');
    await act(async () => { done(null); });
    // 200 이 왔어도 이 줄은 「보류함」을 그리지 않는다 — 카드의 글(meta)이 바뀌어야 바뀐다.
    expect(screen.queryByTestId('card-status')).toBeNull();
    expect(screen.getByTestId('card-hold-button')).toBeTruthy();
  });

  it('거절은 줄 아래 한 줄로 — 409 는 회색, 못 보냄은 빨강', async () => {
    for (const [fail, text, cls] of [
      ['rejected', '보류하지 못했다 — 그 사이 답이 왔거나 카드가 닫혔다', 'text-fg-muted'],
      ['not_allowed', '이 카드는 보류할 수 없다', 'text-fg-muted'],
      ['network', '보내지 못했습니다. 다시 눌러 주세요.', 'text-danger'],
    ] as const) {
      holdAsk.mockResolvedValue(fail);
      card(ask());
      await act(async () => { fireEvent.click(screen.getByTestId('card-hold-button')); });
      const err = screen.getByTestId('card-hold-error');
      expect(err.textContent).toContain(text);
      expect(err.className).toContain(cls);
      expect(screen.getByTestId('card-hold-button')).toBeTruthy();
      cleanup();
    }
  });
});

describe('보류로 닫힌 카드', () => {
  const held = (over: Record<string, unknown> = {}) => ask({ closedAt: '2026-12-05T12:58:00Z', closedBy: ME, closedReason: 'held', ...over });

  it('내가 고를 사람 — 「⏸ 보류함 · 나중에 고를 수 있다」 + 그래도 고르기, 편 뒤에 보류 줄은 다시 없다', () => {
    card(held());
    const st = screen.getByTestId('card-status');
    expect(st.dataset.state).toBe('held');
    expect(st.textContent).toContain('⏸ 보류함');
    expect(st.textContent).toContain('나중에 고를 수 있다');
    expect(screen.queryByTestId('card-choice')).toBeNull();
    expect(screen.getByTestId('card-frame').dataset.mine).toBeUndefined();
    fireEvent.click(screen.getByTestId('card-pick-anyway'));
    expect(screen.getAllByTestId('card-choice').length).toBe(2);
    expect(screen.queryByTestId('card-hold')).toBeNull();
  });

  it('남이 보류했으면 누가 했는지 말한다', () => {
    card(held({ closedBy: OTHER }));
    expect(screen.getByTestId('card-status').textContent).toContain('bob 님이 보류함');
  });

  it('닫힘 사유는 서버 칸 그대로 읽는다 — held 는 held, 모르는 값은 declined', () => {
    expect(serverCardClose({ closedAt: 't', closedReason: 'held' }, undefined)).toBe('held');
    expect(serverCardClose({ closedAt: 't', closedReason: 'later' }, undefined)).toBe('declined');
  });
});

describe('controller.holdAsk — 응답으로만 그린다', () => {
  const run = async (closeAsk: ReturnType<typeof vi.fn>, message = vi.fn()) => {
    const upsertMessages = vi.fn();
    const c = Object.create(Controller.prototype) as Controller;
    Object.assign(c, { api: { closeAsk, message }, store: { getState: () => ({ upsertMessages }) } });
    return { out: await c.holdAsk('m1', 'c1'), upsertMessages };
  };

  it('까닭 held 를 실어 보내고, 돌아온 글을 그대로 넣는다 — 옛 서버가 declined 로 닫아 돌려주면 화면은 닫힘이다', async () => {
    const row = msg(ask({ closedAt: '2026-12-05T12:58:00Z', closedBy: ME, closedReason: 'declined' }));
    const closeAsk = vi.fn().mockResolvedValue(row);
    const { out, upsertMessages } = await run(closeAsk);
    expect(closeAsk).toHaveBeenCalledWith('c1', 'm1', 'held');
    expect(out).toBeNull();
    expect(upsertMessages).toHaveBeenCalledWith('c1', [row]);
    card(row.meta);
    expect(screen.getByTestId('card-status').dataset.state).toBe('closed');
    expect(screen.getByTestId('card-status').textContent).not.toContain('보류함');
  });

  it('409 는 카드를 다시 받아 맞추고 까닭을 돌려준다, 그 밖의 실패는 못 보냄이다', async () => {
    const fresh = msg(ask({ answeredWith: 'opt-yes' }));
    const message = vi.fn().mockResolvedValue(fresh);
    const a = await run(vi.fn().mockRejectedValue(new ApiError(409, 'hold_not_allowed', 'no')), message);
    expect(a.out).toBe('not_allowed');
    expect(message).toHaveBeenCalledWith('m1');
    expect(a.upsertMessages).toHaveBeenCalledWith(fresh.channelId, [fresh]);
    expect((await run(vi.fn().mockRejectedValue(new ApiError(409, 'conflict', 'no')), message)).out).toBe('rejected');
    expect((await run(vi.fn().mockRejectedValue(new ApiError(500, 'internal', 'no')))).out).toBe('network');
    expect((await run(vi.fn().mockRejectedValue(new Error('offline')))).out).toBe('network');
  });
});

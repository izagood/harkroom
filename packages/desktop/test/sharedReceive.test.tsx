import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { AgentView } from '@harkroom/shared';
import { ApiError } from '../src/lib/api';
import { AgentsSettings } from '../src/components/settings/AgentsSettings';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { acc } from './helpers/fakeApi';

const SHARED = '- 답은 결론부터 쓴다.';
const OWN = '글을 다듬는다.\n- 답은 결론부터 쓴다.';
const ID = 'a1';
const agent = (over: Partial<AgentView> = {}) => ({
  id: ID, handle: 'writer', displayName: 'writer', kind: 'agent', isAdmin: false, disabled: false, deleted: false,
  instructions: OWN, harness: 'claude-code', model: null, effort: null, workingDir: null, mentionPermission: 'auto',
  ownerAccountId: 'u1', invokeScope: 'community', credentialScope: 'none', invokers: [], delegates: [], mcpServers: [],
  assignment: null, runnerVersion: null, stopRequestedAt: null, stopAckedAt: null, lastTurnAt: null, avatarAttachmentId: null,
  sharedInstructions: false, ...over,
} as unknown as AgentView);
const current = (revision: number, body: string) => ({
  revision, body, authorId: 'u1', authorHandle: 'haneul', authorDisplayName: '하늘', revertedFrom: null, createdAt: '2026-01-02T03:04:05.000Z', redactedAt: null,
});

function show(a: AgentView, over: Record<string, unknown> = {}, opts: { writable?: boolean; onOpen?: (s: string) => void } = {}) {
  const calls = {
    listAgents: vi.fn(async () => [a]),
    updateAgent: vi.fn(async (_id: string, p: Partial<AgentView>): Promise<AgentView> => ({ ...a, ...p })),
    sharedInstructions: vi.fn(async () => ({ current: current(7, SHARED), maxLength: 4000, canEdit: true, canRedact: true, writable: opts.writable ?? true })),
    sharedInstructionsReceivers: vi.fn(async () => ({ revision: 7, agents: [
      { agentId: ID, handle: a.handle, displayName: a.displayName, ownerAccountId: a.ownerAccountId, setting: a.sharedInstructions ?? null, receives: a.sharedInstructions === true },
    ] })),
    previewSharedInstructions: vi.fn(async () => ({ token: 't', revision: 7, receivers: 1, agents: 1, grantsKept: 2, grantsSuspended: 1, affected: [
      { agentId: ID, handle: a.handle, displayName: a.displayName, ownerAccountId: 'u1', mine: true, receivesBefore: false, receivesAfter: true, grantsKept: 2, grantsSuspended: 1 },
    ] })),
    ...over,
  };
  setController({
    listPats: vi.fn(async () => []), agentMemory: vi.fn(async () => []),
    agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })), ...calls,
  } as unknown as Controller);
  render(<AgentsSettings targetId={`${ID}#profile`} {...(opts.onOpen ? { onOpenSection: opts.onOpen } : {})} />);
  return calls;
}
const field = async () => { const el = await screen.findByLabelText('에이전트 지시문') as HTMLTextAreaElement; await act(async () => {}); return el; };
const sw = () => screen.getByRole('switch', { name: '공통 지시문 받기' }) as HTMLInputElement;
const saveButton = () => screen.getByRole('button', { name: '저장' }) as HTMLButtonElement;
/** 허락을 다 셀 때까지 저장이 잠긴다 — 풀리면 누른다. */
const save = async () => { await waitFor(() => expect(saveButton().disabled).toBe(false)); fireEvent.click(saveButton()); };

/** 화면에 들어왔는지를 시험이 정한다 — jsdom 에는 IntersectionObserver 가 없다. */
function fakeScreen() {
  const live = new Set<{ cb: IntersectionObserverCallback; el: Element | null }>();
  vi.stubGlobal('IntersectionObserver', class {
    private me: { cb: IntersectionObserverCallback; el: Element | null };
    constructor(cb: IntersectionObserverCallback) { this.me = { cb, el: null }; live.add(this.me); }
    observe(el: Element) { this.me.el = el; }
    unobserve() {}
    disconnect() { live.delete(this.me); }
  });
  return {
    watched: () => [...live].map((o) => o.el?.textContent),
    show: (ratio: number, height = 100 * ratio) => act(async () => {
      for (const o of [...live]) o.cb([{ target: o.el!, isIntersecting: ratio > 0, intersectionRatio: ratio, intersectionRect: { height } } as unknown as IntersectionObserverEntry], null as unknown as IntersectionObserver);
    }),
  };
}
const conflict8 = () => new ApiError(409, 'revision_conflict', 'x', { error: {}, current: current(8, '새 규칙') });
/** 상자를 스크롤되는 칸에 넣고 그 칸의 보이는 높이를 정한다 — jsdom 은 크기를 재지 않는다. */
function pane(height: number) {
  const el = screen.getByTestId('shared-receive').parentElement!;
  el.style.overflowY = 'auto';
  Object.defineProperty(el, 'clientHeight', { configurable: true, value: height });
}
/** 세는 사이 8판이 저장돼 새 글을 기다리는 화면. */
async function waiting() {
  show(agent(), { previewSharedInstructions: vi.fn().mockRejectedValueOnce(conflict8()).mockResolvedValue(counted(8)) });
  await field();
  await screen.findByTestId('shared-receive');
  fireEvent.click(sw());
  await screen.findByTestId('shared-newer');
  await act(async () => {});
  expect(saveButton().disabled).toBe(true);
}
const counted = (revision: number) => ({ token: 't', revision, receivers: 1, agents: 1, grantsKept: 0, grantsSuspended: 0, affected: [] });

beforeEach(() => {
  resetCommunityRegistry();
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().set({ me: acc('u1', 'haneul', 'human', true) });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); setController(null as unknown as Controller); usePrefsStore.getState().setLocale('system'); });

describe('에이전트 화면의 공통 지시문 받기', () => {
  it('공통 글은 따로 읽기 전용으로 보이고, 에이전트 지시문 칸에는 섞이지 않는다', async () => {
    show(agent({ sharedInstructions: true, instructions: '글을 다듬는다.' }));
    const el = await field();
    fireEvent.click(await screen.findByRole('button', { name: /지금 실리는 글 · 7판/ }));
    const body = screen.getByTestId('shared-receive-body');
    expect(body.textContent).toBe(SHARED);
    expect(body.querySelector('textarea, input')).toBeNull();
    expect(el.value).toBe('글을 다듬는다.');
    expect(screen.queryByTestId('agent-save-bar')).toBeNull();
  });

  it('지시문과 받기를 PATCH 한 요청으로 저장한다', async () => {
    const c = show(agent());
    const el = await field();
    await screen.findByTestId('shared-receive');
    fireEvent.change(el, { target: { value: '글을 다듬는다.' } });
    fireEvent.click(sw());
    // 켜면 전문이 펼쳐진 채다.
    expect(screen.getByTestId('shared-receive-body').textContent).toBe(SHARED);
    expect(screen.getByTestId('agent-save-count').textContent).toContain('2');
    expect((await screen.findByTestId('shared-strict')).textContent).toContain('최대 3개');
    await save();
    await waitFor(() => expect(c.updateAgent).toHaveBeenCalledTimes(1));
    const patch = c.updateAgent.mock.calls[0]![1];
    expect(patch).toMatchObject({ instructions: '글을 다듬는다.', sharedInstructions: true, sharedInstructionsRevision: 7 });
    expect('ownerAccountId' in patch).toBe(false);
    await waitFor(() => expect(screen.queryByTestId('agent-save-bar')).toBeNull());
  });

  it('받기를 안 건드린 저장에는 받기 칸을 싣지 않는다', async () => {
    const c = show(agent());
    fireEvent.change(await field(), { target: { value: '다른 글' } });
    await save();
    await waitFor(() => expect(c.updateAgent).toHaveBeenCalled());
    const patch = c.updateAgent.mock.calls[0]![1];
    expect('sharedInstructions' in patch || 'sharedInstructionsRevision' in patch).toBe(false);
    expect('ownerAccountId' in patch).toBe(true);
  });

  it('스위치를 제자리로 돌리면 바뀐 것이 없다. 「아직 안 정함」도 그대로다', async () => {
    show(agent({ sharedInstructions: null }));
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    expect(screen.getByTestId('agent-save-bar')).toBeTruthy();
    expect((await screen.findByTestId('shared-grants-suspended')).textContent).toContain('1개가 멈춘다');
    fireEvent.click(sw());
    expect(screen.queryByTestId('agent-save-bar')).toBeNull();
  });

  it('그 사이 새 판이 저장됐으면 고친 것을 두고 새 글을 보인다', async () => {
    const c = show(agent(), {
      updateAgent: vi.fn().mockRejectedValueOnce(new ApiError(409, 'revision_conflict', 'x', { error: {}, current: current(8, '새 규칙') }))
        .mockImplementation(async (_i: string, p: Partial<AgentView>) => ({ ...agent(), ...p })),
    });
    const el = await field();
    await screen.findByTestId('shared-receive');
    fireEvent.change(el, { target: { value: '내가 고친 글' } });
    fireEvent.click(sw());
    // 접어 뒀어도 판이 바뀌면 새 글을 다시 편다.
    fireEvent.click(screen.getByRole('button', { name: /저장하면 실리는 글 · 7판/ }));
    expect(screen.queryByTestId('shared-receive-body')).toBeNull();
    await save();
    expect(await screen.findByText(/8판으로 바뀌어 저장하지 않았다/)).toBeTruthy();
    expect(el.value).toBe('내가 고친 글');
    expect(sw().checked).toBe(true);
    expect(screen.getByTestId('shared-receive-body').textContent).toBe('새 규칙');
    await save();
    await waitFor(() => expect(c.updateAgent).toHaveBeenLastCalledWith(ID, expect.objectContaining({ sharedInstructionsRevision: 8 })));
  });

  it('주인이 아닌 관리자는 켤 수 없고 끌 수는 있다', async () => {
    show(agent({ ownerAccountId: 'u2' }));
    await field();
    await screen.findByTestId('shared-receive');
    expect(sw().disabled).toBe(true);
    expect(screen.getByTestId('shared-receive').textContent).toContain('책임자만');
    cleanup();
    show(agent({ ownerAccountId: 'u2', sharedInstructions: true }));
    await field();
    await screen.findByTestId('shared-receive');
    expect(sw().disabled).toBe(false);
    expect(screen.queryByTestId('shared-one-way')).toBeNull();
    fireEvent.click(sw());
    expect(screen.getByTestId('shared-one-way').textContent).toContain('저장하면 책임자만 다시 켤 수 있다');
    // 저장 전이면 다시 켜서 되돌릴 수 있다.
    expect(sw().checked).toBe(false);
    expect(sw().disabled).toBe(false);
  });

  it('내 에이전트를 끌 때는 주인만 다시 켤 수 있다는 말을 하지 않는다', async () => {
    show(agent({ sharedInstructions: true }));
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    await screen.findByTestId('shared-grants-suspended');
    expect(screen.queryByTestId('shared-one-way')).toBeNull();
  });

  it('멈출 허락을 세는 동안 저장을 막는다. 세지 못하면 그 사실을 말하고 푼다', async () => {
    let fail!: (e: unknown) => void;
    const c = show(agent(), { previewSharedInstructions: vi.fn(() => new Promise((_ok, no) => { fail = no; })) }, { onOpen: vi.fn() });
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    expect(saveButton().disabled).toBe(true);
    expect(screen.getByTestId('shared-counting').textContent).toContain('세는 중');
    // 떠날 때 묻는 창의 저장도 지나가지 못한다.
    fireEvent.click(screen.getByRole('button', { name: '공통 지시문에서 고치기' }));
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: /^저장/ }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(c.updateAgent).not.toHaveBeenCalled();
    // 제자리로 돌리면 바로 풀린다 — 다른 칸은 저장할 수 있다.
    fireEvent.click(sw());
    fireEvent.change(screen.getByLabelText('에이전트 지시문'), { target: { value: 'x' } });
    expect(saveButton().disabled).toBe(false);
    fireEvent.click(sw());
    expect(saveButton().disabled).toBe(true);
    await act(async () => { fail(new Error('x')); });
    expect(saveButton().disabled).toBe(false);
    expect(screen.getByTestId('shared-receive').textContent).toContain('세지 못했다');
  });

  it('세는 사이 새 판이 저장됐으면 새 글을 펴 보이고 그 판으로 다시 센다', async () => {
    const ok = { token: 't', revision: 8, receivers: 1, agents: 1, grantsKept: 0, grantsSuspended: 0, affected: [] };
    const c = show(agent(), { previewSharedInstructions: vi.fn()
      .mockRejectedValueOnce(new ApiError(409, 'revision_conflict', 'x', { error: {}, current: current(8, '새 규칙') })).mockResolvedValue(ok) });
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    expect((await screen.findByTestId('shared-newer')).textContent).toContain('8판으로 바뀌었다');
    expect(screen.getByTestId('shared-receive-body').textContent).toBe('새 규칙');
    expect(c.previewSharedInstructions).toHaveBeenLastCalledWith(8, expect.anything());
    await save();
    await waitFor(() => expect(c.updateAgent).toHaveBeenCalledWith(ID, expect.objectContaining({ sharedInstructionsRevision: 8 })));
  });

  it('다른 탭에 있는 동안 판이 바뀌면, 새 글이 화면에 보일 때까지 저장하지 않는다', async () => {
    const view = fakeScreen();
    let no!: (e: unknown) => void;
    const c = show(agent(), { previewSharedInstructions: vi.fn()
      .mockImplementationOnce(() => new Promise((_ok, fail) => { no = fail; })).mockResolvedValue(counted(8)) }, { onOpen: vi.fn() });
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    fireEvent.click(screen.getByRole('tab', { name: /권한/ }));
    // 세는 동안에는 다른 탭에서도 까닭이 단추 옆에 있다.
    expect(screen.getByTestId('agent-save-blocked').textContent).toBe('비밀 허락 세는 중');
    await act(async () => { no(conflict8()); });
    expect(c.previewSharedInstructions).toHaveBeenLastCalledWith(8, expect.anything());
    expect(screen.getByTestId('agent-save-blocked').textContent).toContain('확인하면 저장할 수 있다');
    expect(saveButton().disabled).toBe(true);
    expect(view.watched()).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: '새 글 보기' }));
    expect(screen.getByRole('tab', { name: /프로필/ }).getAttribute('aria-selected')).toBe('true');
    expect(view.watched()).toEqual(['새 규칙']);
    // 끄트머리만 걸친 것은 본 것이 아니다.
    await view.show(0.1);
    expect(saveButton().disabled).toBe(true);
    // 떠날 때 묻는 창에 가린 동안도 아니고, 그 창의 저장도 지나가지 못한다.
    fireEvent.click(screen.getByRole('button', { name: '공통 지시문에서 고치기' }));
    expect(view.watched()).toEqual([]);
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: /^저장/ }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    // 창이 닫힌 바로 뒤에는 아직 다시 지켜보기 전일 수 있다.
    await waitFor(() => expect(view.watched()).toEqual(['새 규칙']));
    expect(c.updateAgent).not.toHaveBeenCalled();
    await view.show(1);
    expect(saveButton().disabled).toBe(false);
    expect(screen.queryByTestId('agent-save-blocked')).toBeNull();
    await save();
    await waitFor(() => expect(c.updateAgent).toHaveBeenCalledWith(ID, expect.objectContaining({ sharedInstructionsRevision: 8 })));
  });

  it('저장이 409 로 거절된 뒤에도 새 글이 화면에 보일 때까지 다시 저장하지 않는다', async () => {
    const view = fakeScreen();
    const c = show(agent(), {
      previewSharedInstructions: vi.fn(async (n: number) => counted(n)),
      updateAgent: vi.fn().mockRejectedValueOnce(conflict8()).mockImplementation(async (_i: string, p: Partial<AgentView>) => ({ ...agent(), ...p })),
    });
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    fireEvent.click(screen.getByRole('tab', { name: /권한/ }));
    await save();
    await screen.findByText(/8판으로 바뀌어 저장하지 않았다/);
    await waitFor(() => expect(screen.getByTestId('agent-save-blocked').textContent).toContain('새 글 보기'));
    expect(saveButton().disabled).toBe(true);
    fireEvent.click(saveButton());
    expect(c.updateAgent).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: '새 글 보기' }));
    expect(saveButton().disabled).toBe(true);
    await view.show(1);
    await save();
    await waitFor(() => expect(c.updateAgent).toHaveBeenLastCalledWith(ID, expect.objectContaining({ sharedInstructionsRevision: 8 })));
  });

  it('프로필 탭에서 저장이 409 로 거절되면 상자의 같은 자리에서 까닭을 말한다', async () => {
    const view = fakeScreen();
    show(agent(), {
      previewSharedInstructions: vi.fn(async (n: number) => counted(n)),
      updateAgent: vi.fn().mockRejectedValueOnce(conflict8()),
    });
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    await save();
    expect((await screen.findByTestId('shared-newer')).textContent).toBe('! 그 사이 공통 지시문이 8판으로 바뀌었다. 아래 새 글을 확인하고 저장한다.');
    // 새 글이 보여 잠금이 풀려도 까닭은 남는다.
    await view.show(1);
    expect(saveButton().disabled).toBe(false);
    expect(screen.getByTestId('shared-newer')).toBeTruthy();
    fireEvent.click(sw());
    fireEvent.click(sw());
    expect(screen.queryByTestId('shared-newer')).toBeNull();
  });

  it('접힌 글은 본 것으로 치지 않는다. 「새 글 보기」가 글을 펴고 글 가운데로 옮긴다', async () => {
    const view = fakeScreen();
    const scrolled: { el: Element; arg: unknown }[] = [];
    Element.prototype.scrollIntoView = function (this: Element, arg?: unknown) { scrolled.push({ el: this, arg }); };
    try {
      await waiting();
      fireEvent.click(screen.getByRole('button', { name: /저장하면 실리는 글 · 8판/ }));
      expect(screen.queryByTestId('shared-receive-body')).toBeNull();
      expect(view.watched()).toEqual([]);
      await view.show(1);
      expect(saveButton().disabled).toBe(true);
      scrolled.length = 0;
      fireEvent.click(screen.getByRole('button', { name: '새 글 보기' }));
      const body = screen.getByTestId('shared-receive-body');
      expect(scrolled).toEqual([{ el: body.parentElement, arg: { block: 'center' } }]);
      expect(view.watched()).toEqual(['새 규칙']);
      await view.show(1);
      expect(saveButton().disabled).toBe(false);
    } finally {
      delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });

  it.each([
    ['80px 만 넘는다', 0.3, 80, 600, true],
    ['80px 에도 절반에도 못 미친다', 0.49, 79, 600, false],
    ['절반만 넘는다', 0.5, 30, 600, true],
    ['낮은 칸을 80% 채웠다', 0.2, 50, 62, true],
    ['낮은 칸을 80% 못 채웠다', 0.2, 49, 62, false],
    ['칸을 다 채워도 두 줄이 안 된다', 0.13, 39, 39, false],
  ])('보인 만큼으로 가른다: %s', async (_name, ratio, height, panePx, seen) => {
    const view = fakeScreen();
    await waiting();
    pane(panePx);
    await view.show(ratio, height);
    expect(saveButton().disabled).toBe(!seen);
  });

  it('다시 읽을 때 판이 바뀌어 있어도 새 글이 보인 뒤에만 켠다', async () => {
    const view = fakeScreen();
    const c = show(agent({ sharedInstructions: true }), {
      previewSharedInstructions: vi.fn(async (n: number) => counted(n)),
      sharedInstructions: vi.fn()
        .mockResolvedValueOnce({ current: current(7, SHARED), maxLength: 4000, canEdit: true, canRedact: true, writable: true })
        .mockResolvedValue({ current: current(8, '새 규칙'), maxLength: 4000, canEdit: true, canRedact: true, writable: true }),
    });
    await field();
    await screen.findByTestId('shared-receive');
    // 끄고 저장하면 화면이 공통 글을 다시 읽는다. 그때 8판이 와 있다.
    fireEvent.click(sw());
    await save();
    await waitFor(() => expect(c.sharedInstructions).toHaveBeenCalledTimes(2));
    await act(async () => {});
    fireEvent.click(sw());
    await waitFor(() => expect(view.watched()).toEqual(['새 규칙']));
    expect(saveButton().disabled).toBe(true);
    await view.show(1);
    await waitFor(() => expect(saveButton().disabled).toBe(false));
  });

  it('새 판이 빈 글이면 상자가 보인 뒤에 저장한다. 끄는 저장은 새 글을 기다리지 않는다', async () => {
    const view = fakeScreen();
    show(agent(), { previewSharedInstructions: vi.fn()
      .mockRejectedValueOnce(new ApiError(409, 'revision_conflict', 'x', { error: {}, current: current(8, '') })).mockResolvedValue(counted(8)) });
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    await waitFor(() => expect(view.watched()).toHaveLength(1));
    expect(saveButton().disabled).toBe(true);
    await view.show(1);
    await waitFor(() => expect(saveButton().disabled).toBe(false));
    cleanup();
    show(agent({ sharedInstructions: true }), { previewSharedInstructions: vi.fn().mockRejectedValueOnce(conflict8()).mockResolvedValue(counted(8)) });
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    await waitFor(() => expect(saveButton().disabled).toBe(false));
    expect(screen.queryByTestId('agent-save-blocked')).toBeNull();
  });

  it('주인과 받기를 한 번에 바꾸는 저장은 보내지 않고 까닭을 말한다', async () => {
    const c = show(agent());
    await field();
    await screen.findByTestId('shared-receive');
    fireEvent.click(sw());
    fireEvent.click(screen.getByRole('tab', { name: /권한/ }));
    fireEvent.change(await screen.findByLabelText('책임자'), { target: { value: '' } });
    await save();
    expect(await screen.findByText(/한 번에 바꿀 수 없다/)).toBeTruthy();
    expect(c.updateAgent).not.toHaveBeenCalled();
  });

  it('고치러 가는 길은 저장 안 한 것이 있으면 먼저 묻는다', async () => {
    const onOpen = vi.fn();
    show(agent({ sharedInstructions: true }), {}, { onOpen });
    const el = await field();
    fireEvent.click(await screen.findByRole('button', { name: '공통 지시문에서 고치기' }));
    expect(onOpen).toHaveBeenCalledWith('shared-instructions');
    fireEvent.change(el, { target: { value: 'x' } });
    fireEvent.click(screen.getByRole('button', { name: '공통 지시문에서 고치기' }));
    expect(onOpen).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('dialog')).toBeTruthy();
  });

  it('서버가 이 칸을 모르거나 켜지 않았으면 그리지 않는다', async () => {
    const old = show(agent({ sharedInstructions: undefined }));
    expect((await field()).value).toBe(OWN);
    expect(old.sharedInstructions).not.toHaveBeenCalled();
    expect(screen.queryByTestId('shared-receive')).toBeNull();
    cleanup();
    const off = show(agent(), {}, { writable: false });
    await field();
    await waitFor(() => expect(off.sharedInstructionsReceivers).toHaveBeenCalled());
    expect(screen.queryByTestId('shared-receive')).toBeNull();
  });
});

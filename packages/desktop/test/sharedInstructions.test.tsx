import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { ApiError } from '../src/lib/api';
import { canSwitchReceive, changedLines, type SharedPreview, type SharedRevision } from '../src/lib/sharedInstructions';
import { SharedInstructionsSettings } from '../src/components/settings/SharedInstructionsSettings';
import { GrantImpact } from '../src/components/settings/sharedInstructionsParts';
import { guardedLeave } from '../src/components/settings/pendingEdits';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { acc } from './helpers/fakeApi';

const rev = (revision: number, body: string, over: Partial<SharedRevision> = {}): SharedRevision => ({
  revision, body, authorId: 'u1', authorHandle: 'haneul', authorDisplayName: '하늘', revertedFrom: null,
  createdAt: '2026-01-02T03:04:05.000Z', redactedAt: null, ...over,
});
const preview = (over: Partial<SharedPreview> = {}): SharedPreview => ({
  token: 'tok-1', revision: 2, receivers: 2, agents: 3, grantsKept: 1, grantsSuspended: 2,
  affected: [{ agentId: 'a2', handle: 'reviewer', displayName: 'reviewer', ownerAccountId: 'u2', mine: false, receivesBefore: true, receivesAfter: true, grantsKept: 0, grantsSuspended: 2 }],
  ...over,
});
const view = (current: SharedRevision, over = {}) => ({ current, maxLength: 4000, canEdit: true, canRedact: true, writable: true, ...over });

function fake(over: Record<string, unknown> = {}) {
  const past: Record<number, SharedRevision> = { 1: rev(1, '첫 줄'), 2: rev(2, '첫 줄\n둘째 줄') };
  const c = {
    sharedInstructions: vi.fn(async () => view(past[2]!)),
    sharedInstructionsRevisions: vi.fn(async () => ({
      revisions: [2, 1].map((n) => { const { body, ...r } = past[n]!; return { ...r, length: body.length }; }), nextBefore: null,
    })),
    sharedInstructionsRevision: vi.fn(async (n: number) => past[n]!),
    sharedInstructionsReceivers: vi.fn(async () => ({ revision: 2, agents: [
      { agentId: 'a1', handle: 'writer', displayName: 'writer', ownerAccountId: 'u1', setting: true, receives: true },
      { agentId: 'a2', handle: 'reviewer', displayName: 'reviewer', ownerAccountId: 'u2', setting: true, receives: true },
      { agentId: 'a3', handle: 'planner', displayName: 'planner', ownerAccountId: 'u2', setting: null, receives: false },
    ] })),
    previewSharedInstructions: vi.fn(async () => preview()),
    saveSharedInstructions: vi.fn(async (body: string) => view(rev(3, body), { saved: true })),
    revertSharedInstructions: vi.fn(async (n: number) => view(rev(3, past[n]!.body, { revertedFrom: n }), { saved: true })),
    setSharedInstructionsReceivers: vi.fn(async () => ({ revision: 2, receivers: 1 })),
    ...over,
  };
  setController(c as unknown as Controller);
  return c;
}
const box = async () => {
  const el = await screen.findByLabelText('공통 지시문') as HTMLTextAreaElement;
  await act(async () => {});
  return el;
};
const type = async (text: string) => { const el = await box(); fireEvent.change(el, { target: { value: text } }); return el; };
const press = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().reset();
  useActiveStore.getState().set({ me: acc('u1', 'haneul', 'human', true) });
});
afterEach(() => { cleanup(); setController(null as unknown as Controller); usePrefsStore.getState().setLocale('system'); });

describe('판정과 비교', () => {
  it('켜기는 주인만, 관리자는 주인 없는 것만 켠다. 끄기는 관리자도 한다', () => {
    const admin = { id: 'u1', isAdmin: true };
    const member = { id: 'u3', isAdmin: false };
    expect(canSwitchReceive(admin, 'u1', true)).toBe(true);
    expect(canSwitchReceive(admin, 'u2', true)).toBe(false);
    expect(canSwitchReceive(admin, 'u2', false)).toBe(true);
    expect(canSwitchReceive(admin, null, true)).toBe(true);
    expect(canSwitchReceive(member, 'u3', true)).toBe(true);
    expect(canSwitchReceive(member, 'u2', false)).toBe(false);
    expect(canSwitchReceive(member, null, true)).toBe(false);
    expect(canSwitchReceive(null, null, false)).toBe(false);
  });

  it('바뀐 줄만 순서대로 낸다', () => {
    expect(changedLines('a\nb\nc', 'a\nB\nc\nd')).toEqual([
      { kind: 'del', text: 'b' }, { kind: 'add', text: 'B' }, { kind: 'add', text: 'd' },
    ]);
    expect(changedLines('', 'a')).toEqual([{ kind: 'add', text: 'a' }]);
    expect(changedLines('a\nb', 'a\nb')).toEqual([]);
  });
});

describe('저장', () => {
  it('바뀐 줄·받는 수·멈출 허락을 확인한 뒤에만 저장한다', async () => {
    const c = fake();
    render(<SharedInstructionsSettings />);
    await type('첫 줄\n새 줄');
    press('바뀐 곳 보고 저장');
    const dlg = await screen.findByRole('dialog', { name: '에이전트 2명에게 적용할까요?' });
    expect(c.previewSharedInstructions).toHaveBeenCalledWith(2, { body: '첫 줄\n새 줄' });
    expect(c.saveSharedInstructions).not.toHaveBeenCalled();
    const lines = [...within(dlg).getByTestId('shared-diff').querySelectorAll('li')].map((l) => l.textContent);
    expect(lines).toEqual(['− 삭제둘째 줄', '+ 추가새 줄']);
    expect(within(dlg).getByTestId('shared-grants-suspended').textContent).toContain('비밀 사용 허락 2개가 멈춥니다.');
    expect(within(dlg).getByTestId('shared-grants-suspended').textContent).toContain('reviewer');
    expect(within(dlg).getByTestId('shared-grants-kept').textContent).toContain('1개');
    press('2명에게 적용');
    await waitFor(() => expect(c.saveSharedInstructions).toHaveBeenCalledWith('첫 줄\n새 줄', 2, 'tok-1'));
    expect((await screen.findByTestId('shared-saved')).textContent).toContain('저장했습니다 (3판).');
    expect(screen.queryByTestId('shared-save-bar')).toBeNull();
  });

  it('처음 받는 에이전트가 있으면 저장·되돌리기 창에서 글 전체를 펼쳐 본다', async () => {
    const first = preview({ affected: [{ ...preview().affected[0]!, receivesBefore: false }] });
    fake({ previewSharedInstructions: vi.fn(async () => first) });
    render(<SharedInstructionsSettings />);
    await box();
    await screen.findByTestId('shared-revision-1');
    press('1판으로 되돌리기');
    await screen.findByRole('dialog');
    expect(screen.queryByTestId('shared-full-body')).toBeNull();
    press(/글 전체 보기/);
    expect(screen.getByTestId('shared-full-body').textContent).toBe('첫 줄');
    press('취소');
    await type('첫 줄\n새 줄');
    press('바뀐 곳 보고 저장');
    await screen.findByTestId('shared-first');
    press(/글 전체 보기/);
    expect(screen.getByTestId('shared-full-body').textContent).toBe('첫 줄\n새 줄');
  });

  it('취소하면 저장하지 않고 쓰던 글이 남는다', async () => {
    const c = fake();
    render(<SharedInstructionsSettings />);
    const el = await type('새 글');
    press('바뀐 곳 보고 저장');
    await screen.findByRole('dialog');
    press('취소');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(el.value).toBe('새 글');
    expect(c.saveSharedInstructions).not.toHaveBeenCalled();
  });

  it('상한을 넘으면 저장만 막고 글은 둔다', async () => {
    fake();
    render(<SharedInstructionsSettings />);
    const el = await type('가'.repeat(4003));
    expect((screen.getByRole('button', { name: '바뀐 곳 보고 저장' }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/상한을 3자 넘었습니다/)).toBeTruthy();
    expect(el.value.length).toBe(4003);
  });

  it('그 사이 다른 사람이 저장했으면 내 글을 두고 새 판과 견줘 보인다. 이어서 저장하면 새 판이 기준이다', async () => {
    const theirs = rev(3, '첫 줄\n남의 줄', { authorDisplayName: '도윤' });
    const c = fake({
      saveSharedInstructions: vi.fn()
        .mockRejectedValueOnce(new ApiError(409, 'revision_conflict', 'x', { error: {}, current: theirs }))
        .mockImplementation(async (body: string) => view(rev(4, body), { saved: true })),
    });
    render(<SharedInstructionsSettings />);
    const el = await type('첫 줄\n내 줄');
    press('바뀐 곳 보고 저장');
    await screen.findByRole('dialog');
    press('2명에게 적용');
    const note = await screen.findByTestId('shared-conflict');
    expect(note.textContent).toContain('도윤 님이 3판을 저장했습니다.');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(el.value).toBe('첫 줄\n내 줄');
    // 저장을 눌러도 견주는 창이 먼저다.
    press('바뀐 곳 보고 저장');
    const dlg = await screen.findByRole('dialog', { name: '3판과 내 글 비교' });
    expect(within(dlg).getByTestId('shared-diff').textContent).toBe('− 삭제남의 줄+ 추가내 줄');
    expect(dlg.textContent).toContain('이어서 고치면 내 글이 남습니다. 3판에서 살릴 줄(「삭제」로 표시된 줄)은 직접 옮겨 적으세요.');
    press('내 글로 이어서 고치기');
    expect(el.value).toBe('첫 줄\n내 줄');
    press('바뀐 곳 보고 저장');
    await screen.findByRole('dialog');
    expect(c.previewSharedInstructions).toHaveBeenLastCalledWith(3, { body: '첫 줄\n내 줄' });
    press('2명에게 적용');
    await waitFor(() => expect(c.saveSharedInstructions).toHaveBeenLastCalledWith('첫 줄\n내 줄', 3, 'tok-1'));
  });

  it('받는 이나 허락이 바뀌었으면 새 수를 보이고 다시 누르게 한다', async () => {
    const c = fake({
      saveSharedInstructions: vi.fn()
        .mockRejectedValueOnce(new ApiError(409, 'preview_stale', 'x', { error: {}, preview: preview({ token: 'tok-2', receivers: 3 }) }))
        .mockImplementation(async (body: string) => view(rev(3, body), { saved: true })),
    });
    render(<SharedInstructionsSettings />);
    await type('새 글');
    press('바뀐 곳 보고 저장');
    await screen.findByRole('dialog');
    press('2명에게 적용');
    await screen.findByTestId('shared-stale');
    expect(c.saveSharedInstructions).toHaveBeenCalledTimes(1);
    press('3명에게 적용');
    await waitFor(() => expect(c.saveSharedInstructions).toHaveBeenLastCalledWith('새 글', 2, 'tok-2'));
  });

  it('고친 것이 있으면 화면을 떠나기 전에 묻는다', async () => {
    fake();
    render(<SharedInstructionsSettings />);
    await type('새 글');
    const go = vi.fn();
    act(() => guardedLeave(go));
    await screen.findByRole('dialog', { name: /떠날까요/ });
    expect(go).not.toHaveBeenCalled();
    press('버리고 나가기');
    expect(go).toHaveBeenCalledTimes(1);
  });
});

describe('판 기록', () => {
  it('이전 판과 다른 줄을 보고 되돌린다', async () => {
    const c = fake();
    render(<SharedInstructionsSettings />);
    await box();
    expect((await screen.findByTestId('shared-revision-2')).textContent).toContain('+1줄 −0줄');
    press('1판으로 되돌리기');
    const dlg = await screen.findByRole('dialog', { name: '1판으로 되돌릴까요?' });
    expect(c.previewSharedInstructions).toHaveBeenCalledWith(2, { revision: 1 });
    expect(within(dlg).getByTestId('shared-diff').textContent).toBe('− 삭제둘째 줄');
    expect(c.revertSharedInstructions).not.toHaveBeenCalled();
    press('되돌리고 2명에게 적용');
    await waitFor(() => expect(c.revertSharedInstructions).toHaveBeenCalledWith(1, 2, 'tok-1'));
    await screen.findByTestId('shared-saved');
  });

  it('고치는 중에는 되돌릴 수 없고, 본문을 지운 판에는 단추가 없다', async () => {
    fake({ sharedInstructionsRevisions: vi.fn(async () => ({
      revisions: [{ ...rev(2, ''), length: 5 }, { ...rev(1, ''), length: 0, redactedAt: '2026-01-03T00:00:00.000Z' }], nextBefore: null,
    })) });
    const first = render(<SharedInstructionsSettings />);
    await box();
    expect(within(await screen.findByTestId('shared-revision-1')).queryByRole('button')).toBeNull();
    expect(screen.getByTestId('shared-revision-1').textContent).toContain('본문을 지움');
    first.unmount();
    fake();
    render(<SharedInstructionsSettings />);
    await type('새 글');
    expect((screen.getByRole('button', { name: '1판으로 되돌리기' }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe('받는 에이전트 고르기', () => {
  it('켜면 글 전체를 보인 뒤에만 저장한다. 남의 에이전트는 켤 수 없다', async () => {
    const c = fake({ sharedInstructionsReceivers: vi.fn(async () => ({ revision: 2, agents: [
      { agentId: 'a1', handle: 'writer', displayName: 'writer', ownerAccountId: 'u1', setting: false, receives: false },
      { agentId: 'a3', handle: 'planner', displayName: 'planner', ownerAccountId: 'u2', setting: null, receives: false },
    ] })) });
    render(<SharedInstructionsSettings />);
    await box();
    press('고르기');
    expect((screen.getByRole('switch', { name: /planner/ }) as HTMLInputElement).disabled).toBe(true);
    press('모두 켜기');
    expect((screen.getByRole('switch', { name: /planner/ }) as HTMLInputElement).checked).toBe(false);
    press('1명으로 저장');
    expect((await screen.findByTestId('shared-pick-body')).textContent).toBe('첫 줄\n둘째 줄');
    expect(c.previewSharedInstructions).toHaveBeenCalledWith(2, { receivers: [{ agentId: 'a1', receive: true }] });
    expect(c.setSharedInstructionsReceivers).not.toHaveBeenCalled();
    press('2명으로 저장');
    await waitFor(() => expect(c.setSharedInstructionsReceivers).toHaveBeenCalledWith([{ agentId: 'a1', receive: true }], 2, 'tok-1'));
  });

  it('저장 전이면 남의 에이전트도 원래 상태로 되돌린다. 원래 꺼져 있던 것은 못 켜고 까닭을 적는다', async () => {
    const c = fake();
    useActiveStore.getState().set({ accounts: { u2: acc('u2', 'doyun', 'human') } });
    render(<SharedInstructionsSettings />);
    await box();
    press('고르기');
    const sw = (name: RegExp) => screen.getByRole('switch', { name }) as HTMLInputElement;
    const rowOf = (name: RegExp) => sw(name).closest('li')!.textContent!;
    // 켜져 있던 남의 에이전트: 끄고 스위치로 되돌린다.
    fireEvent.click(sw(/reviewer/));
    expect(sw(/reviewer/).checked).toBe(false);
    expect(sw(/reviewer/).disabled).toBe(false);
    expect(rowOf(/reviewer/)).not.toContain('책임자만 켤 수 있음');
    fireEvent.click(sw(/reviewer/));
    expect(sw(/reviewer/).checked).toBe(true);
    expect(screen.queryByRole('button', { name: /명으로 저장/ })).toBeNull();
    // 「모두 끄기」 뒤 「모두 켜기」도 같다. 원래 꺼져 있던 남의 에이전트는 그대로 꺼져 있다.
    press('모두 끄기');
    expect([sw(/writer/).checked, sw(/reviewer/).checked]).toEqual([false, false]);
    press('모두 켜기');
    expect([sw(/writer/).checked, sw(/reviewer/).checked, sw(/planner/).checked]).toEqual([true, true, false]);
    expect(screen.queryByRole('button', { name: /명으로 저장/ })).toBeNull();
    expect(sw(/planner/).disabled).toBe(true);
    expect(rowOf(/planner/)).toContain('책임자 doyun · 책임자만 켤 수 있음');
    expect(document.getElementById(sw(/planner/).getAttribute('aria-describedby')!)!.textContent).toContain('책임자만 켤 수 있음');
    expect(c.previewSharedInstructions).not.toHaveBeenCalled();
  });

  it('끄는 에이전트 가운데 내가 되켤 수 없는 수를 저장 직전에 말한다. 없으면 말하지 않는다', async () => {
    fake();
    render(<SharedInstructionsSettings />);
    await box();
    press('고르기');
    press('모두 끄기');
    press('0명으로 저장');
    // 끄는 것은 둘이고, 그중 남의 것은 하나다.
    expect((await screen.findByTestId('shared-pick-one-way')).textContent).toBe('! 저장하면 끄는 에이전트 가운데 1명은 책임자만 다시 켤 수 있습니다.');
    press('취소');
    fireEvent.click(screen.getByRole('switch', { name: /reviewer/ }));
    press('1명으로 저장');
    await screen.findByRole('dialog', { name: '받는 에이전트를 바꿀까요?' });
    expect(screen.queryByTestId('shared-pick-one-way')).toBeNull();
  });

  it('영어에서 멈출 허락이 하나면 it, 여럿이면 them 이다', async () => {
    usePrefsStore.getState().setLocale('en');
    const { rerender } = render(<GrantImpact preview={preview({ grantsSuspended: 1 })} />);
    expect(screen.getByTestId('shared-grants-suspended').textContent).toContain('Someone else gave it, so they have to approve it again.');
    rerender(<GrantImpact preview={preview({ grantsSuspended: 2 })} />);
    expect(screen.getByTestId('shared-grants-suspended').textContent).toContain('Someone else gave them, so they have to approve them again.');
  });

  it('쓰던 글이 있는데 고르는 사이 새 판이 저장되면 글과 고른 것을 둘 다 남긴다', async () => {
    fake({ previewSharedInstructions: vi.fn().mockRejectedValue(new ApiError(409, 'revision_conflict', 'x', { error: {}, current: rev(3, '남의 글') })) });
    render(<SharedInstructionsSettings />);
    const el = await type('내 글');
    press('고르기');
    fireEvent.click(screen.getByRole('switch', { name: /reviewer/ }));
    press('1명으로 저장');
    expect((await screen.findByRole('alert')).textContent).toContain('3판이 저장됐습니다');
    expect((screen.getByRole('switch', { name: /reviewer/ }) as HTMLInputElement).checked).toBe(false);
    expect(el.value).toBe('내 글');
    expect(screen.getByTestId('shared-conflict')).toBeTruthy();
  });
});

describe('물러나기', () => {
  it('서버가 이 API 를 모르면 한 줄로 말하고 더 부르지 않는다', async () => {
    const c = fake({ sharedInstructions: vi.fn().mockRejectedValue(new ApiError(404, 'not_found', 'x')) });
    render(<SharedInstructionsSettings />);
    await screen.findByTestId('shared-unsupported');
    expect(c.sharedInstructionsReceivers).not.toHaveBeenCalled();
    expect(screen.queryByRole('textbox')).toBeNull();
  });

  it.each([
    ['권한이 없으면', { canEdit: false }, '내 에이전트 가운데 받는 에이전트'],
    ['서버가 아직 켜지 않았으면', { writable: false }, '켜지면 받는 에이전트'],
    ['권한도 없고 서버도 켜지 않았으면', { canEdit: false, writable: false }, '켜지면 받는 내 에이전트'],
  ])('%s 읽기만 되고 고치는 단추가 없다', async (_n, over, label) => {
    const c = fake();
    c.sharedInstructions.mockResolvedValue(view(rev(2, '첫 줄\n둘째 줄'), over));
    render(<SharedInstructionsSettings />);
    expect((await box()).readOnly).toBe(true);
    expect(screen.getByTestId('shared-count').previousElementSibling!.textContent).toBe(label);
    expect(screen.getByTestId('shared-readonly').textContent).toBe('읽기 전용');
    expect(screen.queryByRole('button', { name: '고르기' })).toBeNull();
    expect(screen.queryByRole('button', { name: /되돌리기/ })).toBeNull();
    press('1판 보기');
    expect((await screen.findByTestId('shared-view-body')).textContent).toBe('첫 줄');
  });
});

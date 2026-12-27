/**
 * 멤버와 그룹 › **역할·권한 칸**(designer 시안 B). 화면은 서버 규칙(`grantRoutes.ts`)을 비추기만 한다 —
 * 누가 무엇을 바꿀 수 있는지가 서버와 갈리면 누른 뒤 403 이 나고, 그건 「할 수 있다」는 거짓 신호다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import type { AccountView } from '@harkroom/shared';
import { useActiveStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { InviteSettings } from '../src/components/settings/InviteSettings';
import { roleChoices, canEditCaps } from '../src/components/settings/MemberAccessPanel';
import { acc } from './helpers/fakeApi';
import { usePrefsStore } from '../src/state/prefsStore';

const owner: AccountView = { ...acc('o1', 'boss', 'human', true), role: 'owner' };
const admin: AccountView = acc('a1', 'ops', 'human', true);
const member: AccountView = acc('m1', 'dev', 'human', false);
const guest: AccountView = { ...acc('g1', 'visitor', 'human', false), role: 'guest' };

function fakeController(grants: { capability: string; scope: string; expiresAt?: string | null }[] = []) {
  const c = {
    createInvite: vi.fn(async () => 't'),
    refreshAccounts: vi.fn(async () => {}),
    loginIds: vi.fn(async () => ({})),
    listGrants: vi.fn(async () => grants),
    putGrant: vi.fn(async () => []),
    deleteGrant: vi.fn(async () => undefined),
    setRole: vi.fn(async (_id: string, role: string) => ({ role })),
  };
  setController(c as unknown as Controller);
  return c;
}

function seed(me: AccountView) {
  useActiveStore.getState().set({
    me, accounts: Object.fromEntries([owner, admin, member, guest].map((a) => [a.id, a])),
  });
}

beforeEach(() => { usePrefsStore.getState().setLocale('en'); useActiveStore.getState().reset(); });
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('역할 바꾸기 규칙 — 서버와 같다', () => {
  it('owner 는 owner 를 뺀 모두를, admin 은 admin 이 아닌 사람의 member↔guest 만, member 는 아무것도', () => {
    expect([...roleChoices(owner, member)].sort()).toEqual(['admin', 'guest', 'member']);
    expect([...roleChoices(owner, admin)].sort()).toEqual(['admin', 'guest', 'member']);
    expect(roleChoices(owner, owner).size).toBe(0);
    expect([...roleChoices(admin, member)].sort()).toEqual(['guest', 'member']);
    expect(roleChoices(admin, { ...admin, id: 'a2' }).size).toBe(0);
    expect(roleChoices(admin, owner).size).toBe(0);
    expect(roleChoices(member, guest).size).toBe(0);
  });
  it('권한 스위치는 admin 이 member 에게만', () => {
    expect(canEditCaps(owner, member)).toBe(true);
    expect(canEditCaps(admin, member)).toBe(true);
    expect(canEditCaps(admin, guest)).toBe(false);
    expect(canEditCaps(owner, admin)).toBe(false);
    expect(canEditCaps(member, member)).toBe(false);
  });
});

describe('멤버와 그룹 › 역할·권한 칸', () => {
  it('줄마다 역할 꼬리표가 서고, 펼치면 그 줄 아래에 그 사람의 칸이 열린다 — 하나만', async () => {
    fakeController();
    seed(owner);
    render(<InviteSettings />);
    const row = screen.getByTestId('directory-row-m1');
    expect(within(row).getByTestId('role-chip').getAttribute('data-role')).toBe('member');
    const toggle = screen.getByTestId('member-toggle-m1');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(within(row).getByTestId('member-access')).toBeTruthy();
    fireEvent.click(screen.getByTestId('member-toggle-g1'));
    expect(screen.getAllByTestId('member-access')).toHaveLength(1);
    expect(within(row).queryByTestId('member-access')).toBeNull();
    fireEvent.click(screen.getByTestId('member-toggle-g1'));
    expect(screen.queryByTestId('member-access')).toBeNull();
  });

  it('owner 가 member 에게 「에이전트 만들기」를 켜면 전역 grant 를 준다', async () => {
    const c = fakeController();
    seed(owner);
    render(<InviteSettings />);
    fireEvent.click(screen.getByTestId('member-toggle-m1'));
    const sw = await screen.findByTestId('member-access-cap-agent.create');
    expect((sw as HTMLInputElement).checked).toBe(false);
    fireEvent.click(sw);
    await waitFor(() => expect(c.putGrant).toHaveBeenCalledWith('m1', { capability: 'agent.create', scope: '', expiresAt: null }));
    expect((sw as HTMLInputElement).checked).toBe(true);
  });

  it('켜 둔 권한을 끄면 grant 를 거두고, 실패하면 원래 값으로 돌리고 알린다', async () => {
    const c = fakeController([{ capability: 'agent.create', scope: '' }]);
    c.deleteGrant.mockRejectedValueOnce(new Error('boom'));
    seed(owner);
    render(<InviteSettings />);
    fireEvent.click(screen.getByTestId('member-toggle-m1'));
    const sw = await screen.findByTestId('member-access-cap-agent.create');
    await waitFor(() => expect((sw as HTMLInputElement).checked).toBe(true));
    fireEvent.click(sw);
    await waitFor(() => expect(c.deleteGrant).toHaveBeenCalledWith('m1', 'agent.create', ''));
    await waitFor(() => expect((sw as HTMLInputElement).checked).toBe(true));
    expect(within(screen.getByTestId('member-access')).getByRole('alert').textContent).toContain('Couldn’t change it');
  });

  it('만료가 지난 grant 는 꺼진 것으로 보인다 — 서버 판정과 같다', async () => {
    fakeController([
      { capability: 'agent.create', scope: '', expiresAt: '2000-01-01T00:00:00.000Z' },
      { capability: 'team.create', scope: '', expiresAt: '2999-01-01T00:00:00.000Z' },
    ]);
    seed(owner);
    render(<InviteSettings />);
    fireEvent.click(screen.getByTestId('member-toggle-m1'));
    const team = await screen.findByTestId('member-access-cap-team.create');
    await waitFor(() => expect((team as HTMLInputElement).checked).toBe(true));
    expect((screen.getByTestId('member-access-cap-agent.create') as HTMLInputElement).checked).toBe(false);
  });

  it('관리자 승격은 한 번 더 묻는다 — 확인해야 PUT /role 이 나간다', async () => {
    const c = fakeController();
    seed(owner);
    render(<InviteSettings />);
    fireEvent.click(screen.getByTestId('member-toggle-m1'));
    fireEvent.click(await screen.findByRole('radio', { name: /Admin/ }));
    expect(c.setRole).not.toHaveBeenCalled();
    fireEvent.click(within(screen.getByTestId('member-promote')).getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByTestId('member-promote')).toBeNull();
    expect(c.setRole).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('radio', { name: /Admin/ }));
    fireEvent.click(within(screen.getByTestId('member-promote')).getByRole('button', { name: 'Make admin' }));
    await waitFor(() => expect(c.setRole).toHaveBeenCalledWith('m1', 'admin'));
  });

  it('member↔guest 는 바로 바뀐다', async () => {
    const c = fakeController();
    seed(admin);
    render(<InviteSettings />);
    fireEvent.click(screen.getByTestId('member-toggle-m1'));
    fireEvent.click(await screen.findByRole('radio', { name: /Guest/ }));
    await waitFor(() => expect(c.setRole).toHaveBeenCalledWith('m1', 'guest'));
    expect(screen.queryByTestId('member-promote')).toBeNull();
  });

  it('관리자에게는 관리자로 올리는 칸이 없고, 그 까닭을 말한다', async () => {
    fakeController();
    seed(admin);
    render(<InviteSettings />);
    fireEvent.click(screen.getByTestId('member-toggle-m1'));
    await screen.findByTestId('member-access-cap-agent.create');
    expect(screen.queryByRole('radio', { name: /Admin/ })).toBeNull();
    expect(screen.getByTestId('member-access').textContent).toContain('Only the owner can promote to admin');
  });

  it('소유자의 역할은 아무도 못 바꾼다', () => {
    fakeController();
    seed(owner);
    render(<InviteSettings />);
    fireEvent.click(screen.getByTestId('member-toggle-o1'));
    expect(screen.getByTestId('member-access').textContent).toContain('The owner’s role can’t be changed');
    expect(within(screen.getByTestId('member-access')).queryByRole('radio')).toBeNull();
  });

  it('멤버는 남의 것을 읽기만 하고, 남의 grant 는 묻지도 않는다(서버 403)', async () => {
    const c = fakeController([{ capability: 'agent.create', scope: '' }]);
    const other: AccountView = acc('m2', 'qa');
    seed(member);
    useActiveStore.getState().set({ accounts: { ...useActiveStore.getState().accounts, m2: other } });
    render(<InviteSettings />);
    fireEvent.click(screen.getByTestId('member-toggle-m2'));
    const panel = await screen.findByTestId('member-access');
    // 바꿀 수 있는 것이 하나도 없으면 고르는 칸도 스위치도 없다 — 잠근 컨트롤을 늘어놓지 않는다.
    expect(within(panel).queryByRole('radio')).toBeNull();
    expect(panel.querySelector('input')).toBeNull();
    expect(screen.getByTestId('member-access-caps').textContent).toContain('Only admins can see other people’s permissions');
    expect(c.listGrants).not.toHaveBeenCalled();
    // 자기 것은 글로 읽는다 — 스위치 없이.
    fireEvent.click(screen.getByTestId('member-toggle-m1'));
    expect((await screen.findByTestId('member-has-agent.create')).getAttribute('data-on')).toBe('true');
    expect(screen.getByTestId('member-has-team.create').getAttribute('data-on')).toBe('false');
    expect(screen.queryByTestId('member-access-cap-agent.create')).toBeNull();
    expect(c.listGrants).toHaveBeenCalledWith('m1');
  });

  it('손님은 관리자·다른 멤버의 권한을 보지 못하고, 누구의 grant 도 묻지 않는다', () => {
    const c = fakeController();
    seed(guest);
    render(<InviteSettings />);
    for (const id of ['o1', 'a1', 'm1']) {
      fireEvent.click(screen.getByTestId(`member-toggle-${id}`));
      expect(screen.getByTestId('member-access-caps').textContent).toContain('Only admins can see');
      expect(within(screen.getByTestId('member-access')).queryByRole('radio')).toBeNull();
    }
    expect(c.listGrants).not.toHaveBeenCalled();
    expect(c.loginIds).not.toHaveBeenCalled();
  });
});

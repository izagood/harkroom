/**
 * 「AI 연결」의 회사·개인 표시 — 재는 것: 기능이 켜진 서버에서만 서고, 내 줄만 센다 · 이름으로 미리 채우지 않는다 · 바꾼 줄만 보낸다 ·
 * 못 보낸 줄은 고른 채로 남는다 · 서버가 지운 표시를 말한다 · 주소를 바꾸기 전에 지워진다고 알린다.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

import { ProviderAccountsSettings } from '../src/components/settings/ProviderAccountsSettings';
import type { ExecCredentialRow, ExecKeyRow } from '../src/lib/api';
import { setController, type Controller } from '../src/state/controller';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const row = (id: string, over: Partial<ExecCredentialRow>): ExecCredentialRow => ({
  id, name: id, kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, mine: true, accountSide: null, ...over,
});
const KEY: ExecKeyRow = { id: 'k1', name: 'x', baseUrl: 'https://ai.example.com', provider: 'custom', harnesses: ['claude-code'], kept: true, secretId: 's', agentIds: [] };
const base = () => [
  row('p1', { poolName: 'work', presence: [{ operatorId: 'o1', usable: 1 }] }),
  row('p2', { poolName: 'night', accountSide: 'personal', presence: [] }),
  row('k1', { kind: 'key', mine: false, keyLinkId: 'l1' }),
  row('d1', { kind: 'local', operatorId: 'o1' }),
  // 세지 않는 것: 남의 풀 · 남의 키 · 기기를 가리지 않는 줄 · 목록에 없는 기기.
  row('x1', { poolName: 'theirs', mine: false }), row('x2', { kind: 'key', mine: false }), row('x3', { kind: 'local' }), row('x4', { kind: 'local', operatorId: 'gone' }),
];

function setup({ enabled = true, rows = base(), set = async () => undefined }: { enabled?: boolean; rows?: ExecCredentialRow[]; set?: (id: string, side: unknown) => Promise<void> } = {}) {
  const api = {
    baseUrl: 'https://example.com',
    execCredentials: vi.fn(async () => rows), execKeys: vi.fn(async () => [KEY]), setAccountSide: vi.fn(set),
    execKeySettings: vi.fn(async () => ({ provider: 'custom', custom: true, baseUrl: KEY.baseUrl, model: null, envNames: [] })),
    editExecKey: vi.fn(async () => ({ id: 'k1' })),
  };
  setController({ api, operators: vi.fn(async () => [{ id: 'o1', name: 'home-mac' }]), listAgents: vi.fn(async () => []),
    settingDelegates: vi.fn(async () => ({ enabled, delegates: [] })) } as unknown as Controller);
  useActiveStore.getState().set({ me: { ...acc('u1', 'hana'), isAdmin: true }, accounts: { u1: acc('u1', 'hana') } } as never);
  listens = vi.spyOn(window, 'addEventListener').mockClear();
  render(<ProviderAccountsSettings />);
  return api;
}
let listens: { mock: { calls: unknown[][] } };
/** 창이 다시 앞에 온다. 화면은 표시를 그린 뒤에 포커스 듣기를 붙인다 — 붙기 전에 보낸 포커스는 사라지니 붙은 것을 보고 보낸다. */
const focusWindow = async () => {
  await waitFor(() => expect(listens.mock.calls.map(([type]) => type)).toContain('focus'));
  fireEvent.focus(window);
};
const id = (x: string) => screen.getByTestId(x);
const choose = (line: string, name: string) => fireEvent.click(within(id(`ai-side-row-${line}`)).getByRole('radio', { name }));
const openPanel = async () => { fireEvent.click(await screen.findByTestId('ai-side-open')); return id('ai-side-panel'); };

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => { cleanup(); vi.restoreAllMocks(); useActiveStore.getState().reset(); usePrefsStore.getState().setLocale('system'); setController(null as unknown as Controller); });

describe('회사·개인 표시', () => {
  it('내 줄에만 서고, 표시 없는 수를 말한다', async () => {
    setup();
    expect((await screen.findByTestId('ai-side-band')).textContent).toContain('연결 3개에');
    expect(id('ai-side-p1').textContent).toContain('표시 없음');
    expect(id('ai-side-p2').textContent).toContain('◆개인');
    expect(id('ai-side-k1')).toBeTruthy();
    expect(id('ai-local-d1').textContent).toContain('home-mac');
    // 이 앱이 도는 기기를 모르면 「다른 기기」라고 하지 않는다.
    expect(id('ai-local-d1').textContent).not.toContain('다른 기기');
    for (const x of ['x1', 'x2', 'x3', 'x4']) expect(screen.queryByTestId(`ai-side-${x}`)).toBeNull();
  });
  it('기능이 꺼진 서버에서는 아무것도 그리지 않는다', async () => {
    setup({ enabled: false });
    await screen.findByTestId('ai-remote-p1');
    await screen.findByTestId('ai-key-k1');
    for (const x of ['ai-side-band', 'ai-side-p1', 'ai-side-k1', 'ai-local-d1']) expect(screen.queryByTestId(x)).toBeNull();
  });
  it('줄에서 바로 바꾸고, 실패하면 앞 표시를 둔 채 그 줄에 말한다', async () => {
    const api = setup({ set: async (line) => { if (line === 'p2') throw new Error('x'); } });
    fireEvent.click(await screen.findByTestId('ai-side-p1'));
    fireEvent.click(screen.getByRole('menuitem', { name: '■ 회사' }));
    await waitFor(() => expect(id('ai-side-p1').textContent).toContain('■회사'));
    expect(api.setAccountSide).toHaveBeenCalledWith('p1', 'company');
    expect(id('ai-side-band').textContent).toContain('연결 2개에');
    fireEvent.click(id('ai-side-p2'));
    fireEvent.click(screen.getByRole('menuitem', { name: '? 표시 없음' }));
    await screen.findByTestId('ai-side-error-p2');
    expect(api.setAccountSide).toHaveBeenLastCalledWith('p2', null);
    expect(id('ai-side-p2').textContent).toContain('◆개인');
  });
  it('한 번에 표시하기 — 미리 채우지 않고, 바꾼 줄만 보내고, 목록은 떼지 않는다', async () => {
    const api = setup();
    await openPanel();
    expect(id('ai-side-counts').textContent).toBe('■ 회사 0 · ◆ 개인 1 · ? 표시 없음 3');
    expect((id('ai-side-save') as HTMLButtonElement).disabled).toBe(true);
    expect(id('ai-remote-p1').closest('[hidden]')).toBeTruthy();
    fireEvent.click(id('ai-side-all-personal'));
    choose('k1', '회사'); choose('d1', '표시 없음');
    expect(id('ai-side-counts').textContent).toBe('■ 회사 1 · ◆ 개인 2 · ? 표시 없음 1');
    fireEvent.click(id('ai-side-save'));
    await screen.findByTestId('ai-side-saved');
    // 초점은 알림이 그려진 뒤에 옮겨 간다.
    await waitFor(() => expect(document.activeElement).toBe(id('ai-side-saved')));
    expect(api.setAccountSide.mock.calls).toEqual([['p1', 'personal'], ['k1', 'company']]);
    expect(screen.queryByTestId('ai-side-panel')).toBeNull();
    expect(id('ai-side-band').textContent).toContain('연결 1개에');
  });
  it('일부를 못 보내면 창을 두고, 다시 저장하면 남은 것만 보낸다', async () => {
    let down = true;
    const api = setup({ set: async (line) => { if (line === 'k1' && down) throw new Error('x'); } });
    await openPanel();
    fireEvent.click(id('ai-side-all-company'));
    id('ai-side-save').focus();
    fireEvent.click(id('ai-side-save'));
    // 보내는 동안 잠그지 않고 누름만 무시한다 — `disabled` 면 브라우저가 초점을 거둔다.
    expect((id('ai-side-save') as HTMLButtonElement).disabled).toBe(false);
    expect(id('ai-side-save').getAttribute('aria-disabled')).toBe('true');
    fireEvent.click(id('ai-side-save'));
    expect((await screen.findByTestId('ai-side-save-failed')).textContent).toContain('1개를 저장하지 못했다(ai.example.com의 API 키)');
    expect(within(id('ai-side-row-k1')).getByRole('radio', { name: '회사' }).getAttribute('aria-checked')).toBe('true');
    expect(document.activeElement).toBe(id('ai-side-save'));
    expect(api.setAccountSide).toHaveBeenCalledTimes(4);
    down = false; api.setAccountSide.mockClear();
    fireEvent.click(id('ai-side-save'));
    await screen.findByTestId('ai-side-saved');
    expect(api.setAccountSide.mock.calls).toEqual([['k1', 'company']]);
  });
  it('주소를 바꾸기 전에 표시가 지워진다고 알리고, 지워지면 다시 고르게 한다', async () => {
    const rows = base(); rows[2] = { ...rows[2]!, accountSide: 'company' };
    const api = setup({ rows });
    await screen.findByTestId('ai-side-k1');
    fireEvent.click(within(id('ai-key-k1')).getByRole('button', { name: /고치기/ }));
    const form = await screen.findByTestId('key-edit-k1');
    const url = await within(form).findByDisplayValue(KEY.baseUrl);
    expect(screen.queryByTestId('key-edit-side')).toBeNull();
    fireEvent.change(url, { target: { value: 'https://other.example.com' } });
    expect(id('key-edit-side')).toBeTruthy();
    fireEvent.change(form.querySelector('input[type="password"]')!, { target: { value: 'test-key-value-000' } });
    api.execCredentials.mockResolvedValue(base());
    fireEvent.click(id('key-edit-save'));
    expect((await screen.findByTestId('ai-side-lost')).textContent).toContain('ai.example.com');
    expect(id('ai-side-k1').textContent).toContain('표시 없음');
  });
  const marked = () => base().map((r) => (r.id === 'p1' ? { ...r, accountSide: 'company' as const } : r));
  it('다른 기기 로그인 안내를 닫거나 창이 다시 앞에 오면 지워진 표시를 다시 읽는다', async () => {
    for (const how of ['close', 'focus']) {
      const api = setup({ rows: marked() });
      await waitFor(() => expect(id('ai-side-p1').textContent).toContain('■회사'));
      if (how === 'close') fireEvent.click(within(id('ai-remote-p1')).getByRole('button', { name: /다른 기기/ }));
      api.execCredentials.mockResolvedValue(base());
      if (how === 'close') fireEvent.click(within(id('ai-other-device')).getByRole('button', { name: '닫기' }));
      else await focusWindow();
      expect((await screen.findByTestId('ai-side-lost')).textContent).toContain('work');
      expect(id('ai-side-p1').textContent).toContain('표시 없음');
      if (how === 'close') expect(document.activeElement).toBe(id('ai-add'));
      cleanup();
    }
  });
  it('한 번에 표시하기를 열면 다시 읽고, 그 사이 지워진 줄은 고른 것도 거둔다', async () => {
    const api = setup({ rows: marked() });
    await waitFor(() => expect(id('ai-side-p1').textContent).toContain('■회사'));
    let answer!: (r: ExecCredentialRow[]) => void;
    api.execCredentials.mockImplementation(() => new Promise((ok) => { answer = ok; }));
    await openPanel();
    fireEvent.click(id('ai-side-all-company'));
    await waitFor(() => expect(answer).toBeTruthy());
    answer(base());
    await within(id('ai-side-panel')).findByTestId('ai-side-lost');
    const on = (line: string, name: string) => within(id(`ai-side-row-${line}`)).getByRole('radio', { name }).getAttribute('aria-checked');
    await waitFor(() => expect(on('p1', '표시 없음')).toBe('true'));
    expect(on('p2', '회사')).toBe('true');
    // 알고 다시 고른 것은 또 읽어도 남는다.
    choose('p1', '회사');
    const calls = api.execCredentials.mock.calls.length;
    await focusWindow();
    await waitFor(() => expect(api.execCredentials.mock.calls.length).toBe(calls + 1));
    answer(base());
    await new Promise((ok) => setTimeout(ok, 20));
    expect(on('p1', '회사')).toBe('true');
    fireEvent.click(id('ai-side-save'));
    await screen.findByTestId('ai-side-saved');
    expect(api.setAccountSide).toHaveBeenCalledWith('p1', 'company');
  });
  it('읽는 중에 다른 줄을 표시해 답을 버렸으면 한 번 더 읽는다', async () => {
    const api = setup({ rows: marked() });
    await waitFor(() => expect(id('ai-side-p1').textContent).toContain('■회사'));
    let answer!: (r: ExecCredentialRow[]) => void;
    api.execCredentials.mockImplementationOnce(() => new Promise((ok) => { answer = ok; }));
    await focusWindow();
    await waitFor(() => expect(answer).toBeTruthy());
    const after = base().map((r) => (r.id === 'p2' ? { ...r, accountSide: 'company' as const } : r));
    api.execCredentials.mockResolvedValue(after);
    fireEvent.click(id('ai-side-p2'));
    fireEvent.click(screen.getByRole('menuitem', { name: '■ 회사' }));
    await waitFor(() => expect(id('ai-side-p2').textContent).toContain('■회사'));
    answer(base());
    expect((await screen.findByTestId('ai-side-lost')).textContent).toContain('work');
    expect(id('ai-side-p2').textContent).toContain('■회사');
  });
  it('키 주소가 밖에서 바뀌면 새 주소로 말하고, 키를 다시 못 읽으면 보이던 목록을 둔다', async () => {
    const rows = base(); rows[2] = { ...rows[2]!, accountSide: 'company' };
    const api = setup({ rows });
    await waitFor(() => expect(id('ai-side-k1').textContent).toContain('■회사'));
    api.execCredentials.mockResolvedValue(base());
    api.execKeys.mockResolvedValue([{ ...KEY, baseUrl: 'https://other.example.com' }]);
    await focusWindow();
    await waitFor(() => expect(screen.queryByTestId('ai-side-lost')?.textContent).toContain('other.example.com'));
    api.execKeys.mockRejectedValue(new Error('x'));
    const calls = api.execKeys.mock.calls.length;
    await focusWindow();
    await waitFor(() => expect(api.execKeys.mock.calls.length).toBe(calls + 1));
    await new Promise((ok) => setTimeout(ok, 20));
    expect(id('ai-key-k1').textContent).toContain('other.example.com');
    expect(screen.queryByTestId('ai-keys-error')).toBeNull();
  });
  it('이름이 겹치는 연결에만 서비스를 붙이고, 못 보낸 이름은 셋까지만 적는다', async () => {
    const twin = (side: 'company' | null) => [
      row('m1', { poolName: 'main', accountSide: side, presence: [] }), row('m2', { poolName: 'main', harnesses: ['codex'], accountSide: side, presence: [] }),
      row('p1', { poolName: 'work', accountSide: side, presence: [] }), row('p2', { poolName: 'night', accountSide: side, presence: [] }), row('p3', { poolName: 'day', accountSide: side, presence: [] }),
    ];
    const api = setup({ rows: twin('company'), set: async () => { throw new Error('x'); } });
    await waitFor(() => expect(id('ai-side-m1').textContent).toContain('■회사'));
    api.execCredentials.mockResolvedValue(twin(null));
    await focusWindow();
    expect((await screen.findByTestId('ai-side-lost')).textContent).toContain('main(Claude), main(ChatGPT), work, night, day');
    await openPanel();
    fireEvent.click(id('ai-side-all-company'));
    fireEvent.click(id('ai-side-save'));
    expect((await screen.findByTestId('ai-side-save-failed')).textContent).toContain('5개를 저장하지 못했다(main(Claude), main(ChatGPT), work 외 2개):');
  });
});

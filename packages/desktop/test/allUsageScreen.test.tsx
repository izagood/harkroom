/**
 * 「AI 연결」·「실행 기기」의 내 모든 기기 사용량 — 안내와 확인, 다른 앱에서 확인, 접기, 늦은 답, 새로고침, 스위치, 등록 전 두 줄.
 */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { DevicesSettings } from '../src/components/settings/DevicesSettings';
import { ProviderAccountsSettings } from '../src/components/settings/ProviderAccountsSettings';
import { ApiError } from '../src/lib/api';
import { useActiveStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acct, dev, iso, payload, pool } from './helpers/allUsageData';
import { acc } from './helpers/fakeApi';

const BASE = 'https://example.com';
/** [나중에]로 접은 상태의 열쇠 — 서버 주소와 계정 id. 주소와 id 를 붙여 적으면 저장소의 주소 검사가 통째로 도메인으로 읽는다. */
const COLLAPSED = `harkroom.usageNotice.collapsed:${BASE}|u1`;
const cred = (id: string, poolName: string) => ({ id, name: id, kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: null, poolName, usable: true, mine: true, accountSide: null, presence: [{ operatorId: 'd1', usable: 1 }] });
type Over = Record<string, unknown>;
function setup(answer: () => unknown, over: Over = {}, rows = [cred('c1', 'work')]) {
  const api = {
    baseUrl: BASE, execCredentials: vi.fn(async () => rows), execKeys: vi.fn(async () => []),
    providerUsage: vi.fn(async () => answer()), confirmUsageNotice: vi.fn(async () => ({ needsNotice: false })),
    refreshProviderUsage: vi.fn(async () => ({ started: 1, devices: [{ operatorId: 'd1', state: 'reading' }] })),
    setUsageUpload: vi.fn(async (id: string, on: boolean) => ({ operatorId: id, upload: on })), ...over,
  };
  const op = (id: string, ownerAccountId: string, online = true) => ({ id, name: id, label: null, ownerAccountId, createdAt: iso(-9), lastSeenAt: iso(-2), revokedAt: null, online, version: null });
  setController({
    api, operators: vi.fn(async () => [op('d1', 'u1'), op('d2', 'u1', false), op('x9', 'u2')]), listAgents: vi.fn(async () => []),
    settingDelegates: vi.fn(async () => ({ enabled: false, delegates: [] })), operatorCapabilities: vi.fn(async () => ({ agentIds: [], harnesses: {} })),
  } as unknown as Controller);
  useActiveStore.getState().set({ me: acc('u1', 'hana') } as never);
  return api;
}
const changed = () => act(() => useActiveStore.getState().set({ usageRevision: useActiveStore.getState().usageRevision + 1 }));
const two = (o: Over = {}) => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1, weekly: 40 }), acct('b', { label: 'Beta', session: 95 })])] })], o);
const waiting = () => payload([dev('d1', { pools: [pool('c1', 'work', [], 2)] }), dev('d2', { upload: false })], { needsNotice: true });

beforeEach(() => { localStorage.clear(); usePrefsStore.getState().setLocale('ko'); });
afterEach(() => { cleanup(); vi.restoreAllMocks(); useActiveStore.getState().reset(); usePrefsStore.getState().setLocale('system'); setController(null as unknown as Controller); });

describe('올리기 전 안내', () => {
  it('확인하기 전에는 안내가 서고, 켠 기기와 꺼 둔 기기를 가른다. 확인하면 한 줄이 남고 첫 값이 오면 그 줄도 물러난다', async () => {
    let now: unknown = waiting();
    const api = setup(() => now, { confirmUsageNotice: vi.fn(async () => { now = payload([dev('d1', { pools: [pool('c1', 'work', [], 2)] })]); return { needsNotice: false }; }) });
    render(<ProviderAccountsSettings />);
    const box = await screen.findByTestId('usage-notice');
    expect(box.textContent).toContain('지금: d1');
    expect(box.textContent).toContain('꺼 둠: d2');
    expect(screen.getByTestId('usage-why').textContent).toContain('안내를 확인하면 보인다');
    fireEvent.click(screen.getByTestId('usage-notice-confirm'));
    await screen.findByTestId('usage-confirmed');
    expect(api.confirmUsageNotice).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('usage-notice')).toBeNull();
    now = two(); changed();
    await waitFor(() => expect(screen.queryByTestId('usage-confirmed')).toBeNull());
    expect(screen.getByText('Alpha')).toBeTruthy();
  });
  it('다른 앱에서 확인하면(기기 id 없는 usage.changed) 안내가 사라진다', async () => {
    let now: unknown = waiting();
    setup(() => now);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('usage-notice');
    now = two(); changed();
    await waitFor(() => expect(screen.queryByTestId('usage-notice')).toBeNull());
    expect(screen.queryByTestId('usage-confirmed')).toBeNull();
  });
  it('[나중에]는 확인이 아니다 — 한 줄로 접히고, 다시 열어도 접혀 있고, [안내 보기]로 펼친다', async () => {
    const api = setup(waiting);
    const first = render(<ProviderAccountsSettings />);
    fireEvent.click(await screen.findByTestId('usage-notice-later'));
    expect(api.confirmUsageNotice).not.toHaveBeenCalled();
    first.unmount();
    render(<ProviderAccountsSettings />);
    fireEvent.click(within(await screen.findByTestId('usage-notice-collapsed')).getByRole('button'));
    expect(await screen.findByTestId('usage-notice')).toBeTruthy();
  });
  it('답만 끊겼으면 한 번 다시 읽고, 서버에 적혔으면 실패라고 하지 않는다', async () => {
    let now: unknown = waiting();
    setup(() => now, { confirmUsageNotice: vi.fn(async () => { now = payload([dev('d1', { pools: [pool('c1', 'work', [], 2)] })]); throw new Error('cut'); }) });
    render(<ProviderAccountsSettings />);
    fireEvent.click(await screen.findByTestId('usage-notice-confirm'));
    await screen.findByTestId('usage-confirmed');
    expect(screen.queryByTestId('usage-notice-error')).toBeNull();
  });
  it('정말 저장되지 않았으면 까닭을 적고 안내를 둔다', async () => {
    setup(waiting, { confirmUsageNotice: vi.fn(async () => { throw new Error('cut'); }) });
    render(<ProviderAccountsSettings />);
    fireEvent.click(await screen.findByTestId('usage-notice-confirm'));
    expect((await screen.findByTestId('usage-notice-error')).textContent).toContain('서버에 닿지 못했다');
  });
  it('구독 연결이 없으면 안내도 없다', async () => {
    const api = setup(waiting, {}, []);
    render(<ProviderAccountsSettings />);
    await waitFor(() => expect(api.providerUsage).toHaveBeenCalled());
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByTestId('usage-notice')).toBeNull();
  });
});

describe('사용량', () => {
  it('요약·여유 수·막대가 서고, 찬 한도는 글자와 기호로도 말한다', async () => {
    setup(two);
    render(<ProviderAccountsSettings />);
    const box = await screen.findByTestId('ai-remote-c1');
    await within(box).findByText('Alpha');
    expect(screen.getByTestId('usage-counts').textContent).toBe('✓ 여유 1! 곧 참 1');
    expect(within(box).getByTestId('usage-available').textContent).toBe('여유 1/2');
    expect(box.textContent).toContain('! 95%');
  });
  it('값을 아는 계정이 하나도 없으면 「여유 0」이라고 하지 않는다', async () => {
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { session: null, failure: 'timeout' })])] })]));
    render(<ProviderAccountsSettings />);
    expect((await screen.findByText(/시간 초과/)).textContent).toContain('사용량을 읽지 못했다');
    expect(screen.queryByTestId('usage-available')).toBeNull();
  });
  it('줄에 키보드로 오면 초기화 시각과 읽은 기기가 뜨고 Esc 로 닫힌다', async () => {
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', resets: null })])] })]));
    render(<ProviderAccountsSettings />);
    const line = await screen.findByRole('group', { name: 'Alpha' });
    fireEvent.focus(line);
    expect(screen.getByRole('tooltip').textContent).toContain('초기화 시각 모름');
    expect(screen.getByRole('tooltip').textContent).toMatch(/읽음d1 /);
    fireEvent.keyDown(line, { key: 'Escape' });
    expect(screen.queryByRole('tooltip')).toBeNull();
  });
  it('말풍선은 잠깐 머문 뒤에 뜨고 마우스를 받지 않는다 — 지나가기만 하면 뜨지 않는다', async () => {
    setup(two);
    render(<ProviderAccountsSettings />);
    const line = await screen.findByRole('group', { name: 'Alpha' });
    vi.useFakeTimers();
    try {
      fireEvent.mouseEnter(line);
      act(() => { vi.advanceTimersByTime(200); });
      expect(screen.queryByRole('tooltip')).toBeNull();
      fireEvent.mouseLeave(line);
      act(() => { vi.advanceTimersByTime(1000); });
      expect(screen.queryByRole('tooltip')).toBeNull();
      fireEvent.mouseEnter(line);
      act(() => { vi.advanceTimersByTime(300); });
      expect(screen.getByRole('tooltip').className).toContain('pointer-events-none');
      fireEvent.mouseLeave(line);
      expect(screen.queryByRole('tooltip')).toBeNull();
    } finally { vi.useRealTimers(); }
  });
  it('이름은 글자로만 그린다', async () => {
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: '<img src=x onerror=alert(1)>' })])] })]));
    render(<ProviderAccountsSettings />);
    expect(await screen.findByText('<img src=x onerror=alert(1)>')).toBeTruthy();
    expect(document.querySelector('img')).toBeNull();
  });
  it('계정 이름을 로그나 저장소에 남기지 않는다', async () => {
    const spies = (['log', 'info', 'warn', 'error', 'debug'] as const).map((k) => vi.spyOn(console, k));
    setup(() => ({ ...waiting(), devices: [dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'secret-name@example.com' })])] })] }), { confirmUsageNotice: vi.fn(async () => { throw new Error('x'); }) });
    render(<ProviderAccountsSettings />);
    fireEvent.click(await screen.findByTestId('usage-notice-confirm'));
    await screen.findByTestId('usage-notice-error');
    fireEvent.click(screen.getByTestId('usage-notice-later'));
    expect(JSON.stringify(spies.flatMap((s) => s.mock.calls.map(String)))).not.toContain('secret-name');
    expect(JSON.stringify({ ...localStorage })).not.toContain('secret-name');
    expect(localStorage.getItem(COLLAPSED)).toBe('1');
  });
  it('늦게 온 앞 답은 버린다', async () => {
    const waits: ((v: unknown) => void)[] = [];
    setup(() => new Promise((r) => { waits.push(r); }));
    render(<ProviderAccountsSettings />);
    await waitFor(() => expect(waits).toHaveLength(1));
    changed();
    await waitFor(() => expect(waits).toHaveLength(2));
    await act(async () => { waits[1]!(two()); });
    await act(async () => { waits[0]!(waiting()); });
    expect(await screen.findByText('Alpha')).toBeTruthy();
    expect(screen.queryByTestId('usage-notice')).toBeNull();
  });
  it('계정을 바꾸면 앞 사람의 값을 그 자리에서 비우고, 앞 사람 이름으로 떠난 답도 버린다', async () => {
    let late: ((v: unknown) => void) | null = null;
    let step = 0;
    setup(() => { step += 1; return step === 1 ? two() : step === 2 ? new Promise((r) => { late = r; }) : payload([]); });
    render(<ProviderAccountsSettings />);
    await screen.findByText('Alpha');
    changed();
    await waitFor(() => expect(late).not.toBeNull());
    act(() => useActiveStore.getState().set({ me: acc('u7', 'mina') } as never));
    expect(screen.queryByText('Alpha')).toBeNull();
    await act(async () => { late!(two()); });
    expect(screen.queryByText('Alpha')).toBeNull();
  });
  it('못 읽으면 말하고, 이 기능이 없는 서버(404)에서는 아무 말도 하지 않는다', async () => {
    setup(() => { throw new Error('down'); });
    const { unmount } = render(<ProviderAccountsSettings />);
    expect((await screen.findByTestId('usage-load-failed')).textContent).toContain('다른 기기의 사용량을 불러오지 못했다');
    unmount();
    const api = setup(() => { throw new ApiError(404, 'not_found', 'x'); });
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('ai-remote-c1');
    await waitFor(() => expect(api.providerUsage).toHaveBeenCalled());
    expect(screen.queryByTestId('usage-load-failed')).toBeNull();
    expect(screen.queryByTestId('usage-notice')).toBeNull();
  });
});

describe('이 기기의 연결 상자', () => {
  afterEach(() => { delete (globalThis as Record<string, unknown>).__TAURI_INTERNALS__; });
  const w = (usedPercent: number) => ({ usedPercent, resetsAtMs: Date.now() + 3_600_000 });
  const signedIn = (name: string, orgName: string, more: Over = {}) => ({ name, status: { loggedIn: true, email: `${name}@example.com`, orgName }, ...more });
  const read = (account: string, session: number, weekly = 5) => ({ pool: 'work', account, session: w(session), weekly: w(weekly), fetchedAtMs: Date.now() });
  const machine = (accounts: unknown[], usage: unknown[]) => {
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
      transformCallback: () => 1, metadata: { currentWindow: { label: 'main' } },
      invoke: async (cmd: string) => (cmd === 'claude_accounts_list' ? { root: '/x', mode: 'pools', defaultPool: null, agents: {}, strays: [], pools: [{ name: 'work', accounts }] }
        : cmd === 'claude_accounts_provider_usage' ? { measuredAtMs: Date.now(), accounts: usage }
          : cmd === 'operator_agents_list' ? { communities: [{ baseUrl: BASE, registered: true, operatorId: 'd1', agents: {} }] }
            : { root: '', mode: 'pools', defaultPool: null, agents: {}, strays: [], pools: [] }),
    };
  };
  it('직접 잰 값이 서버 값보다 나중이면 그것을 쓰고, 다른 기기에만 있는 계정도 같은 상자에 선다. 메일은 말풍선에만 있다', async () => {
    machine([{ name: 'a', status: { loggedIn: true, email: 'alpha@example.com', orgName: 'Alpha' } }], [read('a', 77)]);
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1, session: 10 })])] }), dev('d2', { pools: [pool('c1', 'work', [acct('b', { label: 'Beta', group: 2, session: 20 })])] })]));
    render(<ProviderAccountsSettings />);
    await screen.findByText('d2에만');
    const line = screen.getByTestId('claude-account-work-a');
    await waitFor(() => expect(line.textContent).toContain('77%'));
    const box = screen.getByTestId('connection-box');
    expect(await within(box).findByText('d2에만')).toBeTruthy();
    expect(within(box).getByTestId('connection-summary').textContent).toContain('계정 2개');
    expect(document.body.textContent).not.toContain('alpha@example.com');
    fireEvent.mouseEnter(line);
    expect((await screen.findByRole('tooltip')).textContent).toContain('alpha@example.com');
    expect(within(line).getByRole('button')).toBeTruthy();
  });
  it('이 기기의 값이 서버에 없으면 이름이 같은 다른 기기의 줄에 표시하고, 그 구독은 한 번만 센다', async () => {
    machine([signedIn('a', 'Studio-A'), signedIn('b', 'Studio-B')], [read('a', 34), read('b', 62, 93)]);
    setup(() => payload([
      dev('d1', { upload: false, pools: [pool('c1', 'work', [], 2)] }),
      dev('d2', { pools: [
        pool('c1', 'work', [acct('x', { label: 'Studio-A', group: 1 }), acct('y', { label: 'Studio-C', group: 2, session: 100 })]),
        pool('c2', 'night', [acct('z', { label: 'Studio-D', group: 3 }), acct('x', { label: 'Studio-A', group: 1 })])] }),
    ]), {}, [cred('c1', 'work'), cred('c2', 'night')]);
    render(<ProviderAccountsSettings />);
    const twin = await screen.findByText('d2 · 이 기기의 계정과 같은 구독일 수 있다');
    const box = screen.getByTestId('connection-box');
    await waitFor(() => expect(within(box).getByTestId('usage-available').textContent).toBe('여유 1/3'));
    expect(within(box).getByTestId('connection-summary').textContent).toContain('계정 3개');
    expect(within(box).getAllByText('Studio-A')).toHaveLength(2);
    expect(twin.closest('[data-testid^="usage-remote-"]')!.textContent).toContain('Studio-A');
    expect(screen.getAllByText(/같은 구독일 수 있다/)).toHaveLength(1);
    await waitFor(() => expect(screen.getByTestId('usage-counts').textContent).toBe('✓ 여유 2! 곧 참 1✕ 다 씀 1'));
  });
  it('이 기기의 값이 서버에 있으면 이름이 같아도 다른 구독이다 — 표시하지 않고 모두 센다', async () => {
    machine([signedIn('a', 'Studio-A')], [read('a', 34)]);
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Studio-A', group: 1 })])] }), dev('d2', { pools: [pool('c1', 'work', [acct('x', { label: 'Studio-A', group: 2 })])] })]));
    render(<ProviderAccountsSettings />);
    await waitFor(() => expect(within(screen.getByTestId('connection-box')).getByTestId('usage-available').textContent).toBe('여유 2/2'));
    expect(screen.queryByText(/같은 구독일 수 있다/)).toBeNull();
  });
  it.each([
    ['로그인이 풀렸으면', { authFailure: { atMs: Date.now() } }, {}, '⏻ 로그인 풀림', '로그인이 풀렸다. 에이전트가 이 계정을 건너뛴다.'],
    ['사용량 조회만 거절됐으면', {}, { error: 'unauthorized' }, '⏻ 확인 필요', '사용량 조회가 거절됐습니다'],
  ])('%s 까닭 한 문장, 상태 하나, [다시 로그인]만 선다', async (_n, account, usage, status, why) => {
    machine([signedIn('a', 'Alpha', account)], [{ pool: 'work', account: 'a', session: null, weekly: null, fetchedAtMs: Date.now(), ...usage }]);
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1 })])] })]));
    render(<ProviderAccountsSettings />);
    const line = await screen.findByRole('group', { name: 'Alpha' });
    await waitFor(() => expect(line.textContent).toContain(status));
    expect(line.textContent).toContain(why);
    expect(line.textContent!.match(/로그인 풀림|확인 필요/g)).toHaveLength(1);
    expect(line.textContent).not.toMatch(/다시 로그인하면/);
    expect(within(line).queryByTestId('claude-account-signed-out-chip')).toBeNull();
    expect(within(line).getByTestId('claude-account-signed-out-reauth').textContent).toBe('다시 로그인');
  });
});

describe('새로고침', () => {
  const ref = (state: string, startedAt = iso(-5)) => ({ state, startedAt, endsAt: iso(1) });
  const board = (state: string, startedAt?: string) => payload([dev('d1', { refresh: ref(state, startedAt), pools: [pool('c1', 'work', [acct('a')])] })]);
  it('누르면 기기들도 다시 재게 하고, 진행을 보인다', async () => {
    let now = board('done');
    const api = setup(() => now);
    render(<ProviderAccountsSettings />);
    const control = await screen.findByTestId('ai-usage-refresh');
    now = board('reading');
    fireEvent.click(within(control).getByRole('button'));
    expect((await screen.findByTestId('usage-progress')).textContent).toContain('0/1대 읽음 · 읽는 중');
    expect(api.refreshProviderUsage).toHaveBeenCalledWith(undefined);
  });
  it('[다시 읽기]는 그 기기만 보내고, 시작한 지 60초 안이면 보내지 않는다', async () => {
    let now = board('no_response', iso(-0.5));
    const api = setup(() => now);
    render(<ProviderAccountsSettings />);
    const press = async () => fireEvent.click(within(await screen.findByTestId('usage-band-d1')).getByRole('button'));
    await press();
    expect((await screen.findByTestId('usage-press-note')).textContent).toContain('잠시 뒤 다시 누른다');
    expect(api.refreshProviderUsage).not.toHaveBeenCalled();
    now = board('no_response', iso(-2)); changed();
    await waitFor(() => expect(api.providerUsage).toHaveBeenCalledTimes(2));
    await press();
    await waitFor(() => expect(api.refreshProviderUsage).toHaveBeenCalledWith(['d1']));
  });
  it('시작하지 못하면 다시 시도할 수 있고, refresh 칸을 모르는 서버에는 보내지 않는다', async () => {
    setup(() => board('done'), { refreshProviderUsage: vi.fn(async () => { throw new Error('x'); }) });
    const { unmount } = render(<ProviderAccountsSettings />);
    fireEvent.click(within(await screen.findByTestId('ai-usage-refresh')).getByRole('button'));
    expect(within(await screen.findByTestId('usage-press-note')).getByRole('button').textContent).toBe('다시 시도');
    unmount();
    const { refresh: _, ...old } = dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha' })])] });
    setup(() => payload([old]));
    render(<ProviderAccountsSettings />);
    await screen.findByText('Alpha');
    expect(screen.queryByTestId('ai-usage-refresh')).toBeNull();
  });
});

describe('실행 기기의 「사용량 올리기」', () => {
  const openDevice = async (id: string) => { fireEvent.click(await screen.findByTestId(`device-toggle-${id}`)); return screen.getByTestId(`device-detail-${id}`); };
  it('내 기기에만 서고, 끊긴 기기도 끌 수 있다', async () => {
    let on = true;
    const api = setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a')])] }), dev('d2', { online: false, canReport: null, upload: on })]),
      { setUsageUpload: vi.fn(async (operatorId: string, upload: boolean) => { on = upload; return { operatorId, upload }; }) });
    render(<DevicesSettings />);
    const box = await openDevice('d2');
    fireEvent.click(await within(box).findByTestId('usage-upload-switch-d2'));
    await waitFor(() => expect(screen.getByTestId('usage-upload-state-d2').textContent).toBe('꺼짐'));
    expect(api.setUsageUpload).toHaveBeenCalledWith('d2', false);
    await openDevice('x9');
    expect(screen.queryByTestId('usage-upload-x9')).toBeNull();
  });
  it('확인 전에는 「아직 올리지 않음」이고, [안내 보기]는 접어 둔 안내를 펼치고 「AI 연결」로 간다', async () => {
    setup(waiting);
    const open = vi.fn();
    localStorage.setItem(COLLAPSED, '1');
    render(<DevicesSettings onOpenSection={open} />);
    await openDevice('d1');
    expect((await screen.findByTestId('usage-upload-state-d1')).textContent).toBe('아직 올리지 않음');
    fireEvent.click(screen.getByTestId('usage-upload-notice-d1'));
    expect(open).toHaveBeenCalledWith('claude-accounts');
    expect(localStorage.getItem(COLLAPSED)).toBeNull();
  });
  it('옛 버전 기기는 잠기고, 바꾸지 못하면 까닭을 적고 앞 값으로 둔다', async () => {
    let now = payload([dev('d1', { canReport: false })]);
    setup(() => now, { setUsageUpload: vi.fn(async () => { throw new Error('x'); }) });
    render(<DevicesSettings />);
    await openDevice('d1');
    expect((await screen.findByTestId('usage-upload-switch-d1') as HTMLInputElement).disabled).toBe(true);
    now = payload([dev('d1')]); changed();
    await waitFor(() => expect((screen.getByTestId('usage-upload-switch-d1') as HTMLInputElement).disabled).toBe(false));
    fireEvent.click(screen.getByTestId('usage-upload-switch-d1'));
    expect((await screen.findByTestId('usage-upload-error-d1')).textContent).toBe('바꾸지 못했다: 서버에 닿지 못했다');
    expect((screen.getByTestId('usage-upload-switch-d1') as HTMLInputElement).checked).toBe(true);
  });
  it('켜져 있고 구독 계정이 있는데 값이 없을 때만 설정 파일을 말한다', async () => {
    let now = payload([dev('d1', { pools: [pool('c1', 'work', [], 1)] })]);
    setup(() => now);
    render(<DevicesSettings />);
    await openDevice('d1');
    await screen.findByTestId('usage-upload-silent-d1');
    now = payload([dev('d1', { pools: [{ ...pool('c1', 'gpt', [], 1), harness: 'codex' }] })]); changed();
    await waitFor(() => expect(screen.queryByTestId('usage-upload-silent-d1')).toBeNull());
  });
  it('등록 전 두 줄은 안내를 확인하지 않은 사람에게만 선다', async () => {
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke: vi.fn(async (cmd: string) => { if (cmd === 'operator_agents_list') return { communities: [{ baseUrl: BASE, registered: false, operatorId: null, agents: {} }] }; throw new Error(cmd); }), metadata: { currentWindow: { label: 'main' } } };
    try {
      let now: unknown = payload([], { needsNotice: true });
      setup(() => now);
      render(<DevicesSettings />);
      expect((await screen.findByTestId('usage-before-here')).textContent).toContain('이 기기의 AI 구독 사용량과 계정 이름도');
      fireEvent.click(screen.getByTestId('device-add'));
      expect(screen.getByTestId('usage-before-other').textContent).toContain('켜진 채로 시작한다');
      now = payload([]); changed();
      await waitFor(() => expect(screen.queryByTestId('usage-before-here')).toBeNull());
      expect(screen.queryByTestId('usage-before-other')).toBeNull();
    } finally { delete (globalThis as Record<string, unknown>).__TAURI_INTERNALS__; }
  });
});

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
    // 이름이 화면까지 온 뒤에 잰다 — 뜨지 않았으면 남지 않는 것이 당연하다.
    await screen.findByText('secret-name@example.com');
    fireEvent.click(screen.getByTestId('usage-notice-confirm'));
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
  it.each([['저장됨', false], ['끊김', true]])('계정을 바꾸면 앞 사람이 누른 확인의 늦은 답(%s)도 버린다', async (_n, cut) => {
    let settle: (() => void) | null = null;
    const api = setup(waiting, { confirmUsageNotice: vi.fn(() => new Promise((ok, no) => { settle = () => (cut ? no(new Error('cut')) : ok({ needsNotice: false })); })) });
    render(<ProviderAccountsSettings />);
    fireEvent.click(await screen.findByTestId('usage-notice-confirm'));
    await waitFor(() => expect(settle).not.toBeNull());
    act(() => useActiveStore.getState().set({ me: acc('u7', 'mina') } as never));
    await screen.findByTestId('usage-notice');
    const reads = api.providerUsage.mock.calls.length;
    await act(async () => { settle!(); });
    expect(screen.getByTestId('usage-notice')).toBeTruthy();
    expect(screen.getByTestId('usage-notice-confirm').textContent).toBe('확인하고 올리기 시작');
    expect(screen.queryByTestId('usage-confirmed')).toBeNull();
    expect(screen.queryByTestId('usage-notice-error')).toBeNull();
    expect(api.providerUsage).toHaveBeenCalledTimes(reads);
  });
  it('기능이 꺼진 서버에서는 새로고침이 없고, 빈 연결의 까닭으로 기기의 스위치를 들지 않는다', async () => {
    const now = (enabled: boolean) => payload([dev('d2', { upload: false, pools: [pool('c1', 'work', [], 2)] })], { enabled });
    setup(() => now(true));
    const { unmount } = render(<ProviderAccountsSettings />);
    expect((await screen.findByTestId('usage-why')).textContent).toContain('「사용량 올리기」가 꺼져 있다');
    expect(screen.getByTestId('usage-device-d2').textContent).toContain('올리기 꺼짐');
    expect(screen.getByTestId('ai-usage-refresh')).toBeTruthy();
    unmount();
    setup(() => now(false));
    render(<ProviderAccountsSettings />);
    expect((await screen.findByTestId('usage-why')).textContent).toBe('계정 2개아직 받은 값이 없다');
    expect(screen.getByTestId('usage-device-d2').textContent).not.toContain('올리기 꺼짐');
    expect(screen.queryByTestId('ai-usage-refresh')).toBeNull();
    expect(screen.queryByTestId('usage-notice')).toBeNull();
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
    // 이 기기의 번호를 모르니 「에만」이라고 하지 않고 기기 이름만 적는다. 이 기기에 계정이 없는 상자(night)는 앞 그대로다.
    expect(screen.queryByText('d2에만')).toBeNull();
    expect(within(screen.getByTestId('usage-remote-c1/g2')).getByText('d2')).toBeTruthy();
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
  it('로그인한 적 없는 터미널 로그인 계정은 「로그인 풀림」이 아니라 「로그인 필요」다', async () => {
    const grok = { harness: 'grok', runnerHarness: 'grok', login: 'terminal', usage: 'grokPlan' };
    const snap = { root: '', mode: 'pools', defaultPool: null, agents: {}, order: {}, strays: [], pools: [] as unknown[] };
    (globalThis as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
      transformCallback: () => 1,
      invoke: async (cmd: string, args?: { verb?: string }) => (cmd === 'operator_agents_list' ? { communities: [{ baseUrl: BASE, registered: true, operatorId: 'd1', agents: {} }] }
        : cmd !== 'harness_accounts_request' ? snap
          : args?.verb === 'Harnesses' ? { harnesses: [grok] }
            : args?.verb === 'InstallStatus' ? { state: 'ready', supported: true, version: '2.0.31' }
              : args?.verb === 'Usage' ? { measuredAtMs: Date.now(), accounts: [{ account: 'a', pool: 'grok', session: null, weekly: null, fetchedAtMs: Date.now(), error: 'no-credentials' }] }
                : { ...snap, pools: [{ name: 'grok', accounts: [{ name: 'a', status: { loggedIn: false } }] }] }),
    };
    setup(() => payload([dev('d1', { pools: [] })]));
    useActiveStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
    render(<ProviderAccountsSettings />);
    const line = await screen.findByTestId('grok-account-grok-a');
    await waitFor(() => expect(line.textContent).toContain('⏻ 로그인 필요'));
    expect((await screen.findByTestId('usage-counts')).textContent).toBe('⏻ 로그인 필요 1');
    expect(document.body.textContent).not.toMatch(/로그인 풀림|다시 로그인하면/);
  });
  it('맨 위와 연결 머리는 줄에 적힌 상태대로 센다 — 「확인 필요」는 따로, 다른 기기의 로그인 풀림과 로그인 안 된 계정도 함께', async () => {
    machine([signedIn('a', 'Alpha', { authFailure: { atMs: Date.now() } }), signedIn('b', 'Beta'), { name: 'c', status: { loggedIn: false } }, signedIn('d', 'Delta')],
      [read('a', 10), { pool: 'work', account: 'b', session: null, weekly: null, fetchedAtMs: Date.now(), error: 'unauthorized' }, read('d', 10)]);
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1 })])] }), dev('d2', { pools: [pool('c1', 'work', [acct('z', { label: 'Zeta', group: 9, failure: 'signed_out' })])] })]));
    render(<ProviderAccountsSettings />);
    await screen.findByText('Zeta');
    const box = screen.getByTestId('connection-box');
    await waitFor(() => expect(screen.getByTestId('usage-counts').textContent).toBe('✓ 여유 1⏻ 로그인 풀림 3⏻ 확인 필요 1'));
    expect(within(box).getByTestId('connection-summary').textContent).toContain('계정 5개 · 3개는 로그인이 풀림 · 1개는 확인 필요');
    act(() => usePrefsStore.getState().setLocale('en'));
    expect(screen.getByTestId('usage-counts').textContent).toBe('✓ Available 1⏻ Signed out 3⏻ Check sign-in 1');
    expect(within(box).getByTestId('connection-summary').textContent).toContain('5 accounts · 3 signed out · 1 to check');
  });
  it('서버 값이 없을 때 이 기기의 두 연결에 있는 같은 계정은 맨 위에서 한 번만 센다. 메일이나 팀이 다르면 따로다', async () => {
    const same = signedIn('a', 'Studio-A');
    const otherTeam = { name: 'b', status: { ...same.status, orgName: 'Studio-B' } };
    const otherMail = { name: 'c', status: { ...same.status, email: 'c@example.com' } };
    machine([], []);
    const tauri = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke(cmd: string): Promise<unknown> } }).__TAURI_INTERNALS__;
    const base = tauri.invoke;
    tauri.invoke = async (cmd) => (cmd === 'claude_accounts_list' ? { root: '/x', mode: 'pools', defaultPool: null, agents: {}, strays: [], pools: [{ name: 'work', accounts: [same, otherTeam] }, { name: 'night', accounts: [same, otherMail] }] }
      : cmd === 'claude_accounts_provider_usage' ? { measuredAtMs: Date.now(), accounts: [read('a', 10), read('b', 10), { ...read('a', 10), pool: 'night' }, { ...read('c', 10), pool: 'night' }] } : base(cmd));
    setup(() => payload([dev('d1', { upload: false, pools: [pool('c1', 'work', [], 2), pool('c2', 'night', [], 2)] })]), {}, [cred('c1', 'work'), cred('c2', 'night')]);
    render(<ProviderAccountsSettings />);
    await waitFor(() => expect(screen.getByTestId('usage-counts').textContent).toBe('✓ 여유 3'));
    expect(screen.getAllByTestId('usage-available').map((x) => x.textContent)).toEqual(['여유 2/2', '여유 2/2']);
  });
  const SAME = 'd2 · 이 기기의 계정과 같은 구독';
  it.each([
    // 서버 값은 work 에만 있다. night 의 같은 계정도 번호 1로 센다.
    ['한 연결에만 서버 값이 있어도', [], '✓ 여유 1', ['여유 1/1', '여유 1/1'], {}],
    ['다른 기기의 night 에 같은 구독이 있어도', [acct('x', { label: 'Studio-A', group: 1 })], '✓ 여유 1', ['여유 1/1', '여유 1/1'], { 'c2/g1': SAME }],
    ['이름만 같은 다른 구독은 따로 세면서', [acct('x', { label: 'Studio-A', group: 2 }), acct('y', { label: 'Studio-A', group: 1, session: 100 })], '✓ 여유 2', ['여유 1/1', '여유 2/2'], { 'c2/g1': SAME, 'c2/g2': 'd2에만' }],
    ['이름이 달라도 번호가 같으면', [acct('x', { label: 'Renamed', group: 1 })], '✓ 여유 1', ['여유 1/1', '여유 1/1'], { 'c2/g1': SAME }],
  ] as const)('%s 이 기기의 두 연결에 있는 같은 계정은 맨 위에서 한 번만 센다. 줄과 연결 머리도 번호로 견준다', async (_n, far, counts, heads, sides) => {
    const same = signedIn('a', 'Studio-A');
    machine([], []);
    const tauri = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke(cmd: string): Promise<unknown> } }).__TAURI_INTERNALS__;
    const base = tauri.invoke;
    tauri.invoke = async (cmd) => (cmd === 'claude_accounts_list' ? { root: '/x', mode: 'pools', defaultPool: null, agents: {}, strays: [], pools: [{ name: 'work', accounts: [same] }, { name: 'night', accounts: [same] }] }
      : cmd === 'claude_accounts_provider_usage' ? { measuredAtMs: Date.now(), accounts: [read('a', 10), { ...read('a', 10), pool: 'night' }] } : base(cmd));
    setup(() => payload([
      dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Studio-A', group: 1 })]), pool('c2', 'night', [], 1)] }),
      ...(far.length ? [dev('d2', { pools: [pool('c2', 'night', [...far])] })] : []),
    ]), {}, [cred('c1', 'work'), cred('c2', 'night')]);
    render(<ProviderAccountsSettings />);
    await waitFor(() => expect(screen.getByTestId('usage-counts').textContent).toBe(counts));
    expect(screen.getAllByTestId('usage-available').map((x) => x.textContent)).toEqual(heads);
    // 번호로 아는 줄에는 「일 수 있다」도 「work 연결과 같은 구독」도 붙지 않는다.
    const rows = screen.queryAllByTestId(/^usage-remote-/);
    expect(rows).toHaveLength(Object.keys(sides).length);
    for (const [key, side] of Object.entries(sides)) expect(within(screen.getByTestId(`usage-remote-${key}`)).getByText(/^d2/).textContent).toBe(side);
  });
  it('이름으로만 견준 줄에는 다른 연결 이름이 남고, 번호가 없는 다른 계정은 「에만」 없이 기기 이름만 적는다', async () => {
    machine([], []);
    const tauri = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke(cmd: string): Promise<unknown> } }).__TAURI_INTERNALS__;
    const base = tauri.invoke;
    tauri.invoke = async (cmd) => (cmd === 'claude_accounts_list' ? { root: '/x', mode: 'pools', defaultPool: null, agents: {}, strays: [], pools: [{ name: 'work', accounts: [signedIn('a', 'Studio-A')] }, { name: 'night', accounts: [signedIn('a', 'Studio-A')] }] } : base(cmd));
    setup(() => payload([dev('d1', { upload: false, pools: [pool('c1', 'work', [], 1), pool('c2', 'night', [], 1)] }), dev('d2', { pools: [
      pool('c1', 'work', [acct('x', { label: 'Studio-A', group: 1 })]),
      pool('c2', 'night', [acct('x', { label: 'Studio-A', group: 1 }), acct('y', { label: 'Studio-C' })])] })]), {}, [cred('c1', 'work'), cred('c2', 'night')]);
    render(<ProviderAccountsSettings />);
    const row = await screen.findByTestId('usage-remote-c2/g1');
    await waitFor(() => expect(within(row).getByText('d2 · 이 기기의 계정과 같은 구독일 수 있다 · work 연결과 같은 구독')).toBeTruthy());
    expect(within(screen.getByTestId('usage-remote-c2/dd2/y')).getByText(/d2/).textContent).toBe('d2');
    act(() => usePrefsStore.getState().setLocale('en'));
    expect(within(row).getByText('d2 · May be the same subscription as on this device · Same subscription as work')).toBeTruthy();
  });
  it('이 기기 계정 가운데 번호를 모르는 것이 있으면 어느 줄에도 「에만」을 적지 않는다', async () => {
    let b: number | undefined;
    machine([signedIn('a', 'Alpha'), signedIn('b', 'Beta')], [read('a', 34), read('b', 20)]);
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1 }), acct('b', { label: 'Beta', group: b })])] }), dev('d2', { pools: [pool('c1', 'work', [acct('z', { label: 'Zeta', group: 9 })])] })]));
    render(<ProviderAccountsSettings />);
    const far = await screen.findByTestId('usage-remote-c1/g9');
    await waitFor(() => expect(within(far).getByText(/d2/).textContent).toBe('d2'));
    expect(screen.getByTestId('connection-box').textContent).not.toContain('에만');
    b = 2; changed();
    await waitFor(() => expect(within(far).getByText(/d2/).textContent).toBe('d2에만'));
    expect(screen.getAllByText('이 기기에만')).toHaveLength(2);
  });
  it('모델 칸의 머리글은 「주간」이 한 번이고, 이 기기가 한 계정만 새로 재도 사라지지 않는다', async () => {
    const model = (account: string, ago: number) => ({ ...read(account, 20), extra: [{ label: 'Fable weekly', window: w(40) }], fetchedAtMs: Date.now() - ago * 60_000 });
    const usage = [model('a', 9), model('b', 9)];
    machine([signedIn('a', 'Alpha'), signedIn('b', 'Beta')], usage);
    setup(() => payload([
      dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1, weekly: 5, fable: 30 }), acct('b', { label: 'Beta', group: 2, weekly: 5, fable: 30 })])] }),
      dev('d2', { pools: [pool('c1', 'work', [acct('z', { label: 'Zeta', group: 9, weekly: 5, fable: 30 })])] })]));
    render(<ProviderAccountsSettings />);
    await screen.findByText('Zeta');
    const line = screen.getByTestId('claude-account-work-a');
    await waitFor(() => expect(line.textContent).toContain('30%'));
    // 머리글은 계정 줄이 선 다음 그리기에 나타날 수 있다.
    await screen.findByTestId('usage-columns');
    const head = () => screen.getByTestId('usage-columns').textContent;
    expect(head()).toContain('Fable 주간');
    expect(head()).not.toContain('weekly');
    usage[0] = model('a', 0);
    act(() => { document.dispatchEvent(new Event('visibilitychange')); });
    await waitFor(() => expect(line.textContent).toContain('40%'));
    expect(head()).toContain('Fable 주간');
    act(() => usePrefsStore.getState().setLocale('en'));
    expect(head()).toContain('Fable weekly');
    expect(head()).not.toContain('weekly weekly');
  });
  it('이 기기의 줄에 사용량이 서는 바로 그 화면에 칸 머리글과 맨 위 요약도 함께 선다', async () => {
    machine([signedIn('a', 'Alpha')], [read('a', 34)]);
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1, session: 34 })])] })]));
    // 화면이 바뀔 때마다 그 순간을 적는다 — 끝난 화면만 보면 줄이 먼저 서고 머리글이 뒤따르는 틈을 놓친다.
    const frames: { columns: boolean; counts: boolean }[] = [];
    const seen = new MutationObserver(() => {
      if (!screen.queryByTestId('claude-account-work-a')?.querySelector('[data-testid="usage-bar"]')) return;
      if (!screen.queryByTestId('usage-device-d1') && !screen.queryByText('이 기기')) return;
      frames.push({ columns: !!screen.queryByTestId('usage-columns'), counts: !!screen.queryByTestId('usage-counts') });
    });
    seen.observe(document.body, { childList: true, subtree: true, characterData: true });
    try {
      render(<ProviderAccountsSettings />);
      await screen.findByTestId('usage-columns');
    } finally { seen.disconnect(); }
    expect(frames.length).toBeGreaterThan(0);
    expect(frames.filter((f) => !f.columns || !f.counts)).toEqual([]);
  });
  it('이 기기에 없는 계정이 다른 기기 여럿에 있으면 모두 적는다', async () => {
    machine([signedIn('a', 'Alpha')], [read('a', 34)]);
    const beta = (id: string) => dev(id, { pools: [pool('c1', 'work', [acct('b', { label: 'Beta', group: 2 })])] });
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1 })])] }), beta('d2'), beta('d3')]));
    render(<ProviderAccountsSettings />);
    expect(await screen.findByText('d2, d3에만')).toBeTruthy();
    act(() => usePrefsStore.getState().setLocale('en'));
    expect(screen.getByText('Only on d2, d3')).toBeTruthy();
  });
  it('이 기기의 읽기 실패도 서버와 같은 낱말로 적는다', async () => {
    machine([signedIn('a', 'Alpha')], [{ pool: 'work', account: 'a', session: null, weekly: null, fetchedAtMs: Date.now(), error: 'http-429' }]);
    setup(() => payload([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'Alpha', group: 1 })])] })]));
    render(<ProviderAccountsSettings />);
    const line = await screen.findByRole('group', { name: 'Alpha' });
    await waitFor(() => expect(within(line).getAllByTestId('usage-bar').length).toBeGreaterThan(0));
    fireEvent.focus(line);
    await waitFor(() => expect(screen.getByRole('tooltip').textContent).toContain('마지막 읽기 실패: 요청이 너무 많음'));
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
  it('새로 읽지 못한 줄의 시각은 한 번만 적는다 — 「옛 값」이면 상태 아래에만, 아니면 이름 아래에만', async () => {
    // 자정 직후에 돌면 몇 분 앞도 어제다 — 화면은 그때 「어제」를 붙인다.
    const at = (ago: number) => {
      const then = new Date(iso(-ago));
      const clock = new Intl.DateTimeFormat('ko', { hour: 'numeric', minute: '2-digit' }).format(then);
      return then.toDateString() === new Date().toDateString() ? clock : `어제 ${clock}`;
    };
    setup(() => payload([dev('d1', { refresh: ref('done'), pools: [pool('c1', 'work', [acct('a', { group: 1, failure: 'timeout', ago: 50 }), acct('b', { group: 2, failure: 'timeout', ago: 10 })])] })]));
    render(<ProviderAccountsSettings />);
    const old = await screen.findByTestId('usage-remote-c1/g1');
    expect(old.getAttribute('data-status')).toBe('stale');
    expect(within(old).getByText('새로 읽지 못함')).toBeTruthy();
    expect(old.textContent!.split(at(50))).toHaveLength(2);
    expect(within(screen.getByTestId('usage-remote-c1/g2')).getByText(`새로 읽지 못함 · ${at(10)} 값`)).toBeTruthy();
    act(() => usePrefsStore.getState().setLocale('en'));
    expect(within(old).getByText('Not updated')).toBeTruthy();
  });
  it('모두 실패한 기기의 띠는 로그인 풀린 계정의 시각을 쓰지 않는다', async () => {
    const at = (ago: number) => new Intl.DateTimeFormat('ko', { hour: 'numeric', minute: '2-digit' }).format(Date.parse(iso(-ago)));
    setup(() => payload([dev('d1', { refresh: { state: 'done', startedAt: iso(-2), endsAt: iso(-1) }, pools: [pool('c1', 'work', [acct('a', { failure: 'timeout', ago: 25 }), acct('b', { failure: 'signed_out', ago: 5 })])] })]));
    render(<ProviderAccountsSettings />);
    const band = await screen.findByTestId('usage-band-d1');
    expect(band.textContent).toContain(at(25));
    expect(band.textContent).not.toContain(at(5));
  });
  it('누른 직후의 한 줄은 60초 뒤 사라진다. 다시 누르면 그때부터 새로 세고, 시작하지 못했다는 줄은 남는다', async () => {
    let fail = false;
    setup(() => board('done'), { refreshProviderUsage: vi.fn(async () => { if (fail) throw new Error('x'); return { started: 0, devices: [{ operatorId: 'd1', state: 'done' }] }; }) });
    render(<ProviderAccountsSettings />);
    const control = await screen.findByTestId('ai-usage-refresh');
    vi.useFakeTimers();
    try {
      const press = () => act(async () => { fireEvent.click(within(control).getByRole('button')); await vi.advanceTimersByTimeAsync(0); });
      const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
      await press();
      expect(screen.getByTestId('usage-press-note').textContent).toContain('방금 읽었다');
      await pass(50_000);
      await press();
      await pass(50_000);
      expect(screen.getByTestId('usage-press-note').textContent).toContain('방금 읽었다');
      await pass(10_001);
      expect(screen.queryByTestId('usage-press-note')).toBeNull();
      fail = true;
      await press();
      await pass(120_000);
      expect(screen.getByTestId('usage-press-note').textContent).toContain('새로고침을 시작하지 못했다');
    } finally { vi.useRealTimers(); }
  });
  it('받을 값이 없는 기기만 답하면 「방금 읽었다」고 하지 않는다', async () => {
    setup(() => payload([dev('d1', { refresh: ref('done'), pools: [{ ...pool('c1', 'work', [], 1), harness: 'codex' }] })]), { refreshProviderUsage: vi.fn(async () => ({ started: 0, devices: [{ operatorId: 'd1', state: 'done' }] })) });
    render(<ProviderAccountsSettings />);
    fireEvent.click(within(await screen.findByTestId('ai-usage-refresh')).getByRole('button'));
    expect((await screen.findByTestId('usage-press-note')).textContent).toBe('지금 새로 읽을 수 있는 기기가 없다');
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
  it('옛 버전 기기는 켤 수 없지만 끌 수는 있다', async () => {
    let on = true;
    const api = setup(() => payload([dev('d1', { canReport: false, upload: on })]), { setUsageUpload: vi.fn(async (operatorId: string, upload: boolean) => { on = upload; return { operatorId, upload }; }) });
    render(<DevicesSettings />);
    await openDevice('d1');
    const input = () => screen.getByTestId('usage-upload-switch-d1') as HTMLInputElement;
    await screen.findByTestId('usage-upload-switch-d1');
    expect([input().checked, input().disabled]).toEqual([true, false]);
    // 옛 버전은 올리지 않는다 — 「올린다」고도, 끌 수 없다고도 하지 않는다.
    expect(screen.getByTestId('usage-upload-d1').textContent).not.toMatch(/서버에 올린다|켜고 끌 수 있다/);
    expect(screen.getByTestId('usage-upload-state-d1').textContent).toBe('아직 올리지 않음');
    expect(input().className).toContain('checked:!bg-transparent');
    fireEvent.click(input());
    await waitFor(() => expect([input().checked, input().disabled]).toEqual([false, true]));
    expect(api.setUsageUpload).toHaveBeenCalledWith('d1', false);
    expect(screen.getByTestId('usage-upload-d1').textContent).toContain('꺼 두면 업데이트한 뒤에도 올리지 않는다');
    expect(screen.getByTestId('usage-upload-state-d1').textContent).toBe('꺼짐');
  });
  it('옛 버전 기기의 글은 안내 확인 전과 뒤, 꺼짐에서 다르다', async () => {
    let now: unknown = null;
    setup(() => now);
    now = payload([dev('d1', { canReport: false })], { needsNotice: true });
    render(<DevicesSettings onOpenSection={vi.fn()} />);
    await openDevice('d1');
    const text = () => screen.getByTestId('usage-upload-d1').querySelector('[id]')!.textContent;
    await screen.findByTestId('usage-upload-d1');
    expect([screen.getByTestId('usage-upload-state-d1').textContent, text()]).toEqual(['아직 올리지 않음', '안내를 확인하고 그 기기의 하크룸도 업데이트해야 올리기 시작한다. 빼려면 지금 꺼 둔다.']);
    now = payload([dev('d1', { canReport: false })]); changed();
    await waitFor(() => expect(text()).toBe('지금은 올리지 않는다. 그 기기의 하크룸을 업데이트하면 올리기 시작한다. 빼려면 지금 꺼 둔다.전에 올린 것이 있으면 끌 때 서버에서 바로 지워진다. 백업에는 암호화된 이름과 사용량 숫자가 남을 수 있다.'));
    act(() => usePrefsStore.getState().setLocale('en'));
    expect(text()).toMatch(/^Not uploading now\. .*usage numbers\.$/);
    const off = 'While this is off, that device won’t upload even after an update. To turn it back on, update Harkroom on that device first.';
    now = payload([dev('d1', { canReport: false, upload: false })]); changed();
    await waitFor(() => expect(text()).toBe(off));
    now = payload([dev('d1', { canReport: false, upload: false })], { needsNotice: true }); changed();
    await screen.findByTestId('usage-upload-notice-d1');
    expect(text()).toBe(off);
  });
  it.each([
    ['계정을', '저장됨'], ['계정을', '끊김'], ['계정을', '다시 읽는 중'], ['커뮤니티를', '저장됨'], ['커뮤니티를', '끊김'], ['커뮤니티를', '다시 읽는 중'],
  ])('스위치를 누른 뒤 %s 바꾸면 앞에서 누른 것의 늦은 답(%s)을 버린다', async (what, phase) => {
    let settle: (() => void) | null = null;
    let reread: ((v: unknown) => void) | null = null;
    let reads = 0;
    const cut = phase !== '저장됨';
    const first = setup(() => { reads += 1; return reads === 2 && phase === '다시 읽는 중' ? new Promise((r) => { reread = r; }) : payload([dev('d1')]); },
      { setUsageUpload: vi.fn(() => new Promise((ok, no) => { settle = () => (cut ? no(new Error('cut')) : ok({ operatorId: 'd1', upload: false })); })) });
    render(<DevicesSettings />);
    await openDevice('d1');
    fireEvent.click(await screen.findByTestId('usage-upload-switch-d1'));
    await waitFor(() => expect(settle).not.toBeNull());
    if (phase === '다시 읽는 중') { await act(async () => { settle!(); }); await waitFor(() => expect(reread).not.toBeNull()); }
    // 새 쪽에도 같은 id 의 기기가 켜져 있다 — 앞 답이 새면 스위치나 실패 글에 드러난다.
    let api = first;
    if (what === '커뮤니티를') { api = setup(() => payload([dev('d1')]), { baseUrl: 'https://other.example.com' }); changed(); }
    else act(() => useActiveStore.getState().set({ me: acc('u7', 'mina') } as never));
    await waitFor(() => expect(api.providerUsage.mock.calls.length).toBeGreaterThan(what === '커뮤니티를' ? 0 : phase === '다시 읽는 중' ? 2 : 1));
    await act(async () => { await Promise.resolve(); });
    const before = api.providerUsage.mock.calls.length;
    await act(async () => { if (reread) reread(payload([dev('d1')])); else settle!(); });
    expect(api.providerUsage).toHaveBeenCalledTimes(before);
    expect(screen.queryByTestId('usage-upload-error-d1')).toBeNull();
    if (what === '커뮤니티를') expect(screen.getByTestId('usage-upload-state-d1').textContent).toBe('켜짐');
  });
  it('바꾸지 못하면 까닭을 적고 앞 값으로 둔다. 뒤늦게 바뀐 것이 보이면 그 글은 물러난다', async () => {
    let on = true;
    setup(() => payload([dev('d1', { upload: on })]), { setUsageUpload: vi.fn(async () => { throw new Error('x'); }) });
    render(<DevicesSettings />);
    await openDevice('d1');
    fireEvent.click(await screen.findByTestId('usage-upload-switch-d1'));
    expect((await screen.findByTestId('usage-upload-error-d1')).textContent).toBe('바꾸지 못했다: 서버에 닿지 못했다');
    expect((screen.getByTestId('usage-upload-switch-d1') as HTMLInputElement).checked).toBe(true);
    on = false; changed();
    await waitFor(() => expect(screen.queryByTestId('usage-upload-error-d1')).toBeNull());
    // 다른 곳에서 스위치를 되돌려도 옛 실패 글이 다시 뜨지 않는다.
    on = true; changed();
    await waitFor(() => expect(screen.getByTestId('usage-upload-state-d1').textContent).toBe('켜짐'));
    expect(screen.queryByTestId('usage-upload-error-d1')).toBeNull();
  });
  it('바꾼 답만 끊겼으면 한 번 다시 읽고, 서버가 바꿨으면 실패라고 하지 않는다', async () => {
    let on = false;
    const api = setup(() => payload([dev('d1', { upload: on })]), { setUsageUpload: vi.fn(async () => { on = true; throw new Error('cut'); }) });
    render(<DevicesSettings />);
    await openDevice('d1');
    fireEvent.click(await screen.findByTestId('usage-upload-switch-d1'));
    await waitFor(() => expect(screen.getByTestId('usage-upload-state-d1').textContent).toBe('켜짐'));
    expect(api.providerUsage).toHaveBeenCalledTimes(2);
    expect(screen.queryByTestId('usage-upload-error-d1')).toBeNull();
  });
  it('기능이 꺼진 서버에서는 스위치가 없다. 켜졌는지 모르는 옛 서버에서는 앞처럼 선다', async () => {
    let now: Over = payload([dev('d1')], { enabled: false });
    const api = setup(() => now);
    render(<DevicesSettings />);
    await openDevice('d1');
    await waitFor(() => expect(api.providerUsage).toHaveBeenCalled());
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByTestId('usage-upload-d1')).toBeNull();
    const { enabled: _, ...old } = payload([dev('d1')]);
    now = old; changed();
    expect((await screen.findByTestId('usage-upload-state-d1')).textContent).toBe('켜짐');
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
  it('등록 전 두 줄은 켜진 서버에서 선다 — 꺼진 서버에는 없고, 옛 서버에서는 안내를 확인하지 않은 사람에게만', async () => {
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke: vi.fn(async (cmd: string) => { if (cmd === 'operator_agents_list') return { communities: [{ baseUrl: BASE, registered: false, operatorId: null, agents: {} }] }; throw new Error(cmd); }), metadata: { currentWindow: { label: 'main' } } };
    try {
      let now: unknown = payload([], { needsNotice: true });
      setup(() => now);
      render(<DevicesSettings />);
      expect((await screen.findByTestId('usage-before-here')).textContent).toContain('이 기기의 AI 구독 사용량과 계정 이름도');
      fireEvent.click(screen.getByTestId('device-add'));
      expect(screen.getByTestId('usage-before-other').textContent).toContain('켜진 채로 시작한다');
      const shows = async (next: unknown, on: boolean) => {
        now = next; changed();
        await waitFor(() => expect([!!screen.queryByTestId('usage-before-here'), !!screen.queryByTestId('usage-before-other')]).toEqual([on, on]));
      };
      const { enabled: _, ...old } = payload([]);
      await shows(payload([], { enabled: false }), false);
      await shows(payload([]), true);
      await shows(old, false);
      await shows({ ...old, needsNotice: true }, true);
    } finally { delete (globalThis as Record<string, unknown>).__TAURI_INTERNALS__; }
  });
});

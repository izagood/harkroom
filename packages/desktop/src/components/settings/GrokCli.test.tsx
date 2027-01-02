/** Grok 연결 — 설치 줄, 로그인 칸, 연결 상자, 키 칸. 실제 오퍼레이터 대신 요청을 흉내 낸다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

import type { HarnessInstallStatus } from '../../lib/harnessAccounts';
import { useActiveStore } from '../../state/communities';
import { setController, type Controller } from '../../state/controller';
import { usePrefsStore } from '../../state/prefsStore';
import { ProviderAccountsSettings } from './ProviderAccountsSettings';

const CLAUDE = { harness: 'claude', runnerHarness: 'claude-code', login: 'codePaste', usage: 'claudeOauth' };
const GROK = { harness: 'grok', runnerHarness: 'grok', login: 'terminal', usage: 'grokPlan' };
const SOURCE = 'https://x.ai/cli/unified/agent-host-2.0.31-macos-aarch64';
const base = { supported: true, targetVersion: '2.0.31', source: SOURCE, downloadBytes: 359_693_392 };

let pools: { name: string; accounts: unknown[] }[];
let status: HarnessInstallStatus | Error;
let loginStart: (p: { pool: string; account: string }) => void;
let usage: { account: string; pool: string; weekly?: unknown; error?: string }[];
let calls: { verb: string; harness: string; payload: unknown }[];

beforeEach(() => {
  pools = []; usage = []; calls = []; loginStart = () => undefined;
  status = { ...base, state: 'ready', version: '2.0.31' };
  usePrefsStore.setState({ locale: 'ko' });
  vi.stubGlobal('__TAURI_INTERNALS__', {
    transformCallback: () => 1,
    invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      const snap = { root: '/x', mode: 'pools', defaultPool: null, agents: {}, order: {}, pools: [], strays: [] };
      if (cmd !== 'harness_accounts_request') return cmd === 'claude_accounts_list' ? snap : {};
      const { verb, harness, payload } = args as { verb: string; harness: string; payload: { order?: Record<string, string[]> } | null };
      calls.push({ verb, harness, payload });
      if (verb === 'Harnesses') return { harnesses: [CLAUDE, GROK] };
      if (verb === 'List') return { ...snap, defaultPool: pools[0]?.name ?? null, pools };
      if (verb === 'Configure') pools = Object.keys(payload!.order!).map((name) => ({ name, accounts: pools.find((p) => p.name === name)?.accounts ?? [] }));
      if (verb === 'Install') status = { ...base, state: 'installing', receivedBytes: 42, totalBytes: 100 };
      if (verb === 'InstallStatus') { if (status instanceof Error) throw status; return status; }
      if (verb === 'Usage') return { measuredAtMs: Date.now(), accounts: usage.map((u) => ({ session: null, weekly: null, fetchedAtMs: Date.now(), ...u })) };
      if (verb === 'LoginStart') loginStart(payload as unknown as { pool: string; account: string });
      return verb === 'LoginStart' ? { loginId: 'l1' } : {};
    }),
  });
  setController({
    api: {
      baseUrl: 'https://example.com', execCredentials: async () => [], execKeys: async () => [], execKeyImpactOfProvider: async () => [],
    },
    operators: async () => [], listAgents: async () => [],
  } as unknown as Controller);
  useActiveStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useActiveStore.getState().reset(); });

const sent = (verb: string) => calls.filter((c) => c.verb === verb);
async function add(item: RegExp): Promise<void> {
  fireEvent.click(await screen.findByTestId('ai-add'));
  fireEvent.click(await screen.findByRole('menuitem', { name: item }));
}
async function chooser(): Promise<HTMLElement> {
  render(<ProviderAccountsSettings />);
  await screen.findByTestId('provider-grok');
  await add(/^구독 계정으로 로그인/);
  const box = await screen.findByTestId('ai-login-chooser');
  fireEvent.change(within(box).getByLabelText('서비스'), { target: { value: 'grok' } });
  return box;
}
const start = () => screen.getByRole('button', { name: '로그인 시작' }) as HTMLButtonElement;

describe('Grok 구독 로그인 칸', () => {
  it('있으면 판을 보이고, 새 연결 이름으로 만들어 로그인한다', async () => {
    const box = await chooser();
    expect(await within(box).findByText('이 기기에 있음 · 2.0.31')).toBeTruthy();
    expect(within(box).queryByLabelText('넣을 연결')).toBeNull();
    expect((within(box).getByLabelText('연결 이름') as HTMLInputElement).value).toBe('grok');
    expect(box.textContent).toContain('다른 연결로 넘어가지 않는다');
    expect(box.textContent).not.toMatch(/정지|약관/);
    await waitFor(() => expect(start().disabled).toBe(false));
    fireEvent.click(start());
    await waitFor(() => expect(sent('LoginStart')).toHaveLength(1));
    expect(sent('Configure')[0]!.payload).toMatchObject({ order: { grok: [] } });
    expect(sent('LoginStart')[0]!.payload).toMatchObject({ pool: 'grok' });
  });

  it('이미 grok 연결이 있으면 grok-2 를 준다', async () => {
    pools = [{ name: 'grok', accounts: [] }];
    const box = await chooser();
    await waitFor(() => expect((within(box).getByLabelText('연결 이름') as HTMLInputElement).value).toBe('grok-2'));
  });

  it('없으면 누를 때만 받고, 다 받을 때까지 로그인을 막는다', async () => {
    status = { ...base, state: 'missing' };
    const box = await chooser();
    expect(await within(box).findByText('이 기기에 없다')).toBeTruthy();
    expect(within(box).getByTestId('grok-source').textContent).toBe(SOURCE);
    expect(box.textContent).toContain('약 360MB를 받아');
    expect(start().disabled).toBe(true);
    expect(sent('Install')).toHaveLength(0);
    fireEvent.click(within(box).getByRole('button', { name: '설치' }));
    expect((await within(box).findByTestId('grok-cli-percent')).textContent).toBe('42%');
    expect(sent('Install')).toEqual([{ verb: 'Install', harness: 'grok', payload: null }]);
    expect((within(box).getByTestId('grok-install') as HTMLButtonElement).disabled).toBe(true);
    status = { ...base, state: 'ready', version: '2.0.31' };
    await waitFor(() => expect(start().disabled).toBe(false), { timeout: 3000 });
  });

  it.each([
    [{ state: 'old', version: '1.0.122' }, '다른 판(1.0.122)이 있다. 2.0.31 판이 필요하다.', '2.0.31 설치'],
    [{ state: 'old' }, '이 기기에 있지만 판을 읽지 못했다', '2.0.31 설치'],
    [{ state: 'failed', error: 'network' }, '인터넷 연결을 확인하고', '다시 시도'],
    [{ state: 'failed', error: 'disk' }, '디스크 공간을 확인하고', '다시 시도'],
    [{ state: 'failed', error: 'checksum' }, '하크룸이 확인한 것과 다르거나 실행되지 않는다', '다시 시도'],
    [{ state: 'failed', error: 'network', present: false }, '이 기기에 없다', '다시 시도'],
    [{ state: 'failed', error: 'network', present: true }, '이 기기에 있지만 판을 읽지 못했다', '다시 시도'],
  ] as const)('%o', async (over, text, button) => {
    status = { ...base, ...over };
    const box = await chooser();
    await waitFor(() => expect(box.textContent).toContain(text));
    expect(within(box).getByTestId('grok-install').textContent).toBe(button);
    expect(start().disabled).toBe(true);
  });

  it('설치를 지원하지 않는 기기에는 설치 단추가 없고, 키 칸은 깔라고 하지 않는다', async () => {
    status = { state: 'missing', supported: false, source: null };
    const box = await chooser();
    await waitFor(() => expect(box.textContent).toContain('하크룸은 아직 이 기기에 Grok CLI를 설치할 수 없다.'));
    expect(within(box).queryByTestId('grok-install')).toBeNull();
    fireEvent.click(screen.getByTestId('grok-use-key'));
    const form = await screen.findByTestId('ai-key-add');
    expect(await within(form).findByText('키는 지금 넣을 수 있다.')).toBeTruthy();
    expect(form.textContent).not.toContain('설치해야 한다');
  });

  it('상태를 못 읽으면 줄을 세우지 않고 막지도 않는다', async () => {
    status = new Error('old operator');
    const box = await chooser();
    await waitFor(() => expect(start().disabled).toBe(false));
    expect(within(box).queryByTestId('grok-cli')).toBeNull();
  });

  it('키로 쓰려면 xAI 를 고른 키 칸으로 간다 — 없을 때도 키는 넣을 수 있다', async () => {
    status = { ...base, state: 'missing' };
    await chooser();
    fireEvent.click(await screen.findByTestId('grok-use-key'));
    const form = await screen.findByTestId('ai-key-add');
    expect(within(form).getByRole('radio', { name: /xAI/ }).getAttribute('aria-checked')).toBe('true');
    expect(await within(form).findByText('키는 지금 넣을 수 있다. 이 기기에서 일하려면 설치해야 한다.')).toBeTruthy();
    fireEvent.change(within(form).getByLabelText('키'), { target: { value: 'test-key-value-000' } });
    await waitFor(() => expect((within(form).getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(false));
  });
});

describe('Grok 연결 상자', () => {
  const box = async () => (await screen.findByTestId('connection-name')).closest('section')!;

  it('로그인 전이면 머리에 로그인 단추가 서고 계정 추가는 없다', async () => {
    pools = [{ name: 'grok', accounts: [] }];
    render(<ProviderAccountsSettings />);
    const b = await box();
    expect(within(b).getByTestId('connection-summary').textContent).toContain('아직 로그인하지 않았다');
    expect(within(b).queryByText('계정 추가')).toBeNull();
    fireEvent.click(within(b).getByTestId('grok-pool-login-grok'));
    await waitFor(() => expect(sent('LoginStart')).toHaveLength(1));
  });

  const addAccount = ({ pool, account }: { pool: string; account: string }): void => {
    pools = pools.map((p) => (p.name !== pool || p.accounts.some((a) => (a as { name: string }).name === account) ? p
      : { ...p, accounts: [...p.accounts, { name: account, status: { loggedIn: false } }] }));
  };
  const names = () => sent('LoginStart').map((c) => (c.payload as { account: string }).account);

  it('터미널 열기가 실패했는데 계정이 남았으면, 다시 누를 때 그 계정을 쓴다', async () => {
    pools = [{ name: 'grok', accounts: [] }];
    loginStart = (p) => { addAccount(p); throw new Error('open failed'); };
    render(<ProviderAccountsSettings />);
    fireEvent.click(within(await box()).getByTestId('grok-pool-login-grok'));
    const again = await screen.findByTestId('grok-account-terminal-login');
    await waitFor(async () => expect((await box()).textContent).toContain('open failed'));
    fireEvent.click(again);
    await waitFor(() => expect(names()).toHaveLength(2));
    expect(new Set(names()).size).toBe(1);
    expect(pools[0]!.accounts).toHaveLength(1);
  });

  it('터미널을 못 열었으면 내부 이름 대신 할 일을 적는다', async () => {
    pools = [{ name: 'grok', accounts: [] }];
    loginStart = () => { throw new Error('daemon 이 `accountsLoginStart` 를 거절했다 — bad-payload: login-terminal-failed: open -a Terminal 실패'); };
    render(<ProviderAccountsSettings />);
    fireEvent.click(within(await box()).getByTestId('grok-pool-login-grok'));
    await waitFor(async () => expect((await box()).textContent).toContain('로그인할 터미널을 열지 못했다.'));
    expect(document.body.textContent).not.toMatch(/accountsLoginStart|bad-payload|login-terminal-failed/);
  });

  it('판이 안 맞으면 상자에서 바로 설치하고, 그동안 로그인은 막는다', async () => {
    pools = [{ name: 'grok', accounts: [{ name: 'a1', status: { loggedIn: false } }] }];
    status = { ...base, state: 'old', version: '1.0.122' };
    render(<ProviderAccountsSettings />);
    const b = await box();
    const install = await within(b).findByTestId('grok-install');
    expect(install.textContent).toBe('2.0.31 설치');
    const login = () => within(b).getByTestId('grok-account-terminal-login') as HTMLButtonElement;
    expect(login().disabled).toBe(true);
    fireEvent.click(install);
    await waitFor(() => expect(sent('Install')).toHaveLength(1));
    status = { ...base, state: 'ready', version: '2.0.31' };
    await waitFor(() => expect(within(b).queryByTestId('grok-cli')).toBeNull(), { timeout: 3000 });
    expect(login().disabled).toBe(false);
  });

  it('설치할 수 없는 기기의 상자에는 단추 없이 까닭만 선다', async () => {
    pools = [{ name: 'grok', accounts: [{ name: 'a1', status: { loggedIn: true } }] }];
    status = { state: 'missing', supported: false, source: null };
    render(<ProviderAccountsSettings />);
    const b = await box();
    await waitFor(() => expect(b.textContent).toContain('하크룸은 아직 이 기기에 Grok CLI를 설치할 수 없다.'));
    expect(within(b).queryByTestId('grok-install')).toBeNull();
  });

  it('로그인 창을 열 수 없는 기기에서는 로그인 단추 대신 API 키를 안내한다', async () => {
    pools = [{ name: 'grok', accounts: [] }];
    status = { ...base, state: 'ready', version: '2.0.31', canLogin: false };
    render(<ProviderAccountsSettings />);
    const b = await box();
    expect((await within(b).findByTestId('grok-no-login')).textContent).toContain('API 키를 넣어 쓸 수 있다');
    expect(within(b).queryByTestId('grok-pool-login-grok')).toBeNull();
    await add(/^구독 계정으로 로그인/);
    const chooserBox = await screen.findByTestId('ai-login-chooser');
    fireEvent.change(within(chooserBox).getByLabelText('서비스'), { target: { value: 'grok' } });
    expect(await within(chooserBox).findByTestId('grok-no-login')).toBeTruthy();
    expect(start().disabled).toBe(true);
    expect(within(chooserBox).getByTestId('grok-use-key')).toBeTruthy();
  });

  it('설치할 수도 로그인할 수도 없는 기기에서는 API 키를 권하지 않고 설치할 수 없다고만 한다', async () => {
    pools = [{ name: 'grok', accounts: [] }];
    status = { state: 'missing', supported: false, source: null, canLogin: false };
    render(<ProviderAccountsSettings />);
    const b = await box();
    expect((await within(b).findByTestId('grok-cli')).textContent).toContain('하크룸은 아직 이 기기에 Grok CLI를 설치할 수 없다.');
    expect(within(b).queryByTestId('grok-no-login')).toBeNull();
    expect(within(b).queryByTestId('grok-pool-login-grok')).toBeNull();
    await add(/^구독 계정으로 로그인/);
    const chooserBox = await screen.findByTestId('ai-login-chooser');
    fireEvent.change(within(chooserBox).getByLabelText('서비스'), { target: { value: 'grok' } });
    expect((await within(chooserBox).findByTestId('grok-cli')).textContent).toContain('설치할 수 없다');
    expect(within(chooserBox).queryByTestId('grok-no-login')).toBeNull();
    expect(start().disabled).toBe(true);
  });

  it('목록을 다시 읽기 전에 두 번 눌러도 계정은 하나다', async () => {
    pools = [{ name: 'grok', accounts: [] }];
    loginStart = addAccount;
    render(<ProviderAccountsSettings />);
    const button = within(await box()).getByTestId('grok-pool-login-grok');
    fireEvent.click(button);
    fireEvent.click(button);
    await screen.findByTestId('grok-account-terminal-login');
    expect(names()).toHaveLength(1);
    expect(pools[0]!.accounts).toHaveLength(1);
  });

  it('로그인됐으면 메뉴는 머리에 하나뿐이고 이름표를 적지 않는다', async () => {
    pools = [{ name: 'grok', accounts: [{ name: 'a1b2', status: { loggedIn: true } }] }];
    render(<ProviderAccountsSettings />);
    const b = await box();
    expect(within(b).getByTestId('connection-summary').textContent).toContain('한도가 차도 다른 연결로 넘어가지 않는다');
    expect(b.textContent).not.toContain('a1b2');
    expect(b.textContent).not.toContain('계정 1개');
    const more = within(b).getAllByText('⋯');
    expect(more).toHaveLength(1);
    fireEvent.click(more[0]!);
    expect(screen.getAllByRole('menuitem').map((m) => m.textContent)).toEqual(['grok 터미널에서 다시 로그인', expect.stringContaining('grok')]);
  });

  it('밖에서 계정을 둘 넣어 둔 연결은 줄마다 다룬다', async () => {
    pools = [{ name: 'grok', accounts: ['a1', 'b2'].map((name) => ({ name, status: { loggedIn: true } })) }];
    render(<ProviderAccountsSettings />);
    const b = await box();
    expect(b.textContent).toContain('계정 2개');
    expect(within(b).getAllByText('⋯')).toHaveLength(3);
    expect(within(b).queryByText('계정 추가')).toBeNull();
  });
});

it('스위치가 꺼져 있으면 Grok 도 xAI 도 보이지 않는다', async () => {
  useActiveStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '' } });
  render(<ProviderAccountsSettings />);
  await add(/^API 키 넣기/);
  const form = await screen.findByTestId('ai-key-add');
  expect(within(form).queryByRole('radio', { name: /xAI/ })).toBeNull();
  expect(screen.queryByTestId('provider-grok')).toBeNull();
  expect(document.body.textContent).not.toContain('Grok');
});

describe('Grok 사용량', () => {
  const signedIn = { name: 'a1', status: { loggedIn: true } };
  const line = async () => { render(<ProviderAccountsSettings />); return screen.findByTestId('grok-account-home-grok-a1'); };

  it('주간 한도와 쓴 비율을 그리고, 새로고침은 그 하네스에 새로 묻는다', async () => {
    pools = [{ name: 'home-grok', accounts: [signedIn] }];
    usage = [{ account: 'a1', pool: 'home-grok', weekly: { usedPercent: 37, resetsAtMs: Date.now() + 86_400_000 } }];
    await line();
    await waitFor(() => expect(screen.getByTestId('provider-grok').textContent).toContain('37%'));
    expect(screen.getByTestId('provider-grok').textContent).not.toContain('사용량 모름');
    expect(sent('Usage')[0]).toEqual({ verb: 'Usage', harness: 'grok', payload: {} });
  });

  it.each(['cli-unparsed', 'cli-unavailable', 'timeout'])('읽지 못하면(%s) 0%%나 「여유」로 보이지 않는다', async (error) => {
    pools = [{ name: 'home-grok', accounts: [signedIn] }];
    usage = [{ account: 'a1', pool: 'home-grok', error }];
    await line();
    await waitFor(() => expect(screen.getByTestId('provider-grok').textContent).toContain('사용량을'));
    expect(screen.getByTestId('provider-grok').textContent).not.toMatch(/\d%|여유/);
  });

  it.each(['cli-unparsed', 'cli-error'])('값을 안 주면(%s) 업데이트·재로그인을 시키지 않는다', async (error) => {
    pools = [{ name: 'home-grok', accounts: [signedIn] }];
    usage = [{ account: 'a1', pool: 'home-grok', error }];
    await line();
    await waitFor(() => expect(screen.getByTestId('provider-grok').textContent).toContain('Grok CLI가 사용량을 알려 주지 않았습니다.'));
    expect(screen.getByTestId('provider-grok').textContent).not.toMatch(/업데이트하세요|다시 로그인하거나/);
  });
});

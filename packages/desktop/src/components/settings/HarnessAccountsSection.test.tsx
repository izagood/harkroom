/**
 * H11b — 하네스 공통 풀 화면을 claude 밖 하네스(codex)로 그린다. 요청은 `harness_accounts_request` 하나로 가고,
 * claude 전용 꽂음(코드 붙여넣기·터미널·다시 로그인·배정 문턱)은 등록부 칸에 따라 빠진다.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

import { HarnessAccountsSection } from './ClaudeAccountsSettings';
import { ProviderAccountsSettings } from './ProviderAccountsSettings';
import { requestClaudeReauth } from '../../lib/claudeAccounts';
import { useActiveStore } from '../../state/communities';

const CODEX = { harness: 'codex', runnerHarness: 'codex', login: 'localhost', usage: 'codexRateLimit' };

const CODEX_SNAPSHOT = {
  root: '/x',
  mode: 'pools' as const,
  defaultPool: 'default',
  agents: {},
  order: { default: ['a1'], team: ['b2'] },
  pools: [
    { name: 'default', accounts: [{ name: 'a1', status: { loggedIn: true, email: 'user@example.com', plan: 'plus' } }] },
    { name: 'team', accounts: [{ name: 'b2', status: { loggedIn: true, email: 'team@example.com', plan: 'team' } }] },
  ],
  strays: [] as string[],
};

let calls: { cmd: string; args?: Record<string, unknown> }[] = [];

function stub(harnesses?: unknown): void {
  calls = [];
  vi.stubGlobal('__TAURI_INTERNALS__', {
    transformCallback: () => 1,
    invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      calls.push({ cmd, args });
      if (cmd === 'harness_accounts_request') {
        if (args?.verb === 'Harnesses') {
          if (harnesses === undefined) throw new Error('old daemon');
          return { harnesses };
        }
        if (args?.verb === 'List') return CODEX_SNAPSHOT;
        if (args?.verb === 'LoginStart') return { loginId: 'lid-1' };
        return {};
      }
      if (cmd === 'claude_accounts_list') return { ...CODEX_SNAPSHOT, pools: [] };
      return {};
    }),
  });
}

const generic = () => calls.filter((c) => c.cmd === 'harness_accounts_request');

afterEach(() => { cleanup(); vi.unstubAllGlobals(); useActiveStore.getState().reset(); });

describe('HarnessAccountsSection — codex', () => {
  it('사용량 막대는 (풀, 계정)으로 맞춘다 — 이름이 같은 다른 풀의 값이 섞이지 않는다', async () => {
    stub();
    const inner = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__.invoke;
    const row = (pool: string, pct: number) => ({
      account: 'same', pool, session: { usedPercent: pct, resetsAtMs: null }, weekly: null, fetchedAtMs: 1,
    });
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'harness_accounts_request' && args?.verb === 'List') {
          return {
            ...CODEX_SNAPSHOT,
            pools: ['default', 'team'].map((name) => ({ name, accounts: [{ name: 'same', status: { loggedIn: true } }] })),
          };
        }
        if (cmd === 'codex_accounts_provider_usage') return { measuredAtMs: 1, accounts: [row('default', 12), row('team', 77)] };
        return inner(cmd, args);
      }),
    });
    render(<HarnessAccountsSection spec={CODEX} />);
    expect((await screen.findByTestId('codex-provider-usage-default-same')).textContent).toContain('12%');
    expect((await screen.findByTestId('codex-provider-usage-team-same')).textContent).toContain('77%');
  });

  it('풀과 계정을 공통 요청으로 읽어 그린다', async () => {
    stub();
    render(<HarnessAccountsSection spec={CODEX} />);
    await screen.findByTestId('codex-account-default-a1');
    expect(screen.getByTestId('codex-account-team-b2')).toBeTruthy();
    expect(screen.getAllByText(/user@example\.com/).length).toBeGreaterThan(0);
    expect(generic()[0]!.args).toMatchObject({ verb: 'List', harness: 'codex' });
    // 사용량만 옛 길(codex_accounts_provider_usage)이고, 계정 요청은 옛 codex_account* 명령을 타지 않는다.
    expect(calls.some((c) => c.cmd.startsWith('codex_account') && c.cmd !== 'codex_accounts_provider_usage')).toBe(false);
  });

  it('기본 풀 바꾸기는 그 하네스의 Configure 로 간다', async () => {
    stub();
    render(<HarnessAccountsSection spec={CODEX} />);
    await screen.findByTestId('codex-account-team-b2');
    fireEvent.click(screen.getByRole('button', { name: /make default/i }));
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'Configure')).toBe(true));
    const cfg = generic().find((c) => c.args?.verb === 'Configure')!.args!;
    expect(cfg.harness).toBe('codex');
    expect(cfg.payload).toMatchObject({ defaultPool: 'team', order: { default: ['a1'], team: ['b2'] } });
  });

  it('계정 추가는 그 풀로 로그인을 띄우고 코드 입력란이 없다(localhost 로그인)', async () => {
    stub();
    render(<HarnessAccountsSection spec={CODEX} />);
    await screen.findByTestId('codex-account-team-b2');
    fireEvent.click(screen.getAllByRole('button', { name: /add account/i })[1]!);
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'LoginStart')).toBe(true));
    const start = generic().find((c) => c.args?.verb === 'LoginStart')!.args!;
    expect(start.payload).toMatchObject({ pool: 'team' });
    expect(screen.queryByLabelText(/code you got|code from/i)).toBeNull();
  });
});

const KILO = { harness: 'kilo', runnerHarness: 'kilo', login: 'terminal', usage: 'unknown' };
const CLAUDE = { harness: 'claude', runnerHarness: 'claude-code', login: 'codePaste', usage: 'claudeOauth' };

const on = () => useActiveStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
const sections = () => ['claude', 'codex', 'opencode', 'kilo', 'pi', 'omp'].filter((h) => screen.queryByTestId(`provider-${h}`));

/** 설정 10판 — 서비스는 탭이 아니라 한 목록과 거르기다. */
describe('ProviderAccountsSettings', () => {
  it('등록부의 서비스가 탭 없이 한 목록에 서고, 거르면 가릴 뿐 떼지 않는다', async () => {
    stub([CLAUDE, CODEX, KILO]);
    on();
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('codex-account-team-b2');
    await screen.findByTestId('kilo-account-team-b2');
    expect(screen.queryAllByRole('tab')).toHaveLength(0);
    expect(sections()).toEqual(expect.arrayContaining(['claude', 'codex', 'kilo']));
    fireEvent.click(await screen.findByTestId('ai-filter-codex'));
    expect(screen.getByTestId('ai-filter-codex').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('provider-kilo').hidden).toBe(true);
    expect(screen.getByTestId('provider-codex').hidden).toBe(false);
    fireEvent.click(screen.getByTestId('ai-filter-all'));
    expect(screen.getByTestId('provider-kilo').hidden).toBe(false);
  });

  it('옛 오퍼레이터(등록부 요청 모름)이면 claude·codex 둘이다', async () => {
    stub(undefined);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('codex-account-team-b2');
    expect(sections()).toEqual(['claude', 'codex']);
  });

  it('등록부가 OpenCode 를 주면 풀 계정이 서고 안내 카드는 없다', async () => {
    stub([CLAUDE, CODEX, { harness: 'opencode', runnerHarness: 'opencode', login: 'terminal', usage: 'unknown' }]);
    on();
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('opencode-account-team-b2');
    expect(screen.queryByTestId('opencode-display-only')).toBeNull();
  });

  it('서버에서 꺼 두었으면 등록부가 그 하네스를 줘도 세우지 않고 OpenCode 안내도 없다', async () => {
    stub([CLAUDE, CODEX, KILO]);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('codex-account-team-b2');
    await act(async () => {});
    expect(sections()).toEqual(['claude', 'codex']);
    expect(screen.queryByTestId('opencode-display-only')).toBeNull();
  });

  it('켠 서버에서 등록부에 OpenCode 가 없으면(옛 오퍼레이터) 안내 카드가 하나 남는다', async () => {
    stub(undefined);
    on();
    render(<ProviderAccountsSettings />);
    expect(await screen.findByTestId('opencode-display-only')).toBeTruthy();
  });

  it('바꾼 것이 언제 적용되는지 말한다', async () => {
    stub(undefined);
    render(<ProviderAccountsSettings />);
    expect(await screen.findByText(/apply from the next turn/i)).toBeTruthy();
  });

  it('[+ 연결 추가] 로 새 연결을 만들며 로그인하면 먼저 연결을 만들고 그 연결로 로그인을 띄운다', async () => {
    stub(undefined);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('codex-account-team-b2');
    fireEvent.click(screen.getByTestId('ai-add'));
    fireEvent.click(screen.getByRole('menuitem', { name: /sign in with a subscription/i }));
    fireEvent.change(screen.getByLabelText('Service'), { target: { value: 'codex' } });
    fireEvent.change(screen.getByLabelText('Connection'), { target: { value: '' } });
    const start = screen.getByRole('button', { name: 'Start sign-in' }) as HTMLButtonElement;
    fireEvent.change(screen.getByLabelText('New connection name'), { target: { value: 'team' } });
    expect(start.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText('New connection name'), { target: { value: 'side' } });
    fireEvent.click(start);
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'LoginStart')).toBe(true));
    const verbs = generic().filter((c) => c.args?.harness === 'codex').map((c) => c.args?.verb as string);
    expect(verbs.indexOf('Configure')).toBeLessThan(verbs.indexOf('LoginStart'));
    expect(generic().find((c) => c.args?.verb === 'Configure')!.args!.payload).toMatchObject({ order: { side: [] } });
    expect(generic().find((c) => c.args?.verb === 'LoginStart')!.args!.payload).toMatchObject({ pool: 'side' });
    expect(await screen.findByTestId('codex-login')).toBeTruthy();
  });

  it('다른 서비스 묶음이 다시 로그인 부탁을 가로채지 않는다 — Claude 계정의 확인창이 열린다', async () => {
    stub(undefined);
    const inner = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__.invoke;
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      // Claude 목록이 codex 보다 늦게 온다.
      invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd !== 'claude_accounts_list') return inner(cmd, args);
        await new Promise((r) => setTimeout(r, 30));
        return { ...CODEX_SNAPSHOT, pools: [{ name: 'work', accounts: [{ name: 'aria', status: { loggedIn: true, email: 'me@corp.example' } }] }] };
      }),
    });
    requestClaudeReauth('work', 'aria');
    render(<ProviderAccountsSettings />);
    expect(await screen.findByRole('dialog', { name: 'Sign in again to me@corp.example?' })).toBeTruthy();
  });
});

describe('HarnessAccountsSection — 터미널 로그인 하네스(H11c)', () => {
  const OPENCODE = { harness: 'opencode', runnerHarness: 'opencode', login: 'terminal', usage: 'unknown' };

  it('계정 추가는 터미널을 열었다는 안내로 끝나고 로그인 진행 칸·코드 입력란이 없다', async () => {
    stub();
    // 데몬은 로그인 터미널을 열 때 계정 폴더를 만든다 — 다음 목록에 그 계정이 (로그인 전으로) 보인다.
    let added: string | null = null;
    const inner = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__.invoke;
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'harness_accounts_request' && args?.verb === 'LoginStart') {
          added = (args.payload as { account: string }).account;
        }
        if (cmd === 'harness_accounts_request' && args?.verb === 'List' && added) {
          calls.push({ cmd, args });
          return {
            ...CODEX_SNAPSHOT,
            pools: CODEX_SNAPSHOT.pools.map((p) => (p.name === 'team'
              ? { ...p, accounts: [...p.accounts, { name: added!, status: { loggedIn: false } }] }
              : p)),
          };
        }
        return inner(cmd, args);
      }),
    });
    render(<HarnessAccountsSection spec={OPENCODE} />);
    await screen.findByTestId('opencode-account-team-b2');
    fireEvent.click(screen.getAllByRole('button', { name: /add account/i })[1]!);
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'LoginStart')).toBe(true));
    const start = generic().find((c) => c.args?.verb === 'LoginStart')!.args!;
    expect(start).toMatchObject({ harness: 'opencode', payload: { pool: 'team' } });
    expect(await screen.findByTestId('opencode-account-terminal-note')).toBeTruthy();
    expect(screen.queryByLabelText(/code you got|code from/i)).toBeNull();
  });
});

describe('HarnessAccountsSection — 터미널 로그인 줄(designer #3122)', () => {
  /** team 풀의 b2 상태만 바꾼 목록을 돌려준다. */
  function stubWith(status: Record<string, unknown>): void {
    stub();
    const inner = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__.invoke;
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'harness_accounts_request' && args?.verb === 'List') {
          calls.push({ cmd, args });
          return {
            ...CODEX_SNAPSHOT,
            pools: CODEX_SNAPSHOT.pools.map((p) => (p.name === 'team' ? { ...p, accounts: [{ name: 'b2', status }] } : p)),
          };
        }
        return inner(cmd, args);
      }),
    });
  }
  const spec = (harness: string) => ({ harness, runnerHarness: harness, login: 'terminal', usage: 'unknown' });

  it('흔적 「모름」(omp)은 「로그인됨」이 아니라 「확인 못 함」이고, 안내는 저절로 닫히지 않고 [닫기]가 있다', async () => {
    stubWith({ loggedIn: true, marker: 'unknown' });
    render(<HarnessAccountsSection spec={spec('omp')} />);
    const label = await screen.findByTestId('omp-account-label-team-b2');
    expect(label.textContent).toMatch(/not confirmed/i);
    expect(label.className).toMatch(/text-fg-muted/);
    // 있는 계정에 다시 로그인 → 안내가 서고, 목록은 loggedIn 이어도 「로그인됨」으로 바뀌지 않는다.
    fireEvent.click(screen.getByRole('button', { name: /actions for account b2/i }));
    fireEvent.click(await screen.findByText(/sign in b2 in terminal/i));
    const note = await screen.findByTestId('omp-account-terminal-note');
    expect(note.textContent).toMatch(/can’t confirm/);
    await waitFor(() => expect(generic().filter((c) => c.args?.verb === 'List').length).toBeGreaterThan(1));
    expect(screen.queryByTestId('omp-account-terminal-back')).toBeNull();
    fireEvent.click(screen.getByTestId('omp-account-terminal-close'));
    expect(screen.queryByTestId('omp-account-terminal-note')).toBeNull();
  });

  it('로그인 안 된 계정 줄에 [터미널에서 로그인]이 있고 같은 계정으로 LoginStart 를 부른다', async () => {
    stubWith({ loggedIn: false });
    render(<HarnessAccountsSection spec={spec('kilo')} />);
    fireEvent.click(await screen.findByTestId('kilo-account-terminal-login'));
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'LoginStart')).toBe(true));
    expect(generic().find((c) => c.args?.verb === 'LoginStart')!.args).toMatchObject({
      harness: 'kilo', payload: { pool: 'team', account: 'b2' },
    });
    expect(await screen.findByTestId('kilo-account-terminal-note')).toBeTruthy();
  });

  it('pi 안내는 /login 과 /exit 를 말한다', async () => {
    stubWith({ loggedIn: false });
    render(<HarnessAccountsSection spec={spec('pi')} />);
    fireEvent.click(await screen.findByTestId('pi-account-terminal-login'));
    const note = await screen.findByTestId('pi-account-terminal-note');
    expect(note.textContent).toMatch(/\/login/);
    expect(note.textContent).toMatch(/\/exit/);
  });

  it('메일·조직이 없는 로그인 계정은 첫 칸이 id 가 아니라 「로그인됨」이다', async () => {
    stubWith({ loggedIn: true });
    render(<HarnessAccountsSection spec={spec('opencode')} />);
    const label = await screen.findByTestId('opencode-account-label-team-b2');
    expect(label.textContent).toBe('Signed in');
    expect(screen.queryByTestId('opencode-account-terminal-login')).toBeNull();
  });

  it('정체 없는 로그인 줄도 이름 칸이 비지 않고(title=id), 메뉴는 「다시 로그인」이다(designer #3122 n2·n3)', async () => {
    stubWith({ loggedIn: true });
    render(<HarnessAccountsSection spec={spec('pi')} />);
    await screen.findByTestId('pi-account-label-team-b2');
    expect(document.querySelector('[title="b2"]')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /actions for account b2/i }));
    expect(await screen.findByText('Sign in again to b2 in Terminal')).toBeTruthy();
    expect(screen.queryByText('Sign in b2 in Terminal')).toBeNull();
    // 같은 계정으로 다시 로그인한다.
    fireEvent.click(screen.getByText('Sign in again to b2 in Terminal'));
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'LoginStart')).toBe(true));
    expect(generic().find((c) => c.args?.verb === 'LoginStart')!.args).toMatchObject({
      harness: 'pi', payload: { pool: 'team', account: 'b2' },
    });
  });
});

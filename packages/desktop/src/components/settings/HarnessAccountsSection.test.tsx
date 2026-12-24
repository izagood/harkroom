/**
 * H11b — 하네스 공통 풀 화면을 claude 밖 하네스(codex)로 그린다. 요청은 `harness_accounts_request` 하나로 가고,
 * claude 전용 꽂음(코드 붙여넣기·터미널·다시 로그인·배정 문턱)은 등록부 칸에 따라 빠진다.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

import { HarnessAccountsSection } from './ClaudeAccountsSettings';
import { ProviderAccountsSettings } from './ProviderAccountsSettings';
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
    render(<HarnessAccountsSection spec={CODEX} embedded />);
    expect((await screen.findByTestId('codex-provider-usage-default-same')).textContent).toContain('12%');
    expect((await screen.findByTestId('codex-provider-usage-team-same')).textContent).toContain('77%');
  });

  it('풀과 계정을 공통 요청으로 읽어 그린다', async () => {
    stub();
    render(<HarnessAccountsSection spec={CODEX} embedded />);
    await screen.findByTestId('codex-account-default-a1');
    expect(screen.getByTestId('codex-account-team-b2')).toBeTruthy();
    expect(screen.getAllByText(/user@example\.com/).length).toBeGreaterThan(0);
    expect(generic()[0]!.args).toMatchObject({ verb: 'List', harness: 'codex' });
    // 사용량만 옛 길(codex_accounts_provider_usage)이고, 계정 요청은 옛 codex_account* 명령을 타지 않는다.
    expect(calls.some((c) => c.cmd.startsWith('codex_account') && c.cmd !== 'codex_accounts_provider_usage')).toBe(false);
  });

  it('기본 풀 바꾸기는 그 하네스의 Configure 로 간다', async () => {
    stub();
    render(<HarnessAccountsSection spec={CODEX} embedded />);
    await screen.findByTestId('codex-account-team-b2');
    fireEvent.click(screen.getByRole('button', { name: /make default/i }));
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'Configure')).toBe(true));
    const cfg = generic().find((c) => c.args?.verb === 'Configure')!.args!;
    expect(cfg.harness).toBe('codex');
    expect(cfg.payload).toMatchObject({ defaultPool: 'team', order: { default: ['a1'], team: ['b2'] } });
  });

  it('계정 추가는 그 풀로 로그인을 띄우고 코드 입력란이 없다(localhost 로그인)', async () => {
    stub();
    render(<HarnessAccountsSection spec={CODEX} embedded />);
    await screen.findByTestId('codex-account-team-b2');
    fireEvent.click(screen.getAllByRole('button', { name: /add account/i })[1]!);
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'LoginStart')).toBe(true));
    const start = generic().find((c) => c.args?.verb === 'LoginStart')!.args!;
    expect(start.payload).toMatchObject({ pool: 'team' });
    expect(screen.queryByLabelText(/code/i)).toBeNull();
  });
});

const KILO = { harness: 'kilo', runnerHarness: 'kilo', login: 'terminal', usage: 'unknown' };
const CLAUDE = { harness: 'claude', runnerHarness: 'claude-code', login: 'codePaste', usage: 'claudeOauth' };

/** 실행 자격 화면 개선 P4 — 하네스마다 탭 하나, 어느 하네스든 같은 풀 카드. */
describe('ProviderAccountsSettings', () => {
  it('등록부 줄마다 탭을 세우고, 고른 탭의 칸만 그린다', async () => {
    stub([CLAUDE, CODEX]);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('provider-tab-codex');
    expect(screen.getByTestId('provider-tab-claude').getAttribute('aria-selected')).toBe('true');
    expect(screen.getByTestId('provider-claude')).toBeTruthy();
    expect(screen.queryByTestId('provider-codex')).toBeNull();
    fireEvent.click(screen.getByTestId('provider-tab-codex'));
    await screen.findByTestId('provider-codex');
    expect(screen.queryByTestId('provider-claude')).toBeNull();
    expect(screen.getByTestId('provider-tab-codex').getAttribute('aria-selected')).toBe('true');
  });

  it('옛 오퍼레이터(등록부 요청 모름)이면 claude·codex 두 탭', async () => {
    stub(undefined);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('provider-claude');
    expect(screen.getByTestId('provider-tab-codex')).toBeTruthy();
    expect(screen.queryByTestId('provider-tab-kilo')).toBeNull();
  });

  it('등록부가 OpenCode 를 주면 탭은 하나뿐이고 풀 계정이 그 탭에 선다', async () => {
    const row = (harness: string) => ({ harness, runnerHarness: harness, login: 'terminal', usage: 'unknown' });
    stub([CLAUDE, CODEX, row('opencode'), KILO, row('pi'), row('omp')]);
    useActiveStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('provider-tab-kilo');
    const labels = screen.getAllByRole('tab').map((x) => x.textContent);
    expect(labels).toEqual(['Claude Code', 'Codex', 'OpenCode', 'Kilo', 'Pi', 'OMP']);
    fireEvent.click(screen.getByTestId('provider-tab-opencode'));
    await screen.findByTestId('opencode-account-default-a1');
    expect(screen.getByTestId('opencode-account-team-b2')).toBeTruthy();
    expect(screen.getAllByRole('tab', { selected: true })).toHaveLength(1);
    expect(screen.queryByTestId('opencode-display-only')).toBeNull();
  });

  it('안 쓰는 하네스가 꺼져 있으면 표시만 하는 OpenCode 탭도 없다', async () => {
    stub(undefined);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('provider-claude');
    expect(screen.getAllByRole('tab').map((x) => x.textContent)).toEqual(['Claude Code', 'Codex']);
  });

  it('서버에서 꺼 두었으면 오퍼레이터 등록부가 그 하네스를 줘도 탭이 없다', async () => {
    stub([CLAUDE, CODEX, KILO]);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('provider-tab-codex');
    await act(async () => {});
    expect(screen.getAllByRole('tab').map((x) => x.textContent)).toEqual(['Claude Code', 'Codex']);
  });

  it('켠 서버에서 등록부에 OpenCode 가 없으면(옛 오퍼레이터) 표시만 하는 OpenCode 탭이 하나 남는다', async () => {
    stub(undefined);
    useActiveStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('provider-claude');
    expect(screen.getAllByRole('tab').map((x) => x.textContent)).toEqual(['Claude Code', 'Codex', 'OpenCode']);
    fireEvent.click(screen.getByTestId('provider-tab-opencode'));
    expect(screen.getByTestId('opencode-display-only')).toBeTruthy();
  });

  it('세 하네스가 같은 풀 카드 뼈대로 선다 — 제목은 풀 이름, Kilo 는 사용량 모름', async () => {
    stub([CLAUDE, CODEX, KILO]);
    useActiveStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
    render(<ProviderAccountsSettings />);
    const skeleton = (): string[] => screen.getAllByTestId('pool-card').map((card) =>
      [...card.querySelectorAll('[data-testid]')].map((el) => el.getAttribute('data-testid')!)
        .filter((id) => id.startsWith('pool-card-') || id === 'cred-kind-badge' || id === 'harness-chip' || id === 'device-chip-row')
        .join(','));
    const shapes: string[][] = [];
    for (const h of ['codex', 'kilo']) {
      fireEvent.click(await screen.findByTestId(`provider-tab-${h}`));
      await screen.findByTestId(`${h}-account-team-b2`);
      expect(screen.getAllByTestId('pool-card-name').map((n) => n.textContent)).toEqual(['default', 'team']);
      shapes.push(skeleton());
    }
    expect(shapes[0]).toEqual(shapes[1]);
    expect(screen.getAllByTestId('pool-card')[0]!.getAttribute('data-harness')).toBe('kilo');
    expect(screen.getByTestId('kilo-usage-unknown-team-b2').textContent).toMatch(/Usage unknown/);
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
    render(<HarnessAccountsSection spec={OPENCODE} embedded />);
    await screen.findByTestId('opencode-account-team-b2');
    fireEvent.click(screen.getAllByRole('button', { name: /add account/i })[1]!);
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'LoginStart')).toBe(true));
    const start = generic().find((c) => c.args?.verb === 'LoginStart')!.args!;
    expect(start).toMatchObject({ harness: 'opencode', payload: { pool: 'team' } });
    expect(await screen.findByTestId('opencode-account-terminal-note')).toBeTruthy();
    expect(screen.queryByLabelText(/code/i)).toBeNull();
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
    render(<HarnessAccountsSection spec={spec('omp')} embedded />);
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
    render(<HarnessAccountsSection spec={spec('kilo')} embedded />);
    fireEvent.click(await screen.findByTestId('kilo-account-terminal-login'));
    await waitFor(() => expect(generic().some((c) => c.args?.verb === 'LoginStart')).toBe(true));
    expect(generic().find((c) => c.args?.verb === 'LoginStart')!.args).toMatchObject({
      harness: 'kilo', payload: { pool: 'team', account: 'b2' },
    });
    expect(await screen.findByTestId('kilo-account-terminal-note')).toBeTruthy();
  });

  it('pi 안내는 /login 과 /exit 를 말한다', async () => {
    stubWith({ loggedIn: false });
    render(<HarnessAccountsSection spec={spec('pi')} embedded />);
    fireEvent.click(await screen.findByTestId('pi-account-terminal-login'));
    const note = await screen.findByTestId('pi-account-terminal-note');
    expect(note.textContent).toMatch(/\/login/);
    expect(note.textContent).toMatch(/\/exit/);
  });

  it('메일·조직이 없는 로그인 계정은 첫 칸이 id 가 아니라 「로그인됨」이다', async () => {
    stubWith({ loggedIn: true });
    render(<HarnessAccountsSection spec={spec('opencode')} embedded />);
    const label = await screen.findByTestId('opencode-account-label-team-b2');
    expect(label.textContent).toBe('Signed in');
    expect(screen.queryByTestId('opencode-account-terminal-login')).toBeNull();
  });

  it('정체 없는 로그인 줄도 이름 칸이 비지 않고(title=id), 메뉴는 「다시 로그인」이다(designer #3122 n2·n3)', async () => {
    stubWith({ loggedIn: true });
    render(<HarnessAccountsSection spec={spec('pi')} embedded />);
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

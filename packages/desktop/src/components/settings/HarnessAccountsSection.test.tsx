/**
 * H11b — 하네스 공통 풀 화면을 claude 밖 하네스(codex)로 그린다. 요청은 `harness_accounts_request` 하나로 가고,
 * claude 전용 꽂음(코드 붙여넣기·터미널·다시 로그인·배정 문턱)은 등록부 칸에 따라 빠진다.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

import { HarnessAccountsSection } from './ClaudeAccountsSettings';
import { ProviderAccountsSettings } from './ProviderAccountsSettings';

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

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('HarnessAccountsSection — codex', () => {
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

describe('ProviderAccountsSettings', () => {
  it('등록부 줄마다 칸을 세운다', async () => {
    stub([
      { harness: 'claude', runnerHarness: 'claude-code', login: 'codePaste', usage: 'claudeOauth' },
      CODEX,
    ]);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('provider-codex');
    expect(screen.getByTestId('provider-claude')).toBeTruthy();
  });

  it('옛 데몬(등록부 요청 모름)이면 claude·codex 두 칸', async () => {
    stub(undefined);
    render(<ProviderAccountsSettings />);
    await screen.findByTestId('provider-codex');
    expect(screen.getByTestId('provider-claude')).toBeTruthy();
  });
});

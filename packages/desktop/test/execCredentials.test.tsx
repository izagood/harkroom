// CR7 「쓸 자격」 — 에이전트 실행 탭의 자격 칸, 스레드 자격 칩, 시스템 줄.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { AgentExecCredentials, isLegacyLocal, limitMark, limitUntilText, mergeIntoAbove, moveToTier, rowState, swapTiers, tierGroupsOf } from '../src/components/settings/AgentExecCredentials';
import { ThreadCredentialChips, useThreadCredentialRows } from '../src/components/ThreadCredentialChips';

/** 패널처럼 훅으로 한 번 읽어 칩 줄에 넘긴다. */
function Chips({ agents }: { agents: { id: string; handle: string }[] }) {
  const { rows, reload } = useThreadCredentialRows('c1', 'r1', 0);
  return <ThreadCredentialChips channelId="c1" rootId="r1" agents={agents} rows={rows} onChanged={reload} />;
}
import type { OperatorView } from '@harkroom/shared';
import type { ExecCredentialRow, ExecLinesView } from '../src/lib/api';
import { systemText } from '../src/lib/systemText';
import { systemLineShape } from '../src/lib/systemLine';
import { translator } from '../src/i18n';
import { fakeApi } from './helpers/fakeApi';
import { useActiveStore } from '../src/state/communities';
import { ApiError } from '../src/lib/api';

const cred = (id: string, kind: ExecCredentialRow['kind'], over: Partial<ExecCredentialRow> = {}): ExecCredentialRow => ({
  id, name: id, kind, harnesses: kind === 'local' ? [] : ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, ...over,
});
const LOCAL = cred('local-1', 'local', { name: 'local' });

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => {
  usePrefsStore.getState().setLocale('system');
  cleanup();
  setController(null as unknown as Controller);
});

describe('AgentExecCredentials', () => {
  it('기기 로그인 탭: 줄이 모두 다른 하네스인 기기 묶음은 숨김이 켜져 있으면 머리·테째 숨긴다(designer 3)', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [
        cred('dev-a', 'local', { harnesses: ['claude-code'], operatorId: 'op-a' }),
        cred('dev-b', 'local', { harnesses: ['codex'], operatorId: 'op-b' }),
      ]),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    await screen.findByTestId('exec-credentials-tab-local');
    expect(screen.getByTestId('exec-credentials-device-group-op-a').hidden).toBe(false);
    expect(screen.getByTestId('exec-credentials-device-group-op-b').hidden).toBe(true);
    fireEvent.click(screen.getByTestId('exec-credentials-hidden-local'));
    expect(screen.getByTestId('exec-credentials-device-group-op-b').hidden).toBe(false);
  });

  it('한 번도 설정 안 했으면 로컬로 돈다고 설명하고, 풀이 없으면 지어내지 않고 빈 줄을 쓴다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('team key', 'key'), cred('router key', 'key', { harnesses: ['codex'] }), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    await screen.findByTestId('exec-credentials-unset');
    expect(screen.queryByTestId('exec-credentials-blocked')).toBeNull();
    // 빈 묶음(구독 풀 0)은 그리지 않는다(designer s415 B).
    expect(screen.queryByTestId('exec-credentials-group-pool')).toBeNull();
    // P3 — 종류별 탭(API 키·기기 로그인), 기기 로그인 탭 안 옛 로컬은 「배정 기기」 묶음이다.
    expect(screen.getByTestId('exec-credentials-tab-local').getAttribute('aria-selected')).toBe('true');
    expect(screen.getByTestId('exec-credentials-group-key').hidden).toBe(true);
    expect(screen.getByTestId('exec-credentials-group-local').hidden).toBe(false);
    expect(screen.getByTestId('exec-credentials-device-group-assigned').textContent).toContain('돌릴 기기');
    fireEvent.click(screen.getByTestId('exec-credentials-tab-key'));
    // P3 — 하네스가 안 맞는 줄은 기본으로 숨고 「1개 숨김 — 보이기」로 연다.
    expect(screen.getByTestId('exec-credential-router key').hidden).toBe(true);
    expect(screen.getByTestId('exec-credentials-tab-key').textContent).toContain('1');
    const toggle = screen.getByTestId('exec-credentials-hidden-key');
    expect(toggle.textContent).toBe('1개 숨김 — 보이기');
    fireEvent.click(toggle);
    expect(screen.getByTestId('exec-credential-router key').hidden).toBe(false);
    expect(screen.getByTestId('exec-credentials-hidden-key').textContent).toBe('쓸 수 없는 1개 숨기기');
    // 하네스가 안 맞는 줄은 흐리게 + 까닭, 더하지 못한다.
    expect(screen.getByTestId('exec-credential-router key').getAttribute('data-dim')).toBe('true');
    expect(screen.getByTestId('exec-credential-reason-router key').textContent).toContain('Claude Code');
    expect((screen.getByTestId('exec-credential-add-router key') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId('exec-credential-add-team key'));
    await waitFor(() => expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'team key'));
  });

  it('P3 — 맨 위 띠가 에이전트가 도는 기기를 말하고(하네스 이름은 적지 않는다), 배정이 없으면 그렇게 적는다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
      operators: vi.fn(async () => [{ id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: true }] as unknown as OperatorView[]),
    });
    setController(new Controller(api));
    const { unmount } = render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit runsOnOperatorId="op-1" />);
    await screen.findByTestId('exec-credentials-unset');
    expect(screen.getByTestId('exec-run-band').textContent).toBe('✓mac-a에서 일한다');
    unmount();
    api.operators = vi.fn(async () => [{ id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: false, lastSeenAt: null }] as unknown as OperatorView[]);
    const off = render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit runsOnOperatorId="op-1" />);
    await screen.findByTestId('exec-credentials-unset');
    expect(screen.getByTestId('exec-run-band').textContent).toBe('mac-a에서 일한다 · 지금 연결 끊김');
    expect(screen.getByTestId('exec-run-band').className).not.toContain('state-active');
    off.unmount();
    render(<AgentExecCredentials agentId="a1" harness="codex" canEdit />);
    await screen.findByTestId('exec-credentials-unset');
    expect(screen.getByTestId('exec-run-band').textContent).toBe('일할 기기가 정해지지 않았다');
  });

  it('API 키·기기 로그인 줄도 같은 카드와 기기 칩이고, 연결이 있는 기기만 세운다', async () => {
    const key = cred('team key', 'key', { position: 0 });
    const login = cred('login a', 'local', { operatorId: 'op-2', harnesses: ['claude-code'], position: 1 });
    const dead = cred('old key', 'key', { position: 2 });
    const pool = cred('work', 'pool', { operatorId: 'op-1', position: 3 });
    const on = (operatorId: string) => ({ operatorId, usable: true, state: 'present' as const });
    const off = (operatorId: string, why: string, state: 'absent' | 'error') => ({ operatorId, usable: false, why, state });
    const line = (id: string, kind: string, position: number, devices: ExecLinesView['lines'][number]['devices']) => ({ id, kind, position, isDefault: position === 0, humanPins: 0, devices });
    const api = fakeApi({
      execCredentials: vi.fn(async () => [key, login, dead, pool]),
      agentExecCredentials: vi.fn(async () => ({ configured: true, lineModels: true, credentials: [key, login, dead, pool].map((r) => ({ ...r, model: null, effort: null })) })),
      operators: vi.fn(async () => [
        { id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: true },
        { id: 'op-2', name: 'linux-b', label: null, ownerAccountId: 'u1', online: true },
      ] as unknown as OperatorView[]),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: false, limits: true,
        lines: [
          line('team key', 'key', 0, [on('op-1'), off('op-2', 'grant_other_device', 'error')]),
          line('login a', 'local', 1, [off('op-1', 'other_device', 'absent'), on('op-2')]),
          line('work', 'pool', 3, [on('op-1'), on('op-2')]),
          line('old key', 'key', 2, [off('op-1', 'not_granted', 'error'), off('op-2', 'not_granted', 'error')]),
        ],
        devices: [{ operatorId: 'op-1', assigned: true, usable: true, newThread: {}, runner: { state: 'running', missingMcp: ['jira'] } }],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    await screen.findAllByTestId('pool-card');
    const card = (id: string) => within(screen.getByTestId(`exec-credential-${id}`));
    const names = (id: string) => card(id).getAllByTestId('device-chip').map((c) => c.textContent);
    expect(card('team key').getByTestId('cred-kind-badge').getAttribute('data-kind')).toBe('key');
    expect(names('team key')).toEqual(['✓mac-a· 에이전트 도는 중']);
    // 빠진 MCP 는 그 기기가 처음 나오는 줄에만 적는다.
    expect(card('team key').getByTestId('device-chip-missing-mcp').textContent).toContain('jira');
    expect(card('work').queryByTestId('device-chip-missing-mcp')).toBeNull();
    expect(card('login a').getByTestId('cred-kind-badge').getAttribute('data-kind')).toBe('local');
    expect(names('login a')).toEqual(['●linux-b']);
    // 모델 칸은 그 연결의 카드 안에 선다.
    for (const id of ['team key', 'work']) expect(within(card(id).getByTestId('pool-card')).getByTestId(`line-model-${id}`)).toBeTruthy();
    // 까닭이 같으면 한 줄로 묶고, 카드 밖에서 되풀이하지 않는다.
    expect(card('old key').getAllByTestId('device-chip-why').map((x) => x.textContent)).toEqual(['✕ 키가 이 에이전트에게 주어지지 않았다']);
    expect(screen.queryByTestId('exec-credential-why-old key')).toBeNull();
    // 에이전트가 도는 기기는 연결이 없어도 까닭과 함께 남는다.
    cleanup();
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit runsOnOperatorId="op-1" />);
    await screen.findAllByTestId('pool-card');
    expect(names('login a')).toEqual(['○mac-a이 기기', '●linux-b']);
    expect(card('login a').getAllByTestId('device-chip-why').map((x) => x.textContent)).toEqual(['mac-a: 다른 기기의 연결이다']);
    expect(names('team key')).toEqual(['✓mac-a· 에이전트 도는 중이 기기']);
    // 기기가 꺼지면 끊기기 전에 받은 「도는 중」을 그대로 두지 않는다.
    cleanup();
    api.operators = vi.fn(async () => [
      { id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: false, lastSeenAt: null },
      { id: 'op-2', name: 'linux-b', label: null, ownerAccountId: 'u1', online: true },
    ] as unknown as OperatorView[]);
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    await screen.findAllByTestId('pool-card');
    expect(names('team key')).toEqual(['○mac-a· 연결 끊김']);
    // 방금 끊긴 기기는 띠가 아직 켜진 것으로 본다 — 서버가 끊김을 먼저 말해도 칩이 어긋나지 않는다.
    const lines = await api.agentExecLines('a1');
    api.agentExecLines = vi.fn(async (): Promise<ExecLinesView> => ({ ...lines!, devices: [{ operatorId: 'op-1', assigned: true, usable: true, newThread: {}, runner: { state: 'offline' } }] }));
    for (const [ago, chip, band] of [[30_000, '●mac-a이 기기', 'mac-a에서 일한다'], [180_000, '○mac-a· 연결 끊김이 기기', 'mac-a에서 일한다 · 지금 연결 끊김']] as const) {
      cleanup();
      api.operators = vi.fn(async () => [
        { id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: false, lastSeenAt: new Date(Date.now() - ago).toISOString() },
      ] as unknown as OperatorView[]);
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit runsOnOperatorId="op-1" />);
      await screen.findAllByTestId('pool-card');
      expect(names('team key')).toEqual([chip]);
      expect(screen.getByTestId('exec-run-band').textContent).toContain(band);
    }
  });

  it('P3 — 기기 상태를 싣는 서버면 풀 줄을 접힌 풀 카드로 그리고, 「이 기기」는 에이전트가 도는 기기, 로그아웃 까닭은 한 줄로 보인다', async () => {
    const pool = cred('pool a', 'pool', { operatorId: 'op-1', position: 0, presenceDevices: 1 });
    const api = fakeApi({
      execCredentials: vi.fn(async () => [pool]),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [pool] })),
      operators: vi.fn(async () => [
        { id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: true },
        { id: 'op-2', name: 'linux-b', label: null, ownerAccountId: 'u1', online: true },
      ] as unknown as OperatorView[]),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: false, limits: true,
        lines: [{ id: 'pool a', kind: 'pool', position: 0, isDefault: true, humanPins: 0,
          devices: [{ operatorId: 'op-1', usable: true, state: 'present' }, { operatorId: 'op-2', usable: false, why: 'logged_out', state: 'loggedOut' }] }],
        devices: [],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit runsOnOperatorId="op-2" />);
    const card = await screen.findByTestId('pool-card');
    expect(card.getAttribute('data-collapsed')).toBe('true');
    // 계정 목록은 이 탭이 읽지 않는다 — 「계정 0개」로 읽히지 않게 수를 그리지 않는다.
    expect(card.querySelector('[data-testid="pool-card-summary"]')).toBeNull();
    const chips = [...card.querySelectorAll('[data-testid="device-chip"]')];
    expect(chips.map((c) => c.getAttribute('data-state'))).toEqual(['present', 'loggedOut']);
    expect(chips[1]!.getAttribute('data-this-device')).toBe('true');
    expect(card.querySelector('[data-testid="device-chip-why"]')!.textContent).toBe('linux-b: ✕ 연결은 있지만 로그인된 계정이 없다');
    // 옛 ✓/✕ 줄은 서지 않는다.
    expect(screen.queryByTestId('exec-credential-devices-pool a')).toBeNull();
    expect(card.textContent).toContain('쓸 수 있음');
    // 줄 동작(빼기 등)은 다른 줄처럼 카드 안 머리줄에 선다 — 카드 밖에 뜨면 폭·열이 어긋난다(designer 캡처 지적 1).
    expect(card.querySelector('[data-testid="pool-card-head"] [data-testid="exec-credential-remove-pool a"]')).not.toBeNull();
  });

  it('H7 — 줄 하네스 서버면 다른 하네스 줄도 흐리지 않고, 깔린 기기가 없으면 그렇게 적는다', async () => {
    const codexPool = cred('codex pool', 'pool', { harnesses: ['codex'], operatorId: 'op-1', position: 0, isDefault: true, harness: 'codex' });
    const api = fakeApi({
      execCredentials: vi.fn(async () => [codexPool, cred('router key', 'key', { harnesses: ['codex'] }), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [codexPool], lineHarness: true })),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: false, limits: true,
        lines: [{ id: 'codex pool', kind: 'pool', position: 0, isDefault: true, humanPins: 0,
          devices: [{ operatorId: 'op-1', usable: false, why: 'harness_not_installed' }] }],
        devices: [{ operatorId: 'op-1', assigned: true, usable: true, newThread: {} }],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    await screen.findByTestId('exec-credential-state-codex pool');
    // 「이 하네스로 못 쓴다」 줄은 없다.
    expect(screen.queryByTestId('exec-credential-reason-codex pool')).toBeNull();
    expect(screen.getByTestId('exec-credential-state-codex pool').getAttribute('data-state')).toBe('notInstalled');
    expect(screen.getByTestId('exec-credential-state-codex pool').textContent).toContain('깔린 기기 없음');
    // 까닭 줄도 배지와 같은 경고색이다(빨강 아님, designer #3050 n2).
    expect(screen.getByTestId('exec-credential-why-codex pool').className).toContain('text-warning');
    // 더할 줄도 흐리지 않고 더할 수 있다.
    expect(screen.getByTestId('exec-credential-router key').getAttribute('data-dim')).toBe('false');
    expect((screen.getByTestId('exec-credential-add-router key') as HTMLButtonElement).disabled).toBe(false);
    // 하네스 이름은 줄에 적지 않는다.
    expect(screen.getByTestId('exec-credential-router key').textContent).not.toContain('Codex');
  });

  it.each([false, true])('꺼 둔 하네스로만 도는 자격은 더할 목록에 없고, 스위치를 켜면 돌아온다 (켬=%s)', async (extraHarnesses) => {
    useActiveStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses } });
    const kept = cred('kept', 'local', { harnesses: ['pi'], position: 0 });
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('team key', 'key'), cred('kilo login', 'local', { harnesses: ['kilo'] }), kept, cred('both key', 'key', { harnesses: ['claude-code', 'opencode'] })]),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [kept], lineHarness: true })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    await screen.findByTestId('exec-credential-add-team key');
    expect(screen.getByTestId('exec-credential-add-both key')).toBeTruthy();
    expect(screen.queryByTestId('exec-credential-add-kilo login') !== null).toBe(extraHarnesses);
    // 이미 넣은 줄은 스위치와 상관없이 남는다.
    expect(screen.getByTestId('exec-credential-remove-kept')).toBeTruthy();
    useActiveStore.getState().reset();
  });

  it('H7 — 옛 서버(lineHarness 없음)는 하네스 칩 없이 지금처럼 흐린다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('router key', 'key', { harnesses: ['codex'] }), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    await screen.findByTestId('exec-credential-router key');
    expect(screen.getByTestId('exec-credential-router key').getAttribute('data-dim')).toBe('true');
  });

  it('줄 상태 답이 오면 줄마다 기기 칩·못 쓰는 까닭·고정 스레드 수를 그린다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('team key', 'key'), cred('pool a', 'pool', { operatorId: 'op-1' }), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({
        configured: true,
        credentials: [cred('team key', 'key', { position: 0 }), cred('pool a', 'pool', { operatorId: 'op-1', position: 1 })],
      })),
      operators: vi.fn(async () => [
        { id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: true },
        { id: 'op-2', name: 'linux-b', label: null, ownerAccountId: 'u2', online: true },
      ] as unknown as OperatorView[]),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: true, limits: true,
        lines: [
          { id: 'team key', kind: 'key', position: 0, isDefault: true, humanPins: 2, grant: { scope: 'none', suspendReason: null },
            devices: [{ operatorId: 'op-1', usable: false, why: 'not_granted' }, { operatorId: 'op-2', usable: false, why: 'not_granted' }] },
          { id: 'pool a', kind: 'pool', position: 1, isDefault: false, humanPins: 0,
            devices: [{ operatorId: 'op-1', usable: true }, { operatorId: 'op-2', usable: false, why: 'other_device' }] },
        ],
        devices: [],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    const pool = await screen.findByTestId('exec-credential-devices-pool a');
    expect(api.agentExecLines).toHaveBeenCalledWith('a1');
    const chips = [...pool.querySelectorAll('[data-usable]')];
    expect(chips.map((c) => c.getAttribute('data-usable'))).toEqual(['true', 'false']);
    expect(chips[0]!.textContent).toContain('mac-a');
    // 못 쓰는 기기의 까닭은 코드가 아니라 문구다.
    expect(chips[1]!.getAttribute('title')).toBe('linux-b에서 못 쓴다 — 다른 기기의 연결이다');
    // 한 기기에서라도 쓸 수 있으면 까닭 줄은 서지 않는다.
    expect(screen.queryByTestId('exec-credential-why-pool a')).toBeNull();
    expect(screen.queryByTestId('exec-credential-pins-pool a')).toBeNull();
    // 어느 기기에서도 못 쓰는 줄은 까닭을 줄로 적는다.
    expect(screen.getByTestId('exec-credential-why-team key').textContent).toBe('키가 이 에이전트에게 주어지지 않았다');
    expect(screen.getByTestId('exec-credential-pins-team key').textContent).toBe('스레드 2곳에서 선호');
    // 모든 기기에서 부여가 없는 줄은 상태 배지가 「비밀 부여 없음」이다. 「지금 씀」은 어디에도 없다(P4).
    expect(screen.getByTestId('exec-credential-state-team key').getAttribute('data-state')).toBe('noGrant');
    expect(screen.getByTestId('exec-credential-state-team key').textContent).toBe('비밀 부여 없음');
    expect(screen.getByTestId('exec-credential-state-pool a').textContent).toBe('쓸 수 있음');
    expect(screen.queryByText('지금 씀')).toBeNull();
  });

  it('한도 표지(RT9): 한도에 걸린 줄에 「한도를 다 씀 · hh:mm에 다시 써 봄」를 달고, 남의 기기 풀 줄·지난 표지는 그리지 않는다', async () => {
    const soon = new Date(Date.now() + 60 * 60 * 1000);
    const until = soon.toISOString();
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('pool mine', 'pool', { operatorId: 'op-1' }), cred('pool theirs', 'pool', { operatorId: 'op-2' }), cred('team key', 'key'), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({
        configured: true,
        credentials: [
          cred('pool mine', 'pool', { operatorId: 'op-1', position: 0 }), cred('pool theirs', 'pool', { operatorId: 'op-2', position: 1 }),
          cred('team key', 'key', { position: 2 }), { ...LOCAL, position: 3 },
        ],
      })),
      operators: vi.fn(async () => [
        { id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: true },
        { id: 'op-2', name: 'linux-b', label: null, ownerAccountId: 'u2', online: true },
      ] as unknown as OperatorView[]),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: true, limits: true,
        lines: [
          { id: 'pool mine', kind: 'pool', position: 0, isDefault: true, humanPins: 0, limit: { reason: 'quota', until },
            devices: [{ operatorId: 'op-1', usable: true }, { operatorId: 'op-2', usable: false, why: 'other_device' }] },
          // 그 기기 주인이 넣지 않은 풀 줄 — 서버는 표지를 싣지만 화면은 한도 시각을 내지 않는다.
          { id: 'pool theirs', kind: 'pool', position: 1, isDefault: false, humanPins: 0, limit: { reason: 'quota', until },
            devices: [{ operatorId: 'op-1', usable: false, why: 'other_device' }, { operatorId: 'op-2', usable: false, why: 'not_owner_added' }] },
          { id: 'team key', kind: 'key', position: 2, isDefault: false, humanPins: 0, limit: { reason: 'key_cap', until },
            devices: [{ operatorId: 'op-1', usable: true }, { operatorId: 'op-2', usable: true }] },
          // 이미 풀린 표지(화면이 열려 있는 사이 지남).
          { id: 'local-1', kind: 'local', position: 3, isDefault: false, humanPins: 0, limit: { reason: 'quota', until: '2020-01-01T00:00:00.000Z' },
            devices: [{ operatorId: 'op-1', usable: true }, { operatorId: 'op-2', usable: true }] },
        ],
        devices: [],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    const mark = await screen.findByTestId('exec-credential-state-pool mine');
    expect(mark.getAttribute('data-state')).toBe('limit');
    const hhmm = soon.toLocaleTimeString('ko', { hour: '2-digit', minute: '2-digit', hour12: false });
    const text = limitUntilText(soon, Date.now(), 'ko');
    expect(mark.textContent).toBe(`한도를 다 씀 · ${text}에 다시 써 봄`);
    expect(text).toContain(hhmm);
    expect(screen.getByTestId('exec-credential-state-team key').textContent).toBe(`하루 한도를 다 씀 · ${text}에 풀림`);
    // 남의 기기 풀 줄은 한도 시각을 내지 않는다 — 어느 기기에서도 못 쓰는 줄로만 보인다. 지난 표지는 그리지 않는다.
    expect(screen.getByTestId('exec-credential-state-pool theirs').getAttribute('data-state')).toBe('unusable');
    expect(screen.getByTestId('exec-credential-state-pool theirs').textContent).not.toContain('한도');
    expect(screen.getByTestId('exec-credential-state-local-1').getAttribute('data-state')).toBe('ok');
  });

  it('limitMark·limitUntilText: 모르는 까닭은 뭉뚱그리고, 날이 다르면 날짜를 붙인다', () => {
    const now = new Date(2026, 11, 6, 18, 0).getTime();
    const line = (over: Partial<ExecLinesView['lines'][number]>): ExecLinesView['lines'][number] => ({
      id: 'x', kind: 'local', position: 0, isDefault: true, humanPins: 0, devices: [], ...over,
    });
    const until = new Date(2026, 11, 6, 23, 0).toISOString();
    expect(limitMark(line({}), now)).toBeNull();
    expect(limitMark(undefined, now)).toBeNull();
    expect(limitMark(line({ limit: { reason: 'quota', until } }), now)?.reason).toBe('quota');
    expect(limitMark(line({ limit: { reason: 'something_new', until } }), now)?.reason).toBe('other');
    expect(limitMark(line({ limit: { reason: 'quota', until: 'not a time' } }), now)).toBeNull();
    // 풀 줄은 어느 기기에서든 쓸 수 있을 때만(= 그 기기 주인이 넣은 줄).
    expect(limitMark(line({ kind: 'pool', limit: { reason: 'quota', until }, devices: [{ operatorId: 'o', usable: false, why: 'device_unusable' }] }), now)).toBeNull();
    expect(limitMark(line({ kind: 'pool', limit: { reason: 'quota', until }, devices: [{ operatorId: 'o', usable: true }] }), now)).not.toBeNull();
    expect(limitUntilText(new Date(2026, 11, 6, 23, 0), now, 'en')).toBe('23:00');
    const later = limitUntilText(new Date(2026, 11, 9, 9, 5), now, 'en');
    expect(later).toBe('12/9 09:05');
    // 구독 풀 칩(`clock`)과 같은 꼴이다 — ko 에서도 「12. 09.」가 아니라 「12/9」.
    expect(limitUntilText(new Date(2026, 11, 7, 0, 5), now, 'ko')).toBe('12/7 00:05');
  });

  it('대표 까닭은 「다른 기기의 풀」이 아닌 첫 까닭이고, 하네스 불일치는 두 번 적지 않는다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('pool a', 'pool', { operatorId: 'op-1' }), cred('codex key', 'key', { harnesses: ['codex'] }), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({
        configured: true,
        credentials: [cred('pool a', 'pool', { operatorId: 'op-1', position: 0 }), cred('codex key', 'key', { harnesses: ['codex'], position: 1 })],
      })),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: true,
        lines: [
          { id: 'pool a', kind: 'pool', position: 0, isDefault: true, humanPins: 0,
            devices: [{ operatorId: 'op-2', usable: false, why: 'other_device' }, { operatorId: 'op-1', usable: false, why: 'device_not_allowed' }] },
          { id: 'codex key', kind: 'key', position: 1, isDefault: false, humanPins: 0,
            devices: [{ operatorId: 'op-1', usable: false, why: 'harness_mismatch' }] },
        ],
        devices: [],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    const why = await screen.findByTestId('exec-credential-why-pool a');
    expect(why.textContent).toBe(translator('ko')('execCred.why.deviceNotAllowed'));
    expect(screen.getByTestId('exec-credential-devices-codex key')).toBeTruthy();
    expect(screen.queryByTestId('exec-credential-why-codex key')).toBeNull();
  });

  it('줄 상태를 못 읽으면(옛 서버·실패) 기기 칸만 빠지고 목록은 그대로 선다', async () => {
    for (const lines of [vi.fn(async () => null), vi.fn(async () => { throw new ApiError(403, 'forbidden', 'HTTP 403'); })]) {
      const api = fakeApi({
        execCredentials: vi.fn(async () => [cred('team key', 'key'), LOCAL]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [cred('team key', 'key', { position: 0 })] })),
        agentExecLines: lines,
      });
      setController(new Controller(api));
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
      await screen.findByTestId('exec-credentials-order');
      expect(lines).toHaveBeenCalled();
      expect(screen.queryByTestId('exec-credentials-error')).toBeNull();
      expect(screen.queryByTestId('exec-credential-devices-team key')).toBeNull();
      cleanup();
    }
  });

  it('설정했는데 비었으면 막힘이고, 한 버튼이 로컬을 체크하고 기본으로 둔다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [] })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="codex" canEdit />);
    await screen.findByTestId('exec-credentials-blocked');
    fireEvent.click(screen.getByTestId('exec-credentials-run-local'));
    await waitFor(() => expect(api.setAgentExecCredentialDefault).toHaveBeenCalledWith('a1', 'local-1'));
    expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'local-1');
  });

  it('옛 서버(길 없음)면 못 불렀다고만 적는다', async () => {
    setController(new Controller(fakeApi()));
    render(<AgentExecCredentials agentId="a1" harness="codex" canEdit />);
    await screen.findByTestId('exec-credentials-error');
  });

  describe('2안 — 순서 있는 한 목록(s363 R5)', () => {
    const K1 = cred('k1', 'key', { name: 'team key' });
    const P1 = cred('p1', 'pool', { name: 'work' });
    const DEAD = cred('k2', 'key', { name: 'old key', usable: false });
    const setup = (allowed: ExecCredentialRow[], over: Record<string, unknown> = {}, laneActive = false) => {
      const api = fakeApi({
        execCredentials: vi.fn(async () => [K1, DEAD, P1, LOCAL]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: allowed })),
        setAgentExecCredentialOrder: vi.fn(async () => undefined),
        ...over,
      } as never);
      setController(new Controller(api));
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit laneActive={laneActive} />);
      return api;
    };
    const order = () => Array.from(screen.getByTestId('exec-credentials-order').children).map((el) => el.getAttribute('data-testid'));

    it('기기 API 키 설정이 남아 있고 1번이 로컬 줄이면 1번은 기본만이고 지금 씀·강조는 세우지 않는다(띠가 단다)', async () => {
      setup([{ ...K1, position: 1, isDefault: false }, { ...LOCAL, position: 0, isDefault: true }], {}, true);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByText('지금 씀')).toBeNull();
      expect(screen.queryByTestId('exec-credential-default-badge')).toBeNull();
      expect(screen.queryByText('지금 씀')).toBeNull();
    });

    it('기기 API 키 설정이 남아 있어도 1번이 풀 줄·키 줄이면 목록이 평소대로 그린다 — 「지금 씀」은 없다(P4)', async () => {
      setup([{ ...K1, position: 1, isDefault: false }, { ...P1, position: 0, isDefault: true }], {}, true);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByText('지금 씀')).toBeNull();
      expect(screen.queryByText('지금 씀')).toBeNull();
    });

    it('1번 줄이 못 쓰이면 목록 위에 경고 한 줄 — 쓸 수 있는 1번에는 없고, 기기 설정이 남아 있어도 선다(대신 돌지 않는다)', async () => {
      setup([{ ...DEAD, position: 0, isDefault: true }, { ...P1, position: 1 }]);
      expect((await screen.findByTestId('exec-credentials-head-down')).textContent).toContain('old key');
      cleanup();
      setup([{ ...P1, position: 0, isDefault: true }, { ...DEAD, position: 1 }]);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credentials-head-down')).toBeNull();
      cleanup();
      setup([{ ...DEAD, position: 0, isDefault: true }, { ...P1, position: 1 }], {}, true);
      const warn = await screen.findByTestId('exec-credentials-head-down');
      // 탭을 열 때마다 그려지는 고정 안내다 — 스크린리더가 끼어들지 않게 role 을 달지 않는다(designer n1).
      expect(warn.getAttribute('role')).toBeNull();
    });

    it('지금 쓰이는 줄의 종류를 알린다 — 키 줄이 1번이고 stdio MCP 가 붙어 있으면 목록에 경고', async () => {
      const mount = (allowed: ExecCredentialRow[], laneActive = false) => {
        const onHead = vi.fn();
        setController(new Controller(fakeApi({
          execCredentials: vi.fn(async () => [K1, DEAD, P1, LOCAL]),
          agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: allowed })),
        } as never)));
        render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit laneActive={laneActive} onHead={onHead} stdioServers={['files']} />);
        return onHead;
      };
      const keyFirst = mount([{ ...K1, position: 0, isDefault: true }, { ...P1, position: 1 }]);
      expect((await screen.findByTestId('exec-credentials-stdio-warn')).textContent).toContain('files');
      await waitFor(() => expect(keyFirst).toHaveBeenLastCalledWith('key', 'idle'));
      expect(screen.getByTestId('exec-credentials-stdio-warn').getAttribute('role')).toBeNull();
      cleanup();
      // 풀 줄이 1번이면 키는 안 쓰인다 — 경고 없음.
      const poolFirst = mount([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }]);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credentials-stdio-warn')).toBeNull();
      await waitFor(() => expect(poolFirst).toHaveBeenLastCalledWith('pool', 'idle'));
      cleanup();
      // 못 쓰는 키 줄이 1번이면 쓰이는 줄이 없다.
      const dead = mount([{ ...DEAD, position: 0, isDefault: true }, { ...P1, position: 1 }]);
      await screen.findByTestId('exec-credentials-order');
      await waitFor(() => expect(dead).toHaveBeenLastCalledWith(null, 'idle'));
      cleanup();
      // 기기 설정이 남아 있어도 1번이 키 줄이면 그 키 줄로 돈다 — 목록이 경고한다(띠는 안 쓰이는 설정이라 경고하지 않는다).
      mount([{ ...K1, position: 0, isDefault: true }], true);
      expect(await screen.findByTestId('exec-credentials-stdio-warn')).toBeTruthy();
      cleanup();
      // 1번이 로컬 줄이면 로컬로 돈다고 알린다 — 기기 설정이 있으면 띠가 경고하고 목록에는 안 선다.
      const localFirst = mount([{ ...LOCAL, position: 0, isDefault: true }, { ...K1, position: 1 }], true);
      await screen.findByTestId('exec-credentials-order');
      await waitFor(() => expect(localFirst).toHaveBeenLastCalledWith('local', 'runs'));
      cleanup();
      // 로컬 줄이 2번 이하여도 목록에 있으면 그 줄을 쓰던 스레드가 남는다 — `pinned` 로 알린다(띠가 경고를 잇는다).
      const localLater = mount([{ ...P1, position: 0, isDefault: true }, { ...LOCAL, position: 1 }], true);
      await screen.findByTestId('exec-credentials-order');
      await waitFor(() => expect(localLater).toHaveBeenLastCalledWith('pool', 'pinned'));
      expect(screen.queryByTestId('exec-credentials-stdio-warn')).toBeNull();
    });

    it('position 순서로 그린다, 「지금 씀」·Default 라디오는 없다(P4)', async () => {
      setup([{ ...K1, position: 1, isDefault: false }, { ...P1, position: 0, isDefault: true }]);
      await screen.findByTestId('exec-credentials-order');
      expect(order()).toEqual(['exec-credential-p1', 'exec-credential-k1']);
      expect(screen.queryByText('지금 씀')).toBeNull();
      expect(screen.queryByText('지금 씀')).toBeNull();
      // 「지금 씀」은 알약 하나로만 — 줄 바탕을 주황으로 채우지 않는다(designer s415 A).
      expect(screen.getByTestId('exec-credential-p1').className).not.toContain('bg-accent-surface');
      expect(screen.getByTestId('exec-credential-p1').textContent).not.toContain('지금 씀');
      expect(screen.queryByTestId('exec-credential-default-badge')).toBeNull();
      expect(screen.queryByRole('radio')).toBeNull();
      // 목록에 넣은 줄은 아래 「더할 수 있는 자격」에 다시 나오지 않는다.
      expect(screen.getAllByTestId('exec-credential-p1')).toHaveLength(1);
      expect(screen.getByTestId('exec-credential-add-local-1')).toBeTruthy();
    });

    it('↓ 는 줄 전부를 새 순서로 보낸다, 맨 위 ↑·맨 아래 ↓ 는 꺼져 있다', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }]);
      const down = await screen.findByTestId('exec-credential-down-p1');
      expect((screen.getByTestId('exec-credential-up-p1') as HTMLButtonElement).disabled).toBe(true);
      expect((screen.getByTestId('exec-credential-down-k1') as HTMLButtonElement).disabled).toBe(true);
      fireEvent.click(down);
      await waitFor(() => expect(api.setAgentExecCredentialOrder).toHaveBeenCalledWith('a1', ['k1', 'p1']));
    });

    it('못 쓰는 1번 줄은 「쓸 수 없음」으로 남고 뺄 수 있다', async () => {
      const api = setup([{ ...DEAD, position: 0, isDefault: true }, { ...P1, position: 1 }]);
      const row = await screen.findByTestId('exec-credential-k2');
      expect(screen.queryByText('지금 씀')).toBeNull();
      expect(row.textContent).toContain('쓸 수 없음');
      expect(screen.queryByText('지금 씀')).toBeNull();
      fireEvent.click(screen.getByTestId('exec-credential-remove-k2'));
      await waitFor(() => expect(api.disallowAgentExecCredential).toHaveBeenCalledWith('a1', 'k2'));
    });

    it('옛 서버(position 없음)면 순서 길을 부르지 않는다 — 기본 줄이 맨 앞, 「맨 위로」는 기본 정하기다', async () => {
      const api = setup([{ ...K1, isDefault: false }, { ...P1, isDefault: true }]);
      await screen.findByTestId('exec-credentials-order');
      expect(order()).toEqual(['exec-credential-p1', 'exec-credential-k1']);
      expect(screen.queryByTestId('exec-credential-up-k1')).toBeNull();
      fireEvent.click(screen.getByTestId('exec-credential-top-k1'));
      await waitFor(() => expect(api.setAgentExecCredentialDefault).toHaveBeenCalledWith('a1', 'k1'));
      expect(api.setAgentExecCredentialOrder).not.toHaveBeenCalled();
    });

    it('옛 서버에서 기본이 없는 목록이면 첫 줄에 「기본」·「지금 씀」을 붙이지 않는다(R6)', async () => {
      setup([{ ...K1, isDefault: false }, { ...P1, isDefault: false }]);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credential-default-badge')).toBeNull();
      expect(screen.queryByText('지금 씀')).toBeNull();
      // 기본이 없으니 두 줄 모두 「맨 위로」(= 기본 정하기)가 선다.
      expect(screen.getByTestId('exec-credential-top-k1')).toBeTruthy();
      expect(screen.getByTestId('exec-credential-top-p1')).toBeTruthy();
    });

    it('순서 저장이 400 이면 「목록이 바뀌었다」고 적고 다시 읽는다, 그 밖의 실패는 소유자 문구다(R6)', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }], {
        setAgentExecCredentialOrder: vi.fn(async () => { throw new ApiError(400, 'bad_order', 'bad_order'); }),
      });
      fireEvent.click(await screen.findByTestId('exec-credential-down-p1'));
      await screen.findByTestId('exec-credentials-stale');
      expect(screen.queryByTestId('exec-credentials-save-failed')).toBeNull();
      expect((api.agentExecCredentials as ReturnType<typeof vi.fn>).mock.calls.length).toBeGreaterThanOrEqual(2);
      fireEvent.click(screen.getByTestId('exec-credential-remove-k1'));
      await waitFor(() => expect(api.disallowAgentExecCredential).toHaveBeenCalled());
    });

    it('단계 그룹(P4): 단계가 위에서부터 그룹으로 쌓이고, 머리에는 이름·줄 수만 — 기기·「지금 씀」은 없다', async () => {
      setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }, { ...LOCAL, position: 2 }], {
        agentExecCredentialTierGroups: vi.fn(async () => [['p1', 'k1'], ['local-1']]),
      });
      const box = await screen.findByTestId('exec-credentials-tiers');
      expect(screen.queryByTestId('exec-credentials-order')).toBeNull();
      const tiers = Array.from(box.querySelectorAll('[data-testid^="exec-tier-"][role="group"]'));
      expect(tiers.map((el) => el.getAttribute('aria-label'))).toEqual(['1단계', '2단계']);
      expect(screen.getByTestId('exec-tier-count-1').textContent).toBe('연결 2개');
      expect(screen.getByTestId('exec-tier-1').querySelector('[data-testid="exec-credential-k1"]')).toBeTruthy();
      expect(screen.getByTestId('exec-tier-2').querySelector('[data-testid="exec-credential-local-1"]')).toBeTruthy();
      // 단계 설명이 목록 설명을 대신한다 — 「1번이 기본」은 단계 그룹에서 맞지 않는 말이다.
      expect(screen.getByText(/다음 단계는 앞 단계 연결이 모두/)).toBeTruthy();
      expect(screen.queryByText(/1번이 기본이다/)).toBeNull();
      expect(screen.queryByText('지금 씀')).toBeNull();
      // 그룹 안 순서는 없다 — 줄 번호·↑↓ 대신 「옮기기」다.
      expect(screen.queryByTestId('exec-credential-up-k1')).toBeNull();
      expect((screen.getByTestId('exec-tier-up-1') as HTMLButtonElement).disabled).toBe(true);
      expect((screen.getByTestId('exec-tier-down-2') as HTMLButtonElement).disabled).toBe(true);
    });

    it('단계 그룹(P4): 줄을 다른 단계·새 단계로 옮기면 그룹 전부를 보낸다, 비게 된 단계는 빠진다(D2)', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }, { ...LOCAL, position: 2 }], {
        agentExecCredentialTierGroups: vi.fn(async () => [['p1', 'k1'], ['local-1']]),
        setAgentExecCredentialTierGroups: vi.fn(async () => undefined),
      });
      const sel = await screen.findByTestId('exec-credential-move-local-1') as HTMLSelectElement;
      fireEvent.change(sel, { target: { value: '0' } });
      await waitFor(() => expect(api.setAgentExecCredentialTierGroups).toHaveBeenCalledWith('a1', [['p1', 'k1', 'local-1']]));
      fireEvent.change(screen.getByTestId('exec-credential-move-k1'), { target: { value: '2' } });
      await waitFor(() => expect(api.setAgentExecCredentialTierGroups).toHaveBeenLastCalledWith('a1', [['p1'], ['local-1'], ['k1']]));
    });

    it('단계 그룹(P4): 단계 ↑·위 단계와 합치기, 새 빈 단계는 화면에만 있고 지울 수 있다', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }, { ...LOCAL, position: 2 }], {
        agentExecCredentialTierGroups: vi.fn(async () => [['p1'], ['k1'], ['local-1']]),
        setAgentExecCredentialTierGroups: vi.fn(async () => undefined),
      });
      fireEvent.click(await screen.findByTestId('exec-tier-up-3'));
      await waitFor(() => expect(api.setAgentExecCredentialTierGroups).toHaveBeenCalledWith('a1', [['p1'], ['local-1'], ['k1']]));
      fireEvent.click(await screen.findByTestId('exec-tier-menu-2'));
      fireEvent.click(screen.getByRole('menuitem', { name: '위 단계와 합치기' }));
      await waitFor(() => expect(api.setAgentExecCredentialTierGroups).toHaveBeenLastCalledWith('a1', [['p1', 'k1'], ['local-1']]));
      const calls = (api.setAgentExecCredentialTierGroups as ReturnType<typeof vi.fn>).mock.calls.length;
      fireEvent.click(screen.getByTestId('exec-tier-new'));
      const empty = await screen.findByTestId('exec-tier-4');
      expect(empty.getAttribute('data-empty')).toBe('true');
      expect(screen.getByTestId('exec-tier-count-4').textContent).toBe('비어 있음');
      // 「옮기기」에 빈 단계도 서고, 빈 단계를 더하는 것만으로는 저장하지 않는다.
      expect(Array.from((screen.getByTestId('exec-credential-move-p1') as HTMLSelectElement).options).map((o) => o.textContent))
        .toEqual(['옮기기', '1단계', '2단계', '3단계', '4단계', '새 단계']);
      expect((api.setAgentExecCredentialTierGroups as ReturnType<typeof vi.fn>).mock.calls.length).toBe(calls);
      fireEvent.click(screen.getByTestId('exec-tier-menu-4'));
      fireEvent.click(screen.getByRole('menuitem', { name: '빈 단계 지우기' }));
      await waitFor(() => expect(screen.queryByTestId('exec-tier-4')).toBeNull());
    });

    it('단계 그룹(P4): ⋯ 메뉴는 Menu 프리미티브 — Esc·밖 누름으로 닫히고 1단계의 「합치기」는 못 누른다', async () => {
      setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }], {
        agentExecCredentialTierGroups: vi.fn(async () => [['p1'], ['k1']]),
        setAgentExecCredentialTierGroups: vi.fn(async () => undefined),
      });
      const trigger = await screen.findByTestId('exec-tier-menu-1');
      fireEvent.click(trigger);
      expect(trigger.getAttribute('aria-expanded')).toBe('true');
      const item = screen.getByRole('menuitem', { name: '위 단계와 합치기' }) as HTMLButtonElement;
      expect(item.disabled).toBe(true);
      fireEvent.keyDown(screen.getByRole('menu'), { key: 'Escape' });
      expect(screen.queryByRole('menu')).toBeNull();
      expect(document.activeElement).toBe(trigger);
      fireEvent.click(trigger);
      fireEvent.mouseDown(document.body);
      expect(screen.queryByRole('menu')).toBeNull();
    });

    it('단계 그룹(P4): 400 이면 「목록이 바뀌었다」고 적는다', async () => {
      setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }], {
        agentExecCredentialTierGroups: vi.fn(async () => [['p1'], ['k1']]),
        setAgentExecCredentialTierGroups: vi.fn(async () => { throw new ApiError(400, 'invalid_request', 'groups: invalid'); }),
      });
      fireEvent.change(await screen.findByTestId('exec-credential-move-k1'), { target: { value: '0' } });
      await screen.findByTestId('exec-credentials-stale');
    });

    it('단계 그룹(P4): 끌어다 놓으면 그 단계로 옮긴다', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }], {
        agentExecCredentialTierGroups: vi.fn(async () => [['p1'], ['k1']]),
        setAgentExecCredentialTierGroups: vi.fn(async () => undefined),
      });
      const row = await screen.findByTestId('exec-credential-k1');
      expect(row.getAttribute('draggable')).toBe('true');
      const store = new Map<string, string>();
      const dataTransfer = {
        setData: (k: string, v: string) => store.set(k, v), getData: (k: string) => store.get(k) ?? '',
        get types() { return [...store.keys()]; }, effectAllowed: '', dropEffect: '',
      };
      fireEvent.dragStart(row, { dataTransfer });
      fireEvent.dragOver(screen.getByTestId('exec-tier-1'), { dataTransfer });
      fireEvent.drop(screen.getByTestId('exec-tier-1'), { dataTransfer });
      await waitFor(() => expect(api.setAgentExecCredentialTierGroups).toHaveBeenCalledWith('a1', [['p1', 'k1']]));
    });

    it('단계 그룹 답이 없으면(꺼짐·옛 서버·소유자 아님) 한 목록으로 그린다', async () => {
      setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }]);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credentials-tiers')).toBeNull();
      expect(screen.queryByTestId('exec-credential-move-p1')).toBeNull();
    });

    it('단계 그룹(P4): 고칠 수 없는 사람에게는 그룹만 읽기로 — 옮기기·단계 단추·끌기가 없다', async () => {
      const api = fakeApi({
        execCredentials: vi.fn(async () => [K1, P1, LOCAL]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [{ ...P1, position: 0, isDefault: true }, { ...LOCAL, position: 1 }] })),
        agentExecCredentialTierGroups: vi.fn(async () => [['p1'], ['local-1']]),
      } as never);
      setController(new Controller(api));
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit={false} />);
      await screen.findByTestId('exec-tier-2');
      expect(screen.queryByRole('combobox')).toBeNull();
      expect(screen.queryByTestId('exec-tier-up-1')).toBeNull();
      expect(screen.queryByTestId('exec-tier-new')).toBeNull();
      expect(screen.getByTestId('exec-credential-p1').getAttribute('draggable')).toBeNull();
    });

    it('옛 로컬 줄: 기기 로그인 줄(C4)이 보이면 「예전 방식」 표지를 달고, 기기 로그인 줄은 제 이름·하네스로 그린다', async () => {
      const LOGIN = cred('login-1', 'local', { name: 'codex login a1b2c3', harnesses: ['codex'] });
      const api = fakeApi({
        execCredentials: vi.fn(async () => [K1, LOCAL, LOGIN]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [{ ...LOCAL, position: 0, isDefault: true }] })),
      } as never);
      setController(new Controller(api));
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
      const legacy = await screen.findAllByTestId('exec-credential-legacy-local-1');
      expect(legacy[0]!.textContent).toBe('예전 방식');
      expect(screen.getByTestId('exec-credential-login-1').textContent).toContain('codex login a1b2c3');
      expect(screen.getByTestId('exec-credential-device-login-login-1').textContent).toBe('ChatGPT 기기 로그인');
      expect(screen.queryByTestId('exec-credential-legacy-login-1')).toBeNull();
      cleanup();
      // 기기 로그인 줄이 없으면 「옛」 이라 부를 까닭이 없다.
      setController(new Controller(fakeApi({
        execCredentials: vi.fn(async () => [K1, LOCAL]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [{ ...LOCAL, position: 0, isDefault: true }] })),
      } as never)));
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credential-legacy-local-1')).toBeNull();
    });

    it('단계 그룹 셈: 답에 없는 줄은 맨 뒤 새 단계 · 옮기기·자리 바꾸기·합치기', () => {
      expect(tierGroupsOf([['a', 'gone'], [], ['b']], ['a', 'b', 'c'])).toEqual([['a'], ['b'], ['c']]);
      expect(moveToTier([['a'], ['b', 'c']], 'a', 1)).toEqual([['b', 'c', 'a']]);
      expect(moveToTier([['a', 'b']], 'b', 5)).toEqual([['a'], ['b']]);
      expect(swapTiers([['a'], ['b']], 0, 1)).toEqual([['b'], ['a']]);
      expect(mergeIntoAbove([['a'], ['b'], ['c']], 2)).toEqual([['a'], ['b', 'c']]);
      expect(mergeIntoAbove([['a'], ['b']], 0)).toEqual([['a'], ['b']]);
      expect(isLegacyLocal(LOCAL)).toBe(true);
      expect(isLegacyLocal(cred('l2', 'local', { harnesses: ['codex'] }))).toBe(false);
    });

    it('rowState: 풀을 가진 기기가 없으면(모두 사라졌어도) 로그인 끊김이 아니라 가진 기기 없음', () => {
      const at = (accounts: number | null, usable: number | null) => ({ operatorId: 'op-1', usable, accounts });
      const pool = (presence: ExecCredentialRow['presence']) => cred('p', 'pool', { presenceDevices: presence!.length, presence });
      expect(rowState(pool([]), undefined, false, true)).toBe('noDevice');
      expect(rowState(pool([at(0, 0)]), undefined, false, true)).toBe('noDevice');
      expect(rowState(pool([at(0, 0), at(2, 2)]), undefined, false, true)).toBe('ok');
      expect(rowState(pool([at(null, null)]), undefined, false, true)).toBe('ok');
    });

    it('rowState: 한도 > 가진 기기 없음 > 부여 없음 > 쓸 수 없음 > 쓸 수 있음', () => {
      const pool = cred('p', 'pool');
      expect(rowState(pool, undefined, true, true)).toBe('limit');
      expect(rowState({ ...pool, presenceDevices: 0 }, undefined, false, true)).toBe('noDevice');
      expect(rowState({ ...pool, presenceDevices: 2 }, undefined, false, true)).toBe('ok');
      const key = cred('k', 'key');
      const st = (why: string[]) => ({ id: 'k', kind: 'key', position: 0, isDefault: true, humanPins: 0, devices: why.map((w, i) => ({ operatorId: `o${i}`, usable: false, why: w })) });
      expect(rowState(key, st(['not_granted', 'other_device']), false, true)).toBe('noGrant');
      expect(rowState(key, st(['not_granted', 'secret_expired']), false, true)).toBe('unusable');
      expect(rowState({ ...key, usable: false }, undefined, false, true)).toBe('unusable');
      expect(rowState(key, undefined, false, false)).toBe('unusable');
    });

    it('안 넣은 줄은 「추가」로 넣는다, 하네스가 안 맞으면 꺼져 있다', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }], {
        execCredentials: vi.fn(async () => [K1, cred('r1', 'key', { harnesses: ['codex'] }), P1, LOCAL]),
      });
      fireEvent.click(await screen.findByTestId('exec-credential-add-k1'));
      await waitFor(() => expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'k1'));
      expect((screen.getByTestId('exec-credential-add-r1') as HTMLButtonElement).disabled).toBe(true);
    });
  });
});

describe('AgentExecCredentials 풀 줄 이름 바꾸기(N14e)', () => {
  const POOL = cred('p1', 'pool', { name: 'claude-code pool a1b2c3', operatorId: 'op-mine', poolName: 'team' });
  const OTHER = cred('p2', 'pool', { name: 'claude-code pool d4e5f6', operatorId: 'op-other', poolName: 'lab' });
  const op = (id: string, ownerAccountId: string) => ({ id, ownerAccountId, name: id, createdAt: '', lastSeenAt: null, revokedAt: null, online: true });
  beforeEach(() => useActiveStore.getState().set({ me: { id: 'me' } as never }));
  afterEach(() => useActiveStore.getState().set({ me: null as never }));
  const setup = (over: Record<string, unknown> = {}) => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [POOL, OTHER, LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
      operators: vi.fn(async () => [op('op-mine', 'me'), op('op-other', 'admin-sees-it')]),
      ...over,
    } as never);
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit={false} />);
    return api;
  };

  it('연필은 내가 주인인 오퍼레이터의 풀 줄에만 선다 — poolName 이 보여도(관리자) 남의 것에는 없다', async () => {
    setup();
    await screen.findByTestId('exec-credential-rename-p1');
    expect(screen.queryByTestId('exec-credential-rename-p2')).toBeNull();
  });

  it('Enter 로 저장하고 앞뒤 공백을 깎는다, 안내 문구가 보인다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-credential-rename-p1'));
    const input = screen.getByTestId('exec-credential-rename-input-p1');
    expect(screen.getByText(/채널 멤버에게 보인다/)).toBeTruthy();
    fireEvent.change(input, { target: { value: '  회사 풀 ' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(api.renameExecCredential).toHaveBeenCalledWith('p1', '회사 풀'));
  });

  it('화면이 지은 이름이면 빈칸으로 연다 — 가려지던 풀 이름이 모두에게 보이는 이름에 섞이지 않는다', async () => {
    setup();
    fireEvent.click(await screen.findByTestId('exec-credential-rename-p1'));
    const input = screen.getByTestId('exec-credential-rename-input-p1') as HTMLInputElement;
    expect(input.value).toBe('');
    expect(input.placeholder).not.toBe('');
    cleanup();
    setup({ execCredentials: vi.fn(async () => [{ ...POOL, name: '회사 구독' }, LOCAL]) });
    fireEvent.click(await screen.findByTestId('exec-credential-rename-p1'));
    expect((screen.getByTestId('exec-credential-rename-input-p1') as HTMLInputElement).value).toBe('회사 구독');
  });

  it('Esc·빈 값은 요청 없이 닫는다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-credential-rename-p1'));
    fireEvent.keyDown(screen.getByTestId('exec-credential-rename-input-p1'), { key: 'Escape' });
    fireEvent.click(screen.getByTestId('exec-credential-rename-p1'));
    const input = screen.getByTestId('exec-credential-rename-input-p1');
    fireEvent.change(input, { target: { value: '   ' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(api.renameExecCredential).not.toHaveBeenCalled();
    expect(screen.getByTestId('exec-credential-rename-p1')).toBeTruthy();
  });

  it('409 면 같은 이름이 있다고 알리고 친 글자를 그대로 둔다', async () => {
    setup({ renameExecCredential: vi.fn(async () => { throw new ApiError(409, 'conflict', 'conflict'); }) });
    fireEvent.click(await screen.findByTestId('exec-credential-rename-p1'));
    const input = screen.getByTestId('exec-credential-rename-input-p1') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'dup' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect((await screen.findByTestId('exec-credential-rename-error-p1')).textContent).toContain('같은 이름');
    expect(input.value).toBe('dup');
    // 오류일 때 테두리는 accent 가 아니라 danger 다(s317).
    expect(input.className).toContain('border-danger');
    expect(input.className).not.toContain('border-accent');
  });

  it('오퍼레이터 목록을 못 읽으면 연필만 빠지고 자격 칸은 선다', async () => {
    setup({ operators: vi.fn(async () => { throw new Error('nope'); }) });
    await screen.findByTestId('exec-credential-p1');
    expect(screen.queryByTestId('exec-credential-rename-p1')).toBeNull();
  });
});


describe('ThreadCredentialChips', () => {
  it('허용된 줄만 고르개에 서고, 고르면 PUT 한다', async () => {
    const api = fakeApi({
      threadAgentCredentials: vi.fn(async () => []),
      threadAgentCredentialOptions: vi.fn(async () => [{ id: 'k1', name: 'team key', kind: 'key', isDefault: true }]),
    });
    setController(new Controller(api));
    render(<Chips agents={[{ id: 'a1', handle: 'helper' }]} />);
    fireEvent.click(await screen.findByTestId('thread-credential-chip-a1'));
    fireEvent.click(await screen.findByRole('radio'));
    fireEvent.click(screen.getByText('적용'));
    await waitFor(() => expect(api.setThreadAgentCredential).toHaveBeenCalledWith('c1', 'r1', 'a1', 'k1'));
    // 바꾼 뒤 다시 읽는다 — 고정 표지가 바로 선다.
    await waitFor(() => expect(api.threadAgentCredentials).toHaveBeenCalledTimes(2));
  });

  it('고르개는 Esc 와 바깥 누르기로 닫히고, Esc 면 칩으로 초점이 돌아온다', async () => {
    const api = fakeApi({
      threadAgentCredentials: vi.fn(async () => []),
      threadAgentCredentialOptions: vi.fn(async () => [{ id: 'k1', name: 'team key', kind: 'key', isDefault: true }]),
    });
    setController(new Controller(api));
    render(<Chips agents={[{ id: 'a1', handle: 'helper' }]} />);
    const chip = await screen.findByTestId('thread-credential-chip-a1');
    fireEvent.click(chip);
    fireEvent.keyDown(await screen.findByTestId('thread-credential-picker-a1'), { key: 'Escape' });
    expect(screen.queryByTestId('thread-credential-picker-a1')).toBeNull();
    expect(document.activeElement).toBe(chip);
    fireEvent.click(chip);
    const picker = await screen.findByTestId('thread-credential-picker-a1');
    fireEvent.mouseDown(picker);
    expect(screen.queryByTestId('thread-credential-picker-a1')).not.toBeNull();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByTestId('thread-credential-picker-a1')).toBeNull();
    expect(api.setThreadAgentCredential).not.toHaveBeenCalled();
  });

  it('읽지 못하면(옛 서버) 아무것도 그리지 않는다', async () => {
    const api = fakeApi();
    setController(new Controller(api));
    const { container } = render(<Chips agents={[{ id: 'a1', handle: 'helper' }]} />);
    await waitFor(() => expect(api.threadAgentCredentials).toHaveBeenCalled());
    expect(container.textContent).toBe('');
  });
});

describe('system.credFailover', () => {
  const line = (key: string): MessageRow => ({
    kind: 'system', body: 'server body',
    meta: { accountId: 'a1', credFailover: { kind: 'cred.failover', reason: 'quota', agentId: 'a1', from: { name: 'work sub', kind: 'pool' }, to: { name: 'team key', kind: 'key' } },
      i18n: { key, args: { agentId: 'a1', from: 'work sub', to: 'team key' } } },
  } as unknown as MessageRow);
  const accounts = { a1: { handle: 'helper' } };
  it('넘긴 턴을 앱 언어로 적고 기록 줄로 그린다', () => {
    const ko = translator('ko');
    const en = translator('en');
    expect(systemText(line('system.credFailover.quota'), accounts, ko)).toBe('helper: 「work sub」 사용 한도 도달 → 이 턴은 「team key」(으)로 실행');
    expect(systemText(line('system.credFailover.keyCap'), accounts, ko)).toBe('helper: 「work sub」 키 예산 상한 도달 → 이 턴은 「team key」(으)로 실행');
    expect(systemText(line('system.credFailover.quota'), accounts, en)).toBe('helper: “work sub” hit its usage limit → this turn runs on “team key”');
    expect(systemText(line('system.credFailover.keyCap'), accounts, en)).toBe('helper: “work sub” hit its key budget cap → this turn runs on “team key”');
    expect(systemLineShape(line('system.credFailover.quota'))).toBe('record');
  });
});

describe('system.threadCredential', () => {
  const line = (key: string): MessageRow => ({
    kind: 'system', body: 'server body',
    meta: { accountId: 'u1', threadAgentCredential: { agentId: 'a1', credentialId: 'k1', byKind: 'human' },
      i18n: { key, args: { accountId: 'u1', agentId: 'a1', value: 'team key' } } },
  } as unknown as MessageRow);
  const accounts = { u1: { handle: 'mira' }, a1: { handle: 'helper' } };
  it('정함·바꿈을 앱 언어로 적고 기록 줄로 그린다', () => {
    const ko = translator('ko');
    const en = translator('en');
    expect(systemText(line('system.threadCredential.set'), accounts, ko)).toContain('helper 의 연결을 「team key」(으)로 정했다');
    expect(systemText(line('system.threadCredential.changed'), accounts, en)).toContain('changed helper\'s connection');
    expect(systemLineShape(line('system.threadCredential.set'))).toBe('record');
  });
});

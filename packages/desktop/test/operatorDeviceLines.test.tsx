/**
 * 설정 › 오퍼레이터 — 기기별 풀·로그인 줄(P5).
 *
 * 기기 카드 아래에는 **그 기기에 묶인 줄만** 선다: 그 기기의 풀 줄과 로컬 줄. 다른 기기의 줄,
 * 키 줄, 워크스페이스 로컬 줄(기기 없음)은 안 선다. 지우기는 한 번 묻고 서버에 닿은 뒤 다시 읽는다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { OperatorsSettings, deviceLines } from '../src/components/settings/OperatorsSettings';
import type { ExecCredentialRow } from '../src/lib/api';
import { ApiError } from '../src/lib/api';
import { acc } from './helpers/fakeApi';
import { usePrefsStore } from '../src/state/prefsStore';

const op = (id: string, name: string): OperatorView => ({
  id, name, ownerAccountId: 'u1', createdAt: '2026-09-21T00:00:00Z', lastSeenAt: null, revokedAt: null,
  online: false, version: null,
});
const row = (id: string, extra: Partial<ExecCredentialRow>): ExecCredentialRow => ({
  id, name: id, kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, ...extra,
});

const ROWS: ExecCredentialRow[] = [
  row('c-pool-a', { operatorId: 'op-1', poolName: 'main' }),
  row('c-pool-b', { operatorId: 'op-1', poolName: 'work', harnesses: ['codex'] }),
  row('c-pool-other', { operatorId: 'op-2', poolName: 'elsewhere' }),
  row('c-key', { kind: 'key', keyLinkId: 'kl-1', name: 'team key' }),
  row('c-local-tenant', { kind: 'local', name: 'local' }),
];

function fakeController(rows: ExecCredentialRow[]) {
  let current = rows;
  const api = {
    baseUrl: 'https://example.com',
    execCredentials: vi.fn(async () => current),
    deleteExecCredential: vi.fn(async (id: string) => { current = current.filter((r) => r.id !== id); }),
  };
  const c = {
    operators: vi.fn(async () => [op('op-1', 'alpha-box'), op('op-3', 'empty-box')]),
    api,
    operatorCapabilities: vi.fn(async () => Promise.reject(new Error('offline'))),
    operatorRegisterCode: vi.fn(),
    revokeOperator: vi.fn(),
    renameOperator: vi.fn(),
  };
  setController(c as unknown as Controller);
  return c;
}

beforeEach(() => {
  usePrefsStore.getState().setLocale('en');
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'me') });
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('기기별 줄', () => {
  it('deviceLines 는 그 기기의 풀·로컬 줄만 고른다', () => {
    const extra = [...ROWS, row('c-local-dev', { kind: 'local', operatorId: 'op-1' })];
    expect(deviceLines(extra, 'op-1').map((r) => r.id)).toEqual(['c-pool-a', 'c-pool-b', 'c-local-dev']);
    expect(deviceLines(extra, 'op-3')).toEqual([]);
  });

  it('그 기기의 풀 줄만 보이고, 없는 기기는 빈 줄을 보인다', async () => {
    fakeController(ROWS);
    render(<OperatorsSettings />);
    const box = await screen.findByTestId('operator-lines-op-1');
    expect(within(box).getByText('claude-code · main')).toBeTruthy();
    expect(within(box).getByText('codex · work')).toBeTruthy();
    expect(within(box).queryByText(/elsewhere/)).toBeNull();
    expect(within(box).queryByText(/team key/)).toBeNull();
    expect(within(box).queryByTestId('operator-line-c-local-tenant')).toBeNull();
    // 풀 만드는 법은 카드 안이 아니라 목록 아래 한 번만 선다.
    expect(within(box).queryByText(/account login/)).toBeNull();
    // 다른 기기의 PATH 에 깔린 이름(`harkroom-operator`)과 지금 서버 주소가 든 명령 — 복붙하면 바로 된다.
    expect(screen.getAllByText('harkroom-operator account login <pool> <account> --base-url https://example.com')).toHaveLength(1);
    expect(screen.getByTestId('operator-lines-hint-command').textContent).not.toMatch(/operator-rs/);
    expect(screen.getByTestId('operator-lines-hint')).toBeTruthy();
    expect(screen.getByTestId('operator-lines-empty-op-3').textContent).toBe('No pools reported by this device');
  });

  it('서버가 꺼 둔 하네스의 줄은 안 서고, 켜 두면 선다', async () => {
    const rows = [...ROWS, row('c-off', { kind: 'local', operatorId: 'op-1', harnesses: ['opencode'] })];
    fakeController(rows);
    render(<OperatorsSettings />);
    expect(await screen.findByTestId('operator-line-c-pool-a')).toBeTruthy();
    expect(screen.queryByTestId('operator-line-c-off')).toBeNull();
    cleanup();
    useAppStore.getState().set({ serverVersion: { ...useAppStore.getState().serverVersion, extraHarnesses: true } as never });
    fakeController(rows);
    render(<OperatorsSettings />);
    expect(await screen.findByTestId('operator-line-c-off')).toBeTruthy();
  });

  it('기기 로컬 줄은 보이되 삭제 단추는 없다(서버는 풀 줄만 지운다)', async () => {
    fakeController([...ROWS, row('c-local-dev', { kind: 'local', operatorId: 'op-1', harnesses: ['claude-code'] })]);
    render(<OperatorsSettings />);
    const li = await screen.findByTestId('operator-line-c-local-dev');
    expect(within(li).queryByRole('button')).toBeNull();
    expect(within(await screen.findByTestId('operator-line-c-pool-a')).getByRole('button')).toBeTruthy();
  });

  it('줄 툴팁은 화면 글과 같다(내부 name 을 보이지 않는다)', async () => {
    fakeController([...ROWS, row('c-local-dev', { kind: 'local', operatorId: 'op-1', harnesses: ['claude-code'], name: 'local:op-1:claude-code' })]);
    render(<OperatorsSettings />);
    const li = await screen.findByTestId('operator-line-c-local-dev');
    const label = within(li).getByText('Local · claude-code');
    expect(label.getAttribute('title')).toBe('Local · claude-code');
  });

  it('이 머신 안내는 이동할 곳이 있을 때만 단추다', async () => {
    fakeController(ROWS);
    const onOpenSection = vi.fn();
    render(<OperatorsSettings onOpenSection={onOpenSection} />);
    await screen.findByTestId('operator-lines-hint');
    // 시험 환경은 Tauri 가 아니라 이 머신 표면이 없다 — 글로만 선다.
    expect(screen.queryByTestId('operator-lines-open-accounts')).toBeNull();
    expect(screen.getByText('Settings › Provider accounts')).toBeTruthy();
  });

  it('삭제는 확인을 거쳐 그 id 로 API 에 닿고 다시 읽는다', async () => {
    const c = fakeController(ROWS);
    render(<OperatorsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'Delete line claude-code · main' }));
    expect(c.api.deleteExecCredential).not.toHaveBeenCalled();
    const dialog = await screen.findByRole('dialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Delete' }));
    await waitFor(() => expect(c.api.deleteExecCredential).toHaveBeenCalledWith('c-pool-a'));
    await waitFor(() => expect(screen.queryByTestId('operator-line-c-pool-a')).toBeNull());
    expect(c.api.execCredentials).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId('operator-line-c-pool-b')).toBeTruthy();
  });

  it('서버가 거절하면 그 글을 확인 창에 보인다', async () => {
    const c = fakeController(ROWS);
    c.api.deleteExecCredential.mockRejectedValueOnce(new ApiError(403, 'Not-Owner', 'not the operator owner'));
    render(<OperatorsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'Delete line codex · work' }));
    const dialog = await screen.findByRole('dialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Delete' }));
    await waitFor(() => expect(within(dialog).getByText(/not the operator owner/)).toBeTruthy());
    expect(screen.getByTestId('operator-line-c-pool-b')).toBeTruthy();
  });
});

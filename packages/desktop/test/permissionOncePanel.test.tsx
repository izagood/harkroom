/**
 * 머지 거절에서 온 권한 카드의 [이번 한 번 머지](스레드 1b75d7a0 ③). 판정은 전부 서버다. 여기서 재는 것:
 * `once` 가 있을 때만 서는가 · 소유자에게만 버튼 · 펼친 뒤에만 계정·CI 칸 · ✕ 계정은 못 고름 · byScope ✓ 미리 고름 ·
 * 계정은 비워 두는 것이 기본(오퍼레이터가 고른다) · 다른 기기여도 승인 버튼 · 보내는 것은 계정·CI 완화뿐 · 결정 뒤 한 줄 · cause_not_human 은 7일이 안 풀린다는 안내.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { PermissionOncePanel, readPermissionOnce } from '../src/components/PermissionOncePanel';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';
import { ApiError } from '../src/lib/api';

const ME = 'owner-1';
const HEAD = 'abcdef0123456789abcdef0123456789abcdef01';
const card = (over: Record<string, unknown> = {}, once: Record<string, unknown> | null = {}): MessageRow => ({
  id: 'm1', seq: 1, channelId: 'c1', threadRootId: 't1', authorId: 'agent-1', body: 'card',
  kind: 'user', createdAt: '', editedAt: null, reactions: [], attachments: [],
  meta: {
    kind: 'ask', ask: { options: [{ id: 'approve', label: '승인' }, { id: 'deny', label: '거절' }], to: { kind: 'human' } },
    permissionRequest: {
      requestId: 'req-1', agentId: 'agent-1', ownerAccountId: ME, kind: 'merge', target: 'example-org/service-api', channelId: null,
      warnings: [], reason: 'x', requestedAt: '', expiresAt: '',
      ...(once ? { once: { number: 42, headSha: HEAD, reason: 'not_granted', ...once } } : {}),
      ...over,
    },
  },
} as unknown as MessageRow);

let invoke: ReturnType<typeof vi.fn>;
function tauri(opts: { here?: boolean; byScope?: Record<string, string>; reach?: Record<string, 'ok' | 'no' | 'unknown'> } = {}) {
  const { here = true, byScope = {}, reach = { izagood: 'ok', 'corp-account': 'no', other: 'unknown' } } = opts;
  invoke = vi.fn(async (cmd: string) => {
    if (cmd === 'operator_agents_list') return { communities: [{ baseUrl: 'x', registered: true, operatorId: 'op', agents: here ? { 'agent-1': {} } : {} }] };
    if (cmd === 'operator_merge_get') return { ghUser: null, byScope, accounts: [{ login: 'izagood', active: false }, { login: 'corp-account', active: true }, { login: 'other', active: false }], host: 'mac' };
    if (cmd === 'operator_merge_check') {
      return { reach: { 'example-org/service-api': Object.fromEntries(Object.entries(reach).map(([k, v]) => [k, { status: v, checkedAt: '2026-10-10T00:00:00Z' }])) } };
    }
    throw new Error(`unexpected ${cmd}`);
  });
  (globalThis as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = { invoke };
}
function setup<O extends Record<string, unknown>>(over: O = {} as O) {
  const c = { approvePermissionOnce: vi.fn(async () => ({ status: 'approved_once', approvalExpiresAt: '2026-10-11T05:14:00Z', cardMessageId: 'm1' })), ...over };
  setController(c as unknown as Controller);
  return c;
}

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({
    me: acc(ME, 'owner'),
    accounts: { [ME]: acc(ME, 'owner'), 'agent-1': acc('agent-1', 'alpha', 'agent', false, { ownerAccountId: ME }), other: acc('other', 'carol') },
  });
});
afterEach(() => {
  usePrefsStore.getState().setLocale('system');
  delete (globalThis as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  cleanup();
});

describe('PermissionOncePanel', () => {
  it('거절에서 온 머지 카드(once)에만 선다 — 일반 권한 카드·명령 카드에는 없다', () => {
    expect(readPermissionOnce(card({}, null).meta)).toBeNull();
    expect(readPermissionOnce(card({ kind: 'tool' }).meta)).toBeNull();
    setup();
    const { container } = render(<PermissionOncePanel message={card({}, null)} />);
    expect(container.innerHTML).toBe('');
  });

  it('CI 거절 카드(스레드 1fccc9a5): 실패 체크를 거른 텍스트로 보이고, 체크박스 없이 언제나 relaxChecks:true 로 보낸다', async () => {
    tauri(); const c = setup();
    const names = ['test', 'rev\u202eiew', '<b>x</b>', 'y'.repeat(120), ...Array.from({ length: 30 }, (_, i) => `job-${i}`)];
    render(<PermissionOncePanel message={card({}, { reason: 'ci_not_green', failedChecks: names })} />);
    expect(screen.getByTestId('merge-once-reason').getAttribute('data-reason')).toBe('ci_not_green');
    const items = [...screen.getByTestId('merge-once-checks').querySelectorAll('li')].map((li) => li.textContent);
    expect(items.slice(0, 4)).toEqual(['✕ test', '✕ review', '✕ <b>x</b>', `✕ ${'y'.repeat(80)}`]);
    expect(items).toHaveLength(20);
    expect(screen.getByTestId('merge-once-checks').querySelector('b')).toBeNull();
    expect(screen.getByTestId('merge-once-open').textContent).toContain('CI 실패 무시하고 이번 한 번 머지');
    fireEvent.click(screen.getByTestId('merge-once-open'));
    const select = await screen.findByTestId('merge-once-account') as HTMLSelectElement;
    expect(screen.queryByTestId('merge-once-relax')).toBeNull();
    expect(screen.getByTestId('merge-once-ci-fixed')).toBeTruthy();
    fireEvent.change(select, { target: { value: 'izagood' } });
    fireEvent.click(screen.getByTestId('merge-once-submit'));
    await waitFor(() => expect(c.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { ghUser: 'izagood', relaxChecks: true, number: 42, headSha: HEAD, failedChecks: items.map((x) => x!.slice(2)) }));
  });

  it('CI 카드에 실패 체크가 하나도 없으면 칩 대신 경고 한 줄(designer s2) — 승인 버튼은 그대로', () => {
    tauri(); setup();
    render(<PermissionOncePanel message={card({}, { reason: 'ci_not_green', failedChecks: [] })} />);
    expect(screen.queryByTestId('merge-once-checks')).toBeNull();
    expect(screen.getByTestId('merge-once-no-checks').textContent).toContain('아직 보고된 체크가 없다');
    expect(screen.getByTestId('merge-once-open')).toBeTruthy();
  });

  it('readPermissionOnce — 모르는 사유는 not_granted, CI 사유가 아니면 failedChecks 를 읽지 않는다', () => {
    expect(readPermissionOnce(card({}, { reason: 'weird', failedChecks: ['a'] }).meta)).toMatchObject({ reason: 'not_granted', failedChecks: [] });
    expect(readPermissionOnce(card({}, { reason: 'ci_not_green', failedChecks: 'nope' }).meta)).toMatchObject({ reason: 'ci_not_green', failedChecks: [] });
  });

  it('위층에 저장소·PR·head 7자리·이유, 펼치기 전엔 계정·CI 칸이 없고 오퍼레이터에도 묻지 않는다', () => {
    tauri(); setup();
    render(<PermissionOncePanel message={card()} />);
    expect(screen.getByTestId('merge-once-repo').textContent).toBe('example-org/service-api');
    expect(screen.getByTestId('merge-once-pr').getAttribute('href')).toBe('https://github.com/example-org/service-api/pull/42');
    expect(screen.getByTestId('merge-once-head').textContent).toBe(HEAD.slice(0, 7));
    expect(screen.getByTestId('merge-once-reason').dataset.reason).toBe('not_granted');
    expect(screen.queryByTestId('merge-once-form')).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
  });

  it('펼치면 ✕ 계정은 못 고르고, 비워 둔 채로도 승인할 수 있고, 보내는 것은 계정·CI 완화뿐이다', async () => {
    tauri(); const c = setup();
    render(<PermissionOncePanel message={card()} />);
    fireEvent.click(screen.getByTestId('merge-once-open'));
    const select = await screen.findByTestId('merge-once-account') as HTMLSelectElement;
    await waitFor(() => expect([...select.options].find((o) => o.value === 'corp-account')?.disabled).toBe(true));
    expect((screen.getByTestId('merge-once-submit') as HTMLButtonElement).disabled).toBe(false);
    expect(select.value).toBe('');
    fireEvent.change(select, { target: { value: 'izagood' } });
    fireEvent.click(screen.getByTestId('merge-once-relax'));
    fireEvent.click(screen.getByTestId('merge-once-submit'));
    await waitFor(() => expect(c.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { ghUser: 'izagood', relaxChecks: true, number: 42, headSha: HEAD }));
    expect((await screen.findByTestId('merge-once-approved')).textContent).toContain('izagood');
    // 저장하지 않는다 — byScope 를 쓰는 명령을 부르지 않는다.
    expect(invoke.mock.calls.map((x) => x[0])).not.toContain('operator_merge_set');
  });

  it('이 저장소 줄에 정해 둔 계정이 있어도 미리 고르지 않는다(기본은 오퍼레이터가 고름) · 「확인 못 함」은 고를 수 있고 경고를 붙인다', async () => {
    tauri({ byScope: { 'example-org/service-api': 'izagood' } }); const c = setup();
    render(<PermissionOncePanel message={card()} />);
    fireEvent.click(screen.getByTestId('merge-once-open'));
    const select = await screen.findByTestId('merge-once-account') as HTMLSelectElement;
    await waitFor(() => expect([...select.options].some((o) => o.value === 'izagood')).toBe(true));
    expect(select.value).toBe('');
    // 빈칸이 기본값이라 경고 모양(주황 점선)이 아니다 — 경고색은 reachUnknown 줄에만.
    expect(select.className).not.toMatch(/warning|border-dashed/);
    expect(screen.getByTestId('merge-once-operator-picks').textContent).toContain('오퍼레이터가 이 저장소용 계정을 고른다');
    fireEvent.click(screen.getByTestId('merge-once-submit'));
    await waitFor(() => expect(c.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { relaxChecks: false, number: 42, headSha: HEAD }));
    expect((await screen.findByTestId('merge-once-approved')).textContent).toContain('계정 오퍼레이터가 고름');
    cleanup();
    render(<PermissionOncePanel message={card()} />);
    fireEvent.click(screen.getByTestId('merge-once-open'));
    const select2 = await screen.findByTestId('merge-once-account') as HTMLSelectElement;
    await waitFor(() => expect([...select2.options].some((o) => o.value === 'other')).toBe(true));
    fireEvent.change(select2, { target: { value: 'other' } });
    expect(screen.getByTestId('merge-once-unknown')).toBeTruthy();
  });

  it('에이전트가 다른 기기에서 돌아도 승인 버튼이 있다 — 계정 칸 없이, ghUser 없이 보낸다(G1)', async () => {
    tauri({ here: false }); const c = setup();
    render(<PermissionOncePanel message={card()} />);
    fireEvent.click(screen.getByTestId('merge-once-open'));
    expect((await screen.findByTestId('merge-once-elsewhere')).textContent).toContain('그 기기의 오퍼레이터');
    expect(screen.queryByTestId('merge-once-account')).toBeNull();
    expect(invoke.mock.calls.map((x) => x[0])).toEqual(['operator_agents_list']);
    fireEvent.click(screen.getByTestId('merge-once-submit'));
    await waitFor(() => expect(c.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { relaxChecks: false, number: 42, headSha: HEAD }));
    expect(Object.keys((c.approvePermissionOnce.mock.calls[0] as unknown[])[2] as object)).not.toContain('ghUser');
  });

  it('오퍼레이터 로컬 창구가 없어도(no-surface) 승인할 수 있다 — 오퍼레이터가 고른다는 안내', async () => {
    const c = setup();
    render(<PermissionOncePanel message={card({}, { reason: 'ci_not_green', failedChecks: ['test'] })} />);
    fireEvent.click(screen.getByTestId('merge-once-open'));
    expect((await screen.findByTestId('merge-once-operator-picks')).textContent).toContain('오퍼레이터가 이 저장소용 계정을 고른다');
    fireEvent.click(screen.getByTestId('merge-once-submit'));
    await waitFor(() => expect(c.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { relaxChecks: true, number: 42, headSha: HEAD, failedChecks: ['test'] }));
  });

  describe('[계정 바꾸기] — 다른 기기에서 도는 에이전트(D4)', () => {
    const report = (over: Record<string, unknown> = {}) => ({
      operatorId: 'op-remote',
      report: {
        logins: ['remote-a', 'remote-b', 'remote-x'], defaultGhUser: null, byScope: { 'example-org/*': 'remote-a' },
        reach: [
          { scope: 'example-org/*', login: 'remote-a', reachable: true },
          { scope: 'example-org/service-api', login: 'remote-x', reachable: false },
          { scope: 'other-org/thing', login: 'remote-b', reachable: true },
        ],
        reportedAt: '2026-10-23T00:00:00Z', ...over,
      },
    });
    const withVersion = (v: string) => useActiveStore.getState().set({ serverVersion: { version: v } as never });

    it('서버 보고의 로그인을 고를 수 있고, 고른 계정을 ghUser 로 보낸다 · ✕ 는 못 고른다', async () => {
      tauri({ here: false }); withVersion('0.4.170');
      const c = setup({ getMergeAccounts: vi.fn(async () => report()) });
      render(<PermissionOncePanel message={card()} />);
      fireEvent.click(screen.getByTestId('merge-once-open'));
      const btn = await screen.findByTestId('merge-once-change-account');
      expect(btn.textContent).toBe('계정 바꾸기…');
      await waitFor(() => expect((btn as HTMLButtonElement).disabled).toBe(false));
      expect(c.getMergeAccounts).toHaveBeenCalledWith('agent-1');
      fireEvent.click(btn);
      const sel = screen.getByTestId('merge-once-remote-account') as HTMLSelectElement;
      expect(sel.value).toBe('');
      const opts = [...sel.options].map((o) => [o.value, o.textContent, o.disabled]);
      expect(opts).toEqual([['', '오퍼레이터가 고름 (기본)', false], ['remote-a', 'remote-a ✓', false], ['remote-b', 'remote-b', false], ['remote-x', 'remote-x ✕', true]]);
      fireEvent.change(sel, { target: { value: 'remote-a' } });
      fireEvent.click(screen.getByTestId('merge-once-submit'));
      await waitFor(() => expect(c.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { ghUser: 'remote-a', relaxChecks: false, number: 42, headSha: HEAD }));
    });

    it('목록을 펼쳐도 비워 두면 ghUser 없이 보낸다(G1)', async () => {
      tauri({ here: false }); withVersion('0.4.171');
      const c = setup({ getMergeAccounts: vi.fn(async () => report()) });
      render(<PermissionOncePanel message={card()} />);
      fireEvent.click(screen.getByTestId('merge-once-open'));
      const btn = await screen.findByTestId('merge-once-change-account');
      await waitFor(() => expect((btn as HTMLButtonElement).disabled).toBe(false));
      fireEvent.click(btn);
      fireEvent.click(screen.getByTestId('merge-once-submit'));
      await waitFor(() => expect(c.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { relaxChecks: false, number: 42, headSha: HEAD }));
    });

    it('logins 가 없으면(기기 주인이 아니다) 버튼을 끄고 까닭 한 줄 — 승인은 그대로 된다', async () => {
      withVersion('0.4.170');
      const { logins: _l, defaultGhUser: _d, ...rest } = report().report;
      const c = setup({ getMergeAccounts: vi.fn(async () => ({ operatorId: 'op-remote', report: rest })) });
      render(<PermissionOncePanel message={card()} />);
      fireEvent.click(screen.getByTestId('merge-once-open'));
      const reason = await screen.findByText('그 기기 주인만 계정을 고를 수 있다');
      expect(reason.getAttribute('data-reason')).toBe('mergeOnce.changeNotOwner');
      expect((screen.getByTestId('merge-once-change-account') as HTMLButtonElement).disabled).toBe(true);
      expect(screen.queryByTestId('merge-once-remote-account')).toBeNull();
      fireEvent.click(screen.getByTestId('merge-once-submit'));
      await waitFor(() => expect(c.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { relaxChecks: false, number: 42, headSha: HEAD }));
    });

    it('en: 기기 주인이 아니라는 까닭', async () => {
      usePrefsStore.getState().setLocale('en'); withVersion('0.4.170');
      setup({ getMergeAccounts: vi.fn(async () => ({ operatorId: 'op-remote', report: { byScope: {}, reach: [], reportedAt: '2026-10-23T00:00:00Z' } })) });
      render(<PermissionOncePanel message={card()} />);
      fireEvent.click(screen.getByTestId('merge-once-open'));
      expect(await screen.findByText('Only the device owner can pick an account')).toBeTruthy();
    });

    it('서버가 그 라우트보다 옛것이면 버튼을 그리지 않고 묻지도 않는다', async () => {
      tauri({ here: false }); withVersion('0.4.169');
      const c = setup({ getMergeAccounts: vi.fn(async () => report()) });
      render(<PermissionOncePanel message={card()} />);
      fireEvent.click(screen.getByTestId('merge-once-open'));
      await screen.findByTestId('merge-once-elsewhere');
      expect(screen.queryByTestId('merge-once-change-account')).toBeNull();
      expect(c.getMergeAccounts).not.toHaveBeenCalled();
    });

    it('에이전트가 이 기기에서 돌면 로컬 목록 그대로 — 서버에 묻지 않는다', async () => {
      tauri(); withVersion('0.4.170');
      const c = setup({ getMergeAccounts: vi.fn(async () => report()) });
      render(<PermissionOncePanel message={card()} />);
      fireEvent.click(screen.getByTestId('merge-once-open'));
      await screen.findByTestId('merge-once-account');
      expect(screen.queryByTestId('merge-once-change-account')).toBeNull();
      expect(c.getMergeAccounts).not.toHaveBeenCalled();
    });

    it('보고가 없거나 읽기에 실패하면 버튼을 끄고 그 까닭', async () => {
      tauri({ here: false }); withVersion('0.4.170');
      setup({ getMergeAccounts: vi.fn(async () => ({ operatorId: 'op-remote', report: null })) });
      render(<PermissionOncePanel message={card()} />);
      fireEvent.click(screen.getByTestId('merge-once-open'));
      expect(await screen.findByText('그 기기의 오퍼레이터가 아직 계정을 알리지 않았다')).toBeTruthy();
      cleanup();
      setup({ getMergeAccounts: vi.fn(async () => { throw new ApiError(404, 'not_found', 'x'); }) });
      render(<PermissionOncePanel message={card()} />);
      fireEvent.click(screen.getByTestId('merge-once-open'));
      expect(await screen.findByText('그 기기의 계정을 읽지 못했다')).toBeTruthy();
      expect((screen.getByTestId('merge-once-change-account') as HTMLButtonElement).disabled).toBe(true);
    });
  });

  // s216·s217: 상태는 서버 칸으로만 — 시한이 지나도 pending 은 pending, 대체됨은 만료로 바꾸지 않는다.
  it('readPermissionOnce — 상태는 서버 칸 그대로(시계로 만료 계산 없음 · 대체됨 유지)', () => {
    expect(readPermissionOnce(card({ status: 'pending', expiresAt: '2000-01-01T00:00:00Z' }).meta)?.status).toBe('pending');
    expect(readPermissionOnce(card({ status: 'superseded' }).meta)?.status).toBe('superseded');
    expect(readPermissionOnce(card({ status: 'expired' }).meta)?.status).toBe('expired');
  });

  it('readPermissionOnce — 계정을 비운 승인(ghUser null)도 읽는다', () => {
    expect(readPermissionOnce(card({ status: 'approved_once', approvedOnce: { ghUser: null, relaxChecks: false, expiresAt: '2999-01-01T00:00:00Z' } }).meta)?.approvedOnce)
      .toEqual({ ghUser: null, relaxChecks: false, expiresAt: '2999-01-01T00:00:00Z' });
  });

  it('소유자가 아니면 버튼 없이 기다림 안내 · cause_not_human 은 7일로 안 풀린다는 줄', () => {
    tauri(); setup();
    useActiveStore.getState().set({ me: acc('other', 'carol') });
    render(<PermissionOncePanel message={card({}, { reason: 'cause_not_human' })} />);
    expect(screen.queryByTestId('merge-once-open')).toBeNull();
    expect(screen.getByTestId('merge-once-owner-only').textContent).toContain('owner');
    cleanup();
    useActiveStore.getState().set({ me: acc(ME, 'owner') });
    render(<PermissionOncePanel message={card({}, { reason: 'cause_not_human' })} />);
    expect(screen.getByTestId('merge-once-7day-note')).toBeTruthy();
  });

  it('PR 이 머지·닫혀 서버가 닫은 카드(obsolete)는 버튼 없이 그 사유 한 줄 (스레드 0e30c565 Q3)', () => {
    setup();
    render(<PermissionOncePanel message={card({ status: 'obsolete', obsoleteReason: 'merged' })} />);
    expect(screen.queryByTestId('merge-once-open')).toBeNull();
    expect(screen.queryByTestId('merge-once-owner-only')).toBeNull();
    expect(screen.getByTestId('merge-once-obsolete').getAttribute('data-reason')).toBe('merged');
    expect(screen.getByTestId('merge-once-obsolete').textContent).toContain('머지됐다');
    cleanup();
    render(<PermissionOncePanel message={card({ status: 'obsolete', obsoleteReason: 'closed' })} />);
    expect(screen.getByTestId('merge-once-obsolete').textContent).toContain('닫혔다');
    expect(readPermissionOnce(card({ status: 'obsolete' }).meta)).toMatchObject({ status: 'obsolete', obsoleteReason: 'merged' });
  });

  it('결정된 카드(approved_once)는 버튼 대신 한 줄 — 기한이 지나면 회색', () => {
    setup();
    render(<PermissionOncePanel message={card({ status: 'approved_once', decidedBy: ME, approvedOnce: { ghUser: 'izagood', relaxChecks: false, expiresAt: '2999-01-01T00:00:00Z' } })} />);
    expect(screen.getByTestId('merge-once-approved').textContent).toContain('izagood');
    expect(screen.queryByTestId('merge-once-open')).toBeNull();
    cleanup();
    render(<PermissionOncePanel message={card({ status: 'approved_once', approvedOnce: { ghUser: 'izagood', relaxChecks: false, expiresAt: '2000-01-01T00:00:00Z' } })} />);
    expect(screen.getByTestId('merge-once-approved').dataset.expired).toBe('true');
  });

  it('카드가 바뀌었으면(card_stale) 다시 확인하라고 보인다(security F1)', async () => {
    tauri(); setup({ approvePermissionOnce: vi.fn(async () => { throw new ApiError(409, 'card_stale', 'the card changed'); }) });
    render(<PermissionOncePanel message={card()} />);
    fireEvent.click(screen.getByTestId('merge-once-open'));
    const select = await screen.findByTestId('merge-once-account') as HTMLSelectElement;
    await waitFor(() => expect([...select.options].some((o) => o.value === 'izagood')).toBe(true));
    fireEvent.change(select, { target: { value: 'izagood' } });
    fireEvent.click(screen.getByTestId('merge-once-submit'));
    const err = await screen.findByTestId('merge-once-error');
    expect(err.dataset.code).toBe('card_stale');
    expect(err.textContent).toContain('카드가 바뀌었다');
  });

  it('새 커밋으로 낡은 카드(head_moved)는 「PR 닫힘」이 아니라 낡았다고 보인다(security n4)', async () => {
    tauri(); setup({ approvePermissionOnce: vi.fn(async () => { throw new ApiError(409, 'head_moved', 'new commit'); }) });
    render(<PermissionOncePanel message={card()} />);
    fireEvent.click(screen.getByTestId('merge-once-open'));
    const select = await screen.findByTestId('merge-once-account') as HTMLSelectElement;
    await waitFor(() => expect([...select.options].some((o) => o.value === 'izagood')).toBe(true));
    fireEvent.change(select, { target: { value: 'izagood' } });
    fireEvent.click(screen.getByTestId('merge-once-submit'));
    const err = await screen.findByTestId('merge-once-error');
    expect(err.dataset.code).toBe('head_moved');
    expect(err.textContent).toContain('새 커밋의 카드에서 승인한다');
  });

  it('서버 거절은 사람에게 하는 말로 — 원문은 title 로만', async () => {
    tauri(); setup({ approvePermissionOnce: vi.fn(async () => { throw new ApiError(409, 'already_decided', 'this request is already granted'); }) });
    render(<PermissionOncePanel message={card()} />);
    fireEvent.click(screen.getByTestId('merge-once-open'));
    const select = await screen.findByTestId('merge-once-account') as HTMLSelectElement;
    await waitFor(() => expect([...select.options].some((o) => o.value === 'izagood')).toBe(true));
    fireEvent.change(select, { target: { value: 'izagood' } });
    fireEvent.click(screen.getByTestId('merge-once-submit'));
    const err = await screen.findByTestId('merge-once-error');
    expect(err.dataset.code).toBe('already_decided');
    expect(err.textContent).not.toContain('already granted');
  });
});

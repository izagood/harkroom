/**
 * 설정 › 실행 기기 › 폴더 정리. 재는 것: 지우지 못한 까닭이 글로 보이는가, `turn-running` 은 「미룸」이고
 * 「지우지 못함」에 안 세는가, 「남겨 두기」·「지울 예정에 넣기」가 확인 창 없이 곧장 오퍼레이터에 닿는가(누른 사람 id 와 함께), 보존한 사람이
 * 보이는가, N 을 줄이면 오늘 기한 경고가 뜨는가, **바로 지우는 버튼이 없는가**.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import type { CleanupItem, CleanupLedger } from '@harkroom/shared/workspaceCleanup';
import { WorkspaceCleanupPanel } from '../src/components/settings/WorkspaceCleanupSettings';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const ME = 'owner-1';
const NOW = new Date('2026-10-06T07:00:00Z');
const T = (r: string) => ({ channelId: 'ch-1', threadRootId: r });
const item = (o: Partial<CleanupItem>): CleanupItem => ({
  path: '/wt/a', kind: 'worktree', state: 'listed', repo: '/repo', branch: 'fix/a', headSha: 'abc1234', thread: T('r1'),
  pr: { number: 1191, state: 'merged', headSha: 'abc1234' }, lastModifiedAt: '2026-09-20T00:00:00Z',
  listedAt: '2026-10-01T00:00:00Z', deleteAfter: '2026-10-09T00:00:00Z', blockReason: null,
  actedBy: null, actedAt: null, sizeBefore: 300, sizeNow: 18 * 1024 ** 2, ...o,
});
const LEDGER: CleanupLedger = {
  version: 1, lastSweepAt: '2026-10-06T06:30:00Z', events: [],
  items: [
    item({ path: '/wt/warn', thread: T('r-warn'), state: 'blocked', blockReason: 'uncommitted' }),
    item({ path: '/wt/run', thread: T('r-run'), state: 'blocked', blockReason: 'turn-running' }),
    item({ path: '/wt/a', listedAt: '2026-10-05T00:00:00Z', deleteAfter: '2026-10-12T00:00:00Z' }),
    item({ path: '/wt/kept', thread: T('r-kept'), state: 'kept', actedBy: ME, actedAt: '2026-10-04T00:00:00Z' }),
    item({ path: '/tmp/orphan', thread: null, state: 'unowned', pr: null, branch: null }),
  ],
};

function tauri() {
  const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === 'workspace_cleanup_get' || cmd === 'workspace_cleanup_act' || cmd === 'workspace_cleanup_settings_set') {
      return { settings: { enabled: true, graceDays: 7 }, ledger: LEDGER, running: false, _args: args };
    }
    throw new Error(`unexpected ${cmd}`);
  });
  (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke };
  return invoke;
}

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({ me: acc(ME, 'owner'), accounts: { [ME]: acc(ME, 'owner') } });
  setController({ api: { message: async () => { throw new Error('no'); } } } as unknown as Controller);
});
/** 묶음 칩을 눌러 그 목록을 세운다. */
const openList = async (bucket: 'stuck' | 'due' | 'kept' | 'unowned' | 'recent') => fireEvent.click(await screen.findByTestId(`cleanup-chip-${bucket}`));
afterEach(() => { cleanup(); delete (globalThis as Record<string, unknown>).__TAURI_INTERNALS__; });

describe('작업 폴더 정리 화면', () => {
  it('지우지 못한 것이 먼저 서고 까닭은 글로, turn-running 은 지울 예정의 「미룸」', async () => {
    tauri();
    const onWarnCount = vi.fn();
    render(<WorkspaceCleanupPanel now={NOW} onWarnCount={onWarnCount} />);
    expect((await screen.findAllByTestId('cleanup-row')).map((r) => r.getAttribute('data-tone'))).toEqual(['warn']);
    expect(screen.getByTestId('cleanup-reason').textContent).toContain('지우지 못함');
    expect(screen.getByTestId('cleanup-reason').textContent).toContain('커밋하지 않은 변경이 폴더에 남아 있다');
    // 줄이 그려진 다음의 effect 에서 부른다 — 느린 기계에서는 줄이 먼저 보인다.
    await waitFor(() => expect(onWarnCount).toHaveBeenLastCalledWith(1));
    await openList('due');
    expect(screen.getAllByTestId('cleanup-row').map((r) => r.getAttribute('data-tone'))).toEqual(['deferred', 'listed']);
    expect(screen.getByTestId('cleanup-reason').textContent).toContain('미뤘다');
    expect(screen.getByTestId('cleanup-reason').textContent).not.toContain('지우지 못함');
  });
  it('묶음마다 목록 하나, 빈 묶음은 칩이 없다', async () => {
    tauri();
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('unowned');
    expect(screen.queryByTestId('cleanup-row')).toBeNull();
    expect(screen.getAllByTestId('cleanup-unowned')).toHaveLength(1);
    expect(screen.queryByTestId('cleanup-chip-recent')).toBeNull();
  });
  it('「남겨 두기」는 확인 창 없이 곧장 누른 사람 id 와 함께 간다', async () => {
    const invoke = tauri();
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('due');
    const keep = screen.getAllByTestId('cleanup-keep')[1]!;
    fireEvent.click(keep);
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('workspace_cleanup_act', { path: '/wt/a', action: 'keep', by: ME }));
    expect(screen.queryByRole('dialog')).toBeNull();
  });
  it('주인 모름 자동: 청소기가 넣은 주인 모름 줄은 「주인 모름 · 자동」, 사람이 넣은 줄·스레드 줄은 아님 · 안내에 N일', async () => {
    const ledger: CleanupLedger = { ...LEDGER, items: [
      item({ path: '/wt/auto', thread: null }),
      item({ path: '/wt/byhand', thread: null, actedBy: ME, actedAt: '2026-10-05T00:00:00Z' }),
      item({ path: '/wt/a' }),
      item({ path: '/tmp/orphan', thread: null, state: 'unowned', pr: null, branch: null }),
    ] };
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: vi.fn(async () => ({ settings: { enabled: true, graceDays: 7 }, ledger, running: false })),
    };
    render(<WorkspaceCleanupPanel now={NOW} />);
    await screen.findAllByTestId('cleanup-row');
    const tags = screen.getAllByTestId('cleanup-unowned-auto');
    expect(tags.map((t) => t.textContent)).toEqual(['주인 모름, 자동으로 넣음']);
    expect(tags[0]!.closest('[data-testid="cleanup-row"]')!.textContent).toContain('auto');
    await openList('unowned');
    expect(screen.getByText(/7일 넘게 손대지 않았으면 「지울 예정」에 자동으로 들어간다/)).toBeTruthy();
    // 스위치 설명(켤 때 동의하는 범위)에도 주인 모름 자동이 적혀 있다(designer s1).
    expect(screen.getByText(/주인 모름 폴더는 PR이 머지되거나 닫혔고 변경이 모두 올라가 있으면 넣는다/)).toBeTruthy();
  });
  it('주인 모름: 「삭제 예정에 넣기」와 「보존」만 — 주인 모름 줄에는 바로 지우는 버튼이 없다(지금 지우기는 삭제 예정 칸에만)', async () => {
    const invoke = tauri();
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('unowned');
    fireEvent.click(screen.getByTestId('cleanup-unowned-list'));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('workspace_cleanup_act', { path: '/tmp/orphan', action: 'list', by: ME }));
    for (const row of screen.getAllByTestId('cleanup-unowned')) {
      expect(within(row).queryByRole('button', { name: /^삭제$|지우기|delete now/i })).toBeNull();
    }
    expect(within(screen.getByTestId('cleanup-unowned-bulk')).queryByRole('button', { name: /지우기|delete now/i })).toBeNull();
    expect(invoke.mock.calls.map((c) => c[0])).not.toContain('workspace_cleanup_delete');
  });
  it('주인 모름 골라 넣기: 체크·전체 선택 → 「선택한 n개」 가 하나씩 넣기와 같은 act(list, 누른 사람 id)를 차례로', async () => {
    const ledger: CleanupLedger = { ...LEDGER, items: [...LEDGER.items,
      item({ path: '/tmp/orphan2', thread: null, state: 'unowned', pr: null, branch: null }),
      item({ path: '/tmp/orphan3', thread: null, state: 'unowned', pr: null, branch: null })] };
    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      void args;
      if (cmd.startsWith('workspace_cleanup_')) return { settings: { enabled: true, graceDays: 7 }, ledger, running: false };
      throw new Error(`unexpected ${cmd}`);
    });
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke };
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('unowned');
    const bulk = screen.getByTestId('cleanup-unowned-list-selected');
    expect(bulk.textContent).toBe('고른 0개 지울 예정에 넣기');
    expect((bulk as HTMLButtonElement).disabled).toBe(true);
    const boxes = screen.getAllByTestId('cleanup-unowned-select');
    fireEvent.click(boxes[0]!); fireEvent.click(boxes[2]!);
    expect(bulk.textContent).toBe('고른 2개 지울 예정에 넣기');
    fireEvent.click(bulk);
    await waitFor(() => expect(invoke.mock.calls.filter((c) => c[0] === 'workspace_cleanup_act').map((c) => c[1]))
      .toEqual([{ path: '/tmp/orphan', action: 'list', by: ME }, { path: '/tmp/orphan3', action: 'list', by: ME }]));
    // 전체 선택은 주인 모름 전부, 다시 누르면 풀린다
    fireEvent.click(screen.getByTestId('cleanup-unowned-select-all'));
    await waitFor(() => expect(screen.getByTestId('cleanup-unowned-list-selected').textContent).toBe('고른 3개 지울 예정에 넣기'));
    fireEvent.click(screen.getByTestId('cleanup-unowned-select-all'));
    expect(screen.getByTestId('cleanup-unowned-list-selected').textContent).toBe('고른 0개 지울 예정에 넣기');
  });
  it('전체 선택은 접힌 줄까지 펴고, 묶음을 다녀와도 고른 줄이 숨지 않는다', async () => {
    const ledger: CleanupLedger = { ...LEDGER, items: [...LEDGER.items.filter((i) => i.state !== 'unowned'),
      ...Array.from({ length: 27 }, (_, i) => item({ path: `/tmp/o${i}`, thread: null, state: 'unowned', pr: null, branch: null }))] };
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke: vi.fn(async () => ({ settings: { enabled: true, graceDays: 7 }, ledger, running: false })) };
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('unowned');
    expect(screen.getAllByTestId('cleanup-unowned')).toHaveLength(20);
    fireEvent.click(screen.getByTestId('cleanup-unowned-select-all'));
    expect(screen.getAllByTestId('cleanup-unowned')).toHaveLength(27);
    expect(screen.queryByTestId('cleanup-more')).toBeNull();
    await openList('kept'); await openList('unowned');
    expect(screen.getAllByTestId('cleanup-unowned')).toHaveLength(27);
  });

  it('지금 정리: 확인 창에 개수·용량, 확인하면 삭제 예정인 것만 deleteNow 로 하나씩 → 「지움 n · 막힘 m」, 주인 모름·보존은 안 보낸다', async () => {
    let ledger: CleanupLedger = { ...LEDGER, items: [...LEDGER.items, item({ path: '/wt/b', thread: T('r-b') })] };
    const invoke = vi.fn(async (cmd: string, args?: { path?: string; action?: string }) => {
      if (cmd === 'workspace_cleanup_act' && args?.action === 'deleteNow') {
        // /wt/a 는 지워지고(원장에서 빠짐), /wt/run 은 막힌다(그대로 blocked), /wt/b 는 실패
        if (args.path === '/wt/b') throw new Error('boom');
        ledger = { ...ledger, items: ledger.items.filter((i) => i.path !== '/wt/a') };
      }
      if (cmd.startsWith('workspace_cleanup_')) return { settings: { enabled: true, graceDays: 7 }, ledger, running: false };
      throw new Error(`unexpected ${cmd}`);
    });
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke };
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('due');
    fireEvent.click(screen.getByTestId('cleanup-now'));
    const dialog = await screen.findByRole('dialog');
    expect(dialog.textContent).toContain('지울 예정 3개(54\u00a0MB)를 지금 지울까?'); // 18MB × 3
    expect(invoke.mock.calls.some((c) => (c[1] as { action?: string } | undefined)?.action === 'deleteNow')).toBe(false); // 확인 전엔 안 보낸다
    fireEvent.click(within(dialog).getByRole('button', { name: '지금 지우기' }));
    await waitFor(() => expect(screen.getByTestId('cleanup-now-result').textContent).toBe('지금 지우기: 지움 1 · 막힘 1 · 실패 1'));
    // 다음 손(보존·넣기)을 대면 결과 줄은 지운다(designer n4)
    fireEvent.click(screen.getAllByTestId('cleanup-keep')[0]!);
    await waitFor(() => expect(screen.queryByTestId('cleanup-now-result')).toBeNull());
    const sent = invoke.mock.calls.filter((c) => (c[1] as { action?: string } | undefined)?.action === 'deleteNow').map((c) => (c[1] as { path: string }).path);
    // 「지우지 못함」(/wt/warn)은 확인 창이 센 수에 없으므로 보내지 않는다.
    expect(sent.sort()).toEqual(['/wt/a', '/wt/b', '/wt/run']);
    expect(screen.queryByRole('dialog')).toBeNull();
  });
  it('주인 모름 고르기: shift 로 범위, 경로·메타를 눌러도 토글', async () => {
    const extra = Array.from({ length: 5 }, (_, i) => item({ path: `/tmp/o${i}`, thread: null, state: 'unowned', pr: null, branch: null, lastModifiedAt: `2026-09-0${i + 1}T00:00:00Z` }));
    const ledger: CleanupLedger = { ...LEDGER, items: [...LEDGER.items.filter((i) => i.state !== 'unowned'), ...extra] };
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: vi.fn(async () => ({ settings: { enabled: true, graceDays: 7 }, ledger, running: false })),
    };
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('unowned');
    const boxes = screen.getAllByTestId('cleanup-unowned-select');
    const checked = () => screen.getAllByTestId('cleanup-unowned-select').map((b) => (b as HTMLInputElement).checked);
    fireEvent.click(boxes[1]!);
    fireEvent.click(boxes[3]!, { shiftKey: true });
    expect(checked()).toEqual([false, true, true, true, false]);
    // 메타 영역을 눌러도 토글, shift 면 범위를 풀기 쪽으로
    fireEvent.click(screen.getAllByTestId('cleanup-unowned-pick')[4]!);
    expect(checked()).toEqual([false, true, true, true, true]);
    fireEvent.click(screen.getAllByTestId('cleanup-unowned-pick')[2]!, { shiftKey: true });
    expect(checked()).toEqual([false, true, false, false, false]);
    expect(screen.getByTestId('cleanup-unowned-list-selected').textContent).toBe('고른 1개 지울 예정에 넣기');
    // 묶음 막대는 칸 안에서 붙는다(designer s2)
    expect(screen.getByTestId('cleanup-unowned-bulk').className).toContain('sticky');
  });
  it('고르기(체크박스·전체 선택·shift)는 줄을 다시 붙이지 않는다 — 다시 붙이면 WKWebView 가 scrollTop 을 잘라 화면이 튄다', async () => {
    tauri();
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('unowned');
    const before = screen.getAllByTestId('cleanup-unowned');
    fireEvent.click(screen.getAllByTestId('cleanup-unowned-select')[0]!);
    fireEvent.click(screen.getByTestId('cleanup-unowned-select-all'));
    fireEvent.click(screen.getAllByTestId('cleanup-unowned-pick')[0]!, { shiftKey: true });
    const after = screen.getAllByTestId('cleanup-unowned');
    expect(after).toHaveLength(before.length);
    after.forEach((el, i) => expect(el).toBe(before[i])); // 같은 DOM 노드 그대로
  });
  it('삭제 예정이 0개면 「지금 지우기」가 없다', async () => {
    const ledger: CleanupLedger = { ...LEDGER, items: LEDGER.items.filter((i) => i.state === 'unowned' || i.state === 'kept') };
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: vi.fn(async () => ({ settings: { enabled: true, graceDays: 7 }, ledger, running: false })),
    };
    render(<WorkspaceCleanupPanel now={NOW} />);
    await screen.findByTestId('cleanup-empty');
    expect(screen.queryByTestId('cleanup-now')).toBeNull();
  });
  it('지금 정리는 자동 정리가 꺼져 있으면 없다', async () => {
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: vi.fn(async () => ({ settings: { enabled: false, graceDays: 7 }, ledger: LEDGER, running: false })),
    };
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('due');
    expect(screen.getAllByTestId('cleanup-row')).toHaveLength(2);
    expect(screen.queryByTestId('cleanup-now')).toBeNull();
  });
  it('보존 묶음에 누가·언제 보존했는지', async () => {
    tauri();
    render(<WorkspaceCleanupPanel now={NOW} />);
    await openList('kept');
    expect(screen.getByTestId('cleanup-kept-by').textContent).toContain('10월 4일');
  });
  it('N 을 줄이면 오늘 기한이 되는 수를 미리 말하고, 누르면 settings_set 으로 간다', async () => {
    const invoke = tauri();
    render(<WorkspaceCleanupPanel now={NOW} />);
    expect((await screen.findByTestId('cleanup-grace-value')).textContent).toBe('7일');
    // /wt/a 는 10-05 에 넣었다 — N=6 이면 10-11, N=1 이면 오늘. 하루 줄이는 것만으로는 0 이라 경고 없음.
    expect(screen.queryByTestId('cleanup-grace-warn')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '하루 줄이기' }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('workspace_cleanup_settings_set', { enabled: null, graceDays: 6 }));
  });
  it('자동 정리가 꺼져 있으면 "지운다"고 말하지 않는다 — 기한 대신 꺼짐, 다음 정리 대신 꺼짐 안내, N일 경고 없음', async () => {
    const invoke = vi.fn(async () => ({ settings: { enabled: false, graceDays: 2 }, ledger: LEDGER, running: false }));
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke };
    render(<WorkspaceCleanupPanel now={NOW} />);
    // 지우지 못한 까닭은 그대로, 지울 예정은 날짜 없이 「꺼짐 · 지우지 않음」
    expect((await screen.findByTestId('cleanup-reason')).textContent).toContain('지우지 못함');
    await openList('due');
    expect(screen.getAllByTestId('cleanup-due').map((d) => d.textContent)).toEqual(['꺼짐 · 지우지 않음', '꺼짐 · 지우지 않음']);
    expect(screen.getByTestId('cleanup-next').textContent).toContain('꺼져 있다');
    expect(screen.getByTestId('cleanup-next').textContent).not.toContain('1시간마다');
    expect(screen.queryByTestId('cleanup-grace-warn')).toBeNull();
  });
  it('보존한 사람은 handle 로(모르면 이름 없이), 최근 기록은 스레드 제목·~ 경로로 — 계정 id·홈 경로를 내지 않는다', async () => {
    const OTHER = '9b3c1f0e-0000-4000-8000-000000000001';
    const ledger: CleanupLedger = {
      ...LEDGER,
      items: [item({ path: '/Users/someone/wt/k', thread: T('r-k'), state: 'kept', actedBy: OTHER, actedAt: '2026-10-04T00:00:00Z' })],
      events: [{ at: '2026-10-05T00:00:00Z', path: '/Users/someone/wt/u', thread: null, action: 'kept', by: OTHER, bytes: null, reason: null }],
    };
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke: vi.fn(async () => ({ settings: { enabled: true, graceDays: 7 }, ledger, running: false })) };
    render(<WorkspaceCleanupPanel now={NOW} />);
    const by = await screen.findByTestId('cleanup-kept-by');
    expect(by.textContent).toBe('10월 4일에 남겨 둠');
    expect(document.body.textContent).not.toContain(OTHER);
    await openList('recent');
    expect(screen.getByTestId('cleanup-event').textContent).toContain('남겨 둠 · ~/wt/u');
    expect(document.body.textContent).not.toContain('/Users/someone');
    cleanup();
    useActiveStore.getState().set({ accounts: { [ME]: acc(ME, 'owner'), [OTHER]: acc(OTHER, 'mina') } });
    render(<WorkspaceCleanupPanel now={NOW} />);
    expect((await screen.findByTestId('cleanup-kept-by')).textContent).toBe('mina · 10월 4일에 남겨 둠');
  });
  it('「지우는 중」은 글로 보이고 ⚠ 가 아니며 「보존」은 그대로 눌린다 · 러너 꺼짐은 미룸 · 주인 보고 전 한 줄', async () => {
    const dirItem = (r: string): CleanupItem => item({ path: `/state/ws/${r}`, kind: 'threadDir', thread: T(r), repo: null, branch: null, headSha: null, pr: null, deleteAfter: '2026-10-06T06:00:00Z' });
    const ledger: CleanupLedger = { ...LEDGER, items: [dirItem('r-del'), dirItem('r-off'), item({ path: '/tmp/o2', thread: null, state: 'unowned', pr: null, branch: null })] };
    const invoke = vi.fn(async (cmd: string) => {
      if (cmd.startsWith('workspace_cleanup_')) return {
        settings: { enabled: true, graceDays: 7 }, ledger, running: false,
        live: { ownersReported: false, threads: {
          'ch-1/r-del': { deleteRequestedAt: '2026-10-06T06:30:00Z', runnerConnected: true },
          'ch-1/r-off': { deleteRequestedAt: null, runnerConnected: false },
        } },
      };
      throw new Error(`unexpected ${cmd}`);
    });
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke };
    render(<WorkspaceCleanupPanel now={NOW} />);
    const rows = await screen.findAllByTestId('cleanup-row');
    expect(rows.map((r) => r.getAttribute('data-tone'))).toEqual(['deferred', 'deleting']);
    expect(screen.getAllByTestId('cleanup-due')[1]!.textContent).toBe('지우는 중 · 30분 안');
    expect(screen.getAllByTestId('cleanup-reason')[1]!.textContent).toContain('최대 30분');
    // 러너 꺼짐은 오른쪽 글이 「에이전트 대기」 — 까닭은 이유 줄이 말한다.
    // 기한이 지났어도 빨강(곧 지워짐)이 아니라 회색 — 지워지지 않는 상태다(designer d2).
    const due0 = screen.getAllByTestId('cleanup-due')[0]!;
    expect(due0.textContent).toBe('에이전트 대기');
    expect(due0.className).toContain('text-fg-muted');
    expect(due0.className).not.toContain('text-accent');
    expect(screen.getAllByTestId('cleanup-reason')[0]!.textContent).toContain('에이전트가 꺼져 있어');
    expect(screen.getAllByTestId('cleanup-reason')[0]!.textContent).not.toContain('지우지 못함');
    fireEvent.click(screen.getAllByTestId('cleanup-keep')[1]!);
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('workspace_cleanup_act', { path: '/state/ws/r-del', action: 'keep', by: ME }));
    await openList('unowned');
    expect(screen.getByTestId('cleanup-owners-pending')).toBeTruthy();
  });
  it('꺼져 있으면 「지우는 중」·러너 꺼짐 「미룸」도 「꺼짐 · 지우지 않음」 하나로, 이유 줄 없음', async () => {
    const dirItem = (r: string): CleanupItem => item({ path: `/state/ws/${r}`, kind: 'threadDir', thread: T(r), repo: null, branch: null, headSha: null, pr: null, deleteAfter: '2026-10-06T06:00:00Z' });
    const ledger: CleanupLedger = { ...LEDGER, items: [dirItem('r-del'), dirItem('r-off')] };
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke: vi.fn(async () => ({
      settings: { enabled: false, graceDays: 7 }, ledger, running: false,
      live: { ownersReported: true, threads: {
        'ch-1/r-del': { deleteRequestedAt: '2026-10-06T06:30:00Z', runnerConnected: true },
        'ch-1/r-off': { deleteRequestedAt: null, runnerConnected: false },
      } },
    })) };
    render(<WorkspaceCleanupPanel now={NOW} />);
    const dues = await screen.findAllByTestId('cleanup-due');
    expect(dues.map((d) => d.textContent)).toEqual(['꺼짐 · 지우지 않음', '꺼짐 · 지우지 않음']);
    expect(screen.queryByTestId('cleanup-reason')).toBeNull();
    expect(document.body.textContent).not.toContain('지우는 중');
  });
  it('Tauri 표면이 없으면 안내만', () => {
    render(<WorkspaceCleanupPanel now={NOW} />);
    expect(screen.getByTestId('cleanup-unavailable')).toBeTruthy();
  });

  describe('스레드 제목 읽기', () => {
    const N = 306;
    const roots = Array.from({ length: N }, (_, i) => `root-${i}`);
    const many: CleanupLedger = { ...LEDGER, items: roots.map((r) => item({ path: `/wt/${r}`, thread: T(r) })) };
    const mount = (message: (id: string) => Promise<unknown>) => {
      (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
        invoke: async () => ({ settings: { enabled: true, graceDays: 7 }, ledger: many, running: false }),
      };
      setController({ api: { message } } as unknown as Controller);
      // `now` 를 주지 않는다 — 실제 앱처럼 그릴 때마다 시각이 바뀌어 목록이 새로 만들어진다.
      return render(<WorkspaceCleanupPanel />);
    };

    it('306개를 한 번씩만, 한꺼번에 4개까지 묻는다', async () => {
      let flying = 0; let peak = 0;
      const message = vi.fn(async (id: string): Promise<unknown> => {
        flying++; peak = Math.max(peak, flying);
        // 답이 제각각 온다 — 한꺼번에 오면 화면이 한 번만 다시 그려져 되풀이 요청이 드러나지 않는다.
        await new Promise((r) => setTimeout(r, message.mock.calls.length % 20));
        flying--;
        return { body: `제목 ${id}` };
      });
      mount(message);
      // 처음에는 보이는 줄의 제목만 묻고, 나머지는 펴야 묻는다.
    await waitFor(() => expect(message).toHaveBeenCalledTimes(20));
      fireEvent.click(screen.getByTestId('cleanup-more'));
      await waitFor(() => expect(screen.getByText('「제목 root-305」')).toBeTruthy(), { timeout: 60_000 });
      expect(message).toHaveBeenCalledTimes(N);
      expect(new Set(message.mock.calls.map(([id]) => id)).size).toBe(N);
      expect(peak).toBe(4);
    }, 90_000);

    it('실패한 제목은 다시 그려도 다시 묻지 않는다', async () => {
      const message = vi.fn(async (id: string) => {
        if (id !== 'root-0') throw new Error('500');
        return { body: '읽힌 제목' };
      });
      const { rerender } = mount(message);
      fireEvent.click(await screen.findByTestId('cleanup-more'));
      await waitFor(() => expect(message).toHaveBeenCalledTimes(N), { timeout: 60_000 });
      for (let i = 0; i < 3; i++) rerender(<WorkspaceCleanupPanel />);
      await new Promise((r) => setTimeout(r, 50));
      expect(message).toHaveBeenCalledTimes(N);
      expect(screen.getByText('「읽힌 제목」')).toBeTruthy();
    }, 90_000);

    it('화면을 닫으면 남은 제목은 묻지 않는다', async () => {
      const release: (() => void)[] = [];
      const message = vi.fn((id: string) => new Promise((r) => { release.push(() => r({ body: id })); }));
      const { unmount } = mount(message);
      await waitFor(() => expect(message).toHaveBeenCalledTimes(4));
      unmount();
      for (const r of release) r();
      await new Promise((r) => setTimeout(r, 20));
      expect(message).toHaveBeenCalledTimes(4);
    });
  });
});

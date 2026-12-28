// 읽기 전용 gate 창(C안) — 서버가 러너의 입력 능력을 모를 때(`runner-outdated`) 막다른 길을 없앤다.
//   1. 관문 창이면 붉은 배너 + 흐림 + 🔒 칩 + 커서 숨김, 헤더 배지는 「입력 기다림」.
//   2. 관문이 아닌 창은 같은 원인이어도 주황, 흐림 없음.
//   3. [다시 연결] = 오퍼레이터 announce 다시 내기 → 다시 붙기 → 첫 writer 프레임으로 성공(초록 3초)/실패(주 버튼 [턴 멈추기]).
//   4. [턴 멈추기] 는 헤더 멈추기와 같은 확인창·cancelAgentTurns 로 간다.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, act, fireEvent } from '@testing-library/react';
import type { AgentSessionView } from '@harkroom/shared';

const resync = vi.hoisted(() => vi.fn(async () => true));
vi.mock('../src/lib/operatorLink', async (orig) => ({
  ...(await orig<typeof import('../src/lib/operatorLink')>()),
  resyncOperatorRelay: resync,
}));

import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { TerminalPanel, RESYNC_SETTLE_MS, RECONNECT_OK_MS, RECONNECT_TIMEOUT_MS } from '../src/components/TerminalPanel';
import { setTerminalSinkFactory } from '../src/lib/terminalSink';
import { acc } from './helpers/fakeApi';

const session = (overrides: Partial<AgentSessionView> = {}): AgentSessionView => ({
  sessionId: 'sess-1',
  acceptsInput: true,
  agentAccountId: 'a1',
  channelId: 'c1',
  threadRootId: 'm1',
  harness: 'claude-code',
  mode: 'mention',
  startedAt: '2026-09-04T00:00:00.000Z',
  ...overrides,
});

class FakeSocket {
  static all: FakeSocket[] = [];
  static get last(): FakeSocket | null { return FakeSocket.all.at(-1) ?? null; }
  static readonly OPEN = 1;
  onmessage: ((ev: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  readyState = 1;
  constructor(public url: string) { FakeSocket.all.push(this); }
  send(): void {}
  close(): void { this.readyState = 3; }
  deliver(frame: unknown): void { this.onmessage?.({ data: JSON.stringify(frame) }); }
}

const OUTDATED = { type: 'writer', writer: false, resize: true, reason: 'runner-outdated' };
const GATE = { sessionId: 'sess-1', agentAccountId: 'a1', agentHandle: 'forge', channelId: 'c1', threadRootId: 'm1' };

let cursorHidden: boolean[] = [];
let cancel: ReturnType<typeof vi.fn>;

async function flush(): Promise<void> {
  await act(async () => { for (let i = 0; i < 5; i++) await Promise.resolve(); });
}

async function mount({ gate }: { gate: boolean }) {
  cursorHidden = [];
  setTerminalSinkFactory(() => ({
    write: () => {},
    setReadOnly: () => {},
    setCursorHidden: (v: boolean) => { cursorHidden.push(v); },
    dispose: () => {},
  }));
  cancel = vi.fn(async () => true);
  const api = {
    baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
    agentSessions: vi.fn(async () => [session()]),
    attachAgentSession: vi.fn(async () => ({ ticket: 'murt_x', session: session() })),
  };
  setController({ api, cancelAgentTurns: cancel } as unknown as Controller);
  const s = useAppStore.getState();
  s.set({ me: acc('u1', 'owner'), accounts: { a1: { ...acc('a1', 'forge', 'agent'), ownerAccountId: 'u1' } } });
  if (gate) s.raiseGate(GATE);
  // 터미널을 열면 관문 카드는 내려가지만(관문 A안) 「사람 손을 기다린다」는 남는다.
  s.set({ terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' } });
  render(<TerminalPanel />);
  await flush();
  await act(async () => {
    FakeSocket.last!.deliver({ type: 'status', state: 'running' });
    FakeSocket.last!.deliver(OUTDATED);
  });
  return api;
}

beforeEach(() => {
  vi.useFakeTimers();
  useAppStore.getState().reset();
  usePrefsStore.getState().setLocale('ko');
  FakeSocket.all = [];
  resync.mockClear();
  vi.stubGlobal('WebSocket', FakeSocket as unknown as typeof WebSocket);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  usePrefsStore.getState().setLocale('system');
  vi.unstubAllGlobals();
  setController(null as unknown as Controller);
});

describe('C안 — 읽기 전용 gate 창', () => {
  it('터미널을 열어 카드를 내려도 관문은 openedGates 에 남고, attention.cleared 로 같이 빠진다', () => {
    const s = useAppStore.getState();
    s.raiseGate(GATE);
    s.set({ terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' } });
    expect(useAppStore.getState().gates).toHaveLength(0);
    expect(useAppStore.getState().openedGates.map((g) => g.sessionId)).toEqual(['sess-1']);
    s.clearGate('sess-1');
    expect(useAppStore.getState().openedGates).toHaveLength(0);
  });

  it('관문 창: 붉은 배너·흐림·🔒 칩·커서 숨김, 배지는 「입력 기다림」, 옛 회색 줄과 「구버전·안 붙음」 문구는 없다', async () => {
    await mount({ gate: true });
    const banner = screen.getByTestId('terminal-gate-banner');
    expect(banner.dataset.kind).toBe('gate');
    expect(banner.getAttribute('role')).toBe('alert');
    expect(banner.textContent).toContain('입력할 수 없다 — 이 에이전트가 입력을 받을 수 있는지 서버가 모른다');
    expect(banner.textContent).toContain('@forge 이 사람 입력을 기다리지만');
    expect(screen.getByTestId('terminal-host').dataset.dimmed).toBe('true');
    expect(screen.getByTestId('terminal-lock-chip').textContent).toBe('🔒 보기 전용');
    expect(cursorHidden.at(-1)).toBe(true);
    expect(screen.getByTestId('terminal-state').textContent).toBe('입력 기다림');
    expect(screen.queryByTestId('writer-note')).toBeNull();
    expect(document.body.textContent).not.toContain('구버전');
    expect(screen.getByTestId('terminal-gate-reconnect').dataset.primary).toBe('true');
  });

  it('관문이 아닌 창: 같은 원인이어도 주황, 흐림·칩 없음, 배지는 그대로', async () => {
    await mount({ gate: false });
    const banner = screen.getByTestId('terminal-gate-banner');
    expect(banner.dataset.kind).toBe('observe');
    expect(banner.textContent).toContain('보기 전용 — 이 에이전트가 입력을 받을 수 있는지 서버가 모른다');
    expect(screen.getByTestId('terminal-host').dataset.dimmed).toBeUndefined();
    expect(screen.queryByTestId('terminal-lock-chip')).toBeNull();
    expect(screen.getByTestId('terminal-state').textContent).toBe('진행 중');
    expect(screen.queryByTestId('terminal-gate-stop')).toBeNull();
  });

  it('[다시 연결] 성공: announce 를 다시 내고 다시 붙어, 입력이 열리면 초록 3초 뒤 걷히고 흐림이 풀린다', async () => {
    const api = await mount({ gate: true });
    fireEvent.click(screen.getByTestId('terminal-gate-reconnect'));
    expect(screen.getByTestId('terminal-gate-reconnect').textContent).toBe('다시 연결 중…');
    await flush();
    expect(resync).toHaveBeenCalledTimes(1);
    const before = FakeSocket.all.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(RESYNC_SETTLE_MS); });
    await flush();
    expect(api.attachAgentSession).toHaveBeenCalledTimes(2);
    expect(FakeSocket.all.length).toBe(before + 1);
    await act(async () => {
      FakeSocket.last!.deliver({ type: 'status', state: 'running' });
      FakeSocket.last!.deliver({ type: 'writer', writer: true, resize: true, reason: null });
    });
    expect(screen.getByTestId('terminal-gate-banner').dataset.kind).toBe('ok');
    expect(screen.getByTestId('terminal-host').dataset.dimmed).toBeUndefined();
    expect(cursorHidden.at(-1)).toBe(false);
    await act(async () => { await vi.advanceTimersByTimeAsync(RECONNECT_OK_MS); });
    expect(screen.queryByTestId('terminal-gate-banner')).toBeNull();
    expect(screen.getByTestId('writer-note').textContent).toContain('입력 가능');
  });

  it('[다시 연결] 실패: 다시 붙어도 runner-outdated 면 「그대로다」 + 주 버튼이 [턴 멈추기]', async () => {
    await mount({ gate: true });
    fireEvent.click(screen.getByTestId('terminal-gate-reconnect'));
    await flush();
    await act(async () => { await vi.advanceTimersByTimeAsync(RESYNC_SETTLE_MS); });
    await flush();
    await act(async () => { FakeSocket.last!.deliver(OUTDATED); });
    const banner = screen.getByTestId('terminal-gate-banner');
    expect(banner.dataset.reconnect).toBe('failed');
    expect(banner.textContent).toContain('다시 연결했지만 그대로다');
    expect(screen.getByTestId('terminal-gate-stop').dataset.primary).toBe('true');
    expect(screen.getByTestId('terminal-gate-reconnect').dataset.primary).toBeUndefined();
  });

  it('[다시 연결] 뒤 다른 까닭(other-writer)으로 막히면 초록을 띄우지 않고 배너를 걷어 writer 줄이 까닭을 말한다', async () => {
    await mount({ gate: true });
    fireEvent.click(screen.getByTestId('terminal-gate-reconnect'));
    await flush();
    await act(async () => { await vi.advanceTimersByTimeAsync(RESYNC_SETTLE_MS); });
    await flush();
    await act(async () => {
      FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' });
    });
    expect(screen.queryByTestId('terminal-gate-banner')).toBeNull();
    expect(screen.getByTestId('writer-note').textContent).toContain('다른 창이 입력 중이다');
    expect(screen.getByTestId('writer-note').textContent).not.toContain('입력 가능');
  });

  it('[다시 연결] 시간 초과: writer 프레임이 안 오면 10초 뒤 실패로 본다', async () => {
    await mount({ gate: true });
    fireEvent.click(screen.getByTestId('terminal-gate-reconnect'));
    await flush();
    await act(async () => { await vi.advanceTimersByTimeAsync(RESYNC_SETTLE_MS); });
    await flush();
    await act(async () => { await vi.advanceTimersByTimeAsync(RECONNECT_TIMEOUT_MS); });
    expect(screen.getByTestId('terminal-gate-banner').dataset.reconnect).toBe('failed');
  });

  it('[턴 멈추기] 는 헤더 멈추기와 같은 확인창을 거쳐 cancelAgentTurns 로 간다', async () => {
    await mount({ gate: true });
    fireEvent.click(screen.getByTestId('terminal-gate-stop'));
    expect(screen.getByText('@forge 의 이 턴을 멈출까?')).toBeTruthy();
    expect(cancel).not.toHaveBeenCalled();
    // 헤더의 [멈추기]도 같은 이름이다 — 확인창 안의 것을 누른다.
    const confirm = screen.getAllByRole('button', { name: '멈추기' }).find((b) => b.dataset.testid !== 'terminal-end-turn')!;
    fireEvent.click(confirm);
    await flush();
    expect(cancel).toHaveBeenCalledWith(['sess-1']);
  });
});

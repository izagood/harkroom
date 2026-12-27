/**
 * 앱 기동 때 오퍼레이터를 못 세우거나 자동 등록을 못 하면 **사유가 화면에 남는다** — 전에는 `swallow` 로 버려져
 * 첫 설치에서 「에이전트가 안 돈다」가 조용히 생겼다. 다시 붙을 때 한 번 더 해 보고, 잘 되면 사유를 지운다.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller, OPERATOR_STARTUP_RETRY_MS } from '../src/state/controller';
import { OperatorStartupBanner, startupDismissKey } from '../src/components/OperatorStartupBanner';
import type { DaemonObserver } from '../src/lib/runnerLauncher';
import { acc, fakeApi, fakeWsFactory } from './helpers/fakeApi';

const NODE_MISSING = 'env: node: No such file or directory';

beforeEach(() => {
  // 자동 등록 표시(커뮤니티마다 한 번, 격리 C P8)는 localStorage 에 남는다 — 앞 시험이 등록하면 다음 시험은 'done-before' 다.
  localStorage.removeItem('harkroom.operatorAutoRegistered');
  (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
    invoke: vi.fn(async (cmd: string) => (cmd === 'operator_agents_list' ? { communities: [] } : { name: 'mac' })),
  };
  useAppStore.getState().set({ me: acc('u1', 'owner', 'human', true), operatorStartupIssue: null, operatorStartupBannerDismissed: null });
});
afterEach(() => {
  cleanup();
  delete (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

function controller(observer: DaemonObserver, api: Parameters<typeof fakeApi>[0] = {}) {
  const full = fakeApi({
    operators: vi.fn(async () => []),
    operatorRegisterCode: vi.fn(async () => ({ code: 'hkreg_test' })),
    ...api,
  } as never);
  return new Controller(full, fakeWsFactory().makeWs, undefined, undefined, undefined, observer, { read: async () => null });
}

const ok: DaemonObserver = { observe: async () => ({ daemonPid: 1, attached: true, runners: [] }) as never };

describe('오퍼레이터 기동 실패를 버리지 않는다', () => {
  it('오퍼레이터가 안 뜨면 사유가 store 에 오르고, 다시 해서 되면 지워진다', async () => {
    let fail = true;
    const observer: DaemonObserver = { observe: async (c) => { if (fail) throw new Error(NODE_MISSING); return ok.observe(c); } };
    const c = controller(observer);
    await c.ensureOperatorAndRegister();
    expect(useAppStore.getState().operatorStartupIssue).toEqual({ kind: 'start', reason: expect.stringContaining('node') });
    fail = false;
    await c.ensureOperatorAndRegister();
    expect(useAppStore.getState().operatorStartupIssue).toBeNull();
  });

  it('자동 등록(코드 발급)이 실패하면 register 사유가 오른다', async () => {
    const c = controller(ok, { operatorRegisterCode: vi.fn(async () => { throw new Error('503 boom'); }) } as never);
    await c.ensureOperatorAndRegister();
    expect(useAppStore.getState().operatorStartupIssue).toEqual({ kind: 'register', reason: expect.stringContaining('boom') });
  });

  it('목록을 못 읽어 판단을 못 해도 사유가 오른다', async () => {
    const c = controller(ok, { operators: vi.fn(async () => { throw new Error('list down'); }) } as never);
    await c.ensureOperatorAndRegister();
    expect(useAppStore.getState().operatorStartupIssue).toEqual({ kind: 'register', reason: expect.stringContaining('list down') });
  });

  it('겹쳐 불러도 한 번만 돈다', async () => {
    const observe = vi.fn(ok.observe);
    const c = controller({ observe });
    await Promise.all([c.ensureOperatorAndRegister(), c.ensureOperatorAndRegister()]);
    expect(observe).toHaveBeenCalledTimes(1);
  });

  it('소켓이 안 끊겨도 시간을 두고 다시 해 보고, 되면 사유가 지워지고 예약도 멈춘다', async () => {
    vi.useFakeTimers();
    try {
      let fail = true;
      const operators = vi.fn(async () => { if (fail) throw new Error('500 internal error'); return []; });
      const c = controller(ok, { operators } as never);
      await c.ensureOperatorAndRegister();
      expect(useAppStore.getState().operatorStartupIssue).toEqual({ kind: 'register', reason: expect.stringContaining('internal error') });
      // 서버가 아직 아프면 사유는 남고 다음 예약이 선다.
      await vi.advanceTimersByTimeAsync(OPERATOR_STARTUP_RETRY_MS[0]);
      expect(operators).toHaveBeenCalledTimes(2);
      expect(useAppStore.getState().operatorStartupIssue).not.toBeNull();
      // 서버가 살아나면 다음 회차에 지워진다.
      fail = false;
      await vi.advanceTimersByTimeAsync(OPERATOR_STARTUP_RETRY_MS[1]);
      expect(operators).toHaveBeenCalledTimes(3);
      expect(useAppStore.getState().operatorStartupIssue).toBeNull();
      // 되면 더 묻지 않는다.
      await vi.advanceTimersByTimeAsync(OPERATOR_STARTUP_RETRY_MS[3] * 2);
      expect(operators).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it('stop() 뒤에는 다시 해 보지 않는다', async () => {
    vi.useFakeTimers();
    try {
      const operators = vi.fn(async () => { throw new Error('500 internal error'); });
      const c = controller(ok, { operators } as never);
      await c.ensureOperatorAndRegister();
      c.stop();
      await vi.advanceTimersByTimeAsync(OPERATOR_STARTUP_RETRY_MS[3] * 2);
      expect(operators).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it('Tauri 표면이 없으면(웹·테스트) 실패로 치지 않는다', async () => {
    delete (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    const c = controller({ observe: async () => { throw new Error('no tauri'); } });
    await c.ensureOperatorAndRegister();
    expect(useAppStore.getState().operatorStartupIssue).toBeNull();
  });
});

describe('서버에서 뺀 기기', () => {
  // 서버 목록은 뺀 기기를 싣지 않는다 — 앱의 로컬 기록은 그대로 남는다.
  const boot = async (state: 'revoked' | 'unknown' | null) => {
    const invoke = vi.fn(async (cmd: string) => (cmd === 'operator_agents_list'
      ? { communities: [{ baseUrl: full.baseUrl, registered: true, operatorId: 'op-mine', agents: {} }] }
      : { name: 'mac' }));
    const mint = vi.fn(async () => ({ code: 'hkreg_test' }));
    const full = fakeApi({ operators: vi.fn(async () => []), operatorState: vi.fn(async () => state), operatorRegisterCode: mint } as never);
    (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = { invoke };
    const c = new Controller(full, fakeWsFactory().makeWs, undefined, undefined, undefined, ok, { read: async () => null });
    await c.ensureOperatorAndRegister();
    return { mint, registered: invoke.mock.calls.some(([cmd]) => cmd === 'operator_register') };
  };

  it('앱을 다시 켜도 저절로 등록되지 않고, 실패로 보이지도 않는다', async () => {
    const { mint, registered } = await boot('revoked');
    expect(mint).not.toHaveBeenCalled();
    expect(registered).toBe(false);
    expect(useAppStore.getState().operatorStartupIssue).toBeNull();
  });

  it('상태를 알려 주지 않는 옛 서버에서도 등록하지 않는다', async () => {
    expect((await boot(null)).registered).toBe(false);
  });

  it('서버가 정말 모르는 기기면(서버 DB 를 새로 만듦) 다시 등록한다', async () => {
    expect((await boot('unknown')).registered).toBe(true);
  });
});

describe('OperatorStartupBanner', () => {
  it('사유를 띠로 말하고, 설정 › 이 기기의 오퍼레이터로 보내고, 닫으면 같은 사유로는 다시 서지 않는다', () => {
    useAppStore.getState().set({ operatorStartupIssue: { kind: 'start', reason: NODE_MISSING } });
    const open = vi.fn();
    const { rerender } = render(<OperatorStartupBanner onOpenSettings={open} />);
    expect(screen.getByTestId('operator-startup-reason').textContent).toBe(NODE_MISSING);
    fireEvent.click(screen.getByTestId('operator-startup-open-settings'));
    expect(open).toHaveBeenCalledWith('operators');
    fireEvent.click(screen.getByTestId('operator-startup-dismiss'));
    expect(screen.queryByTestId('strip-operator-startup')).toBeNull();
    // 사유가 바뀌면 다시 선다.
    useAppStore.getState().set({ operatorStartupIssue: { kind: 'register', reason: 'other' } });
    rerender(<OperatorStartupBanner onOpenSettings={open} />);
    expect(screen.getByTestId('strip-operator-startup')).toBeTruthy();
  });

  it('[나중에] 는 사유의 머리로 기억한다 — 괄호 속 로그 끝줄·PATH 가 바뀌어도 다시 서지 않는다', () => {
    const a = { kind: 'start' as const, reason: '오퍼레이터를 띄우지 못했다 — node 를 못 찾았다 (로그: pid 1 / PATH: /a)' };
    const b = { kind: 'start' as const, reason: '오퍼레이터를 띄우지 못했다 — node 를 못 찾았다 (로그: pid 2 / PATH: /b)' };
    expect(startupDismissKey(a)).toBe(startupDismissKey(b));
    expect(startupDismissKey({ ...a, kind: 'register' })).not.toBe(startupDismissKey(a));
    expect(startupDismissKey({ kind: 'start', reason: '다른 실패 (x)' })).not.toBe(startupDismissKey(a));
    useAppStore.getState().set({ operatorStartupIssue: a });
    const { rerender } = render(<OperatorStartupBanner />);
    fireEvent.click(screen.getByTestId('operator-startup-dismiss'));
    useAppStore.getState().set({ operatorStartupIssue: b });
    rerender(<OperatorStartupBanner />);
    expect(screen.queryByTestId('strip-operator-startup')).toBeNull();
  });

  it('사유는 둘째 줄 블록으로 잘리고 전문은 title 에 있다', () => {
    useAppStore.getState().set({ operatorStartupIssue: { kind: 'start', reason: NODE_MISSING } });
    render(<OperatorStartupBanner />);
    const r = screen.getByTestId('operator-startup-reason');
    expect(r.className).toContain('block');
    expect(r.className).toContain('truncate');
    expect(r.getAttribute('title')).toBe(NODE_MISSING);
  });

  it('사유가 없으면 그리지 않는다', () => {
    render(<OperatorStartupBanner />);
    expect(screen.queryByTestId('strip-operator-startup')).toBeNull();
  });
});

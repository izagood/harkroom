/** 설정 › 실행 기기 — 새 일이 왜 기다리는지. 재는 것: 상태마다의 글과 표식, 「없음」과 「모름」의 구분, 다시 읽기. */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, act, fireEvent } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { DevicesSettings } from '../src/components/settings/DevicesSettings';
import { DeviceWaitNote } from '../src/components/settings/DeviceWaitNote';
import { DEVICES_POLL_MS, WAIT_REASONS_SINCE, operatorWait, type WaitReason } from '../src/lib/operatorWait';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const GIB = 1024 ** 3;
const status = (waitReasons?: unknown, freeBytes = 182 * GIB) => ({
  turns: { running: 3, max: 3 }, disk: { freeBytes, totalBytes: 494 * GIB }, ...(waitReasons === undefined ? {} : { waitReasons }),
}) as OperatorView['status'];
const op = (extra: Partial<OperatorView> = {}): OperatorView => ({
  id: 'op-1', name: 'box', ownerAccountId: 'u1', createdAt: '2026-09-21T00:00:00Z', lastSeenAt: null, revokedAt: null,
  online: true, version: null, status: status([]), ...extra,
});

describe('operatorWait', () => {
  it('빈 목록·끊김·박동 전에는 아무것도 그리지 않는다', () => {
    expect(operatorWait(op(), WAIT_REASONS_SINCE)).toBeNull();
    expect(operatorWait(op({ online: false, status: status(['cpu']) }), WAIT_REASONS_SINCE)).toBeNull();
    expect(operatorWait(op({ status: null }), WAIT_REASONS_SINCE)).toBeNull();
  });
  it('칸이 없으면 모름 — 단 서버가 그 칸을 받는 판일 때만', () => {
    expect(operatorWait(op({ status: status() }), WAIT_REASONS_SINCE)).toEqual({ kind: 'unknown' });
    // 이 칸을 버리던 서버 — 최신 기기에도 업데이트하라고 말하지 않게 숨긴다.
    expect(operatorWait(op({ status: status() }), '0.5.674')).toBeNull();
    expect(operatorWait(op({ status: status() }), null)).toBeNull();
    expect(operatorWait(op({ status: status() }), 'dev')).toBeNull();
  });
  it('할 일이 있는 디스크가 맨 앞이고, 모르는 낱말은 other 로 한 번만 남는다', () => {
    expect(operatorWait(op({ status: status(['cpu', 'memory', 'disk']) }), null)).toEqual({ kind: 'waiting', reasons: ['disk', 'memory', 'cpu'] });
    expect(operatorWait(op({ status: status(['gpu', 'other', 'cpu']) }), null)).toEqual({ kind: 'waiting', reasons: ['cpu', 'other'] });
  });
});

describe('DeviceWaitNote', () => {
  beforeEach(() => usePrefsStore.getState().setLocale('ko'));
  afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });
  const note = (reasons: WaitReason[], isHere = true) => {
    render(<DeviceWaitNote testId="w" isHere={isHere} wait={{ kind: 'waiting', reasons }} />);
    const el = screen.getByTestId('w');
    const out = [el.dataset.state, el.textContent];
    cleanup();
    return out;
  };
  it('저절로 풀리는 이유는 ⏸ 와 「저절로 시작한다」', () => {
    expect(note(['cpu'])).toEqual(['waiting', '새 일은 기다리는 중 · CPU가 꽉 찼다하던 일은 계속된다. 여유가 생기면 저절로 시작한다.']);
    expect(note(['memory', 'cpu'])[1]).toContain('메모리가 꽉 찼다 · CPU가 꽉 찼다');
    expect(note(['ceiling'])[1]).toBe('새 일은 기다리는 중 · 한 번에 할 수 있는 만큼 일하고 있다하던 일은 계속된다. 하나가 끝나면 저절로 시작한다.');
  });
  it('디스크는 사람이 비워야 한다 — 기기마다, 겹쳤는지마다 할 일이 다르다', () => {
    expect(note(['disk'])).toEqual(['needs-person', '!새 일은 기다리는 중 · 디스크가 모자란다하던 일은 계속된다. 「폴더 정리」에서 끝난 일의 폴더를 지우면 시작한다.']);
    expect(note(['disk', 'cpu'])[1]).toContain('먼저 「폴더 정리」에서 끝난 일의 폴더를 지운다.');
    expect(note(['disk'], false)[1]).toContain('그 컴퓨터의 하크룸에서 「폴더 정리」를 열어 비우면 시작한다.');
    expect(note(['disk', 'cpu'], false)[1]).toContain('먼저 그 컴퓨터의 하크룸에서 「폴더 정리」를 열어 비운다.');
  });
  it('까닭을 다 모르면 저절로 시작한다고 약속하지 않는다', () => {
    expect(note(['other'])).toEqual(['unsure', '?새 일은 기다리는 중 · 알 수 없는 이유가 있다하던 일은 계속된다.']);
    expect(note(['cpu', 'other'])).toEqual(['unsure', '?새 일은 기다리는 중 · CPU가 꽉 찼다 · 알 수 없는 이유가 있다하던 일은 계속된다.']);
    expect(note(['disk', 'other'])[0]).toBe('needs-person');
  });
  it('영어', () => {
    usePrefsStore.getState().setLocale('en');
    expect(note(['cpu'])[1]).toBe('New work is waiting · CPU is fully usedWork already running continues. New work starts on its own when there is room.');
  });
});

describe('기기 목록', () => {
  let list: OperatorView[];
  const operators = vi.fn(async () => list);
  beforeEach(() => {
    vi.useFakeTimers();
    operators.mockClear();
    usePrefsStore.getState().setLocale('ko');
    useAppStore.getState().reset();
    useAppStore.getState().set({ me: acc('u1', 'me'), serverVersion: { version: WAIT_REASONS_SINCE } as never });
    setController({
      operators, listAgents: async () => [], operatorCapabilities: async () => ({ agentIds: [], harnesses: {} }),
      renameOperator: async (id: string, label: string) => ({ ...list.find((o) => o.id === id)!, label }),
      api: { baseUrl: 'https://example.com', execCredentials: async () => [] },
    } as unknown as Controller);
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.useRealTimers(); usePrefsStore.getState().setLocale('system'); });
  const show = async () => { render(<DevicesSettings />); await act(async () => { await vi.advanceTimersByTimeAsync(0); }); };
  const tick = (ms = DEVICES_POLL_MS) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

  it('기다리지 않으면 줄이 없고, 옛 기기는 모른다고 적는다', async () => {
    list = [op(), op({ id: 'op-2', status: status() })];
    await show();
    expect(screen.queryByTestId('device-wait-op-1')).toBeNull();
    expect(screen.getByTestId('device-wait-op-2').textContent).toBe('?새 일이 기다리는지 알 수 없다. 그 기기의 하크룸을 업데이트하면 보인다.');
  });

  it('디스크로 기다리면 윗줄은 숫자만 둔다 — 다른 이유면 디스크 경고가 남는다', async () => {
    list = [op({ status: status(['disk'], 4 * GIB) }), op({ id: 'op-2', status: status(['cpu'], 4 * GIB) })];
    await show();
    expect(screen.queryByTestId('operator-disk-op-1')).toBeNull();
    expect(screen.getByTestId('device-note-op-1').textContent).toMatch(/디스크 여유 4\.0\sGB \/ 494\.0\sGB$/);
    expect(screen.getByTestId('operator-disk-op-2').dataset.level).toBe('tight');
  });

  it('열어 둔 동안 다시 읽어 이유가 바뀐다. 못 읽으면 있던 목록을 둔다', async () => {
    list = [op({ status: status(['cpu']) })];
    await show();
    list = [op({ status: status(['memory']) })];
    await tick();
    expect(screen.getByTestId('device-wait-op-1').textContent).toContain('메모리가 꽉 찼다');
    operators.mockRejectedValueOnce(new Error('offline'));
    await tick();
    expect(screen.getByTestId('device-wait-op-1').textContent).toContain('메모리가 꽉 찼다');
    list = [op()];
    await tick();
    expect(screen.queryByTestId('device-wait-op-1')).toBeNull();
  });

  it('창이 가려지면 읽지 않고, 다시 보이면 바로 읽는다', async () => {
    list = [op()];
    await show();
    const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
    await tick(DEVICES_POLL_MS * 3);
    expect(operators).toHaveBeenCalledTimes(1);
    hidden.mockReturnValue(false);
    fireEvent(document, new Event('visibilitychange'));
    await tick(0);
    expect(operators).toHaveBeenCalledTimes(2);
  });

  it('이름을 바꾸기 전에 떠난 읽기가 새 이름을 되돌리지 않는다', async () => {
    list = [op()];
    await show();
    let answer!: (l: OperatorView[]) => void;
    operators.mockImplementationOnce(() => new Promise((r) => { answer = r; }));
    await tick();
    fireEvent.click(screen.getByTestId('device-more-op-1'));
    fireEvent.click(screen.getByRole('menuitem', { name: /이름 바꾸기/ }));
    const input = screen.getByTestId('operator-name-input-op-1');
    fireEvent.change(input, { target: { value: 'studio' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await tick(0);
    expect(screen.getByTestId('operator-name-op-1').textContent).toBe('studio');
    await act(async () => { answer([op()]); });
    expect(screen.getByTestId('operator-name-op-1').textContent).toBe('studio');
  });
});

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import { ExtraDevicesSection, modeOf, removeRefusalText, type HeldLine } from './ExtraDevicesSection';
import { translator } from '../../i18n';
import { setController, type Controller } from '../../state/controller';
import { ApiError, type AllowedOperatorsView } from '../../lib/api';
import { usePrefsStore } from '../../state/prefsStore';

/**
 * MO6 — 「도는 기기」(옛 「추가로 돌릴 기기」). 지키는 것:
 * 1) 꺼짐·shadow·옛 서버·404 에서는 **아무것도 그리지 않는다** — 그래야 「어디서 돌리나」 절이 지금과 글자 하나까지 같다.
 * 2) 켬일 때 재시작은 API 와 1:1(전부=쿼리 없음, 하나=operatorId), 409 `not_allowed_device` 는 안내 + 목록 다시 읽기.
 * 3) 더하기 거절 3종은 각자의 문장, 남의 기기는 「책임자 아님」, 2대 이상이면 모델 교집합 힌트.
 */
beforeEach(() => { usePrefsStore.getState().setLocale('ko'); });
afterEach(() => { cleanup(); setController(null); usePrefsStore.getState().setLocale('system'); });

const ME = 'me-1';
const OTHER = 'other-1';
const A = '00000000-0000-4000-8000-00000000000a';
const B = '00000000-0000-4000-8000-00000000000b';
const C = '00000000-0000-4000-8000-00000000000c';
const D = '00000000-0000-4000-8000-00000000000d';

function op(id: string, name: string, online: boolean, owner = ME): OperatorView {
  return { id, ownerAccountId: owner, name, createdAt: '2026-12-01T00:00:00Z', lastSeenAt: null, revokedAt: null, online, version: null };
}
const OPS = [op(A, 'mac-a', true), op(B, 'linux-b', true), op(C, 'mini-c', false, OTHER), op(D, 'spare-d', true)];

function row(operatorId: string, effective = true) {
  return { agentId: 'ag', operatorId, addedBy: ME, addedAt: '2026-12-01T00:00:00Z', effective };
}

function mount(view: AllowedOperatorsView | Error, extra: Record<string, unknown> = {}, isAdmin = true) {
  const listAllowedOperators = vi.fn(async () => { if (view instanceof Error) throw view; return view; });
  const ctl = { listAllowedOperators, ...extra };
  setController(ctl as unknown as Controller);
  render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin={isAdmin} myId={ME} />);
  return { listAllowedOperators, ctl };
}

describe('modeOf', () => {
  it('reads only on/shadow; a missing or unknown field is off (old server)', () => {
    expect(modeOf({ mode: 'on' })).toBe('on');
    expect(modeOf({ mode: 'shadow' })).toBe('shadow');
    expect(modeOf({})).toBe('off');
    expect(modeOf({ mode: 'weird' as never })).toBe('off');
    expect(modeOf(null)).toBe('off');
  });
});

describe('off · shadow — the screen stays exactly as today', () => {
  for (const [label, view] of [
    ['shadow', { allowed: [row(A), row(B)], mode: 'shadow' }],
    ['off', { allowed: [row(A)], mode: 'off' }],
    ['old server without mode', { allowed: [row(A), row(B)] }],
    ['404 (switch off)', new ApiError(404, 'not_found', 'not found')],
  ] as const) {
    it(`renders nothing for ${label}`, async () => {
      const { listAllowedOperators } = mount(view as AllowedOperatorsView | Error);
      await waitFor(() => expect(listAllowedOperators).toHaveBeenCalled());
      await Promise.resolve();
      expect(screen.queryByTestId('agent-extra-devices')).toBeNull();
      expect(document.body.textContent).toBe('');
    });
  }

  it('does not even ask the admin-only route for a non-admin', async () => {
    const { listAllowedOperators } = mount({ allowed: [row(A), row(B)], mode: 'on' }, {}, false);
    await Promise.resolve();
    expect(listAllowedOperators).not.toHaveBeenCalled();
    expect(document.body.textContent).toBe('');
  });
});

describe('on — device list', () => {
  const ON: AllowedOperatorsView = { allowed: [row(A), row(B), row(C)], mode: 'on' };

  it('lists the default device first with counts, chips and the model hint', async () => {
    mount(ON);
    await screen.findByTestId('agent-extra-devices');
    expect(screen.getByTestId('agent-extra-devices-count').textContent).toBe('3대에서 돈다 (2대 켜짐)');
    const rows = screen.getAllByTestId('agent-extra-device-row');
    expect(rows[0]!.textContent).toContain('mac-a');
    expect(rows[0]!.textContent).toContain('기본');
    expect(rows[2]!.textContent).toContain('끊김');
    expect(rows[2]!.textContent).toContain('책임자 아님');
    expect(rows[1]!.textContent).not.toContain('책임자 아님');
    expect(screen.getByTestId('agent-extra-devices-model-hint').textContent).toBe('3대 모두 쓸 수 있는 모델·effort만 고를 수 있다.');
  });

  it('shows a not-effective row as 「돌지 않음」 and leaves it out of the count', async () => {
    mount({ allowed: [row(A), row(B, false)], mode: 'on' });
    await screen.findByTestId('agent-extra-devices');
    expect(screen.getByTestId('agent-extra-devices-count').textContent).toBe('1대에서 돈다 (1대 켜짐)');
    expect(screen.getAllByTestId('agent-extra-device-row')[1]!.textContent).toContain('돌지 않음');
    expect(screen.queryByTestId('agent-extra-devices-model-hint')).toBeNull();
  });

  it('restart all sends no operatorId and counts from the 202 operatorIds', async () => {
    const restartAgent = vi.fn(async () => ({ operatorId: A, operatorIds: [A, B] }));
    mount(ON, { restartAgent });
    fireEvent.click(await screen.findByText('전부 재시작'));
    await waitFor(() => expect(restartAgent).toHaveBeenCalledWith('ag', undefined));
    expect((await screen.findByTestId('agent-extra-devices-notice')).textContent).toContain('3대 중 2대에 재시작을 보냈다');
  });

  it('restart one sends that operatorId', async () => {
    const restartAgent = vi.fn(async () => ({ operatorId: B, operatorIds: [A, B, C] }));
    mount(ON, { restartAgent });
    fireEvent.click(await screen.findByLabelText('linux-b 메뉴'));
    fireEvent.click(screen.getByText('이 기기만 재시작'));
    await waitFor(() => expect(restartAgent).toHaveBeenCalledWith('ag', B));
    expect((await screen.findByTestId('agent-extra-devices-notice')).textContent).toBe('linux-b 만 재시작 중 — 다른 기기는 그대로 돈다.');
  });

  it('409 not_allowed_device explains and reloads the list at once', async () => {
    const restartAgent = vi.fn(async () => { throw new ApiError(409, 'not_allowed_device', 'x'); });
    const { listAllowedOperators } = mount(ON, { restartAgent });
    fireEvent.click(await screen.findByLabelText('linux-b 메뉴'));
    fireEvent.click(screen.getByText('이 기기만 재시작'));
    await waitFor(() => expect(listAllowedOperators).toHaveBeenCalledTimes(2));
    expect((await screen.findByTestId('agent-extra-devices-notice')).textContent).toContain('linux-b 는 이제 이 에이전트를 돌릴 수 있는 기기가 아니다');
  });

  it('the default device has no remove item; an added one does', async () => {
    const removeAllowedOperator = vi.fn(async () => undefined);
    const { listAllowedOperators } = mount(ON, { removeAllowedOperator });
    fireEvent.click(await screen.findByLabelText('mac-a 메뉴'));
    expect(screen.queryByText('목록에서 빼기')).toBeNull();
    fireEvent.click(screen.getByLabelText('linux-b 메뉴'));
    fireEvent.click(screen.getByText('목록에서 빼기'));
    await waitFor(() => expect(removeAllowedOperator).toHaveBeenCalledWith('ag', B));
    await waitFor(() => expect(listAllowedOperators).toHaveBeenCalledTimes(2));
  });

  it('a device held by a connection stays, and the notice names the connection', async () => {
    const held = new ApiError(409, 'device_held_by_lines', 'x', { error: { code: 'device_held_by_lines', credentialIds: ['c1', 'c2'] } });
    const removeAllowedOperator = vi.fn(async () => { throw held; });
    mount(ON, { removeAllowedOperator });
    fireEvent.click(await screen.findByLabelText('linux-b 메뉴'));
    fireEvent.click(screen.getByText('목록에서 빼기'));
    const notice = await screen.findByTestId('agent-extra-devices-notice');
    expect(notice.textContent).toContain('빼지 않았다: 「쓰는 차례」의 연결이 linux-b에 있어');
    expect(screen.getByLabelText('linux-b 메뉴')).toBeTruthy();

    const lines: Record<string, HeldLine> = { c1: { name: 'work', isKey: false }, c2: { name: 'key-1', isKey: true } };
    const say = (of: (id: string) => HeldLine | undefined, canEdit = true) => removeRefusalText(held, translator('ko'), 'linux-b', of, canEdit);
    const first = '빼지 않았다: 「쓰는 차례」의 연결(work, key-1)이 linux-b에 있어, 여기서 빼도 그 기기에서 돌 수 있다.';
    // 종류마다 멈추는 방법이 다르다 — 키는 그 기기만 뺀다.
    expect(say((id) => lines[id])).toBe(`${first} work: 「쓰는 차례」에서 뺀다. 다른 기기에서도 쓰지 않게 된다. key-1: 「기기 고르기」에서 linux-b만 뺀다.`);
    const onlyKeys = say((id) => ({ name: id, isKey: true }));
    expect(onlyKeys).toContain('c1, c2: 「기기 고르기」에서 linux-b만 뺀다.');
    expect(onlyKeys).not.toContain('「쓰는 차례」에서 뺀다');
    // 하나라도 모르는 줄이 있으면 이름을 빼고 말한다.
    const unnamed = say((id) => (id === 'c1' ? lines.c1 : undefined));
    expect(unnamed).not.toContain('work');
    expect(unnamed).toContain('API 키는 「기기 고르기」에서 이 기기만 빼고');
    // 「쓰는 차례」를 고칠 수 없는 관리자에게는 누가 고치는지 말한다.
    expect(say((id) => lines[id], false)).toBe(`${first} 이 에이전트의 책임자만 고칠 수 있다.`);
  });

  for (const [code, text] of [
    ['personal_on_foreign_operator', '더하지 못했다: 개인 자격증명을 쥔 에이전트는 책임자 자신의 기기에서만 돈다.'],
    ['no_credential_on_operator', '더하지 못했다: 그 기기에서 쓸 수 있는 연결이 없다.'],
    ['not_assigned', '더하지 못했다: 먼저 기본 기기를 정하라.'],
  ] as const) {
    it(`add refusal ${code} gets its own sentence`, async () => {
      const addAllowedOperator = vi.fn(async () => { throw new ApiError(409, code, 'x'); });
      mount(ON, { addAllowedOperator });
      fireEvent.click(await screen.findByText('＋ 기기 더하기'));
      const select = screen.getByLabelText('기기 고르기…') as HTMLSelectElement;
      // 이미 든 기기는 고르개에 없다.
      expect([...select.options].map((o) => o.value)).toEqual(['', D]);
      fireEvent.change(select, { target: { value: D } });
      fireEvent.click(screen.getByText('더하기'));
      await waitFor(() => expect(addAllowedOperator).toHaveBeenCalledWith('ag', D));
      expect((await screen.findByTestId('agent-extra-devices-notice')).textContent).toBe(text);
    });
  }

  it('a foreign device shows merge lines read-only with scopes only (security n1)', async () => {
    const getMergeAccounts = vi.fn(async () => ({
      operatorId: C, operatorIds: [A, B, C],
      report: { byScope: { 'acme/*': 'someone' }, reach: {}, reportedAt: '2026-12-01T00:00:00Z' },
    }));
    mount(ON, { getMergeAccounts });
    fireEvent.click(await screen.findByLabelText('mini-c 메뉴'));
    fireEvent.click(screen.getByText('머지 줄 보기'));
    const box = await screen.findByTestId('agent-extra-device-merge');
    expect(getMergeAccounts).toHaveBeenCalledWith('ag', C);
    // 칸은 읽는 중(「…」)에도 서 있다 — 읽은 줄이 그려질 때까지 기다린다.
    await waitFor(() => expect(box.textContent).toContain('acme/*'));
    expect(box.textContent).not.toContain('someone');
    expect(box.textContent).toContain('그 기기 주인만 바꿀 수 있다');
    expect(box.querySelector('select, input')).toBeNull();
  });
});

describe('RT6 — add a device together with a line (AG4)', () => {
  const view: AllowedOperatorsView = { allowed: [row(A)], mode: 'on' };
  const CRED = '11111111-1111-4111-8111-111111111111';
  function mountWith(extra: Record<string, unknown>, props: Record<string, unknown>) {
    const listAllowedOperators = vi.fn(async () => view);
    setController({ listAllowedOperators, ...extra } as unknown as Controller);
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin myId={ME} {...props} />);
  }
  async function pickB() {
    fireEvent.click(await screen.findByText('＋ 기기 더하기'));
    fireEvent.change(screen.getByLabelText('기기 고르기…'), { target: { value: B } });
    fireEvent.click(screen.getByText('더하기'));
  }

  it('no_credential_on_operator asks for a line instead of refusing, then sends device + line in one request', async () => {
    const addAllowedOperator = vi.fn()
      .mockRejectedValueOnce(new ApiError(409, 'no_credential_on_operator', 'no credential'))
      .mockResolvedValueOnce(undefined);
    const onChanged = vi.fn();
    const lineChoices = vi.fn(() => [{ id: CRED, name: '기기 로그인 · 로컬', kind: 'local' }]);
    mountWith({ addAllowedOperator }, { lineChoices, onChanged });
    await pickB();
    const box = await screen.findByTestId('agent-extra-devices-need-line');
    expect(box.textContent).toContain('linux-b');
    expect(screen.queryByTestId('agent-extra-devices-notice')).toBeNull();
    expect(addAllowedOperator).toHaveBeenLastCalledWith('ag', B);
    // 줄을 고르기 전에는 더하기가 잠긴다.
    expect((screen.getByText('더하기') as HTMLButtonElement).disabled).toBe(true);
    // 잠긴 버튼에서 포커스가 본문으로 빠지지 않는다 — 첫 줄로 옮기고, 안내는 화면 읽기에 알린다.
    // 포커스는 그린 뒤의 effect 가 옮긴다 — 칸이 보이는 순간에는 아직일 수 있다.
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText('기기 로그인 · 로컬')));
    expect(box.querySelector('[role="status"]')?.textContent).toContain('linux-b');
    fireEvent.click(screen.getByLabelText('기기 로그인 · 로컬'));
    fireEvent.click(screen.getByText('더하기'));
    await waitFor(() => expect(addAllowedOperator).toHaveBeenLastCalledWith('ag', B, CRED));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
    // `onChanged` 는 칸이 닫힌 화면보다 먼저 불릴 수 있다.
    await waitFor(() => expect(screen.queryByTestId('agent-extra-devices-need-line')).toBeNull());
  });

  it('cancel returns focus to the add button', async () => {
    mountWith({}, {});
    fireEvent.click(await screen.findByText('＋ 기기 더하기'));
    fireEvent.click(screen.getByText('취소'));
    expect(document.activeElement).toBe(screen.getByText('＋ 기기 더하기'));
  });

  it('a picked line that disappears or signs out on re-read no longer counts as picked', async () => {
    const addAllowedOperator = vi.fn().mockRejectedValue(new ApiError(409, 'no_credential_on_operator', 'no credential'));
    setController({ listAllowedOperators: vi.fn(async () => view), addAllowedOperator } as unknown as Controller);
    const ui = (needsLogin: boolean) => <ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin myId={ME}
      lineChoices={() => [{ id: CRED, name: 'team', kind: 'local', needsLogin }]} />;
    const { rerender } = render(ui(false));
    await pickB();
    fireEvent.click(await screen.findByLabelText('team'));
    expect((screen.getByText('더하기') as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByRole('radio').compareDocumentPosition(screen.getByText('더하기')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    rerender(ui(true));
    expect((screen.getByText('더하기') as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole('radio') as HTMLInputElement).checked).toBe(false);
  });

  it('with nothing to pick the refusal sentence stays', async () => {
    const addAllowedOperator = vi.fn().mockRejectedValue(new ApiError(409, 'no_credential_on_operator', 'no credential'));
    mountWith({ addAllowedOperator }, { lineChoices: () => [] });
    await pickB();
    expect((await screen.findByTestId('agent-extra-devices-notice')).textContent).toContain('쓸 수 있는 연결이 없다');
    expect(screen.queryByTestId('agent-extra-devices-need-line')).toBeNull();
  });

  it('a refusal of the device + line request is shown, not looped back into the picker', async () => {
    const addAllowedOperator = vi.fn()
      .mockRejectedValueOnce(new ApiError(409, 'no_credential_on_operator', 'no credential'))
      .mockRejectedValueOnce(new ApiError(409, 'no_credential_on_operator', 'no credential'));
    mountWith({ addAllowedOperator }, { lineChoices: () => [{ id: CRED, name: 'key-1 · API 키', kind: 'key' }] });
    await pickB();
    fireEvent.click(await screen.findByLabelText('key-1 · API 키'));
    fireEvent.click(screen.getByText('더하기'));
    expect((await screen.findByTestId('agent-extra-devices-notice')).textContent).toContain('쓸 수 있는 연결이 없다');
    expect(addAllowedOperator).toHaveBeenCalledTimes(2);
  });

  it('a line the account may not add gets its own sentence (credential_not_allowed)', async () => {
    const addAllowedOperator = vi.fn()
      .mockRejectedValueOnce(new ApiError(409, 'no_credential_on_operator', 'no credential'))
      .mockRejectedValueOnce(new ApiError(403, 'credential_not_allowed', 'that credential cannot be added'));
    mountWith({ addAllowedOperator }, { lineChoices: () => [{ id: CRED, name: 'work · 풀', kind: 'pool' }] });
    await pickB();
    fireEvent.click(await screen.findByLabelText('work · 풀'));
    fireEvent.click(screen.getByText('더하기'));
    const notice = await screen.findByTestId('agent-extra-devices-notice');
    expect(notice.textContent).toContain('그 연결의 주인만');
    expect(notice.textContent).not.toContain('that credential');
  });

  it('a device already known to have no usable line shows the picker without a refused request first', async () => {
    const addAllowedOperator = vi.fn(async () => undefined);
    mountWith({ addAllowedOperator }, {
      lineChoices: () => [{ id: CRED, name: '기기 로그인 · 로컬', kind: 'local' }],
      lineless: (id: string) => id === B,
    });
    fireEvent.click(await screen.findByText('＋ 기기 더하기'));
    fireEvent.change(screen.getByLabelText('기기 고르기…'), { target: { value: B } });
    expect((await screen.findByTestId('agent-extra-devices-need-line')).textContent).toContain('linux-b에서 쓸 수 없다');
    expect(addAllowedOperator).not.toHaveBeenCalled();
    fireEvent.click(screen.getByLabelText('기기 로그인 · 로컬'));
    fireEvent.click(screen.getByText('더하기'));
    await waitFor(() => expect(addAllowedOperator).toHaveBeenCalledWith('ag', B, CRED));
    // 다른 기기를 고르면 줄 고르기는 걷힌다.
  });

  it('「+ API 키 더하기」 opens the key form and reopens [더하기] (design B3)', async () => {
    const addAllowedOperator = vi.fn()
      .mockRejectedValueOnce(new ApiError(409, 'no_credential_on_operator', 'no credential'))
      .mockResolvedValueOnce(undefined);
    const onAddKey = vi.fn();
    // 고를 줄이 하나도 없어도 키를 넣을 수 있으면 거절 문구가 아니라 줄 고르기다.
    mountWith({ addAllowedOperator }, { lineChoices: () => [], onAddKey });
    await pickB();
    fireEvent.click(await screen.findByTestId('agent-extra-devices-add-key'));
    expect(onAddKey).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('agent-extra-devices-need-line')).toBeNull();
    expect((screen.getByText('더하기') as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByText('더하기'));
    await waitFor(() => expect(addAllowedOperator).toHaveBeenLastCalledWith('ag', B));
  });

  it('removing a device tells the list to reload (its pool lines go with it)', async () => {
    const removeAllowedOperator = vi.fn(async () => undefined);
    const onChanged = vi.fn();
    const listAllowedOperators = vi.fn(async () => ({ allowed: [row(A), row(B)], mode: 'on' as const }));
    setController({ listAllowedOperators, removeAllowedOperator } as unknown as Controller);
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin myId={ME} onChanged={onChanged} />);
    fireEvent.click(await screen.findByLabelText('linux-b 메뉴'));
    fireEvent.click(screen.getByText('목록에서 빼기'));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
    expect(removeAllowedOperator).toHaveBeenCalledWith('ag', B);
  });

  it('does not show what a new thread would use, only a warning when nothing works on a device (P4)', async () => {
    const listAllowedOperators = vi.fn(async () => ({ allowed: [row(A), row(B)], mode: 'on' as const }));
    setController({ listAllowedOperators } as unknown as Controller);
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin myId={ME}
      noLine={(id) => id === B} />);
    const marks = await screen.findAllByTestId('agent-extra-device-no-line');
    expect(marks.map((m) => m.textContent)).toEqual(['이 기기에서 쓸 연결 없음']);
    expect(marks.map((m) => m.getAttribute('title'))).toEqual(['이 기기에서 쓸 연결 없음']);
    expect(screen.queryByText(/새 스레드:/)).toBeNull();
    expect(screen.getByText('도는 기기')).toBeTruthy();
  });

  it('a device that refused to start is not counted as running, and says why', async () => {
    const listAllowedOperators = vi.fn(async () => ({ allowed: [row(A), row(B)], mode: 'on' as const }));
    setController({ listAllowedOperators } as unknown as Controller);
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin myId={ME}
      runnerOf={(id) => (id === B ? { state: 'refused', reason: 'local_consent_missing' } : { state: 'running', missingMcp: ['jira'] })} />);
    expect((await screen.findByTestId('agent-extra-devices-count')).textContent).toBe('1대에서 돈다 (1대 켜짐)');
    expect(screen.getByTestId('agent-extra-device-refused').textContent).toBe('✕ 시작 거절');
    expect(screen.getByTestId('agent-extra-device-refused').getAttribute('title')).toBe('local_consent_missing');
    expect(screen.getByTestId('agent-extra-device-refused-why').textContent).toContain('하크룸 설정');
    expect(screen.getByTestId('agent-extra-device-missing-mcp').textContent).toBe('이 기기에 정의가 없는 MCP를 빼고 돈다 — jira');
    // 고를 수 있는 모델은 거절한 기기까지 견준 것이라 대수를 줄이지 않고 그렇다고 적는다.
    expect(screen.getByTestId('agent-extra-devices-model-hint').textContent).toBe('기기 2대(시작을 거절한 기기 포함)가 모두 쓸 수 있는 모델·effort만 고를 수 있다.');
  });

  it('the default device is offline and the other one refused — nothing runs', async () => {
    const listAllowedOperators = vi.fn(async () => ({ allowed: [row(A), row(B)], mode: 'on' as const }));
    setController({ listAllowedOperators } as unknown as Controller);
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={[op(A, 'mac-a', false), op(B, 'mac-b', true)]} isAdmin myId={ME}
      runnerOf={(id) => (id === B ? { state: 'refused', reason: 'local_consent_missing' } : { state: 'offline' })} />);
    expect((await screen.findByTestId('agent-extra-devices-count')).textContent).toBe('0대에서 돈다 (0대 켜짐)');
  });

  it('a device whose runner state is unknown is still counted', async () => {
    const listAllowedOperators = vi.fn(async () => ({ allowed: [row(A), row(B)], mode: 'on' as const }));
    setController({ listAllowedOperators } as unknown as Controller);
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin myId={ME}
      runnerOf={(id) => (id === B ? { state: 'unknown' } : undefined)} />);
    expect((await screen.findByTestId('agent-extra-devices-count')).textContent).toBe('2대에서 돈다 (2대 켜짐)');
  });

  it('keeps only the chip when a pool row above already says why', async () => {
    const listAllowedOperators = vi.fn(async () => ({ allowed: [row(A), row(B)], mode: 'on' as const }));
    setController({ listAllowedOperators } as unknown as Controller);
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin myId={ME} whyShownAbove={() => true}
      runnerOf={(id) => (id === B ? { state: 'refused', reason: 'local_consent_missing' } : { state: 'running', missingMcp: ['jira'] })} />);
    expect((await screen.findByTestId('agent-extra-device-refused')).textContent).toBe('✕ 시작 거절');
    expect(screen.queryByTestId('agent-extra-device-refused-why')).toBeNull();
    expect(screen.queryByTestId('agent-extra-device-missing-mcp')).toBeNull();
  });

  it('⋯ 에서 기본 기기를 바꾸고 푼다 — 기본 기기가 있을 때만 목록이 그것까지 보인다고 알린다', async () => {
    setController({ listAllowedOperators: vi.fn(async () => ({ allowed: [row(A), row(B)], mode: 'on' })) } as unknown as Controller);
    const onMakeBase = vi.fn(async (): Promise<string | null> => '권한이 없다'); const onUnassign = vi.fn(async (): Promise<string | null> => '끊겼다'); const onListed = vi.fn();
    const ui = (base: string | null) => <ExtraDevicesSection agentId="ag" assignedOperatorId={base} operators={OPS} isAdmin myId={ME} onMakeBase={onMakeBase} onUnassign={onUnassign} onListed={onListed} />;
    const { rerender } = render(ui(A));
    await screen.findByTestId('agent-extra-devices');
    // 알림은 목록을 그린 뒤의 effect 가 보낸다.
    await waitFor(() => expect(onListed).toHaveBeenLastCalledWith(true));
    const menus = screen.getAllByRole('button', { name: /메뉴$/ });
    fireEvent.click(menus[0]!);
    expect(screen.queryByText('기본 기기로 바꾸기')).toBeNull();
    // 더한 기기도 함께 빠지므로, 누르기 전에 그 이름을 대고 묻는다.
    fireEvent.click(screen.getByText('기본 기기 비우기'));
    const ask = await screen.findByRole('dialog');
    expect(ask.textContent).toContain('더한 기기(linux-b)도 목록에서 함께 빠져');
    expect(onUnassign).not.toHaveBeenCalled();
    fireEvent.click(within(ask).getByText('취소'));
    expect(screen.queryByRole('dialog')).toBeNull();
    fireEvent.click(menus[0]!);
    fireEvent.click(screen.getByText('기본 기기 비우기'));
    fireEvent.click(within(await screen.findByRole('dialog')).getByText('기본 기기 비우기'));
    await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('끊겼다'));
    onUnassign.mockResolvedValueOnce(null);
    fireEvent.click(within(screen.getByRole('dialog')).getByText('기본 기기 비우기'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    fireEvent.click(menus[1]!);
    fireEvent.click(screen.getByText('기본 기기로 바꾸기'));
    await waitFor(() => expect(onMakeBase).toHaveBeenCalledWith(B));
    expect((await screen.findByTestId('agent-extra-devices-notice')).textContent).toBe('권한이 없다');
    rerender(ui(null));
    await waitFor(() => expect(onListed).toHaveBeenLastCalledWith(false));
  });

  it('더한 기기가 없으면 묻지 않고 기본 기기를 비운다', async () => {
    setController({ listAllowedOperators: vi.fn(async () => ({ allowed: [row(A)], mode: 'on' })) } as unknown as Controller);
    const onUnassign = vi.fn(async () => null);
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId={A} operators={OPS} isAdmin myId={ME} onUnassign={onUnassign} />);
    fireEvent.click(await screen.findByLabelText('mac-a 메뉴'));
    fireEvent.click(screen.getByText('기본 기기 비우기'));
    await waitFor(() => expect(onUnassign).toHaveBeenCalledOnce());
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});

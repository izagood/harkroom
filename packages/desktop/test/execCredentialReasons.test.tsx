// 「모델과 연결」 거절 까닭(시안 2판) — 실패 문구, 미리 끄는 [추가], 기기 이름, 짧은 한 줄 + 자세히.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, act, within } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import { usePrefsStore } from '../src/state/prefsStore';
import { useActiveStore } from '../src/state/communities';
import { Controller, getController, setController } from '../src/state/controller';
import { AgentExecCredentials, LINE_STATUS_POLL_MS } from '../src/components/settings/AgentExecCredentials';
import { ReasonNote } from '../src/components/settings/ReasonNote';
import { ApiError, RequestFailure, type ExecCredentialRow, type ExecLinesView } from '../src/lib/api';
import { poolPlace, saveFailure } from '../src/lib/poolPlace';
import { fakeApi } from './helpers/fakeApi';

const pool = (over: Partial<ExecCredentialRow> = {}): ExecCredentialRow => ({
  id: 'p1', name: 'team', kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: 'op-a', poolName: 'team', usable: true,
  mine: true, presenceDevices: 1, presence: [{ operatorId: 'op-b', usable: 1 }], ...over,
});
const OPS = [
  { id: 'op-a', name: 'my-macbook', label: null, ownerAccountId: 'u1', online: true },
  { id: 'op-b', name: 'office-mini', label: null, ownerAccountId: 'u1', online: true },
] as unknown as OperatorView[];
const lines = (poolDevices?: string[]): ExecLinesView => ({
  configured: true, harness: 'claude-code', deviceGate: false, limits: true, lines: [], devices: [], ...(poolDevices ? { poolDevices } : {}),
});
const fails = (e: unknown) => vi.fn(async () => { throw e; });

function mount(over: Record<string, unknown> = {}, isAdmin = true) {
  const api = fakeApi({
    execCredentials: vi.fn(async () => [pool()]),
    agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [] })),
    operators: vi.fn(async () => OPS),
    agentExecLines: vi.fn(async () => lines(['op-a'])),
    ...over,
  });
  const c = new Controller(api);
  setController(c);
  vi.spyOn(c, 'listAllowedOperators').mockImplementation((over.listAllowedOperators as never) ?? (async () => ({ mode: 'on', allowed: [] }) as never));
  render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit runsOnOperatorId="op-a" onOpenPermissions={() => undefined}
    devices={{ assignedOperatorId: 'op-a', operators: OPS, isAdmin, myId: 'u1' }} />);
  return api;
}
const addBtn = () => screen.findByTestId('exec-credential-add-p1');
const place = () => screen.findByTestId('exec-credential-place-p1');
const failure = () => screen.findByTestId('exec-credentials-save-failed');
const openDetail = (el: HTMLElement) => { fireEvent.click(within(el).getByRole('button', { expanded: false })); return within(el).getByTestId('reason-detail').textContent; };

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => {
  vi.useRealTimers();
  useActiveStore.getState().set({ me: null } as never);
  usePrefsStore.getState().setLocale('system');
  cleanup();
  setController(null as unknown as Controller);
});

describe('poolPlace — 확실히 알 때만 다른 기기라고 한다', () => {
  it('풀이 있는 기기와 에이전트의 기기를 둘 다 알 때만 가른다', () => {
    expect(poolPlace(pool(), ['op-a'])).toEqual({ kind: 'elsewhere', devices: ['op-b'] });
    expect(poolPlace(pool(), ['op-a', 'op-b'])).toEqual({ kind: 'on', devices: ['op-b'] });
    expect(poolPlace(pool(), null)).toEqual({ kind: 'unknown' });
    expect(poolPlace(pool({ presence: null, presenceDevices: null }), ['op-a'])).toEqual({ kind: 'unknown' });
    // 기기 수만 주고 어느 기기인지는 안 주는 서버 — 줄의 첫 기기로 짐작하지 않는다.
    expect(poolPlace(pool({ presence: undefined, presenceDevices: 2 }), ['op-c'])).toEqual({ kind: 'unknown' });
    expect(poolPlace(pool({ presence: [] }), ['op-a'])).toEqual({ kind: 'unknown' });
  });
  it('단계 고르기가 꺼진 서버는 줄의 기기로 가르고, 남의 풀·풀 아닌 줄에는 말하지 않는다', () => {
    const old = { mine: undefined, presence: undefined, presenceDevices: undefined };
    expect(poolPlace(pool(old), ['op-a'])).toEqual({ kind: 'on', devices: ['op-a'] });
    expect(poolPlace(pool(old), ['op-b'])).toEqual({ kind: 'elsewhere', devices: ['op-a'] });
    expect(poolPlace(pool({ mine: false }), ['op-a'])).toBeNull();
    expect(poolPlace(pool({ kind: 'key' }), ['op-a'])).toBeNull();
  });
});

it('saveFailure — 코드·상태·다시 읽었는지로 가른다', () => {
  expect(saveFailure(new ApiError(403, 'pool_not_on_agent_device', ''), true)).toBe('otherDevice');
  expect(saveFailure(new ApiError(403, 'forbidden', ''), true)).toBe('forbidden');
  expect(saveFailure(new ApiError(404, 'not_found', ''), true)).toBe('refused');
  expect(saveFailure(new ApiError(503, 'unknown', ''), true)).toBe('server');
  expect(saveFailure(new ApiError(500, 'unknown', ''), false)).toBe('unknownServer');
  expect(saveFailure(new RequestFailure('unreachable', ''), true)).toBe('unknown');
});

describe('[추가] 버튼', () => {
  it('다른 기기에만 있으면 끄고, 눌러도 요청하지 않으며, [+ 기기 더하기]가 그 기기를 고른 채 연다', async () => {
    const api = mount();
    const b = await addBtn();
    expect(b.getAttribute('aria-disabled')).toBe('true');
    fireEvent.click(b);
    expect(api.allowAgentExecCredential).not.toHaveBeenCalled();
    const note = await place();
    expect(note.textContent).toContain('다른 기기에만 있음');
    expect(document.getElementById(b.getAttribute('aria-describedby')!)!.textContent).toBe('다른 기기에만 있음');
    const go = await within(note).findByRole('button', { name: '＋ 기기 더하기' });
    expect(note.textContent).not.toContain('office-mini');
    expect(openDetail(note)).toBe('office-mini에만 있어 지금은 더할 수 없다.이 에이전트가 일하는 기기: my-macbookoffice-mini에서도 일하게 하면 더할 수 있다.');
    fireEvent.click(go);
    expect((await screen.findByLabelText('기기 고르기…') as HTMLSelectElement).value).toBe('op-b');
  });

  it('일하는 기기에 있으면 켜 두고 기기 이름만 적는다', async () => {
    const api = mount({ agentExecLines: vi.fn(async () => lines(['op-a', 'op-b'])) });
    expect((await place()).textContent).toBe('✓office-mini에 있음');
    fireEvent.click(await addBtn());
    await waitFor(() => expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'p1'));
  });

  describe('기기에서 사라진 풀 — 적는 기기는 지금 있는 기기만, [추가] 판정은 그대로', () => {
    const at = (operatorId: string, n: number) => ({ operatorId, usable: n, accounts: n });
    const show = async (presence: ExecCredentialRow['presence'], runs: string[]) => {
      mount({ execCredentials: vi.fn(async () => [pool({ presenceDevices: presence!.length, presence })]), agentExecLines: vi.fn(async () => lines(runs)) });
      return { note: await place(), off: (await addBtn()).getAttribute('aria-disabled') === 'true' };
    };
    it('모두 사라졌으면 「가진 기기 없음」이고 기기 더하기를 권하지 않는다', async () => {
      const on = await show([at('op-a', 0)], ['op-a']);
      expect(on.note.textContent).toBe('!가진 기기 없음');
      expect(on.off).toBe(false);
      cleanup();
      const elsewhere = await show([at('op-b', 0)], ['op-a']);
      expect(elsewhere.note.textContent).toBe('!가진 기기 없음');
      expect(elsewhere.off).toBe(true);
    });
    it('남은 기기만 센다', async () => {
      const { note, off } = await show([at('op-a', 0), at('op-b', 1)], ['op-a', 'op-b']);
      expect(note.textContent).toBe('✓office-mini에 있음');
      expect(off).toBe(false);
    });
    it('일하는 기기에서만 사라졌으면 「다른 기기에만 있음」이고 [추가]는 켜 둔다', async () => {
      const { note, off } = await show([at('op-a', 0), at('op-b', 1)], ['op-a']);
      expect(note.textContent).toBe('!다른 기기에만 있음');
      expect(off).toBe(false);
    });
    it('「○○에만 있음」에도 사라진 기기는 적지 않는다', async () => {
      const { note, off } = await show([at('op-b', 1), at('op-c', 0)], ['op-a']);
      expect(off).toBe(true);
      expect(openDetail(note)).toContain('office-mini에만 있어');
      cleanup();
      const swapped = await show([at('op-a', 0), at('op-b', 1)], ['op-c']);
      expect(openDetail(swapped.note)).toContain('office-mini에만 있어');
      expect(swapped.note.textContent).not.toContain('my-macbook');
    });
  });

  it('옛 서버(poolDevices 없음)면 모르는 것이다 — 켜 둔다', async () => {
    const api = mount({ agentExecLines: vi.fn(async () => lines()) });
    expect((await place()).textContent).toContain('어느 기기에 있는지 확인 못 함');
    const b = await addBtn();
    expect(b.getAttribute('aria-disabled')).toBeNull();
    fireEvent.click(b);
    await waitFor(() => expect(api.allowAgentExecCredential).toHaveBeenCalled());
  });

  it('기기 더하기가 꺼진 서버·관리자가 아님·이름을 모름이면 버튼 없이 까닭이 다르다', async () => {
    mount({ listAllowedOperators: vi.fn(async () => ({ mode: 'off', allowed: [] })) });
    await waitFor(async () => expect(within(await place()).queryByRole('button', { name: '＋ 기기 더하기' })).toBeNull());
    expect(openDetail(await place())).toContain('기본 기기를 바꿔야 한다: my-macbook → office-mini');
    cleanup();
    mount({}, false);
    expect(openDetail(await place())).toContain('관리자에게 office-mini도 더해 달라고');
    cleanup();
    mount({ operators: fails(new ApiError(500, 'x', '')) });
    const note = await place();
    expect((await addBtn()).getAttribute('aria-disabled')).toBe('true');
    expect(openDetail(note)).toContain('기기 이름은 불러오지 못했다.');
  });
});

describe('실패 문구 — 누른 줄 아래에 진짜 까닭', () => {
  const unknownPlace = { agentExecLines: vi.fn(async () => lines()) };
  const tryAdd = async (e: unknown, over: Record<string, unknown> = {}) => {
    const api = mount({ ...unknownPlace, allowAgentExecCredential: fails(e), ...over });
    fireEvent.click(await addBtn());
    return api;
  };

  it('다른 기기의 풀·그 밖의 403·서버 오류·응답 없음을 가른다', async () => {
    await tryAdd(new ApiError(403, 'pool_not_on_agent_device', ''));
    expect((await failure()).textContent).toContain('더하지 못함 · 다른 기기에만 있음');
    expect(screen.getByTestId('exec-credential-p1').contains(await failure())).toBe(true);
    // 실패가 서면 그 줄의 다른 안내는 숨는다.
    expect(screen.queryByTestId('exec-credential-place-p1')).toBeNull();
    cleanup();
    // 옛 서버는 다른 기기의 풀도 이 403 이다 — 책임자 탓으로 단정하지 않는다.
    await tryAdd(new ApiError(403, 'forbidden', ''));
    expect((await failure()).textContent).toContain('더하지 못함 · 서버가 거절함');
    expect((await failure()).textContent).not.toContain('책임자');
    expect(openDetail(await failure())).toContain('일하는 기기에 있는지 확인한다');
    expect(within(await failure()).getByRole('button', { name: '권한 탭 열기' })).toBeTruthy();
    cleanup();
    await tryAdd(new ApiError(502, 'unknown', ''));
    expect((await failure()).textContent).toContain('더하지 못함 · 서버 오류');
    cleanup();
    const api = await tryAdd(new RequestFailure('unreachable', ''));
    expect((await failure()).textContent).toContain('더했는지 확인 못 함 · 서버 응답 없음');
    expect((await failure()).getAttribute('data-mark')).toBe('unknown');
    fireEvent.click(within(await failure()).getByRole('button', { name: '다시 시도' }));
    await waitFor(() => expect(api.allowAgentExecCredential).toHaveBeenCalledTimes(2));
  });

  it.each(['기기를 더한 뒤 다시 읽기', '60초마다 다시 읽기'])('다른 기기라 거절된 풀이 일하는 기기에 있게 되면 실패가 사라진다 — %s', async (how) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let where = 'op-a';
    let runs = ['op-a'];
    const moved = () => pool({ presence: [{ operatorId: where, usable: 1 }] });
    mount({
      execCredentials: vi.fn(async () => [moved()]),
      agentExecLines: vi.fn(async () => lines(runs)),
      allowAgentExecCredential: vi.fn(async () => { where = 'op-b'; throw new ApiError(403, 'pool_not_on_agent_device', ''); }),
    });
    fireEvent.click(await addBtn());
    const note = await failure();
    // 아직 다른 기기에 있으면 다시 읽어도 남는다.
    await act(async () => { await vi.advanceTimersByTimeAsync(LINE_STATUS_POLL_MS); });
    expect(screen.queryByTestId('exec-credentials-save-failed')).not.toBeNull();
    if (how === '60초마다 다시 읽기') {
      runs = ['op-a', 'op-b'];
      await act(async () => { await vi.advanceTimersByTimeAsync(LINE_STATUS_POLL_MS); });
    } else {
      vi.spyOn(getController(), 'addAllowedOperator').mockImplementation((async () => { runs = ['op-a', 'op-b']; }) as never);
      fireEvent.click(await within(note).findByRole('button', { name: '＋ 기기 더하기' }));
      await screen.findByLabelText('기기 고르기…');
      fireEvent.click(screen.getByRole('button', { name: '더하기' }));
    }
    await waitFor(() => expect(screen.queryByTestId('exec-credentials-save-failed')).toBeNull());
    expect((await place()).textContent).toBe('✓office-mini에 있음');
    expect((await addBtn()).getAttribute('aria-disabled')).toBeNull();
  });

  it('풀이 있는 기기를 모르는 채 거절되면 자세히에 일하는 기기만 적는다', async () => {
    await tryAdd(new ApiError(403, 'pool_not_on_agent_device', ''), {
      execCredentials: vi.fn(async () => [pool({ presence: null, presenceDevices: null })]), agentExecLines: vi.fn(async () => lines(['op-a'])),
    });
    expect(within(await failure()).queryByRole('button', { name: '＋ 기기 더하기' })).toBeNull();
    expect(openDetail(await failure())).toBe('이 에이전트가 일하지 않는 기기에만 있어 지금은 더할 수 없다.이 에이전트가 일하는 기기: my-macbook');
  });

  it('실패했어도 다시 읽은 목록에 그 연결이 있으면 실패를 보이지 않는다', async () => {
    let added = false;
    await tryAdd(null, {
      allowAgentExecCredential: vi.fn(async () => { added = true; throw new RequestFailure('unreachable', ''); }),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: added ? [pool({ position: 0 })] : [] })),
    });
    await screen.findByTestId('exec-credential-remove-p1');
    expect(screen.queryByTestId('exec-credentials-save-failed')).toBeNull();
  });

  it('서버 오류 뒤 목록도 못 읽으면 「확인 못 함」이고 목록은 남는다. 다시 연결되면 새로 읽어 답을 낸다', async () => {
    let down = false;
    let added = false;
    const api = await tryAdd(null, {
      allowAgentExecCredential: vi.fn(async () => { down = true; throw new ApiError(500, 'x', ''); }),
      agentExecCredentials: vi.fn(async () => { if (down) throw new ApiError(500, 'x', ''); return { configured: true, credentials: added ? [pool({ position: 0 })] : [] }; }),
    });
    expect((await failure()).textContent).toContain('더했는지 확인 못 함 · 서버 오류');
    expect(screen.queryByTestId('exec-credentials-error')).toBeNull();
    down = false;
    act(() => { window.dispatchEvent(new Event('online')); });
    await waitFor(async () => expect((await failure()).textContent).toContain('더하지 못함 · 서버 오류'));
    // 응답을 못 받은 저장이 실은 됐으면, 다시 연결된 뒤 실패가 사라지고 그 줄이 목록에 선다.
    (api.allowAgentExecCredential as ReturnType<typeof vi.fn>).mockImplementation(async () => { down = true; throw new RequestFailure('unreachable', ''); });
    fireEvent.click(within(await failure()).getByRole('button', { name: '다시 시도' }));
    await waitFor(async () => expect((await failure()).textContent).toContain('서버 응답 없음'));
    down = false;
    added = true;
    act(() => { window.dispatchEvent(new Event('online')); });
    await screen.findByTestId('exec-credential-remove-p1');
    expect(screen.queryByTestId('exec-credentials-save-failed')).toBeNull();
  });

  it.each(['저장 요청을 기다리는 동안', '저장이 실패해 목록을 다시 읽는 동안', '「확인 못 함」이 그려진 바로 뒤'])('다시 연결된 신호가 일찍 와도 목록을 새로 읽어 답을 낸다 — %s', async (when) => {
    let down = false;
    let saved = false;
    const online = () => { down = false; window.dispatchEvent(new Event('online')); };
    let failSave = () => {};
    let failRead = () => {};
    const saving = new Promise<void>((_, no) => { failSave = () => no(new ApiError(500, 'x', '')); });
    const reading = new Promise<never>((_, no) => { failRead = () => no(new ApiError(500, 'x', '')); });
    const api = mount({
      ...unknownPlace,
      allowAgentExecCredential: vi.fn(async () => { try { await saving; } finally { saved = true; down = true; } }),
      // 저장이 실패한 뒤 처음 읽기만 붙잡았다가 떨어뜨린다. 그 뒤로는 연결돼 있으면 읽힌다.
      agentExecCredentials: vi.fn(async () => {
        if (saved) { saved = false; return reading; }
        if (down) throw new ApiError(500, 'x', '');
        return { configured: true, credentials: [] };
      }),
    });
    fireEvent.click(await addBtn());
    await waitFor(() => expect(api.allowAgentExecCredential).toHaveBeenCalled());
    const seen = vi.fn();
    // 화면이 바뀐 직후(그린 뒤에 도는 effect 보다 앞)에 신호를 쏜다.
    const watch = new MutationObserver(() => {
      if (seen.mock.calls.length > 0 || !document.body.textContent!.includes('더했는지 확인 못 함')) return;
      seen();
      if (when === '「확인 못 함」이 그려진 바로 뒤') online();
    });
    watch.observe(document.body, { childList: true, subtree: true, characterData: true });
    try {
      if (when === '저장 요청을 기다리는 동안') online();
      const reads = vi.mocked(api.agentExecCredentials).mock.calls.length;
      failSave();
      await waitFor(() => expect(vi.mocked(api.agentExecCredentials).mock.calls.length).toBeGreaterThan(reads));
      if (when === '저장 요청을 기다리는 동안') down = false;
      if (when === '저장이 실패해 목록을 다시 읽는 동안') online();
      failRead();
      await waitFor(async () => expect((await failure()).textContent).toContain('더하지 못함 · 서버 오류'));
      expect(seen).toHaveBeenCalled();
    } finally { watch.disconnect(); }
  });

  it('빼기의 403 은 「바꾸지 못함」이고, 문구는 영어도 있다', async () => {
    usePrefsStore.getState().setLocale('en');
    mount({
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [pool({ position: 0 })] })),
      disallowAgentExecCredential: fails(new ApiError(403, 'forbidden', '')),
    });
    fireEvent.click(await screen.findByTestId('exec-credential-remove-p1'));
    expect((await failure()).textContent).toContain('Not changed · the server refused');
    expect(openDetail(await failure())).toContain('Only this agent’s owner can edit.');
    cleanup();
    mount();
    expect((await place()).textContent).toContain('Only on another device');
    cleanup();
    await tryAdd(new RequestFailure('unreachable', ''));
    expect((await failure()).textContent).toContain('Can’t tell if it was added · no response');
  });
});

describe('기기 이름', () => {
  it('쓸 수 있는 기기의 이름을 못 읽었으면 ✓ 없이 글자만 적고, 못 쓰는 기기의 ✕ 와 까닭은 둔다', async () => {
    const local = { ...pool(), id: 'l', name: 'local', kind: 'local', harnesses: [], operatorId: null, poolName: null, position: 0 } as ExecCredentialRow;
    mount({
      operators: fails(new ApiError(500, 'x', '')),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [local] })),
      agentExecLines: vi.fn(async () => ({ ...lines(['op-a']), lines: [{ id: 'l', kind: 'local', position: 0, isDefault: true, humanPins: 0,
        devices: [{ operatorId: 'op-a', usable: true }, { operatorId: 'op-b', usable: false, why: 'device_unusable' }] }] })),
    });
    const row = await screen.findByTestId('exec-credential-devices-l');
    expect(row.querySelector('[data-usable="true"]')!.textContent).toBe('이름을 불러오지 못함');
    expect(row.querySelector('[data-usable="false"]')!.textContent).toContain('✕ 이름을 불러오지 못함');
  });

  it('주인을 안 주는 서버면 다시 읽기만 실패해도 남의 풀에 기기 안내가 없고, 처음부터 못 읽었으면 모름이다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let down = false;
    const others = [OPS[0]!, { ...OPS[1]!, ownerAccountId: 'u2' }];
    const over = {
      execCredentials: vi.fn(async () => [pool({ mine: undefined, presence: undefined, presenceDevices: undefined, operatorId: 'op-b' })]),
      operators: vi.fn(async () => { if (down) throw new ApiError(500, 'x', ''); return others; }),
    };
    useActiveStore.getState().set({ me: { id: 'u1' } as never });
    mount(over);
    await addBtn();
    expect(screen.queryByTestId('exec-credential-place-p1')).toBeNull();
    down = true;
    await act(async () => { await vi.advanceTimersByTimeAsync(LINE_STATUS_POLL_MS); });
    await screen.findByTestId('exec-devices-stale');
    expect(screen.queryByTestId('exec-credential-place-p1')).toBeNull();
    cleanup();
    mount(over);
    expect((await place()).textContent).toContain('어느 기기에 있는지 확인 못 함');
    expect((await addBtn()).getAttribute('aria-disabled')).toBeNull();
  });

  it('처음부터 못 읽으면 띠 대신 안내가 서고, [다시 시도]가 다시 읽는다', async () => {
    let down = true;
    mount({ operators: vi.fn(async () => { if (down) throw new ApiError(500, 'x', ''); return OPS; }) });
    const note = await screen.findByTestId('exec-devices-failed');
    expect(note.textContent).toContain('기기 목록을 불러오지 못함');
    expect(screen.queryByText(/알 수 없는 기기/)).toBeNull();
    down = false;
    fireEvent.click(within(note).getByRole('button', { name: '다시 시도' }));
    await waitFor(() => expect(screen.getByTestId('exec-run-band').textContent).toBe('✓my-macbook에서 일한다'));
  });

  it('다시 읽기만 실패하면 이름을 남기고, 성공하면 이름도 새로 고친다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let read: () => OperatorView[] = () => OPS;
    mount({ operators: vi.fn(async () => read()) });
    await waitFor(() => expect(screen.getByTestId('exec-run-band').textContent).toBe('✓my-macbook에서 일한다'));
    read = () => { throw new ApiError(500, 'x', ''); };
    await act(async () => { await vi.advanceTimersByTimeAsync(LINE_STATUS_POLL_MS); });
    expect((await screen.findByTestId('exec-devices-stale')).textContent).toContain('기기 상태를 새로 읽지 못함');
    expect(screen.getByTestId('exec-run-band').textContent).toBe('✓my-macbook에서 일한다');
    expect(screen.getByTestId('agent-extra-devices').textContent).toContain('상태 모름');
    read = () => [{ ...OPS[0]!, label: '새 이름' }, OPS[1]!];
    await act(async () => { await vi.advanceTimersByTimeAsync(LINE_STATUS_POLL_MS); });
    await waitFor(() => expect(screen.getByTestId('exec-run-band').textContent).toBe('✓새 이름에서 일한다'));
    expect(screen.queryByTestId('exec-devices-stale')).toBeNull();
  });
});

describe('ReasonNote — 짧은 한 줄 + 자세히', () => {
  const setup = (peek = false) => render(<div style={{ overflow: 'hidden' }} data-testid="box"><ReasonNote testId="n" mark="no" short="짧은 까닭" detail={['긴 설명']} peek={peek} /></div>);
  const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

  it('누르면 그 자리에 펼쳐지고 Esc 로 닫힌다 — 그 Esc 는 바깥으로 나가지 않는다', () => {
    setup();
    const outer = vi.fn();
    document.addEventListener('keydown', outer);
    const b = screen.getByRole('button', { expanded: false });
    expect(screen.queryByText('긴 설명')).toBeNull();
    fireEvent.click(b);
    expect(screen.getByTestId('n').contains(screen.getByText('긴 설명'))).toBe(true);
    fireEvent.keyDown(b, { key: 'Escape' });
    expect(screen.queryByText('긴 설명')).toBeNull();
    expect(outer).not.toHaveBeenCalled();
    document.removeEventListener('keydown', outer);
  });

  it('마우스를 올리면 상자 밖(body)에 뜨고, 설명 위로 옮겨도 남고, 눌러 닫으면 나갔다 와야 다시 뜬다', async () => {
    vi.useFakeTimers();
    setup();
    const n = screen.getByTestId('n');
    fireEvent.mouseEnter(n);
    await wait(200);
    expect(screen.queryByTestId('reason-pop')).toBeNull();
    await wait(150);
    const pop = screen.getByTestId('reason-pop');
    expect(screen.getByTestId('box').contains(pop)).toBe(false);
    fireEvent.mouseLeave(n);
    fireEvent.mouseEnter(pop);
    await wait(500);
    expect(screen.queryByTestId('reason-pop')).not.toBeNull();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(screen.queryByTestId('reason-pop')).toBeNull();
    fireEvent.mouseLeave(n);
    await wait(200);
    fireEvent.mouseEnter(n);
    await wait(350);
    expect(screen.queryByTestId('reason-pop')).not.toBeNull();
  });

  it('옆의 꺼진 버튼에 올려도 뜬다', async () => {
    vi.useFakeTimers();
    setup(true);
    await wait(350);
    expect(screen.getByTestId('reason-pop').textContent).toBe('긴 설명');
  });
});

describe('기기를 더할 때 고르는 연결 목록', () => {
  const inList = pool({ id: 'p0', name: 'first', presence: [{ operatorId: 'op-a', usable: 1 }] });
  const auto = (id: string, hex: string, poolName: string, over: Partial<ExecCredentialRow> = {}) => pool({ id, name: `claude-code pool ${hex}`, poolName, ...over });
  const login = (id: string, hex: string, operatorId: string) => pool({ id, name: `claude-code login ${hex}`, kind: 'local', operatorId, poolName: null, presence: null, presenceDevices: null });
  const open = async (rows: ExecCredentialRow[], ops = OPS) => {
    mount({
      execCredentials: vi.fn(async () => [inList, ...rows]),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [{ ...inList, position: 0 }] })),
      operators: vi.fn(async () => ops),
      addAllowedOperator: vi.fn(async () => { throw new ApiError(409, 'no_credential_on_operator', 'x'); }),
    });
    fireEvent.click(within(await screen.findByTestId('agent-extra-devices')).getByText('＋ 기기 더하기'));
    fireEvent.change(screen.getByLabelText('기기 고르기…'), { target: { value: 'op-b' } });
  };
  const box = () => screen.findByTestId('agent-extra-devices-need-line');

  it('풀 이름·기기 이름으로 묶어 보이고, 고른 기기에서 못 쓰는 줄은 뺀다', async () => {
    await open([
      auto('p1', 'aaaaaa', 'work'),
      auto('p2', 'bbbbbb', 'elsewhere', { presence: [{ operatorId: 'op-a', usable: 1 }] }),
      login('l1', 'cccccc', 'op-b'), login('l2', 'dddddd', 'op-a'),
      pool({ id: 'k1', kind: 'key', name: 'API key · api.example.com · 0a1b2c3d', poolName: null, operatorId: null }),
    ]);
    const el = await box();
    expect(within(el).getByTestId('agent-extra-devices-lines-pool').textContent).toBe('구독workClaude');
    expect(within(el).getByTestId('agent-extra-devices-lines-local').textContent).toBe('기기 로그인office-mini에 로그인한 계정Claude');
    expect(within(el).getByTestId('agent-extra-devices-lines-key').textContent).toBe('API 키api.example.comClaude');
  });

  it('로그인된 계정이 없는 구독은 남기되 고를 수 없고, 고를 것이 없으면 그렇다고 적는다', async () => {
    await open([auto('p1', 'aaaaaa', 'work', { presence: [{ operatorId: 'op-b', usable: 0 }] })]);
    const el = await box();
    expect(el.textContent).toContain('✗ 로그인 필요');
    expect((within(el).getByRole('radio') as HTMLInputElement).disabled).toBe(true);
    expect(el.textContent).toContain('쓸 수 있는 연결이 없다');
  });

  it('고른 기기에서 사라진 구독은 「로그인 필요」로 남기지 않고 뺀다', async () => {
    await open([auto('p1', 'aaaaaa', 'work', { presence: [{ operatorId: 'op-b', usable: 0, accounts: 0 }] })]);
    const el = await box();
    expect(el.textContent).not.toContain('로그인 필요');
    expect(el.textContent).not.toContain('work');
  });

  it('고른 기기가 끊겨 있으면 구독을 거르지 않는다 — 어느 풀이 있는지 모른다', async () => {
    await open([auto('p2', 'bbbbbb', 'elsewhere', { presence: [{ operatorId: 'op-a', usable: 1 }] })],
      OPS.map((o) => (o.id === 'op-b' ? { ...o, online: false } : o)));
    fireEvent.click(screen.getByText('더하기'));
    expect((await box()).textContent).toContain('elsewhere');
  });
});

describe('기기가 붙거나 끊기면 다음 주기를 기다리지 않고 다시 읽는다', () => {
  const signal = () => act(async () => { useActiveStore.getState().set({ operatorsRevision: useActiveStore.getState().operatorsRevision + 1 }); });
  const off = OPS.map((o) => (o.id === 'op-b' ? { ...o, online: false } : o));
  const openList = async (operators: () => Promise<OperatorView[]>) => {
    const api = mount({ operators: vi.fn(operators) });
    fireEvent.click(within(await screen.findByTestId('agent-extra-devices')).getByText('＋ 기기 더하기'));
    return api;
  };
  const choices = () => screen.getByLabelText('기기 고르기…').textContent;

  it('다시 붙으면 「끊김」이 바로 사라지고, 못 읽으면 있던 이름을 둔다', async () => {
    let read = async () => off;
    await openList(() => read());
    expect(choices()).toContain('office-mini (끊김)');
    read = async () => { throw new Error('x'); };
    await signal();
    expect(choices()).toContain('office-mini');
    read = async () => OPS;
    await signal();
    expect(choices()).toContain('office-mini');
    expect(choices()).not.toContain('끊김');
  });

  it('끊김과 다시 붙음이 잇달아 오면 늦게 닿은 앞 읽기를 버린다', async () => {
    let read: () => Promise<OperatorView[]> = async () => OPS;
    await openList(() => read());
    let late: (rows: OperatorView[]) => void = () => undefined;
    read = () => new Promise((resolve) => { late = resolve; });
    await signal();
    read = async () => OPS;
    await signal();
    await act(async () => { late(off); });
    expect(choices()).toContain('office-mini');
    expect(choices()).not.toContain('끊김');
  });
});

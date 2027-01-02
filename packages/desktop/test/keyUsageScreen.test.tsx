/** 설정 › AI 연결의 「API 키 사용량」 — 꺼짐·옛 서버·읽기 실패를 가르고, 모르는 값을 0 으로 적지 않는다. */
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { ProviderAccountsSettings } from '../src/components/settings/ProviderAccountsSettings';
import { forgetKeyUsageSeen, useKeyUsage } from '../src/components/settings/useKeyUsage';
import { ApiError, type ExecKeyRow } from '../src/lib/api';
import { parseKeyUsage } from '../src/lib/keyUsage';
import { useActiveStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';
import { goneKey, keyUsage, kst, model, usageKey } from './helpers/keyUsageData';

const key = (id: string, provider = 'anthropic', agentIds = ['a1']): ExecKeyRow => ({ id, name: id, baseUrl: `https://api.${provider}.com`, provider, harnesses: ['claude-code'], kept: true, secretId: `s-${id}`, agentIds });
function setup(answer: (days: number) => unknown, keys: ExecKeyRow[] = [key('k1')], over: Record<string, unknown> = {}) {
  const api = {
    baseUrl: 'https://example.com', execCredentials: vi.fn(async () => []), execKeys: vi.fn(async () => keys),
    keyUsage: vi.fn(async (days: number) => answer(days)), deleteExecKey: vi.fn(async () => undefined), execKeyImpactOfKey: vi.fn(async () => []), ...over,
  };
  setController({ api, operators: vi.fn(async () => []), listAgents: vi.fn(async () => []) } as unknown as Controller);
  useActiveStore.getState().set({ me: acc('u1', 'hana'), accounts: { u1: acc('u1', 'hana'), a1: acc('a1', 'writer') } } as never);
  render(<ProviderAccountsSettings />);
  return api;
}
const card = async (id = 'k1') => screen.findByTestId(`ai-key-${id}`);
const period = () => screen.getByTestId('key-usage-period').textContent;
const pick = (name: RegExp) => fireEvent.click(screen.getByRole('radio', { name }));
const some = [model('m-large', 1_000_000, 200_000, { cacheRead: 213_900_000 }), model('m-small', 840, 3_900)];
/** 수 칸이 하나라도 섰는가. */
const numbers = () => screen.queryAllByTestId(/^key-usage-(input|output|cacheRead|cacheWrite)$/);

beforeEach(() => { localStorage.clear(); forgetKeyUsageSeen(); usePrefsStore.getState().setLocale('ko'); });
afterEach(() => { cleanup(); vi.restoreAllMocks(); useActiveStore.getState().reset(); usePrefsStore.getState().setLocale('system'); setController(null as unknown as Controller); });

describe('꺼짐 · 옛 서버 · 읽기 실패', () => {
  it.each([
    ['꺼진 서버', () => ({ enabled: false })],
    ['길이 없는 서버(404)', () => { throw new ApiError(404, 'not_found', 'x'); }],
  ])('%s에서는 앞 모습의 키 줄만 선다 — 수도 오류도 없다', async (_n, answer) => {
    const api = setup(answer);
    await waitFor(() => expect(screen.queryByText('API 키 사용량')).toBeNull());
    await waitFor(() => expect(api.keyUsage).toHaveBeenCalled());
    expect(within(await card()).getByRole('button', { name: /쓸 에이전트 고치기/ })).toBeTruthy();
    expect(numbers()).toHaveLength(0);
    expect(screen.queryByTestId('key-usage-error')).toBeNull();
    expect(screen.queryByTestId('key-usage-none')).toBeNull();
  });
  it.each([
    ['500', () => { throw new ApiError(500, 'internal', 'x'); }],
    ['모르는 모양의 답', () => ({ enabled: true, days: 7, from: '2026-12-25', keys: [{ credentialId: 'k1', models: [{ model: 'm' }] }] })],
  ])('%s이면 못 읽었다고 말하고 수를 비운다. 키 메뉴는 그대로 쓰고, 다시 시도하면 선다', async (_n, answer) => {
    let now: (d: number) => unknown = answer;
    setup((d) => now(d));
    expect((await screen.findByTestId('key-usage-error')).textContent).toContain('API 키 사용량을 불러오지 못했다');
    expect(numbers()).toHaveLength(0);
    expect(screen.queryByTestId('key-usage-none')).toBeNull();
    fireEvent.click(within(await card()).getByRole('button', { name: 'Anthropic API 키 동작' }));
    expect(screen.getAllByRole('menuitem').map((m) => m.textContent)).toEqual(['쓸 에이전트 고치기', '설정 고치기', '지우기…']);
    now = (d) => keyUsage(d, [usageKey('k1', some)]);
    fireEvent.click(screen.getByRole('button', { name: '다시 시도' }));
    await waitFor(() => expect(numbers()).toHaveLength(4));
    expect(screen.queryByTestId('key-usage-error')).toBeNull();
  });
  it('다른 기간을 못 읽으면 앞 기간의 수를 그 아래에 두지 않는다', async () => {
    setup((d) => { if (d === 30) throw new ApiError(500, 'internal', 'x'); return keyUsage(d, [usageKey('k1', some)]); });
    await waitFor(() => expect(numbers()).toHaveLength(4));
    pick(/30일/);
    await screen.findByTestId('key-usage-error');
    expect(numbers()).toHaveLength(0);
    expect(period()).toBe('');
  });
  it('켜진 줄 아는 서버를 읽는 동안에는 키 이름만 서고 수는 비어 있다. 「읽는 중」은 키가 몇이든 하나다', async () => {
    const keys = [key('k1'), key('k2', 'openai')];
    setup((d) => keyUsage(d, [usageKey('k1', some)]), keys);
    await waitFor(() => expect(numbers()).toHaveLength(4));
    cleanup();
    setup(() => new Promise(() => {}), keys);
    await card();
    expect(within(screen.getByTestId('ai-keys')).getAllByRole('status').map((x) => x.textContent)).toEqual(['API 키 사용량을 읽는 중…']);
    expect(numbers()).toHaveLength(0);
  });
  it.each([
    ['읽기에 실패해도', () => { throw new ApiError(500, 'internal', 'x'); }, '다시 시도'],
    ['읽는 동안에도', () => new Promise(() => {}), null],
  ])('%s 펼친 칸은 접히지 않고 쓰는 에이전트가 보인다', async (_n, answer, button) => {
    setup((d) => (d === 30 ? answer() : keyUsage(d, [usageKey('k1', some)])));
    await waitFor(() => expect(numbers()).toHaveLength(4));
    fireEvent.click(within(await card()).getByRole('button', { name: 'Anthropic API 키 펼치기' }));
    pick(/30일/);
    if (button) await screen.findByRole('button', { name: button });
    expect(numbers()).toHaveLength(0);
    expect(within(await card()).getByRole('button', { name: 'Anthropic API 키 접기' })).toBeTruthy();
    expect((await card()).textContent).toContain('이 키에 연결된 에이전트: writer');
  });
});

describe('첫 답 전 — 기능이 켜졌는지 아직 모른다', () => {
  const plain = async () => within(await card()).queryByRole('button', { name: /쓸 에이전트 고치기/ }) !== null;
  const fresh = () => screen.queryByText('API 키 사용량') !== null;
  /** 답을 손으로 놓는다. 키 줄이 선 뒤에도 요청은 아직 안 나갔을 수 있다 — 나간 다음에 놓는다. 먼저 놓으면 그 답은 영영 오지 않는다. */
  const held = () => {
    const waiting: ((v: unknown) => void)[] = [];
    return {
      answer: () => new Promise((ok) => { waiting.push(ok); }),
      go: async (v: unknown) => {
        await waitFor(() => expect(waiting.length).toBeGreaterThan(0));
        await act(async () => { waiting.forEach((f) => f(v)); await Promise.resolve(); });
      },
    };
  };
  const open = async (v: unknown) => { const h = held(); setup(h.answer); const before = { plain: await plain(), fresh: fresh() }; await h.go(v); return before; };
  const on = () => keyUsage(7, [usageKey('k1', some)]);

  it('앞 모습의 키 줄로 시작하고, 켜졌다는 답이 온 뒤에 새 화면이 선다', async () => {
    expect(await open(on())).toEqual({ plain: true, fresh: false });
    expect(fresh()).toBe(true);
  });
  it('꺼진 서버에서는 새 화면이 한 번도 서지 않는다', async () => {
    expect(await open({ enabled: false })).toEqual({ plain: true, fresh: false });
    expect([await plain(), fresh()]).toEqual([true, false]);
  });
  it('켜졌던 서버는 다음부터 새 화면으로 시작한다. 꺼졌다는 답이 오면 잊는다. 디스크에는 적지 않는다', async () => {
    await open(on()); cleanup();
    expect(await open({ enabled: false })).toEqual({ plain: false, fresh: true });
    expect(await plain()).toBe(true);
    cleanup();
    expect(await open(on())).toEqual({ plain: true, fresh: false });
    expect(Object.keys(localStorage).filter((k) => /keyUsage/.test(k))).toEqual([]);
  });
  it.each([
    ['다른 사람', { me: 'u2', baseUrl: 'https://example.com' }],
    ['다른 서버', { me: 'u1', baseUrl: 'https://other.example.com' }],
  ])('%s에게는 그 기억을 쓰지 않는다', async (_n, who) => {
    await open(on()); cleanup();
    setup(() => new Promise(() => {}), undefined, { baseUrl: who.baseUrl });
    act(() => useActiveStore.getState().set({ me: acc(who.me, 'x') } as never));
    expect([await plain(), fresh()]).toEqual([true, false]);
  });
  it('첫 읽기에 실패한 뒤 기간을 바꿔도 앞 모습으로 돌아가지 않는다', async () => {
    setup((d) => { if (d === 7) throw new ApiError(500, 'internal', 'x'); return new Promise(() => {}); });
    await screen.findByTestId('key-usage-error');
    pick(/30일/);
    expect([await plain(), fresh()]).toEqual([false, true]);
  });
});

describe('사람이 바뀔 때', () => {
  interface Late { ok(v: unknown): void; no(e: unknown): void }
  /** 그린 것마다 누구의 화면이었는지와 어느 키의 값을 들었는지를 적는다. */
  function watch(answer: () => unknown) {
    setController({ api: { baseUrl: 'https://example.com', keyUsage: vi.fn(async () => answer()) } } as unknown as Controller);
    useActiveStore.getState().set({ me: acc('u1', 'hana') } as never);
    const seen: { me: string | undefined; key: string | undefined }[] = [];
    renderHook(() => {
      const me = useActiveStore((s) => s.me?.id);
      const state = useKeyUsage('k');
      seen.push({ me, key: state.usage?.keys[0]?.credentialId });
      return state;
    });
    return seen;
  }
  const own = (id: string) => keyUsage(7, [usageKey(id, some)]);
  const swap = () => act(() => useActiveStore.getState().set({ me: acc('u2', 'duri') } as never));

  it('바뀐 직후의 첫 그리기에도 앞사람의 값을 내지 않는다', async () => {
    let first = true;
    const seen = watch(() => { if (first) { first = false; return own('of-u1'); } return new Promise(() => {}); });
    await waitFor(() => expect(seen.at(-1)).toEqual({ me: 'u1', key: 'of-u1' }));
    swap();
    const after = seen.filter((x) => x.me === 'u2');
    expect(after.length).toBeGreaterThan(0);
    expect(after.filter((x) => x.key !== undefined)).toEqual([]);
  });
  it('늦게 온 앞사람의 답은 버린다', async () => {
    const go: ((v: unknown) => void)[] = [];
    const seen = watch(() => new Promise((ok) => { go.push(ok); }));
    await waitFor(() => expect(go).toHaveLength(1));
    swap();
    await waitFor(() => expect(go).toHaveLength(2));
    await act(async () => { go[1]!(own('of-u2')); await Promise.resolve(); });
    await act(async () => { go[0]!(own('of-u1')); await Promise.resolve(); });
    expect(seen.at(-1)).toEqual({ me: 'u2', key: 'of-u2' });
    expect(seen.some((x) => x.me === 'u2' && x.key === 'of-u1')).toBe(false);
  });
  it.each([
    ['켜짐', false, (go: Late) => go.ok(own('of-u1'))],
    ['꺼짐', true, (go: Late) => go.ok({ enabled: false })],
    ['길이 없음(404)', true, (go: Late) => go.no(new ApiError(404, 'not_found', 'x'))],
  ])('버려진 답(%s)은 앞사람의 켜짐 기억을 바꾸지 않는다', async (_n, wasOn, reply) => {
    const me = (id: string) => act(() => useActiveStore.getState().set({ me: acc(id, 'x') } as never));
    /** u1 의 첫 그리기가 새 화면인가 — 켜짐을 기억하면 답 전부터 그렇다. */
    const remembers = () => { setController({ api: { baseUrl: 'https://example.com', keyUsage: () => new Promise(() => {}) } } as unknown as Controller); me('u1'); const { result, unmount } = renderHook(() => useKeyUsage('k')); const on = !result.current.off; unmount(); return on; };
    if (wasOn) { const seen = watch(() => own('of-u1')); await waitFor(() => expect(seen.at(-1)!.key).toBe('of-u1')); cleanup(); }
    expect(remembers()).toBe(wasOn);
    const late: Late[] = [];
    watch(() => new Promise((ok, no) => { late.push({ ok, no }); }));
    await waitFor(() => expect(late).toHaveLength(1));
    swap();
    await waitFor(() => expect(late).toHaveLength(2));
    await act(async () => { reply(late[0]!); await new Promise((r) => setTimeout(r, 0)); });
    cleanup();
    expect(remembers()).toBe(wasOn);
  });
});

describe('서버 값이 비거나 늦을 때', () => {
  it.each([
    ['첫 기록이 기간보다 늦으면 그 날을 말한다', '2026-12-29', 7, '이 기간의 첫 기록은 12/29 · 한국 시간'],
    ['첫 기록이 기간의 첫날이면 평소대로다', '2026-12-25', 7, '12/25부터 오늘까지 · 한국 시간'],
    ['첫 기록이 기간보다 이르면 평소대로다', '2026-11-20', 30, '12/2부터 오늘까지 · 한국 시간'],
    ['첫 기록을 모르면 평소대로다', null, 7, '12/25부터 오늘까지 · 한국 시간'],
    ['오늘은 자정부터다', null, 1, '12/31 00:00부터 · 한국 시간'],
  ])('%s', async (_n, countedSince, days, line) => {
    localStorage.setItem('harkroom.keyUsage.days', String(days));
    setup((d) => keyUsage(d, [usageKey('k1', some)], { countedSince }));
    await waitFor(() => expect(period()).toBe(line));
    expect(period()).not.toContain('◷');
  });
  it('마지막 사용이 비면 그 말을 빼고, 쓴 적 없다고 하지 않는다', async () => {
    setup((d) => keyUsage(d, [usageKey('k1', [], { lastUsedAt: null, turns: 0 }), usageKey('k2', [], { lastUsedAt: kst('12-11 09:20'), turns: 0 })]), [key('k1'), key('k2', 'openai')]);
    await waitFor(() => expect(screen.getAllByTestId('key-usage-none')).toHaveLength(2));
    const [first, second] = [await card('k1'), await card('k2')];
    expect(within(first).queryByTestId('key-usage-last')).toBeNull();
    expect(within(first).getByTestId('key-usage-none').textContent).toBe('이 기간에 쓴 기록이 없다');
    expect(within(second).getByTestId('key-usage-last').textContent).toBe('마지막 사용 12/11 09:20');
    expect(numbers()).toHaveLength(0);
  });
  it('지운 키의 못 센 턴이 비면 그 줄을 뺀다 — 0번이라고 하지 않는다', async () => {
    setup((d) => keyUsage(d, [usageKey('k1', some, { turnsWithoutTokens: 3 }), goneKey('g1', '12-27 17:30', [model('m-old', 10, 1)])]));
    const gone = await screen.findByTestId('key-usage-deleted-g1');
    fireEvent.click(within(gone).getByRole('button', { name: '12/27까지 쓴 키 펼치기' }));
    expect(gone.textContent).not.toContain('토큰 기록이 없는');
    expect(gone.textContent).toContain('키를 지우면 이름도 지워진다');
    expect(within(await card()).getByTestId('key-usage-missed').textContent).toBe('? 토큰 기록이 없는 턴 3번');
  });
});

describe('수와 줄', () => {
  it('긴 주소는 점 뒤에서 꺾이되 마지막 점 뒤에서는 꺾이지 않는다', async () => {
    setup((d) => keyUsage(d, [usageKey('k1', some)]), [{ ...key('k1', 'other'), baseUrl: 'https://llm.gateway.example.com' }]);
    await waitFor(() => expect(numbers()).toHaveLength(4));
    const name = [...(await card()).querySelectorAll('span')].find((x) => x.querySelector(':scope > wbr'))!;
    expect(name.innerHTML).toContain('llm.<wbr>gateway.<wbr>example.com');
  });
  it('접은 줄은 합계, 펼치면 많이 쓴 모델부터. 이름 모르는 모델은 맨 끝, 줄이지 않은 수는 title 에', async () => {
    setup((d) => keyUsage(d, [usageKey('k1', [model(null, 9_000_000, 0), ...[...some].reverse()])]));
    await waitFor(() => expect(numbers()).toHaveLength(4));
    const box = await card();
    expect(within(box).getByTestId('key-usage-cacheRead').textContent).toBe('캐시 읽기 2.1억');
    expect(within(box).getByTitle('213,900,000 토큰')).toBeTruthy();
    expect(within(box).getByTestId('key-usage-last').textContent).toBe('마지막 사용 오늘 14:02');
    fireEvent.click(within(box).getByRole('button', { name: 'Anthropic API 키 펼치기' }));
    const lines = within(box).getAllByTestId('key-usage-model').map((m) => m.textContent);
    expect(lines.map((l) => /^(m-large|m-small|모델 이름 모름)/.exec(l!)?.[1])).toEqual(['m-large', 'm-small', '모델 이름 모름']);
    expect(lines[1]).toContain('출력 3.9천');
    expect(box.textContent).toContain('이 키에 연결된 에이전트: writer');
  });
  it('토큰 기록이 없는 턴만 있으면 0 이 아니라 그렇다고 적는다', async () => {
    setup((d) => keyUsage(d, [usageKey('k1', [], { turnsWithoutTokens: 12 })]));
    expect((await screen.findByTestId('key-usage-none')).textContent).toContain('토큰 기록이 없는 턴만 12번 있다');
    expect(numbers()).toHaveLength(0);
  });
  it('모델은 여덟까지, 지운 키는 셋까지 보이고 나머지는 펼친다', async () => {
    const models = Array.from({ length: 11 }, (_, i) => model(`m${i}`, 1000 - i, 0));
    setup((d) => keyUsage(d, [usageKey('k1', models), ...['20', '24', '22', '23'].map((x) => goneKey(`g${x}`, `12-${x} 10:00`, [model('a', 5, 1), model('b', 1, 1)]))]));
    await screen.findByTestId('key-usage-deleted-g24');
    const titles = () => screen.getAllByTestId(/^key-usage-deleted-/).map((x) => x.getAttribute('aria-label'));
    expect(titles()).toEqual(['12/24까지 쓴 키', '12/23까지 쓴 키', '12/22까지 쓴 키']);
    expect(screen.getAllByTestId('key-usage-top-model')[0]!.textContent).toBe('a 외 1개');
    fireEvent.click(screen.getByRole('button', { name: '지운 키 1개 더 보기' }));
    expect(titles()).toHaveLength(4);
    const box = await card();
    fireEvent.click(within(box).getByRole('button', { name: /펼치기/ }));
    expect(within(box).getAllByTestId('key-usage-model')).toHaveLength(8);
    fireEvent.click(within(box).getByRole('button', { name: '3개 더 보기' }));
    expect(within(box).getAllByTestId('key-usage-model')).toHaveLength(11);
  });
  it('같은 날까지 쓴 지운 키에만 시각을 붙인다 — 날은 한국 시간으로 가른다', async () => {
    setup((d) => keyUsage(d, [goneKey('g1', '12-27 00:30', [model('a', 1, 1)]), goneKey('g2', '12-27 17:30', [model('a', 1, 1)]), goneKey('g3', '12-26 23:50', [model('a', 1, 1)])], { deletedKeyUsedRecently: true }), []);
    await screen.findByTestId('key-usage-deleted-g1');
    expect(screen.getAllByTestId(/^key-usage-deleted-/).map((x) => x.getAttribute('aria-label'))).toEqual(['12/27 17:30까지 쓴 키', '12/27 00:30까지 쓴 키', '12/26까지 쓴 키']);
  });
  it('살아 있는 키가 없으면 최근에 쓴 지운 키가 있을 때만 칸이 선다', async () => {
    const api = setup((d) => keyUsage(d, []), []);
    await waitFor(() => expect(api.keyUsage).toHaveBeenCalled());
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByText('API 키 사용량')).toBeNull();
    cleanup();
    setup((d) => keyUsage(d, [], { deletedKeyUsedRecently: true }), []);
    expect((await screen.findByTestId('key-usage-empty')).textContent).toBe('이 기간에 쓴 기록이 없다');
  });
});

describe('기간과 문구', () => {
  it('처음은 7일이고, 바꾼 기간을 이 컴퓨터에 기억한다. 늦게 온 앞 기간의 답은 버린다', async () => {
    // 켜진 줄 아는 서버라야 첫 답 전에 기간을 고를 수 있다.
    setup((d) => keyUsage(d, [usageKey('k1', some)]));
    await waitFor(() => expect(period()).toContain('12/25부터'));
    cleanup();
    const late: (() => void)[] = [];
    const api = setup((d) => (d === 7 ? new Promise((ok) => late.push(() => ok(keyUsage(7, [usageKey('k1', some)])))) : keyUsage(d, [usageKey('k1', [model('m', 5, 5)])])));
    await waitFor(() => expect(api.keyUsage).toHaveBeenCalledWith(7));
    pick(/30일/);
    await waitFor(() => expect(period()).toContain('12/2부터'));
    await act(async () => { late.forEach((f) => f()); await Promise.resolve(); });
    expect(period()).toContain('12/2부터');
    expect(localStorage.getItem('harkroom.keyUsage.days')).toBe('30');
  });
  it('머리와 바닥의 말 — 구독과 따로 센다, 90일 뒤에도 서버에 남는다. 백업 이야기는 없다', async () => {
    setup((d) => keyUsage(d, [usageKey('k1', some)]));
    await screen.findByTestId('key-usage-foot');
    const box = screen.getByTestId('ai-keys');
    expect(box.textContent).toContain('구독과 따로 센다. 「사용량 올리기」를 끄거나 안내를 확인하지 않아도 서버에 기록한다.');
    expect(screen.getByTestId('key-usage-foot').textContent).toBe('90일이 지난 사용량은 여기에 보이지 않는다. 서버에는 토큰 기록이 그 뒤에도 남는다.');
    act(() => usePrefsStore.getState().setLocale('en'));
    expect(screen.getByTestId('key-usage-foot').textContent).toBe('Usage older than 90 days isn’t shown here. The server still keeps the token records after that.');
    expect(box.textContent).not.toMatch(/백업|한동안|[Bb]ackup|for a while/);
  });
  it('메뉴의 지우기는 확인을 거친다', async () => {
    const api = setup((d) => keyUsage(d, [usageKey('k1', some)]));
    await screen.findByTestId('key-usage-foot');
    fireEvent.click(within(await card()).getByRole('button', { name: 'Anthropic API 키 동작' }));
    fireEvent.click(screen.getByRole('menuitem', { name: '지우기…' }));
    expect(api.deleteExecKey).not.toHaveBeenCalled();
    fireEvent.click(within(screen.getByTestId('ai-key-delete-k1')).getByRole('button', { name: '지우기' }));
    await waitFor(() => expect(api.deleteExecKey).toHaveBeenCalledWith('k1'));
  });
});

describe('parseKeyUsage', () => {
  it('지운 키의 못 센 턴은 0 이 아니라 모름으로 남는다', () => {
    expect(parseKeyUsage(keyUsage(7, [goneKey('g', '12-27 10:00', [model('m', 1, 1)])]))!.keys[0]!.turnsWithoutTokens).toBeNull();
  });
  it('꺼짐은 null, 수가 빠진 답은 0 으로 채우지 않고 던진다', () => {
    expect(parseKeyUsage({ enabled: false })).toBeNull();
    for (const bad of [null, {}, keyUsage(7, [usageKey('k', [{ model: 'm', input: 1 }])]), keyUsage(9, []), keyUsage(7, 'x' as never)]) expect(() => parseKeyUsage(bad)).toThrow();
  });
});

// 넘어감 알림(에이전트 설정 8판) — 판정(lib/tierUse·lib/localUsage)과 화면.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import type { PoolChainEntry } from '@harkroom/shared/claudePoolChain';
import { AgentExecCredentials, LINE_STATUS_POLL_MS } from '../src/components/settings/AgentExecCredentials';
import { clock } from '../src/components/settings/AgentPoolChain';
import type { ExecCredentialRow, ExecLineStatus, ExecLinesView } from '../src/lib/api';
import { rowUsageOf, type LocalUsage } from '../src/lib/localUsage';
import { deviceLive, rowUse, tierUse, type RowUse } from '../src/lib/tierUse';
import { Controller, setController } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { fakeApi } from './helpers/fakeApi';

const HOUR = 3_600_000;
const NOW = Date.now();
const use = (can: RowUse['can'], limitedUntil: number | null = null): RowUse =>
  ({ can, limitedUntil, someDeviceLimited: false, deviceOff: false, deviceUnknown: false, soleDevice: null });

describe('deviceLive', () => {
  it('붙어 있거나 2분 안에 보였으면 켜짐, 둘 다 아니면 꺼짐, 목록에 없으면 모름', () => {
    const seen = (ms: number) => new Date(NOW - ms).toISOString();
    expect(deviceLive({ online: true, lastSeenAt: null }, NOW)).toBe(true);
    // 다른 서버에 붙은 기기는 답한 서버가 끊긴 것으로 적을 수 있다.
    expect(deviceLive({ online: false, lastSeenAt: seen(60_000) }, NOW)).toBe(true);
    expect(deviceLive({ online: false, lastSeenAt: seen(121_000) }, NOW)).toBe(false);
    expect(deviceLive({ online: false, lastSeenAt: null }, NOW)).toBe(false);
    expect(deviceLive(undefined, NOW)).toBeNull();
  });
});

describe('rowUse', () => {
  type D = ExecLineStatus['devices'];
  const run = (o: { kind?: ExecCredentialRow['kind']; devices: D; mark?: number | null; known?: boolean; off?: string[]; hidden?: string[];
    operatorId?: string | null; presence?: ExecCredentialRow['presence']; broken?: boolean }) => rowUse({
    row: { kind: o.kind ?? 'pool', operatorId: o.operatorId ?? null, ...(o.presence !== undefined ? { presence: o.presence } : {}) },
    status: { id: 'x', kind: o.kind ?? 'pool', position: 0, isDefault: true, humanPins: 0, devices: o.devices },
    broken: o.broken ?? !o.devices.some((d) => d.usable), markUntil: o.mark ?? null, limitsKnown: o.known ?? true,
    live: (id) => (o.off?.includes(id) ? false : o.hidden?.includes(id) ? null : true),
  });
  const ok = (id: string) => ({ operatorId: id, usable: true });
  const no = (id: string, why: string) => ({ operatorId: id, usable: false, why });

  it('기기가 하나면 표지가 그 줄의 한도다', () => {
    expect(run({ devices: [ok('a')], mark: 5 })).toMatchObject({ can: 'no', limitedUntil: 5 });
    expect(run({ devices: [ok('a'), no('b', 'other_device')], mark: 5 })).toMatchObject({ can: 'no', limitedUntil: 5 });
  });
  it('여러 기기에서 쓰는 풀은 표지가 있어도 막혔다고 하지 않는다 — 로그아웃된 기기의 표지일 수도 있다', () => {
    expect(run({ devices: [ok('a'), ok('b')], mark: 5 })).toMatchObject({ can: 'maybe', limitedUntil: null, someDeviceLimited: true });
    expect(run({ devices: [ok('a'), no('b', 'logged_out')], mark: 5 })).toMatchObject({ can: 'maybe', someDeviceLimited: true });
    // 이 에이전트가 돌지 않는 기기에도 같은 풀이 있다.
    expect(run({ devices: [ok('a')], mark: 5, presence: [{ operatorId: 'a', usable: 1 }, { operatorId: 'z', usable: 1 }] })).toMatchObject({ can: 'maybe', someDeviceLimited: true });
  });
  it('API 키의 한도는 기기가 몇이든 키의 한도다', () => {
    expect(run({ kind: 'key', devices: [ok('a'), ok('b')], mark: 5 })).toMatchObject({ can: 'no', limitedUntil: 5 });
  });
  it('쓸 수 있는 기기가 모두 꺼졌으면 못 쓴다, 하나라도 켜져 있으면 쓴다', () => {
    expect(run({ devices: [ok('a')], off: ['a'], mark: 5 })).toMatchObject({ can: 'no', deviceOff: true, limitedUntil: null });
    expect(run({ devices: [ok('a'), ok('b')], off: ['a'] })).toMatchObject({ can: 'yes', deviceOff: false });
  });
  it('한도 정보가 없거나 기기를 모르면 maybe', () => {
    expect(run({ devices: [ok('a')], known: false }).can).toBe('maybe');
    expect(run({ devices: [ok('a')], hidden: ['a'] })).toMatchObject({ can: 'maybe', deviceUnknown: true });
    // 켜진 기기가 하나라도 확실하면 기기를 탓하지 않는다. 한도 표지나 「한도 모름」이 먼저다.
    expect(run({ devices: [ok('a'), ok('b')], hidden: ['a'] })).toMatchObject({ can: 'yes', deviceUnknown: false });
    expect(run({ devices: [ok('a')], hidden: ['a'], mark: 5 })).toMatchObject({ limitedUntil: 5, deviceUnknown: false });
    expect(run({ devices: [ok('a')], hidden: ['a'], known: false }).deviceUnknown).toBe(false);
    // 맡은 기기는 모두 꺼졌고 다른 기기에 연결이 살아 있다 — 단계는 모르지만 줄은 「끊김」이다.
    expect(run({ devices: [ok('a')], off: ['a'], presence: [{ operatorId: 'z', usable: 1 }] })).toMatchObject({ can: 'maybe', deviceOff: true });
  });
  it('이 에이전트가 돌지 않는 기기에만 있는 연결은 서버가 기다린다 — 못 쓴다고 하지 않는다', () => {
    const devices = [no('a', 'no_pool')];
    expect(run({ devices, presence: [{ operatorId: 'z', usable: 1 }] }).can).toBe('maybe');
    expect(run({ devices, presence: [{ operatorId: 'z', usable: 0 }] }).can).toBe('no');
    expect(run({ devices, presence: [{ operatorId: 'z', usable: 1 }], off: ['z'] }).can).toBe('no');
    expect(run({ kind: 'local', operatorId: 'z', devices: [no('a', 'other_device')] }).can).toBe('maybe');
    expect(run({ kind: 'local', operatorId: 'z', devices: [no('a', 'harness_mismatch')] }).can).toBe('no');
  });
});

describe('tierUse', () => {
  const tiers = (...g: RowUse[][]) => g.map((rows, t) => rows.map((u, i) => ({ id: `${t}-${i}`, use: u })));
  it('1단계를 확실히 쓸 수 있으면 null, 하나뿐인 단계를 모르면 null', () => {
    expect(tierUse(tiers([use('yes'), use('no', 5)], [use('yes')]))).toBeNull();
    expect(tierUse(tiers([use('maybe')]))).toBeNull();
    expect(tierUse([])).toBeNull();
  });
  it('앞 단계가 모두 한도면 까닭과 가장 먼저 다시 써 볼 단계를 준다', () => {
    expect(tierUse(tiers([use('no', 9)], [use('no', 7), use('no', 8)], [use('yes')])))
      .toEqual({ kind: 'over', tier: 2, only: '2-0', count: 1, allLimited: true, retry: { at: 7, tier: 1 } });
  });
  it('까닭이 섞이면 allLimited 가 거짓, 쓸 수 있는 줄이 여럿이면 only 가 없다', () => {
    expect(tierUse(tiers([use('no', 9), use('no')], [use('yes'), use('yes'), use('no')])))
      .toEqual({ kind: 'over', tier: 1, only: null, count: 2, allLimited: false, retry: { at: 9, tier: 0 } });
    expect(tierUse(tiers([use('no')], [use('yes'), use('maybe')]))).toMatchObject({ only: null, count: 2, retry: null });
  });
  it('막혔는지 모르는 단계를 만나면 unknown, 모두 막혔으면 none', () => {
    expect(tierUse(tiers([use('maybe'), use('no', 5)], [use('yes')]))).toEqual({ kind: 'unknown' });
    expect(tierUse(tiers([use('no', 5)], [use('maybe')]))).toEqual({ kind: 'unknown' });
    expect(tierUse(tiers([use('no', 5)], [use('no', 3)]))).toEqual({ kind: 'none', retry: { at: 3, tier: 1 } });
    expect(tierUse(tiers([use('no')]))).toEqual({ kind: 'none', retry: null });
  });
});

describe('rowUsageOf', () => {
  const entry = (over: Partial<PoolChainEntry>, accounts: { s: number | null; w: number | null }[]): PoolChainEntry => ({
    pool: 'p', status: 'available', thresholds: {} as PoolChainEntry['thresholds'], unblockAtMs: null, exhaustedBy: null, ...over,
    accounts: accounts.map((a, i) => ({ account: `a${i}`, known: a.w !== null, sessionPct: a.s, weeklyPct: a.w, hot: false, hotBy: null, unblockAtMs: null })),
  });
  it('가장 여유 있는 계정의 남은 비율, 하나라도 모르면 null', () => {
    expect(rowUsageOf([entry({}, [{ s: 10, w: 90 }, { s: 38, w: 20 }])])?.leftPct).toBe(62);
    expect(rowUsageOf([entry({}, [{ s: 10, w: 90 }, { s: null, w: null }])])?.leftPct).toBeNull();
    expect(rowUsageOf([entry({ status: 'empty' }, [])])).toBeNull();
  });
  it('계정마다 한도 종류가 다르거나 풀리는 때를 모르면 종류를 말하지 않는다', () => {
    const a = [{ s: 0, w: 100 }];
    expect(rowUsageOf([entry({ status: 'exhausted', exhaustedBy: 'weekly', unblockAtMs: 9 }, a)])?.spent).toEqual({ by: 'weekly', until: 9 });
    expect(rowUsageOf([entry({ status: 'exhausted', exhaustedBy: 'mixed', unblockAtMs: 9 }, a)])?.spent).toBeNull();
    expect(rowUsageOf([entry({ status: 'exhausted', exhaustedBy: 'weekly' }, a)])?.spent).toBeNull();
    expect(rowUsageOf([entry({ status: 'exhausted', exhaustedBy: 'weekly', unblockAtMs: 9 }, a), entry({ status: 'exhausted', exhaustedBy: 'session', unblockAtMs: 5 }, a)])?.spent).toBeNull();
  });
});

describe('넘어감 알림 화면', () => {
  beforeEach(() => usePrefsStore.getState().setLocale('ko'));
  afterEach(() => { usePrefsStore.getState().setLocale('system'); cleanup(); vi.useRealTimers(); setController(null as unknown as Controller); });

  const iso = (h: number) => new Date(NOW + h * HOUR).toISOString();
  const at = (h: number) => clock(NOW + h * HOUR, 'ko');
  const quota = (h: number) => ({ reason: 'quota', until: iso(h) });
  type L = { kind?: ExecCredentialRow['kind']; limit?: ExecLineStatus['limit']; on?: string[]; why?: string };
  const setup = (tiers: Record<string, L>[], o: { limits?: boolean; ops?: string[]; off?: string[]; localUsage?: LocalUsage; failLines?: boolean; failOps?: boolean } = {}) => {
    const all = tiers.flatMap((g) => Object.entries(g));
    const ops = o.ops ?? ['a'];
    const rows = all.map(([id, l], i): ExecCredentialRow => ({
      id, name: id, kind: l.kind ?? 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, position: i }));
    const lines = vi.fn(async (): Promise<ExecLinesView> => {
      if (o.failLines) throw new Error('x');
      return {
        configured: true, harness: 'claude-code', deviceGate: false, ...(o.limits === undefined ? { limits: true } : { limits: o.limits }), devices: [],
        lines: all.map(([id, l], i) => ({ id, kind: l.kind ?? 'pool', position: i, isDefault: i === 0, humanPins: 0, ...(l.limit ? { limit: l.limit } : {}),
          devices: ops.map((op) => ((l.on ?? ops).includes(op) ? { operatorId: op, usable: true } : { operatorId: op, usable: false, why: l.why ?? 'other_device' })) })),
      };
    });
    const api = fakeApi({
      execCredentials: vi.fn(async () => rows), agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: rows })),
      agentExecCredentialTierGroups: vi.fn(async () => tiers.map((g) => Object.keys(g))), agentExecLines: lines,
      operators: vi.fn(async () => { if (o.failOps) throw new Error('x'); return ops.map((id) => ({ id, name: id, label: null, ownerAccountId: 'u1', online: !o.off?.includes(id), lastSeenAt: iso(-1) })) as unknown as OperatorView[]; }),
    } as never);
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit localUsage={o.localUsage} />);
    return { lines };
  };
  const ready = () => screen.findByTestId('exec-credentials-tiers');
  const notice = () => screen.queryByTestId('exec-tier-notice');
  const state = (id: string) => screen.getByTestId(`exec-credential-state-${id}`).textContent;

  it('앞 단계가 모두 한도고 쓸 수 있는 연결이 하나면 그 연결을 말한다', async () => {
    setup([{ p1: { limit: quota(3) }, p2: { limit: quota(2) } }, { k1: { kind: 'key' } }]);
    await ready();
    expect(notice()!.textContent).toBe(`↓지금은 2단계를 쓴다 · 연결 「k1」1단계 연결이 모두 한도를 다 썼다. ${at(2)}에 1단계를 다시 써 본다. 그때도 한도가 남아 있지 않으면 다시 2단계를 쓴다.`);
    expect(notice()!.textContent).not.toContain('남는다');
    expect(screen.getByTestId('exec-credential-in-use-k1').textContent).toBe('↓ 지금 쓰는 연결');
    expect(screen.queryByTestId('exec-tier-in-use-2')).toBeNull();
    expect(state('p1')).toBe(`한도를 다 씀 · ${at(3)}에 다시 써 봄`);
  });
  it('쓸 수 있는 연결이 여럿이면 단계까지만, 까닭이 섞이면 「쓸 수 없다」', async () => {
    setup([{ p1: { limit: quota(3) } }, { p2: { on: [], why: 'logged_out' } }, { k1: { kind: 'key' }, k2: { kind: 'key' } }]);
    await ready();
    expect(notice()!.textContent).toContain('지금은 3단계를 쓴다3단계의 연결 2개 중에서 그때그때 고른다. 1~2단계 연결을 지금 쓸 수 없다.');
    expect(screen.getByTestId('exec-tier-in-use-3').textContent).toBe('↓ 지금 쓰는 단계');
    expect(screen.queryByTestId('exec-credential-in-use-k1')).toBeNull();
  });
  it('모든 단계가 막히면 가장 먼저 다시 써 볼 단계를, 한도가 없으면 상태를 보라고 한다', async () => {
    setup([{ p1: { limit: quota(3) } }, { p2: { limit: quota(1) } }]);
    await ready();
    expect(notice()!.textContent).toBe(`!지금 쓸 수 있는 연결이 없다${at(1)}에 2단계를 다시 써 본다.`);
    cleanup();
    setup([{ p1: { on: [], why: 'logged_out' } }, { p2: { on: [], why: 'logged_out' } }]);
    await ready();
    expect(notice()!.textContent).toBe('!지금 쓸 수 있는 연결이 없다아래에서 연결의 상태를 확인한다.');
  });
  it('한도 정보가 꺼졌거나 줄 상태를 못 읽으면 모름 — 지금 쓰는 표가 없다. 단계가 하나면 알림도 없다', async () => {
    for (const o of [{ limits: false }, { failLines: true }]) {
      setup([{ p1: {} }, { k1: { kind: 'key' } }], o);
      await ready();
      expect(notice()!.getAttribute('data-kind')).toBe('unknown');
      expect(notice()!.textContent).toContain('지금 몇 단계를 쓰는지 모름');
      expect(state('p1')).toBe('한도 모름');
      expect(screen.queryByText(/지금 쓰는/)).toBeNull();
      cleanup();
    }
    setup([{ p1: {} }], { limits: false });
    await ready();
    expect(notice()).toBeNull();
  });
  it('여러 기기 중 하나만 한도면 넘어갔다고 하지 않는다 — 같은 단계에 쓸 수 있는 연결이 있으면 알림도 없다', async () => {
    setup([{ p1: { limit: quota(3) } }, { k1: { kind: 'key' } }], { ops: ['a', 'b'] });
    await ready();
    expect(state('p1')).toBe('한도를 다 쓴 기기가 있음');
    expect(notice()!.getAttribute('data-kind')).toBe('unknown');
    cleanup();
    setup([{ p1: { limit: quota(3) }, p2: {} }, { k1: { kind: 'key' } }], { ops: ['a', 'b'] });
    await ready();
    expect(notice()).toBeNull();
  });
  it('기기가 꺼져서 넘어간 것도 알린다', async () => {
    setup([{ p1: { on: ['a'] } }, { p2: { on: ['b'] } }], { ops: ['a', 'b'], off: ['a'] });
    await ready();
    expect(state('p1')).toBe('기기 연결 끊김');
    expect(notice()!.textContent).toContain('지금은 2단계를 쓴다 · 연결 「p2」1단계 연결을 지금 쓸 수 없다. 1단계 연결을 다시 쓸 수 있게 되면');
  });
  it('기기 목록을 못 읽으면 알림과 줄이 같은 말을 한다', async () => {
    setup([{ p1: {} }, { k1: { kind: 'key' } }], { failOps: true });
    await ready();
    expect(notice()!.textContent).toBe('?지금 몇 단계를 쓰는지 모름일부 연결을 지금 쓸 수 있는지 확인할 수 없다. 다음 단계로 넘어가 있을 수도 있다.');
    expect(state('p1')).toBe('기기 상태 모름');
    expect(state('k1')).toBe('기기 상태 모름');
  });
  it('이 기기의 사용률은 덧붙이기만 한다 — 100% 를 써도 표지가 없으면 한도라고 하지 않는다', async () => {
    const localUsage = (operatorId: string): LocalUsage => ({ operatorId, of: () => ({ spent: { by: 'weekly', until: NOW + 50 * HOUR }, leftPct: 0 }) });
    setup([{ p1: { limit: quota(3) } }, { p2: {} }], { localUsage: localUsage('a') });
    await ready();
    expect(state('p1')).toBe(`주간 한도를 다 씀 · ${at(50)}에 풀림`);
    expect(state('p2')).toBe('쓸 수 있음');
    expect(notice()!.getAttribute('data-kind')).toBe('over');
    cleanup();
    setup([{ p1: { limit: quota(3) } }, { p2: {} }], { localUsage: localUsage('other') });
    await ready();
    expect(state('p1')).toBe(`한도를 다 씀 · ${at(3)}에 다시 써 봄`);
    expect(state('p2')).toBe('쓸 수 있음');
  });
  it('화면이 열려 있는 동안 다시 읽는다 — 못 읽으면 옛 한도로 말하지 않고 모름으로 돌린다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { lines } = setup([{ p1: { limit: quota(3) } }, { p2: {} }]);
    await ready();
    expect(notice()!.getAttribute('data-kind')).toBe('over');
    lines.mockRejectedValue(new Error('x'));
    await act(async () => { await vi.advanceTimersByTimeAsync(LINE_STATUS_POLL_MS); });
    expect(notice()!.getAttribute('data-kind')).toBe('unknown');
  });
});

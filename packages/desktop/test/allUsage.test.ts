/** 내 모든 기기의 사용량 — 응답 읽기, 합치기, 상태, 새로고침 셈. 모바일의 `provider_usage_test.dart` 와 같은 규칙을 잰다. */
import { describe, expect, it } from 'vitest';
import { boardReadAt, buildPools, judge, localFailure, parseAllUsage, pressNote, refreshView, type AllUsage } from '../src/lib/allUsage';
import { findTwins } from '../src/components/settings/usageBoard';
import { acct, dev, iso, NOW, payload, pool } from './helpers/allUsageData';

const read = (devices: unknown[], extra = {}): AllUsage => parseAllUsage(payload(devices, extra))!;
const local = { id: null, reading: false, failed: false, has: false, asked: false };
const rows = (u: AllUsage, i = 0) => buildPools(u, NOW)[i]!.rows;

describe('응답 읽기', () => {
  it('needsNotice 를 모르는 옛 서버·모양이 다른 답은 기능 없음이다', () => {
    expect(parseAllUsage({ devices: [], now: iso(0) })).toBeNull();
    expect(parseAllUsage(null)).toBeNull();
    expect(parseAllUsage({ devices: 'x', needsNotice: true })).toBeNull();
  });
  it('enabled 를 그대로 읽고, 없으면 모름이다. 꺼진 서버에서는 새로고침이 없다', () => {
    const d = [dev('d1', { refresh: { state: 'done', startedAt: null, endsAt: null } })];
    const { enabled: _, ...old } = payload(d);
    expect([read(d), read(d, { enabled: false }), parseAllUsage(old)!].map((u) => [u.enabled, u.canRefresh, u.devices[0]!.refresh?.state ?? null])).toEqual([[true, true, 'done'], [false, false, null], [null, true, 'done']]);
  });
  it('이 기기의 실패 낱말을 서버의 낱말로 바꾼다', () => {
    expect(['unauthorized', 'no-credentials', 'http-429', 'timeout', 'network', 'cli-error', 'http-500', null].map(localFailure)).toEqual(['signed_out', 'signed_out', 'rate_limited', 'timeout', 'network', 'other', 'other', null]);
  });
  it('이상한 칸은 버리고 나머지를 읽는다 — %는 0~100 으로 자른다', () => {
    const u = read([{ nope: 1 }, dev('d1', { pools: [pool('c1', 'work', [acct('a', { session: 250 }), { label: 'x' }])] })]);
    expect(u.devices).toHaveLength(1);
    expect(u.devices[0]!.pools[0]!.accounts).toHaveLength(1);
    expect(u.devices[0]!.pools[0]!.accounts[0]!.limits[0]!.percent).toBe(100);
  });
});

describe('상태', () => {
  const l = (percent: number, reset: number | null) => ({ kind: 'session' as const, percent, resetsAt: reset === null ? null : NOW + reset });
  it.each([
    ['여유', [l(20, 1000)], 0, 'available'], ['곧 참', [l(90, 1000)], 0, 'near'], ['다 씀', [l(100, 1000)], 0, 'full'],
    ['오래된 여유는 옛 값', [l(20, 1000)], 31, 'stale'], ['오래돼도 초기화 전의 다 씀은 맞다', [l(100, 1000)], 31, 'full'],
    ['오래됐고 초기화 시각을 모르면 다 썼다고 못 한다', [l(100, null)], 31, 'stale'], ['초기화가 지났으면 옛 값', [l(100, -1)], 0, 'stale'],
    ['한도를 모르면 모름', [], 0, 'unknown'],
  ] as const)('%s', (_n, limits, minutes, want) => {
    expect(judge([...limits], NOW - minutes * 60_000, false, NOW).status).toBe(want);
  });
  it('풀리는 때는 찬 한도가 모두 풀리는 때다. 하나라도 모르면 비운다', () => {
    expect(judge([l(100, 1000), l(100, 5000)], NOW, false, NOW).until).toBe(NOW + 5000);
    expect(judge([l(100, 1000), l(100, null)], NOW, false, NOW).until).toBeNull();
  });
  it('로그인 풀림이 먼저다', () => expect(judge([l(100, 1)], NOW, true, NOW).status).toBe('signedOut'));
});

describe('합치기', () => {
  it('같은 구독은 한 줄이고 나중에 읽은 값을 쓴다. 읽은 기기가 모두 남는다', () => {
    const u = read([dev('d1', { pools: [pool('c1', 'work', [acct('a', { session: 10, group: 1, ago: 9 })])] }), dev('d2', { pools: [pool('c1', 'work', [acct('b', { session: 40, group: 1, ago: 2 })])] })]);
    expect(rows(u)).toHaveLength(1);
    expect(rows(u)[0]!.limits[0]!.percent).toBe(40);
    expect(rows(u)[0]!.readers.map((r) => r.device.id)).toEqual(['d2', 'd1']);
  });
  it('묶음 번호가 없으면 같은 이름이어도 합치지 않고 순번을 단다', () => {
    const u = read([dev('d1', { pools: [pool('c1', 'work', [acct('a', { label: 'T' }), acct('b', { label: 'T' })])] })]);
    expect(rows(u).map((r) => r.ordinal).sort()).toEqual([1, 2]);
  });
  it('끈 기기의 값은 응답에 남아 있어도 쓰지 않는다', () => {
    expect(rows(read([dev('d1', { upload: false, pools: [pool('c1', 'work', [acct('a')])] })]))).toEqual([]);
  });
  it('여러 기기에 있는 연결에서 한 기기에만 있는 계정을 안다', () => {
    const u = read([dev('d1', { pools: [pool('c1', 'work', [acct('a', { group: 1 })])] }), dev('d2', { pools: [pool('c1', 'work', [acct('a', { group: 1 }), acct('b', { group: 2 })])] })]);
    expect(rows(u).map((r) => r.onlyOn?.id ?? null).sort()).toEqual(['d2', null].sort());
  });
});

describe('같은 구독일 수 있는 줄', () => {
  it('이름이 같은 줄에 모두 표시하고, 이 기기 계정의 수만큼만 여유 있는 것부터 셈에서 뺀다', () => {
    const r = rows(read([dev('d2', { pools: [pool('c1', 'work', [acct('a', { label: 'T', group: 1, session: 100 }), acct('b', { label: 'T', group: 2 }), acct('c', { label: 'U', group: 3 }), acct('d', { label: null, group: 4 })])] })]));
    const { marked, skipped } = findTwins(['T', null, undefined], r);
    expect([...marked].map((x) => x.group).sort()).toEqual([1, 2]);
    expect([...skipped].map((x) => x.group)).toEqual([2]);
  });
});

describe('새로고침', () => {
  const ref = (state: string) => ({ state, startedAt: iso(-1), endsAt: iso(1) });
  const p = (o = {}) => [pool('c1', 'work', [acct('a', o)])];
  it('끊김·옛 버전·끈 기기와 받을 값 없는 기기는 분모에서 빠진다', () => {
    const u = read([dev('a', { refresh: ref('done'), pools: p() }), dev('b', { refresh: ref('reading'), pools: p() }), dev('c', { online: false, refresh: ref('offline'), pools: p() }),
      dev('d', { refresh: ref('off'), pools: p() }), dev('e', { refresh: ref('unsupported'), pools: p() }), dev('f', { refresh: ref('done'), pools: [{ ...pool('c9', 'gpt', []), harness: 'codex' }] })]);
    const v = refreshView(u, local);
    expect([v.total, v.done, v.reading]).toEqual([2, 1, true]);
    expect(v.outdated.map((d) => d.id)).toEqual(['e']);
  });
  it('계정 하나만 실패 · 모든 계정 실패 · 저장 실패 · 응답 없음을 가른다', () => {
    const u = read([
      dev('one', { refresh: ref('done'), pools: [pool('c1', 'w', [acct('a'), acct('b', { failure: 'timeout' })])] }), dev('all', { refresh: ref('done'), pools: p({ failure: 'timeout' }) }),
      dev('bad', { refresh: ref('failed'), pools: p() }), dev('mute', { refresh: ref('no_response'), pools: p() }), dev('gone', { online: false, refresh: ref('no_response'), pools: p() })]);
    const v = refreshView(u, local);
    expect(v.bands.map((b) => [b.device.id, b.kind, b.count])).toEqual([['one', 'accounts', 1], ['all', 'all', 1], ['bad', 'failed', 0], ['mute', 'no_response', 0]]);
    expect([v.total, v.done]).toEqual([5, 1]);
  });
  it('로그인 풀림과, 같은 구독을 다른 기기가 새로 읽은 것은 실패가 아니다', () => {
    const u = read([dev('a', { refresh: ref('done'), pools: [pool('c1', 'w', [acct('a', { failure: 'signed_out' }), acct('b', { failure: 'timeout', group: 7 })])] }), dev('b', { refresh: ref('done'), pools: p({ group: 7 }) })]);
    expect(refreshView(u, local).bands).toEqual([]);
  });
  it('이 기기는 앱이 잰 결과로 센다 — 올리기를 꺼도 센다', () => {
    const u = read([dev('me', { upload: false, pools: p() }), dev('b', { refresh: ref('done'), pools: p() })]);
    const v = refreshView(u, { id: 'me', reading: false, failed: false, has: true, asked: true });
    expect([v.total, v.done]).toEqual([2, 2]);
  });
  it('누른 직후의 말', () => {
    expect(pressNote(0, ['offline', 'offline'], false)).toBe('noneOnline');
    expect(pressNote(0, ['offline', 'unsupported'], false)).toBe('noneReadable');
    expect(pressNote(0, ['done'], false)).toBe('justRead');
    expect(pressNote(0, ['failed', 'done'], false)).toBe('soon');
    expect(pressNote(0, ['reading'], false)).toBeNull();
    expect(pressNote(0, ['offline'], true)).toBeNull();
  });
  it('머리의 읽은 시각은 연결된 기기 가운데 가장 오래된 것이다', () => {
    const u = read([dev('a', { pools: p({ ago: 5 }) }), dev('b', { pools: p({ ago: 12 }) }), dev('c', { online: false, pools: p({ ago: 500 }) })]);
    expect(boardReadAt(u, { id: null, readAt: null }, [])).toBe(NOW - 12 * 60_000);
  });
});

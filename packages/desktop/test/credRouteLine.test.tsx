import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { MessageItem } from '../src/components/MessageItem';
import { systemLineShape, systemRecordIcon, systemRecordTone } from '../src/lib/systemLine';
import { credRouteBody, credRouteOf, systemText, turnPickStopText } from '../src/lib/systemText';
import { translator } from '../src/i18n';
import { acc, msg } from './helpers/fakeApi';

/**
 * P5(s49) — 서버 P2(`cred_route.rs`)가 세우는 자격 길 줄(↪ 선호 빗나감 · ↩ 선호로 돌아옴 · ⤵ 단계 넘어감 · ⤴ 첫 단계로 돌아옴)을
 * 시안 v3 ④ 모양대로 그린다: 기록 줄 · 거터 아이콘 · 선호는 accent, 단계는 warning. 서버는 인자로 agentId 만 싣고
 * 재료는 meta.credRoute 에 싣는다 — 재료가 틀리면 번역을 버리고 본문으로 물러난다.
 */
const KEY = { pref_miss: 'prefMiss', pref_back: 'prefBack', tier_down: 'tierDown', tier_up: 'tierUp', turn_miss: 'turnMiss', kind_miss: 'kindMiss' } as const;
type Route = keyof typeof KEY;

function line(route: Route, detail: Record<string, unknown>, over: Partial<MessageRow> = {}): MessageRow {
  return {
    kind: 'system', body: 'server body',
    meta: {
      accountId: 'a1',
      credRoute: { kind: 'cred.route', route, agentId: 'a1', ...detail },
      i18n: { key: `system.credRoute.${KEY[route]}`, args: { agentId: 'a1' } },
    },
    ...over,
  } as unknown as MessageRow;
}

const miss = () => line('pref_miss', { miss: 'not_here', pref: { name: null, harness: 'codex' }, to: { name: 'pool 812c7b', kind: 'pool', harness: 'claude-code' } });
const back = () => line('pref_back', { to: { name: 'Mac codex', kind: 'pool', harness: 'codex' } });
const down = () => line('tier_down', { fromTier: 1, toTier: 2, reason: 'quota', to: { name: 'Local login', kind: 'local' } });
const up = () => line('tier_up', { toTier: 1, to: { name: 'pool 812c7b', kind: 'pool' } });

const accounts = { a1: { handle: 'qa-cc-sub' } };
const ko = translator('ko');
const en = translator('en');

describe('자격 길 줄 문장', () => {
  it('네 갈래를 앱 언어로 적는다', () => {
    expect(systemText(miss(), accounts, ko)).toBe('qa-cc-sub: 선호(고른 모델) 대신 「pool 812c7b」(으)로 돎 — 까닭: 이 기기에서 쓸 수 없음');
    expect(systemText(back(), accounts, ko)).toBe('qa-cc-sub: 선호한 「Mac codex」(으)로 돌아옴');
    expect(systemText(down(), accounts, ko)).toBe('qa-cc-sub: 1단계 대신 2단계 · 「Local login」(으)로 돎 — 까닭: 1단계에 지금 쓸 수 있는 연결이 없음(사용 한도 소진·로그인 끊김)');
    expect(systemText(up(), accounts, ko)).toBe('qa-cc-sub: 다시 1단계 · 「pool 812c7b」(으)로 돎');
    expect(systemText(miss(), accounts, en)).toBe('qa-cc-sub: runs on “pool 812c7b” instead of the preference (the chosen model) — because it can\'t be used on this device');
    expect(systemText(down(), accounts, en)).toBe('qa-cc-sub: runs on Tier 2 · “Local login” instead of Tier 1 — no Tier 1 connection is available right now (out of quota or logged out)');
  });

  it('모델 서버에 닿지 못해 넘어간 까닭을 적는다', () => {
    const m = line('tier_down', { fromTier: 1, toTier: 2, reason: 'unreachable', to: { name: 'Local login', kind: 'local' } });
    expect(systemText(m, accounts, ko)).toBe('qa-cc-sub: 1단계 대신 2단계 · 「Local login」(으)로 돎 — 까닭: 1단계에 지금 쓸 수 있는 연결이 없음(모델 서버에 닿지 못함)');
    expect(systemText(m, accounts, en)).toBe('qa-cc-sub: runs on Tier 2 · “Local login” instead of Tier 1 — no Tier 1 connection is available right now (couldn\'t reach the model server)');
  });

  it('연결과 하네스를 함께 정해 두었으면 연결 이름만 적는다', () => {
    const m = line('pref_miss', { miss: 'limited', pref: { name: 'team key', harness: 'codex' }, to: { name: 'pool', kind: 'pool', harness: 'claude-code' } });
    expect(systemText(m, accounts, ko)).toBe('qa-cc-sub: 선호(team key) 대신 「pool」(으)로 돎 — 까닭: 선호한 연결이 한도 소진·로그인 끊김');
  });

  it('연결은 그대로고 하네스만 바뀌면 같은 이름을 두 번 적지 않는다', () => {
    const m = line('pref_miss', { miss: 'no_harness', pref: { name: 'team key', harness: 'codex' }, to: { name: 'team key', kind: 'pool', harness: 'claude-code' } });
    expect(systemText(m, accounts, ko)).toBe('qa-cc-sub: 선호(고른 모델) 대신 「team key」(으)로 돎 — 까닭: 선호한 AI 도구를 쓸 수 없음');
  });

  it('모델이 안 맞아 비켜 간 까닭에 모델 이름을 적는다', () => {
    const d = line('tier_down', { fromTier: 1, toTier: 2, reason: 'model', model: 'glm-4.6', to: { name: 'team key', kind: 'key' } });
    expect(systemText(d, accounts, ko)).toBe('qa-cc-sub: 1단계 대신 2단계 · 「team key」(으)로 돎 — 까닭: 1단계에 지금 glm-4.6 모델로 돌 수 있는 연결이 없음');
    expect(systemText(d, accounts, en)).toBe('qa-cc-sub: runs on Tier 2 · “team key” instead of Tier 1 — no Tier 1 connection can run the model glm-4.6 right now');
    const p = line('pref_miss', { miss: 'model', model: 'glm-4.6', pref: { name: 'pool', harness: null }, to: { name: 'team key', kind: 'key', harness: 'claude-code' } });
    expect(systemText(p, accounts, ko)).toBe('qa-cc-sub: 선호(pool) 대신 「team key」(으)로 돎 — 까닭: 선호한 연결은 glm-4.6 모델을 쓸 수 없음');
  });

  it('모델을 고르지 않은 연결을 비켜 갔으면 그렇게 적는다', () => {
    const d = line('tier_down', { fromTier: 1, toTier: 2, reason: 'model', to: { name: 'team key', kind: 'key' } });
    expect(systemText(d, accounts, ko)).toBe('qa-cc-sub: 1단계 대신 2단계 · 「team key」(으)로 돎 — 까닭: 1단계에 지금 쓸 수 있는 연결이 없음(모델을 고르지 않은 연결이 있음)');
    expect(systemText(d, accounts, en)).toBe('qa-cc-sub: runs on Tier 2 · “team key” instead of Tier 1 — no Tier 1 connection is available right now (a connection has no model chosen yet)');
    const p = line('pref_miss', { miss: 'model', pref: { name: 'pool', harness: null }, to: { name: 'team key', kind: 'key', harness: 'claude-code' } });
    expect(systemText(p, accounts, ko)).toBe('qa-cc-sub: 선호(pool) 대신 「team key」(으)로 돎 — 까닭: 선호한 연결의 모델을 아직 고르지 않음');
  });

  it('서버 본문으로 물러나면 앞 화살표를 뗀다', () => {
    const m = line('tier_down', { fromTier: 1, toTier: 2, reason: 'other', to: { name: 'p', kind: 'pool' } });
    expect(credRouteBody(m, '⤵ bot: 1단계 대신 2단계')).toBe('bot: 1단계 대신 2단계');
    expect(credRouteBody({ ...m, kind: 'user' } as MessageRow, '⤵ bot')).toBe('⤵ bot');
  });

  it('재료가 틀리면 번역하지 않는다(본문으로 물러남)', () => {
    const bad: MessageRow[] = [
      line('tier_down', { fromTier: 1, toTier: 2, reason: 'model', model: 7, to: { name: 'p', kind: 'pool' } }),
      line('pref_miss', { miss: 'weird', pref: { harness: 'codex' }, to: { name: 'p', kind: 'pool', harness: 'claude-code' } }),
      line('pref_miss', { miss: 'busy', pref: { name: null, harness: null }, to: { name: 'p', kind: 'pool', harness: 'claude-code' } }),
      line('pref_miss', { miss: 'busy', pref: { harness: 7 }, to: { name: 'p', kind: 'pool', harness: 'claude-code' } }),
      line('pref_back', { to: { kind: 'pool' } }),
      line('tier_down', { fromTier: '1', toTier: 2, reason: 'quota', to: { name: 'p', kind: 'pool' } }),
      line('tier_down', { fromTier: 1, toTier: 2, reason: 'other', to: { name: 'p', kind: 'pool' } }),
      line('tier_up', { toTier: 1.5, to: { name: 'p', kind: 'pool' } }),
      line('tier_up', { toTier: 1, to: { name: 'x'.repeat(201), kind: 'pool' } }),
      line('tier_up', { toTier: 1 }),
      // 키와 갈래가 다르면 버린다.
      { ...up(), meta: { ...up().meta, i18n: { key: 'system.credRoute.tierDown', args: { agentId: 'a1' } } } } as MessageRow,
      // 사람·에이전트 글에 실려 와도 그리지 않는다(C2).
      { ...up(), kind: 'user' } as MessageRow,
    ];
    for (const m of bad) expect(systemText(m, accounts, ko)).toBeNull();
  });

  it('제어·방향 바꿈 문자를 지운다', () => {
    const m = line('tier_up', { toTier: 1, to: { name: 'a‮b', kind: 'pool' } });
    expect(systemText(m, accounts, ko)).toBe('qa-cc-sub: 다시 1단계 · 「a b」(으)로 돎');
  });
});

describe('자격 길 줄 모양', () => {
  it('기록 줄 · 갈래 아이콘 · ⤵만 경고색', () => {
    expect([miss(), back(), down(), up()].map(credRouteOf)).toEqual(['pref_miss', 'pref_back', 'tier_down', 'tier_up']);
    expect([miss(), back(), down(), up()].map(systemLineShape)).toEqual(['record', 'record', 'record', 'record']);
    expect([miss(), back(), down(), up()].map(systemRecordIcon)).toEqual(['↪', '↩', '⤵', '⤴']);
    expect([miss(), back(), down(), up()].map(systemRecordTone)).toEqual([null, null, 'tier', null]);
    expect(systemRecordTone({ kind: 'system', meta: { i18n: { key: 'system.credFailover.quota', args: { agentId: 'a1', from: 'a', to: 'b' } } } } as unknown as MessageRow)).toBeNull();
  });
});

describe('스레드에 그림', () => {
  beforeEach(() => {
    useAppStore.getState().reset();
    useAppStore.getState().set({ me: acc('u1', 'owner'), accounts: { u1: acc('u1', 'owner'), a1: acc('a1', 'qa-cc-sub') } });
  });
  afterEach(() => cleanup());

  it('⤵ 줄은 warning 색 기록 줄로, 본문 대신 번역 문장으로', () => {
    render(<MessageItem message={msg('r1', 'c1', 1, 'server body', 'a1', { kind: 'system', meta: down().meta })} />);
    const p = screen.getByTestId('system-record-line');
    expect(p.dataset.tone).toBe('tier');
    expect(p.className).toContain('text-warning');
    expect(p.textContent).toContain('runs on Tier 2 · “Local login” instead of Tier 1');
    expect(p.textContent).not.toContain('server body');
    const gutter = screen.getByTestId('author-gutter');
    expect(gutter.textContent).toBe('⤵');
    expect(gutter.dataset.tone).toBe('tier');
  });

  it('↪ 줄은 색 없이 흐린 글자(accent 아님)', () => {
    render(<MessageItem message={msg('r2', 'c1', 1, 'server body', 'a1', { kind: 'system', meta: miss().meta })} />);
    const p = screen.getByTestId('system-record-line');
    expect(p.dataset.tone).toBeUndefined();
    expect(p.className).toContain('text-fg-muted');
    expect(p.className).not.toContain('accent');
    expect(screen.getByTestId('author-gutter').textContent).toBe('↪');
  });

  it('⤴ 줄은 경고색 아님', () => {
    render(<MessageItem message={msg('r3', 'c1', 1, 'server body', 'a1', { kind: 'system', meta: up().meta })} />);
    const p = screen.getByTestId('system-record-line');
    expect(p.className).toContain('text-fg-muted');
    expect(p.className).not.toContain('text-warning');
    expect(screen.getByTestId('author-gutter').textContent).toBe('⤴');
  });
});

describe('턴에 지정한 연결 · 선호 종류', () => {
  const turn = (d: Record<string, unknown>) => line('turn_miss', { miss: 'limited', from: { name: 'team key' }, to: { name: 'main', kind: 'pool' }, ...d });
  const kind = (d: Record<string, unknown>) => line('kind_miss', { miss: 'not_listed', prefKind: 'api_key', to: { name: 'main', kind: 'pool' }, ...d });

  it('넘긴 줄을 앱 언어로 적고 흐린 ↪ 로 그린다', () => {
    expect(systemText(turn({}), accounts, ko)).toBe('qa-cc-sub: 이번 턴에 고른 「team key」 대신 「main」(으)로 돎 — 까닭: 한도·로그인·모델 서버 연결 중 하나가 막힘');
    expect(systemText(turn({ from: { name: null }, miss: 'not_listed' }), accounts, ko)).toBe('qa-cc-sub: 이번 턴에 고른 연결(지워짐) 대신 「main」(으)로 돎 — 까닭: 허용된 연결 목록에 없음');
    expect(systemText(turn({ miss: 'model', model: 'glm-4.6' }), accounts, en)).toBe('qa-cc-sub: runs on “main” instead of “team key” chosen for this turn — because it can\'t use the model glm-4.6');
    expect(systemText(kind({}), accounts, ko)).toBe('qa-cc-sub: 선호하는 API 키 대신 「main」(으)로 돎 — 까닭: 허용된 API 키 없음');
    expect(systemText(kind({ prefKind: 'subscription', miss: 'busy' }), accounts, en)).toBe('qa-cc-sub: runs on “main” instead of the preferred kind (Subscription) — because other turns are using all of it');
    for (const m of [turn({}), kind({})]) {
      expect(systemRecordIcon(m)).toBe('↪');
      expect(systemRecordTone(m)).toBeNull();
    }
  });

  it('구독과 API 키 사이를 넘었으면 까닭 뒤에 적는다', () => {
    const toKey = { crossed: { from: 'subscription', to: 'api_key' } };
    const toSub = { crossed: { from: 'api_key', to: 'subscription' } };
    expect(systemText(turn(toKey), accounts, ko)).toBe('qa-cc-sub: 이번 턴에 고른 「team key」 대신 「main」(으)로 돎 — 까닭: 한도·로그인·모델 서버 연결 중 하나가 막힘 · 구독에서 API 키로 넘어감');
    expect(systemText(turn(toSub), accounts, en)).toContain(' · moved from an API key to a subscription');
    expect(systemText(kind(toSub), accounts, ko)).toBe('qa-cc-sub: 선호하는 API 키 대신 「main」(으)로 돎 — 까닭: 허용된 API 키 없음 · API 키에서 구독으로 넘어감');
    for (const crossed of [null, { from: 'pool', to: 'key' }, { from: 'api_key', to: 'api_key' }]) {
      expect(systemText(turn({ crossed }), accounts, ko)).toBeNull();
    }
  });

  it('재료가 틀리면 본문으로 물러난다', () => {
    for (const m of [turn({ miss: 'other' }), turn({ from: undefined }), turn({ from: { name: 7 } }), kind({ prefKind: 'key' }), kind({ to: null })]) {
      expect(systemText(m, accounts, ko)).toBeNull();
    }
  });
});

describe('「꼭 이 연결로」 때문에 시작하지 않은 턴', () => {
  afterEach(cleanup);
  const stop = (turnPick: unknown) => msg('s1', 'c1', 1, 'server body', 'a1', { kind: 'user', meta: { kind: 'failure', failure: { retryable: true, what: 'w', turnPick } } } as never);

  it('연결 이름과 까닭을 앱 언어로 적는다', () => {
    expect(turnPickStopText(stop({ name: 'team key', miss: 'not_here' }), accounts, ko)).toBe('qa-cc-sub: 이번 턴을 시작하지 않음 — 꼭 「team key」(으)로만 돌기로 했는데 쓸 수 없음. 까닭: 지금 켜진 기기에서 쓸 수 없음. 다시 부르면 평소 순서대로 돎');
    expect(turnPickStopText(stop({ name: null, miss: null }), accounts, en)).toBe('qa-cc-sub: this turn didn\'t start — it had to run on one chosen connection only, and that can\'t be used because the connection didn\'t arrive in time. Call again to run in the usual order');
    expect(turnPickStopText(stop({ name: 'team key', miss: 'model' }), accounts, ko)).toContain('까닭: 고른 모델을 쓸 수 없음');
  });

  it('표시가 없던 지정이면 「꼭」 정했다고 적지 않는다', () => {
    const named = stop({ name: 'team key', miss: 'not_here', required: false });
    const gone = stop({ name: null, miss: null, required: false });
    expect(turnPickStopText(named, accounts, ko)).toBe('qa-cc-sub: 이번 턴을 시작하지 않음 — 이 턴에 고른 「team key」 연결을 쓸 수 없음. 까닭: 지금 켜진 기기에서 쓸 수 없음. 다시 부르면 평소 순서대로 돎');
    expect(turnPickStopText(gone, accounts, ko)).toBe('qa-cc-sub: 이번 턴을 시작하지 않음 — 이 턴에 고른 연결을 쓸 수 없음. 까닭: 그 연결을 제때 받지 못함. 다시 부르면 평소 순서대로 돎');
    for (const m of [named, gone]) {
      const text = turnPickStopText(m, accounts, en);
      expect(text).toContain('the connection chosen for it');
      expect(text).not.toContain('had to run');
    }
    expect(turnPickStopText(stop({ name: 'team key', miss: 'not_here', required: true }), accounts, ko)).toContain('꼭 「team key」');
  });

  it('실패 카드 대신 경고색 ✕ 한 줄로 그린다', () => {
    render(<MessageItem message={stop({ name: 'team key', miss: 'limited' })} />);
    const p = screen.getByTestId('system-record-line');
    expect(p.className).toContain('text-warning');
    expect(p.textContent).toContain('“team key”');
    expect(p.textContent).not.toContain('server body');
    expect(screen.getByTestId('author-gutter').textContent).toBe('✕');
    expect(screen.queryByTestId('failure-card')).toBeNull();
  });

  it('모르는 까닭이거나 재료가 틀리면 전처럼 실패 카드다', () => {
    for (const bad of [undefined, { name: 'team key', miss: 'later' }, { name: 3, miss: null }, { name: 'team key', miss: null, required: 'no' }]) {
      render(<MessageItem message={stop(bad)} />);
      expect(screen.getByTestId('failure-card')).toBeTruthy();
      expect(screen.queryByTestId('system-record-line')).toBeNull();
      cleanup();
    }
  });
});

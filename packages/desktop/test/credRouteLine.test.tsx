import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { MessageItem } from '../src/components/MessageItem';
import { systemLineShape, systemRecordIcon, systemRecordTone } from '../src/lib/systemLine';
import { credRouteBody, credRouteOf, systemText } from '../src/lib/systemText';
import { translator } from '../src/i18n';
import { acc, msg } from './helpers/fakeApi';

/**
 * P5(s49) — 서버 P2(`cred_route.rs`)가 세우는 자격 길 줄(↪ 선호 빗나감 · ↩ 선호로 돌아옴 · ⤵ 단계 넘어감 · ⤴ 첫 단계로 돌아옴)을
 * 시안 v3 ④ 모양대로 그린다: 기록 줄 · 거터 아이콘 · 선호는 accent, 단계는 warning. 서버는 인자로 agentId 만 싣고
 * 재료는 meta.credRoute 에 싣는다 — 재료가 틀리면 번역을 버리고 본문으로 물러난다.
 */
const KEY = { pref_miss: 'prefMiss', pref_back: 'prefBack', tier_down: 'tierDown', tier_up: 'tierUp' } as const;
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

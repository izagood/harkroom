import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { AgentExchange } from '../src/components/AgentExchange';
import { groupAgentExchanges } from '../src/lib/agentExchange';
import { groupProgress } from '../src/lib/progressGroup';
import { acc, msg } from './helpers/fakeApi';

/** CL-5 — 서버 칸 표지(`message.lane`)가 있으면 그것으로 접는다(s350 시안 A안). */
const ME = 'u-me';
const FORGE = 'a-forge';
const CODEX = 'a-codex';
const isAgent = (id: string): boolean => id === FORGE || id === CODEX;
const laned = (m: MessageRow, lane: 'human' | 'work' | null): MessageRow => ({ ...m, lane });
const kinds = (rows: MessageRow[]) => groupAgentExchanges(groupProgress(rows), isAgent).map((s) =>
  s.kind === 'exchange' ? `fold${s.lane ? ':lane' : ''}(${s.messages.map((m) => m.id).join(',')})` : s.kind === 'message' ? s.message.id : 'progress');

describe('칸 표지로 접기 (CL-5)', () => {
  it('work 글은 혼잣말·한 줄이어도 접고, human 글은 에이전트 글이어도 펼친다', () => {
    const rows = [
      laned(msg('h1', 'c1', 1, '해 줘', ME), 'human'),
      laned(msg('w1', 'c1', 2, '넘김', FORGE), 'work'),
      laned(msg('r1', 'c1', 3, '@me 끝냈어', FORGE), 'human'),
      laned(msg('w2', 'c1', 4, '혼잣말', CODEX), 'work'),
    ];
    expect(kinds(rows)).toEqual(['h1', 'fold:lane(w1)', 'r1', 'fold:lane(w2)']);
  });

  it('표지 없는 옛 글은 규칙 04 그대로다 — 혼잣말은 접지 않는다', () => {
    const rows = [
      msg('o1', 'c1', 1, '하나', FORGE),
      msg('o2', 'c1', 2, '둘', FORGE),
    ];
    expect(kinds(rows)).toEqual(['o1', 'o2']);
  });

  it('옛 글과 work 글이 이어지면 한 구간으로 접고 칸 접힘으로 그린다', () => {
    const rows = [
      laned(msg('h1', 'c1', 1, '해 줘', ME), 'human'),
      laned(msg('f1', 'c1', 2, '첫 답', FORGE), 'human'),
      msg('o1', 'c1', 3, '옛 글', FORGE),
      laned(msg('w1', 'c1', 4, '로그', CODEX), 'work'),
    ];
    expect(kinds(rows)).toEqual(['h1', 'f1', 'fold:lane(o1,w1)']);
  });
});

describe('작업 로그 접힌 줄 (CL-5 화면)', () => {
  beforeEach(() => {
    usePrefsStore.getState().setLocale('ko');
    useAppStore.getState().reset();
    setController({} as unknown as Controller);
    useAppStore.getState().set({
      me: acc(ME, 'alice'),
      accounts: { [ME]: acc(ME, 'alice'), [FORGE]: acc(FORGE, 'forge', 'agent'), [CODEX]: acc(CODEX, 'codex', 'agent') },
    });
  });
  afterEach(() => { cleanup(); });

  it('「작업 로그 N줄」로 접고, 펼치면 한 줄 목록, 줄을 누르면 본문', () => {
    const rows = [
      { ...msg('w1', 'c1', 1, '첫 위임 글\n둘째 줄', FORGE), lane: 'work' as const,
        meta: { kind: 'delegation', delegation: { to: ['codex'], open: [], closeOn: 'report', unreachable: [] } } },
      { ...msg('w2', 'c1', 2, '보고 본문', CODEX), lane: 'work' as const },
    ];
    render(<AgentExchange messages={rows} lane />);
    const toggle = screen.getByTestId('agent-exchange-toggle');
    expect(toggle.textContent).toContain('작업 로그 2줄');
    expect(toggle.textContent).not.toContain('주고받음');
    fireEvent.click(toggle);
    const list = screen.getAllByTestId('lane-log-row');
    expect(list).toHaveLength(2);
    expect(list[0]!.dataset.kind).toBe('delegation');
    expect(list[0]!.textContent).toContain('forge → codex');
    expect(list[0]!.textContent).toContain('첫 위임 글');
    expect(list[0]!.textContent).not.toContain('둘째 줄');
    fireEvent.click(list[1]!.querySelector('button')!);
    expect(list[1]!.getAttribute('data-kind')).toBe('post');
    expect(screen.getAllByText('보고 본문').length).toBeGreaterThan(1);
  });

  it('강조 점프 대상이 목록 안이면 띠와 그 줄을 처음부터 열고 본문을 그린다', () => {
    const rows = [
      { ...msg('w1', 'c1', 1, '앞 글', FORGE), lane: 'work' as const },
      { ...msg('w2', 'c1', 2, '점프 대상 본문', CODEX), lane: 'work' as const },
    ];
    useAppStore.getState().set({ highlightedMessageId: 'w2' });
    render(<AgentExchange messages={rows} lane />);
    const list = screen.getAllByTestId('lane-log-row');
    expect(list[0]!.querySelector('button')!.getAttribute('aria-expanded')).toBe('false');
    expect(list[1]!.querySelector('button')!.getAttribute('aria-expanded')).toBe('true');
    expect(list[1]!.dataset.highlighted).toBe('true');
    expect(screen.getAllByText('점프 대상 본문').length).toBeGreaterThan(1);
    // 강조 색은 아래 본문만 — 줄 버튼은 열린 줄 배경(두 겹 칠하지 않음, #2952 nit ②)
    const btn = list[1]!.querySelector('button')!;
    expect(btn.className).toContain('bg-surface-sunken');
    expect(btn.className).not.toContain('bg-accent-surface');
  });

  it('날이 바뀌어 오늘이 된 줄에도 날짜를 붙인다(어제 밤 → 오늘 새벽)', () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date('2026-01-06T05:00:00'));
    try {
      const at = (id: string, iso: string, author: string): MessageRow =>
        ({ ...msg(id, 'c1', 1, id, author), createdAt: iso, lane: 'work' as const });
      render(<AgentExchange messages={[at('y1', '2026-01-05T23:50:00', FORGE), at('t1', '2026-01-06T00:10:00', CODEX)]} lane />);
      fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
      const stamps = screen.getAllByTestId('lane-log-stamp').map((e) => e.textContent ?? '');
      expect(stamps[0]).not.toMatch(/2026/);
      expect(stamps[1]).toMatch(/2026/);
    } finally {
      vi.useRealTimers();
    }
  });

  it('종류는 색 칩이고 권한·머지 거절 카드는 「거부」로 따로 센다', () => {
    const rows = [
      { ...msg('k1', 'c1', 1, '위임', FORGE), lane: 'work' as const,
        meta: { kind: 'delegation', delegation: { to: ['codex'], open: [], closeOn: 'report', unreachable: [] } } },
      { ...msg('k2', 'c1', 2, '머지 거절', FORGE), lane: 'work' as const, kind: 'system' as const, meta: { mergeDenial: true } },
      { ...msg('k3', 'c1', 3, '그냥 글', CODEX), lane: 'work' as const },
    ];
    render(<AgentExchange messages={rows} lane />);
    fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
    const list = screen.getAllByTestId('lane-log-row');
    expect(list.map((r) => r.dataset.kind)).toEqual(['delegation', 'deny', 'post']);
    const chips = screen.getAllByTestId('lane-log-kind');
    expect(chips[0]!.className).toContain('text-fg-lane');
    expect(chips[1]!.textContent).toBe('거부');
    expect(chips[1]!.className).toContain('text-danger');
    expect(chips[2]!.className).toContain('text-fg-muted');
  });

  it('목록 시각은 hh:mm 만, 날이 바뀌는 줄에만 날짜를 붙인다', () => {
    const at = (id: string, iso: string, author: string): MessageRow =>
      ({ ...msg(id, 'c1', 1, id, author), createdAt: iso, lane: 'work' as const });
    const rows = [
      at('d1', '2026-01-05T01:00:00', FORGE),
      at('d2', '2026-01-05T02:00:00', CODEX),
      at('d3', '2026-01-06T01:00:00', FORGE),
    ];
    render(<AgentExchange messages={rows} lane />);
    fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
    const stamps = screen.getAllByTestId('lane-log-stamp').map((e) => e.textContent ?? '');
    expect(stamps[0]).not.toMatch(/2026/);
    expect(stamps[1]).not.toMatch(/2026/);
    expect(stamps[2]).toMatch(/2026/);
  });

  it('칸 접힘의 참여자 칸은 줄어들 수 있고 「작업 로그 N줄」·시각은 남는다', () => {
    const rows = [{ ...msg('w1', 'c1', 1, '글', FORGE), lane: 'work' as const }];
    render(<AgentExchange messages={rows} lane />);
    expect(screen.getByTestId('exchange-participants').className).toContain('truncate');
    expect(screen.getByTestId('exchange-participants').className).not.toContain('shrink-0');
  });
});

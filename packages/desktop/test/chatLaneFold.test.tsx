import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, render, screen, cleanup, fireEvent } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { AgentExchange } from '../src/components/AgentExchange';
import { groupAgentExchanges, laneParticipants } from '../src/lib/agentExchange';
import { setLaneView, resetLaneViewCache, laneViewKey } from '../src/lib/laneView';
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

  it('옛 글 run 은 첫 work 글에서 끊는다 — 옛 줄이 작업 로그(경계 아래)로 내려가지 않는다 (⑥ nit n1)', () => {
    const rows = [
      laned(msg('h1', 'c1', 1, '해 줘', ME), 'human'),
      laned(msg('f1', 'c1', 2, '첫 답', FORGE), 'human'),
      msg('o1', 'c1', 3, '옛 글', FORGE),
      laned(msg('w1', 'c1', 4, '로그', CODEX), 'work'),
    ];
    expect(kinds(rows)).toEqual(['h1', 'f1', 'o1', 'fold:lane(w1)']);
  });

  it('옛 주고받음 묶음 한가운데에 표지가 켜지면 옛 묶음과 작업 로그로 갈린다 (⑥ nit n1)', () => {
    const rows = [
      msg('o1', 'c1', 1, '옛 하나', FORGE),
      msg('o2', 'c1', 2, '옛 둘', CODEX),
      msg('o3', 'c1', 3, '옛 셋', FORGE),
      laned(msg('w1', 'c1', 4, '새 로그', CODEX), 'work'),
      laned(msg('w2', 'c1', 5, '새 로그 둘', FORGE), 'work'),
    ];
    expect(kinds(rows)).toEqual(['fold(o1,o2,o3)', 'fold:lane(w1,w2)']);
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
    render(<AgentExchange messages={rows} lane inThread />);
    const toggle = screen.getByTestId('agent-exchange-toggle');
    expect(toggle.textContent).toContain('작업 기록 2줄');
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
    render(<AgentExchange messages={rows} lane inThread />);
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

  it('날이 바뀌어 오늘이 된 자리에도 날짜 구분 줄이 서고 줄 시각에는 날짜가 없다(어제 밤 → 오늘 새벽)', () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date('2026-01-06T05:00:00'));
    try {
      const at = (id: string, iso: string, author: string): MessageRow =>
        ({ ...msg(id, 'c1', 1, id, author), createdAt: iso, lane: 'work' as const });
      render(<AgentExchange messages={[at('y1', '2026-01-05T23:50:00', FORGE), at('t1', '2026-01-06T00:10:00', CODEX)]} lane inThread />);
      fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
      const days = screen.getAllByTestId('lane-log-day').map((e) => e.textContent ?? '');
      expect(days).toHaveLength(1);
      expect(days[0]).toMatch(/1\.\s*6\./);
      const stamps = screen.getAllByTestId('lane-log-stamp').map((e) => e.textContent ?? '');
      for (const s of stamps) expect(s).not.toMatch(/2026|\d+\.\s*\d+\./);
    } finally {
      vi.useRealTimers();
    }
  });

  it('종류는 색 칩이다(위임 보라 · 글 회색)', () => {
    const rows = [
      { ...msg('k1', 'c1', 1, '위임', FORGE), lane: 'work' as const,
        meta: { kind: 'delegation', delegation: { to: ['codex'], open: [], closeOn: 'report', unreachable: [] } } },
      { ...msg('k3', 'c1', 3, '그냥 글', CODEX), lane: 'work' as const },
    ];
    render(<AgentExchange messages={rows} lane inThread />);
    fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
    const list = screen.getAllByTestId('lane-log-row');
    expect(list.map((r) => r.dataset.kind)).toEqual(['delegation', 'post']);
    const chips = screen.getAllByTestId('lane-log-kind');
    expect(chips[0]!.className).toContain('text-fg-lane');
    expect(chips[1]!.className).toContain('text-fg-muted');
  });

  it('목록 시각은 hh:mm 만, 날이 바뀌는 자리에만 날짜 구분 줄', () => {
    const at = (id: string, iso: string, author: string): MessageRow =>
      ({ ...msg(id, 'c1', 1, id, author), createdAt: iso, lane: 'work' as const });
    const rows = [
      at('d1', '2026-01-05T01:00:00', FORGE),
      at('d2', '2026-01-05T02:00:00', CODEX),
      at('d3', '2026-01-06T01:00:00', FORGE),
    ];
    render(<AgentExchange messages={rows} lane inThread />);
    fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
    const stamps = screen.getAllByTestId('lane-log-stamp').map((e) => e.textContent ?? '');
    for (const s of stamps) expect(s).not.toMatch(/2026/);
    expect(screen.getAllByTestId('lane-log-day')).toHaveLength(1);
  });

  it('칸 접힘의 참여자 칸은 줄어들 수 있고 「작업 로그 N줄」·시각은 남는다', () => {
    const rows = [{ ...msg('w1', 'c1', 1, '글', FORGE), lane: 'work' as const }];
    render(<AgentExchange messages={rows} lane inThread />);
    expect(screen.getByTestId('exchange-participants').className).toContain('truncate');
    expect(screen.getByTestId('exchange-participants').className).not.toContain('shrink-0');
  });

  describe('긴 구간은 1시간 묶음 (s350 ④)', () => {
    /** 00:10 부터 분 단위로 n 줄 — 3줄마다 위임 하나, 10줄마다 머지 시스템 줄 하나. */
    const longRows = (n: number, stepMin: number): MessageRow[] => Array.from({ length: n }, (_, i) => {
      const createdAt = new Date(new Date('2026-01-05T00:10:00').getTime() + i * stepMin * 60_000).toISOString();
      const base = { ...msg(`l${i}`, 'c1', i + 1, `줄 ${i}`, i % 2 ? CODEX : FORGE), createdAt, lane: 'work' as const };
      if (i % 10 === 9) {
        return { ...base, kind: 'system' as const,
          meta: { i18n: { key: 'system.merge.merged', args: { repo: 'o/r', number: i, sha: 'abc' } } } };
      }
      if (i % 3 === 0) {
        return { ...base, meta: { kind: 'delegation', delegation: { to: ['codex'], open: [], closeOn: 'report', unreachable: [] } } };
      }
      return base;
    });

    it('띠에 기간과 위임·머지 수를 싣고, 펼치면 시간 묶음이 닫힌 채로 선다', () => {
      // 60줄 · 2분 간격 → 00:10–02:08, 00시·01시·02시 세 묶음
      render(<AgentExchange messages={longRows(60, 2)} lane inThread />);
      const period = screen.getByTestId('lane-period').textContent ?? '';
      expect(period).toContain('1시간 58분');
      expect(period).toContain('위임 18'); // 3의 배수 20개 중 머지 줄(9·39) 둘은 머지
      expect(period).toContain('머지 6');
      expect(period).not.toContain('보고');
      expect(screen.queryByTestId('exchange-participants')).toBeNull();
      // 앞뒤가 같은 오전이면 뒤쪽 오전은 뺀다(designer #2954 n3)
      // (노드 ICU 판에 따라 ko 오전이 「AM」으로 나와서 둘 다 받는다)
      expect(period).toMatch(/^· (오전|AM) 12:10–02:08 /);
      fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
      // 펼쳐도 띠의 기간·수는 남는다(n1)
      expect(screen.getByTestId('lane-period').textContent).toContain('위임 18');
      const hours = screen.getAllByTestId('lane-log-hour');
      expect(hours.map((h) => h.textContent?.match(/\d+시/)?.[0])).toEqual(['00시', '01시', '02시']);
      expect(hours[0]!.textContent).toContain('25줄');
      expect(screen.queryAllByTestId('lane-log-row')).toHaveLength(0);
      fireEvent.click(hours[1]!.querySelector('button')!);
      const rows = screen.getAllByTestId('lane-log-row');
      expect(rows).toHaveLength(30);
      expect(rows.some((r) => r.dataset.kind === 'merge')).toBe(true);
      // 머지 줄의 「누가」는 일으킨 계정이 아니라 「시스템」(n2)
      fireEvent.click(hours[0]!.querySelector('button')!);
      const merge = screen.getAllByTestId('lane-log-row').find((r) => r.dataset.kind === 'merge')!;
      expect(merge.textContent).toContain('시스템');
      expect(merge.textContent).not.toContain('codex');
    });

    it('한 묶음이 40줄을 넘으면 20줄 + 「N줄 더」', () => {
      render(<AgentExchange messages={longRows(55, 1)} lane inThread />);
      fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
      fireEvent.click(screen.getAllByTestId('lane-log-hour')[0]!.querySelector('button')!);
      expect(screen.getAllByTestId('lane-log-row')).toHaveLength(20);
      const more = screen.getByTestId('lane-log-more');
      expect(more.textContent).toBe('30줄 더');
      fireEvent.click(more);
      expect(screen.getAllByTestId('lane-log-row')).toHaveLength(50);
      expect(screen.queryByTestId('lane-log-more')).toBeNull();
    });

    it('강조 점프 대상이 든 묶음은 처음부터 열리고 「더」 뒤에 있어도 그 줄이 그려진다', () => {
      useAppStore.getState().set({ highlightedMessageId: 'l45' });
      render(<AgentExchange messages={longRows(55, 1)} lane inThread />);
      const hours = screen.getAllByTestId('lane-log-hour');
      expect(hours[0]!.dataset.open).toBe('true');
      expect(hours[1]!.dataset.open).toBeUndefined();
      const hl = screen.getAllByTestId('lane-log-row').find((r) => r.dataset.highlighted === 'true');
      expect(hl).toBeDefined();
    });

    it('50줄 미만은 묶지 않고 띠도 지금 그대로다', () => {
      render(<AgentExchange messages={longRows(49, 2)} lane inThread />);
      expect(screen.queryByTestId('lane-period')).toBeNull();
      fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
      expect(screen.queryAllByTestId('lane-log-hour')).toHaveLength(0);
      // s127 A ⑥ — 20줄 넘는 띠는 앞 3 + 뒤 3과 「43줄 더 보기」만, 누르면 전부.
      expect(screen.getAllByTestId('lane-log-row')).toHaveLength(6);
      fireEvent.click(screen.getByTestId('band-more'));
      expect(screen.getAllByTestId('lane-log-row')).toHaveLength(49);
    });
  });
});

describe('스레드의 대화 / 전체 (⑥ 시안 s350 D3 — 고르는 자리는 스레드 ⋯ 메뉴)', () => {
  beforeEach(() => {
    usePrefsStore.getState().setLocale('ko');
    useAppStore.getState().reset();
    setController({} as unknown as Controller);
    useAppStore.getState().set({
      me: acc(ME, 'alice'),
      accounts: { [ME]: acc(ME, 'alice'), [FORGE]: acc(FORGE, 'forge', 'agent'), [CODEX]: acc(CODEX, 'codex', 'agent') },
    });
    localStorage.clear();
    resetLaneViewCache();
  });
  afterEach(() => { cleanup(); localStorage.clear(); resetLaneViewCache(); });

  const rows = () => [
    laned(msg('w1', 'c1', 1, '로그 하나', FORGE), 'work'),
    laned(msg('w2', 'c1', 2, '로그 둘', CODEX), 'work'),
  ];

  it('기본은 「대화」 — 접힌 줄로 선다', () => {
    render(<><AgentExchange messages={rows()} lane inThread /></>);
    expect(screen.getByTestId('agent-exchange').getAttribute('data-open')).toBe('false');
  });

  it('「전체」를 누르면 접힌 줄이 모두 펼쳐지고, 보는 사람별로 기억한다', () => {
    render(<><AgentExchange messages={rows()} lane inThread /><AgentExchange messages={rows().map((m) => ({ ...m, id: `${m.id}b` }))} lane inThread /></>);
    act(() => setLaneView(ME, 'all'));
    expect(screen.getAllByTestId('agent-exchange').every((el) => el.getAttribute('data-open') === 'true')).toBe(true);
    expect(localStorage.getItem(laneViewKey(ME))).toBe('all');
    // 「전체」에서는 머리말이 접기 버튼이 아니다 — 접기는 스위치 몫
    const toggle = screen.getAllByTestId('agent-exchange-toggle')[0]!;
    expect((toggle as HTMLButtonElement).disabled).toBe(true);
    expect(toggle.textContent).not.toContain('접기');
  });

  it('「대화」로 돌아오면 손으로 펼친 구간도 접힌다', () => {
    render(<><AgentExchange messages={rows()} lane inThread /></>);
    fireEvent.click(screen.getByTestId('agent-exchange-toggle'));
    expect(screen.getByTestId('agent-exchange').getAttribute('data-open')).toBe('true');
    act(() => setLaneView(ME, 'all'));
    act(() => setLaneView(ME, 'chat'));
    expect(screen.getByTestId('agent-exchange').getAttribute('data-open')).toBe('false');
    expect(localStorage.getItem(laneViewKey(ME))).toBeNull();
  });

  it('기억은 계정마다 따로다', () => {
    setLaneView('someone-else', 'all');
    render(<AgentExchange messages={rows()} lane inThread />);
    expect(screen.getByTestId('agent-exchange').getAttribute('data-open')).toBe('false');
  });

  it('「전체」면 긴 띠의 시간 묶음도 펼치고 「N줄 더」 없이 다 그린다(designer #2959 1)', () => {
    const long = Array.from({ length: 55 }, (_, i) => laned(msg(`v${i}`, 'c1', i + 1, `로그 ${i}`, i % 2 ? FORGE : CODEX), 'work'));
    render(<><AgentExchange messages={long} lane inThread /></>);
    act(() => setLaneView(ME, 'all'));
    const hours = screen.getAllByTestId('lane-log-hour');
    expect(hours.every((h) => h.dataset.open === 'true')).toBe(true);
    expect(hours.every((h) => h.querySelector('button')!.disabled)).toBe(true);
    expect(screen.getAllByTestId('lane-log-row')).toHaveLength(55);
    expect(screen.queryByTestId('lane-log-more')).toBeNull();
  });

  it('채널은 스레드에서 고른 「전체」를 따르지 않는다 — 접을 손잡이 없이 다 펼쳐지지 않게', () => {
    setLaneView(ME, 'all');
    render(<AgentExchange messages={rows()} lane />);
    expect(screen.getByTestId('agent-exchange').getAttribute('data-open')).toBe('false');
  });
});

describe('작업 로그 참여자 순서 (⑥)', () => {
  it('말한 줄이 많은 순, 같으면 처음 나온 순 — 위임 경로처럼 읽히지 않게', () => {
    const rs = [
      laned(msg('w1', 'c1', 1, 'a', FORGE), 'work'),
      laned(msg('w2', 'c1', 2, 'b', CODEX), 'work'),
      laned(msg('w3', 'c1', 3, 'c', CODEX), 'work'),
    ];
    expect(laneParticipants(rs)).toEqual([CODEX, FORGE]);
    expect(laneParticipants(rs.slice(0, 2))).toEqual([FORGE, CODEX]);
  });
});

describe('채널에 선 작업 글 묶음 (대화 쪽 시안 11판)', () => {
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

  it('누구의 작업 글 몇 줄인지로 접고, 줄을 누르면 본문, 「작업 글 접기」로 닫는다', () => {
    render(<AgentExchange messages={[
      laned(msg('w1', 'c1', 1, '채널 작업 하나', FORGE), 'work'),
      laned(msg('w2', 'c1', 2, '채널 작업 둘', CODEX), 'work'),
    ]} lane />);
    const fold = screen.getByTestId('agent-exchange-toggle');
    expect(fold.textContent).toContain('forge · codex의 작업 글');
    expect(fold.textContent).toContain('2줄 · 마지막');
    expect(fold.textContent).not.toContain('작업 로그');
    fireEvent.click(fold);
    const list = screen.getAllByTestId('lane-log-row');
    expect(list).toHaveLength(2);
    expect(list[0]!.textContent).toContain('forge');
    fireEvent.click(list[0]!.querySelector('button')!);
    expect(screen.getAllByText('채널 작업 하나').length).toBeGreaterThan(0);
    const close = screen.getByTestId('agent-exchange-toggle');
    expect(close.textContent).toBe('작업 글 접기');
    fireEvent.click(close);
    expect(screen.queryAllByTestId('lane-log-row')).toHaveLength(0);
  });
});

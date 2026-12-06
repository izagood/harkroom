import { describe, it, expect, beforeEach, afterEach } from 'vitest';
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
});

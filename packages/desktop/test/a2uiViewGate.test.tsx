// 카드 통합 P1 — A2uiView 입구의 B1 두 겹(층 판정 + 서버 층에서만 하는 그리기 등록), B9, 옛 꼴.
import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { A2uiView } from '../src/components/A2uiView';
import { serverOnlyRenderer, type PressDeps } from '../src/components/CardUi';

// 둘째 겹 시험용 — 판정(checkUiTier)을 끌 수 있게 감싼다. 기본은 진짜 판정이다.
const tierOff = vi.hoisted(() => ({ on: false }));
vi.mock('@harkroom/shared/a2ui', async (orig) => {
  const real = await orig<typeof import('@harkroom/shared/a2ui')>();
  return { ...real, checkUiTier: (ui: unknown, tier: never) => (tierOff.on ? { ok: true } : real.checkUiTier(ui, tier)) };
});

afterEach(() => {
  cleanup();
  tierOff.on = false;
});

function tree(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}

function msg(over: Partial<MessageRow> = {}): MessageRow {
  return {
    id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: '22222222-2222-4222-8222-222222222222', threadRootId: null,
    authorId: 'a1', body: 'hi', kind: 'user', meta: {}, createdAt: '2026-01-01T00:00:00Z', editedAt: null,
    reactions: [], attachments: [], ...over,
  } as MessageRow;
}

function deps(): PressDeps {
  return {
    uiAction: vi.fn(async () => ({})), answerAsk: vi.fn(async () => null), answerAskText: vi.fn(async () => null),
    openMessage: vi.fn(async () => undefined), planStart: vi.fn(async () => undefined),
    grantFromMergeDenial: vi.fn(async () => ({})), approvePermissionOnce: vi.fn(async () => ({})),
    getMergeAccounts: vi.fn(async () => ({ report: { logins: ['x'] } })),
  };
}

// 서버 전용 5종 — 그 칸이 그려지면 meta 가 받쳐 주도록 meta 도 같이 준다(둘째 겹이 없으면 실제로 그려질 조건).
const mergeOnceMeta = {
  permissionRequest: { kind: 'merge', requestId: 'req-1', agentId: 'agent-1', target: 'o/r', ownerAccountId: 'me', once: { number: 7, headSha: 'abc123' } },
};
const bundleMeta = { kind: 'askBundle', askBundle: { items: [{ rootId: 'r1', prompt: 'P', options: [] }] } };
const SERVER_ONLY: { name: string; node: Record<string, unknown>; meta: Record<string, unknown> }[] = [
  { name: 'TextField', node: { component: 'TextField', label: 'Reply', placeholder: 'reply' }, meta: {} },
  { name: 'BundleRow', node: { component: 'BundleRow', item: 0 }, meta: bundleMeta },
  { name: 'ScopeList', node: { component: 'ScopeList', rows: [{ field: 'repo', value: 'o/r' }] }, meta: {} },
  { name: 'GrantButton', node: { component: 'GrantButton', grant: 'approve_once' }, meta: mergeOnceMeta },
  { name: 'AccountSelect', node: { component: 'AccountSelect' }, meta: mergeOnceMeta },
];

function agentWith(s: (typeof SERVER_ONLY)[number]): MessageRow {
  return msg({
    meta: s.meta,
    ui: tree([
      { id: 'root', component: 'Column', children: ['b', 'x'] },
      { id: 'b', component: 'Button', label: 'Go', value: 'go' },
      { id: 'x', ...s.node } as unknown as A2uiComponent,
    ]),
  } as Partial<MessageRow>);
}

/** 누를 수 있는 칸(버튼·입력·고르기) 수. */
function pressables(): number {
  return document.querySelectorAll('button, textarea, select, input').length;
}

describe('A2uiView agent tier — 서버 전용 5종', () => {
  for (const s of SERVER_ONLY) {
    it(`첫 겹: m.ui 에 ${s.name} → 거절 상자, 누를 칸 0`, () => {
      render(<A2uiView tier="agent" message={agentWith(s)} deps={deps()} />);
      expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
      expect(pressables()).toBe(0);
    });

    it(`둘째 겹: 층 판정이 뚫려도 ${s.name} 는 agent 층에서 그려지지 않는다`, () => {
      tierOff.on = true;
      render(<A2uiView tier="agent" message={agentWith(s)} deps={deps()} />);
      if (s.name === 'TextField') {
        // v10: TextField 는 에이전트 층 입력이다 — {path} 없는 답 칸 꼴은 구조 판정(bad_binding)이 거절한다.
        expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
        expect(pressables()).toBe(0);
        return;
      }
      expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
      // 에이전트 버튼 하나만 남는다 — 5종의 칸은 0.
      expect(screen.getAllByTestId('card-button')).toHaveLength(1);
      expect(pressables()).toBe(1);
      for (const id of ['card-textfield', 'card-bundle-row', 'card-scope', 'card-grant', 'card-account-open']) {
        expect(screen.queryByTestId(id)).toBeNull();
      }
    });
  }

  it('렌더러 표: agent 층은 비고, server 층은 자기 허용 목록 것만', () => {
    for (const s of SERVER_ONLY) expect(serverOnlyRenderer('agent', s.name)).toBeNull();
    expect(serverOnlyRenderer('server_choice', 'TextField')).not.toBeNull();
    expect(serverOnlyRenderer('server_choice', 'BundleRow')).not.toBeNull();
    expect(serverOnlyRenderer('server_choice', 'GrantButton')).toBeNull();
    expect(serverOnlyRenderer('server_grant', 'GrantButton')).not.toBeNull();
    expect(serverOnlyRenderer('server_grant', 'TextField')).toBeNull();
    // 원형 사슬 이름으로 표 밖을 꺼내지 못한다.
    expect(serverOnlyRenderer('agent', 'toString')).toBeNull();
    expect(serverOnlyRenderer('agent', '__proto__')).toBeNull();
  });

  it('서버 층 입구는 같은 5종을 그린다(server_grant ScopeList)', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['s'] },
      { id: 's', component: 'ScopeList', rows: [{ field: 'repo', value: 'o/r' }] } as unknown as A2uiComponent,
    ]);
    render(<A2uiView tier="server_grant" ui={ui} message={msg({ meta: mergeOnceMeta })} deps={deps()} fallback={<p data-testid="old" />} />);
    expect(screen.getByTestId('card-scope')).toBeTruthy();
    expect(screen.queryByTestId('old')).toBeNull();
  });
});

describe('A2uiView agent tier — B9·옛 꼴', () => {
  it('B9: Text 안의 맨 URL 은 링크가 되지 않는다(텍스트 노드만)', () => {
    const m = msg({
      ui: tree([
        { id: 'root', component: 'Column', children: ['t', 'b'] },
        { id: 't', component: 'Text', text: 'see https://evil.example/x and harkroom://message/abc' },
        { id: 'b', component: 'Button', label: 'Go', value: 'go' },
      ]),
    } as Partial<MessageRow>);
    render(<A2uiView tier="agent" message={m} deps={deps()} />);
    expect(screen.getByText(/https:\/\/evil\.example\/x/)).toBeTruthy();
    expect(document.querySelectorAll('a').length).toBe(0);
  });

  it('옛 꼴: 버튼 든 옛 에이전트 그림(uiOrigin 없음·cardUi 없음)도 ① 틀로 그린다', () => {
    const m = msg({
      ui: tree([
        { id: 'root', component: 'Column', children: ['t', 'b', 'c'] },
        { id: 't', component: 'Text', text: 'old' },
        { id: 'b', component: 'Button', label: 'Go', value: 'go' },
        { id: 'c', component: 'ChoicePicker', options: [{ label: 'A', value: 'a' }, { label: 'B', value: 'b' }] },
      ]),
    } as Partial<MessageRow>);
    render(<A2uiView tier="agent" message={m} deps={deps()} />);
    expect(screen.getByTestId('card-frame').getAttribute('data-origin')).toBe('agent');
    expect(screen.getByTestId('card-button')).toBeTruthy();
    const rows = screen.getAllByTestId('card-choice');
    expect(rows).toHaveLength(2);
    // designer n1 — 첫·끝 줄이 목록의 둥근 모서리를 따른다(inset 링이 깎이지 않게).
    expect(rows[0]!.className).toContain('first:rounded-t-row');
    expect(rows[1]!.className).toContain('last:rounded-b-row');
    // 누르기 전 목록 테두리는 fg-subtle.
    expect(screen.getByTestId('card-choice-list').className).toContain('border-fg-subtle');
  });

  it('누를 것 없는 그림은 ① 틀 없이 그림 그대로', () => {
    const m = msg({ ui: tree([{ id: 'root', component: 'Text', text: 'plain' }]) } as Partial<MessageRow>);
    render(<A2uiView tier="agent" message={m} deps={deps()} />);
    expect(screen.queryByTestId('card-frame')).toBeNull();
    expect(screen.getByTestId('a2ui-picture')).toBeTruthy();
  });

  it('v9 List 는 버튼과 섞이면 카드 틀 안에 그린다(R1d)', () => {
    const m = msg({
      ui: tree([
        { id: 'root', component: 'Column', children: ['l', 'b'] },
        { id: 'l', component: 'List', children: ['t'] },
        { id: 't', component: 'Text', text: 'x' },
        { id: 'b', component: 'Button', label: 'Go', value: 'go' },
      ]),
    } as Partial<MessageRow>);
    render(<A2uiView tier="agent" message={m} deps={deps()} />);
    expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
    expect(screen.getByTestId('card-frame')).toBeTruthy();
    expect(document.querySelector('[data-a2ui="List"]')?.textContent).toBe('x');
  });

  it('ui 없는 글은 아무것도 그리지 않는다', () => {
    const { container } = render(<A2uiView tier="agent" message={msg()} deps={deps()} />);
    expect(container.innerHTML).toBe('');
  });

  it('designer n2: 누르는 중에는 선택지 목록 테두리가 border 로 흐려진다(모바일과 같다)', () => {
    const d = deps();
    (d.uiAction as ReturnType<typeof vi.fn>).mockImplementation(() => new Promise(() => {}));
    const m = msg({
      ui: tree([
        { id: 'root', component: 'Column', children: ['c'] },
        { id: 'c', component: 'ChoicePicker', options: [{ label: 'A', value: 'a' }, { label: 'B', value: 'b' }] },
      ]),
    } as Partial<MessageRow>);
    render(<A2uiView tier="agent" message={m} deps={d} />);
    fireEvent.click(screen.getAllByTestId('card-choice')[0]!);
    const list = screen.getByTestId('card-choice-list');
    expect(list.getAttribute('data-busy')).toBe('true');
    expect(list.className).toContain('border-border');
    expect(list.className).not.toContain('border-fg-subtle');
  });
});

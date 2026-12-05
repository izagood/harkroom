// B 틀(버튼·고르기가 섞인 에이전트 그림)도 예전 그림(A2uiPicture)과 같은 모양 — 12-02 목킹(mock2)에서 숫자 Stat 이 타일로는
// 나왔지만 글 값 Stat 이 배지 대신 숫자 타일, 이어진 Stat 이 덩이로 안 묶임, 표 긴 칸이 줄바꿈 없이 넘침이 나왔다.
// 아래 그림은 그 목킹과 같은 모양이다(글자·주소는 가짜 값).
import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup, within, act } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { A2uiView } from '../src/components/A2uiView';
import type { PressDeps } from '../src/components/CardUi';
import { A2uiPicture } from '../src/components/A2uiPicture';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function tree(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}

function msg(ui: unknown[]): MessageRow {
  return {
    id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: '22222222-2222-4222-8222-222222222222', threadRootId: null,
    authorId: 'a1', body: 'hi', kind: 'user', meta: {}, createdAt: '2026-01-01T00:00:00Z', editedAt: null,
    reactions: [], attachments: [], ui, uiOrigin: 'agent',
  } as unknown as MessageRow;
}

function deps(): PressDeps {
  const f = vi.fn(async () => ({}));
  return {
    uiAction: f, answerAsk: f, answerAskText: f, openMessage: f, planStart: f,
    grantFromMergeDenial: f, approvePermissionOnce: f, getMergeAccounts: f,
  } as unknown as PressDeps;
}

const LONG = '목킹 B — 아주 긴 설명이 들어가서 줄바꿈이 어떻게 되는지 보는 칸';

const table: A2uiComponent = {
  id: 's8', component: 'Table', caption: '가짜 PR 목록', columns: ['PR', '내용', 'CI', '판정'],
  rows: [
    [{ text: '#1', href: 'https://example.com/1' }, '목킹 A', 11, 'OK'],
    [{ text: '#2', href: 'https://example.com/2' }, LONG, 7, '대기'],
  ],
} as A2uiComponent;

const mixed = tree([
  { id: 'root', component: 'Column', children: ['h', 'b2', 's12', 's2', 's3', 's4', 's6', 's8'] },
  { id: 'h', component: 'Text', text: '목킹 시험판', variant: 'heading' },
  { id: 'b2', component: 'Button', label: '요청자만 누르기', value: 'v', allowedClickers: 'requester' },
  { id: 's12', component: 'ChoicePicker', label: 'T6 하나 고르기', allowedClickers: 'requester', options: [{ label: 'A안', value: 'a' }, { label: 'B안', value: 'b' }] },
  { id: 's2', component: 'Stat', label: 'CI 초록', value: '11', unit: '/11', delta: '+2', trend: 'up' },
  { id: 's3', component: 'Stat', label: '빌드 시간', value: '9.4', unit: '분', delta: '-1.2분', trend: 'down' },
  { id: 's4', component: 'Stat', label: '열린 카드', value: '0', unit: '장', delta: '변화 없음', trend: 'flat' },
  { id: 's6', component: 'Column', children: ['st1', 'st2', 'st3'] },
  { id: 'st1', component: 'Stat', label: 'security', value: 'OK' },
  { id: 'st2', component: 'Stat', label: 'designer', value: '검토 중' },
  { id: 'st3', component: 'Stat', label: 'build-ios', value: '러너 대기' },
  table,
] as A2uiComponent[]);

describe('B 틀 — 버튼·고르기 + 숫자 Stat + 글 값 Stat + 긴 칸 표', () => {
  it('숫자 Stat 은 한 타일 줄(delta·trend), 글 값 Stat 은 한 상태 목록의 배지', () => {
    render(<A2uiView tier="agent" message={msg(mixed)} deps={deps()} />);
    expect(screen.getByTestId('card-frame').dataset.origin).toBe('agent');
    const rows = screen.getAllByTestId('a2ui-stat-row');
    expect(rows).toHaveLength(1);
    expect(within(rows[0]!).getAllByRole('group')).toHaveLength(3);
    expect(within(rows[0]!).getAllByTestId('a2ui-stat-delta').map((d) => d.textContent)).toEqual(['▲ +2', '▼ -1.2분', '– 변화 없음']);
    const lists = screen.getAllByTestId('a2ui-status-list');
    expect(lists).toHaveLength(1);
    expect(within(lists[0]!).getAllByTestId('a2ui-status-badge').map((b) => b.textContent)).toEqual(['OK', '검토 중', '러너 대기']);
    // 글 값은 숫자 타일로 가지 않는다.
    expect(within(rows[0]!).queryByText('검토 중')).toBeNull();
  });

  it('고르기 제목은 목록 위', () => {
    render(<A2uiView tier="agent" message={msg(mixed)} deps={deps()} />);
    const label = screen.getByText('T6 하나 고르기');
    const list = screen.getByTestId('card-choice-list');
    expect(label.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('표 글 칸은 최대 폭 안에서 줄바꿈(첫 열도), 숫자 칸은 줄바꿈 없음', () => {
    render(<A2uiView tier="agent" message={msg(mixed)} deps={deps()} />);
    const texts = screen.getAllByTestId('a2ui-table-text');
    const long = texts.find((t) => t.textContent === LONG)!;
    expect(long.className).toContain('max-w-[24em]');
    expect(long.className).toContain('break-words');
    expect(long.closest('td')!.className).not.toContain('whitespace-nowrap');
    const num = screen.getAllByRole('cell').find((c) => c.dataset.numeric === 'true')!;
    expect(num.className).toContain('whitespace-nowrap');
    // 글 열 머리는 줄바꿈될 수 있고, 숫자 열 머리는 아니다.
    const heads = screen.getAllByRole('columnheader');
    expect(heads[1]!.className).not.toContain('whitespace-nowrap');
    expect(heads[2]!.className).toContain('whitespace-nowrap');
  });

  it('카드 폭을 넘칠 때만 넘침 표시, 끝까지 밀면 사라진다', async () => {
    const sizes = { scrollWidth: 300, clientWidth: 300 };
    vi.spyOn(HTMLElement.prototype, 'scrollWidth', 'get').mockImplementation(() => sizes.scrollWidth);
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(() => sizes.clientWidth);
    const { unmount } = render(<A2uiView tier="agent" message={msg(mixed)} deps={deps()} />);
    expect(screen.queryByTestId('a2ui-table-overflow')).toBeNull();
    unmount();

    sizes.scrollWidth = 520;
    render(<A2uiView tier="agent" message={msg(mixed)} deps={deps()} />);
    const scroll = screen.getByTestId('a2ui-table-scroll');
    expect(screen.getByTestId('a2ui-table-overflow')).toBeTruthy();
    expect(scroll.dataset.overflow).toBe('true');
    await act(async () => {
      scroll.scrollLeft = 220;
      scroll.dispatchEvent(new Event('scroll'));
    });
    expect(screen.queryByTestId('a2ui-table-overflow')).toBeNull();
  });

  it('예전 그림(A2uiPicture) 표도 같은 규칙', () => {
    render(<A2uiPicture ui={tree([{ id: 'root', component: 'Column', children: ['s8'] }, table] as A2uiComponent[])} />);
    expect(screen.getAllByTestId('a2ui-table-text').find((t) => t.textContent === LONG)!.className).toContain('max-w-[24em]');
  });
});

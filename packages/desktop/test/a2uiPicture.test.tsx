// 메시지 `ui`(A2UI 카탈로그 v1) 렌더러. 계약 표(`packages/shared/a2ui/cases.json`)를 서버·모바일과 같이 읽는다.
import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { MessageProcessor } from '@a2ui/web_core';
import { A2UI_DESKTOP_DRAWABLE, A2uiPicture, groupShapes, judgeUi, loadIntoLibrary, shapeOf, type A2uiShape } from '../src/components/A2uiPicture';
import type { HarkroomUiPayload } from '@harkroom/shared/a2ui';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

interface UiCase { name: string; valid: boolean; code?: string; actions?: boolean; ui: unknown }
const table = JSON.parse(
  readFileSync(join(import.meta.dirname, '../../shared/a2ui/cases.json'), 'utf8'),
) as { cases: UiCase[] };

function payload(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}

/** v10 그림 — 셋째 메시지(데이터 모델)·입력 칸·{path}/함수 글. 라이브러리 단독 그림이 아니라 CardUi 가 그린다. */
function usesV10Ui(ui: unknown): boolean {
  const j = JSON.stringify(ui);
  return (Array.isArray(ui) && ui.length > 2) || /"component":"(CheckBox|TextField|DateTimeInput|Slider)"/.test(j) || /"text":\{/.test(j);
}

describe('A2uiPicture — cases.json', () => {
  it('has both valid and invalid cases', () => {
    expect(table.cases.some((c) => c.valid)).toBe(true);
    expect(table.cases.some((c) => !c.valid)).toBe(true);
  });

  // 카탈로그 v2 버튼(R5, actions=true)은 계약은 지나지만 이 앱은 아직 그리지 않는다(P4 전) — 같은 거절 상자, 원문 없음.
  it.each(table.cases.filter((c) => c.valid && c.actions).map((c) => [c.name, c] as const))('v2 %s: contract passes, drawn as the box', (_n, c) => {
    const { container } = render(<A2uiPicture ui={c.ui as unknown[]} />);
    expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
    expect(container.querySelector('button')).toBeNull();
    expect(container.textContent ?? '').not.toContain('{');
  });

  // 계약(cases.json)이 렌더러보다 먼저 늘 수 있다(v9). 이 앱이 아직 못 그리는 컴포넌트를 쓴 유효 사례는 빈 자리가 아니라
  // 이름을 대는 거절 상자여야 한다 — 렌더러가 들어오면 그 사례는 아래 `draws` 쪽으로 옮겨 간다.
  const usesUndrawable = (c: UiCase) =>
    JSON.stringify(c.ui).match(/"component":"([A-Za-z]+)"/g)?.some((m) => !A2UI_DESKTOP_DRAWABLE.has(m.slice(13, -1))) ?? false;
  it.each(table.cases.filter((c) => c.valid && !c.actions && usesUndrawable(c)).map((c) => [c.name, c] as const))(
    'valid but not drawn by this app yet: %s → named rejection box',
    (_n, c) => {
      render(<A2uiPicture ui={c.ui as unknown[]} />);
      expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
      expect(screen.queryByTestId('a2ui-picture')).toBeNull();
    },
  );

  // 누르는 칸(Button·ChoicePicker)이 섞인 그림은 A2uiView 가 CardUi 틀로 보낸다 — A2uiPicture 단독 사례가 아니다.
  const usesPress = (c: UiCase) => /"component":"(Button|ChoicePicker)"/.test(JSON.stringify(c.ui));
  // v10(입력·바인딩 글·데이터 모델)도 A2uiView 가 CardUi 로 보낸다 — 보는 사람의 데이터 모델이 거기 산다(a2uiV10.test).
  const usesV10 = (c: UiCase) => usesV10Ui(c.ui);
  it.each(table.cases.filter((c) => c.valid && !c.actions && !usesUndrawable(c) && !usesPress(c) && !usesV10(c)).map((c) => [c.name, c] as const))('valid: %s draws', (_n, c) => {
    const { container } = render(<A2uiPicture ui={c.ui as unknown[]} />);
    expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
    expect(screen.getByTestId('a2ui-picture')).toBeTruthy();
    expect(container.textContent).not.toContain('"component"');
  });

  it.each(table.cases.filter((c) => !c.valid).map((c) => [c.name, c] as const))('invalid: %s is rejected', (_n, c) => {
    const { container } = render(<A2uiPicture ui={c.ui as unknown[]} />);
    expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
    expect(screen.queryByTestId('a2ui-picture')).toBeNull();
    const text = container.textContent ?? '';
    expect(text).not.toContain('{');
    expect(text).not.toContain('createSurface');
    expect(text).not.toContain('updateComponents');
  });

  it('null ui draws nothing', () => {
    const { container } = render(<A2uiPicture ui={null} />);
    expect(container.innerHTML).toBe('');
  });
});

describe('A2uiPicture — layout rules', () => {
  it('groups consecutive Stat siblings into one row', () => {
    render(<A2uiPicture ui={payload([
      { id: 'root', component: 'Column', children: ['a', 'b', 'h', 'c'] },
      { id: 'a', component: 'Stat', label: 'A', value: '1', trend: 'up', delta: '+1' },
      { id: 'b', component: 'Stat', label: 'B', value: '2' },
      { id: 'h', component: 'Text', text: 'between' },
      { id: 'c', component: 'Stat', label: 'C', value: '3' },
    ])} />);
    const rows = screen.getAllByTestId('a2ui-stat-row');
    expect(rows).toHaveLength(2);
    expect(rows[0]!.querySelectorAll('[data-a2ui="Stat"]')).toHaveLength(2);
    expect(rows[1]!.querySelectorAll('[data-a2ui="Stat"]')).toHaveLength(1);
    expect(screen.getByTestId('a2ui-stat-delta').textContent).toContain('▲');
  });

  it('right-aligns only JSON number cells', () => {
    const { container } = render(<A2uiPicture ui={payload([
      { id: 'root', component: 'Table', columns: ['name', 'n'], rows: [['x', 12], ['42', 3.5]] },
    ])} />);
    const cells = Array.from(container.querySelectorAll('td'));
    expect(cells.map((td) => td.className.includes('text-right'))).toEqual([false, true, false, true]);
    expect(cells[1]!.className).toContain('tabular-nums');
  });

  it('right-aligns the header of an all-number column too (designer nit: CI head vs digits)', () => {
    const { container } = render(<A2uiPicture ui={payload([
      { id: 'root', component: 'Table', columns: ['name', 'CI', 'mixed'], rows: [['x', 11, 1], ['y', 7, 'n/a']] },
    ])} />);
    const heads = Array.from(container.querySelectorAll('th'));
    expect(heads.map((th) => th.className.includes('text-right'))).toEqual([false, true, false]);
    expect(heads.map((th) => th.className.includes('text-left'))).toEqual([true, false, true]);
    expect(heads[1]!.className).toContain('whitespace-nowrap');
  });

  it('folds after 20 rows and opens on click', () => {
    const rows = Array.from({ length: 25 }, (_, i) => [`r${i}`, i]);
    const { container } = render(<A2uiPicture ui={payload([
      { id: 'root', component: 'Table', columns: ['k', 'v'], rows },
    ])} />);
    expect(container.querySelectorAll('tbody tr')).toHaveLength(20);
    const more = screen.getByTestId('a2ui-table-more');
    expect(more.textContent).toMatch(/5/);
    fireEvent.click(more);
    expect(container.querySelectorAll('tbody tr')).toHaveLength(25);
    expect(screen.queryByTestId('a2ui-table-more')).toBeNull();
  });

  it('shows the empty text for 0 rows', () => {
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'Table', columns: ['k'], rows: [] }])} />);
    expect(screen.getByTestId('a2ui-table-empty')).toBeTruthy();
  });

  it('renders text as plain text, never HTML', () => {
    const { container } = render(<A2uiPicture ui={payload([
      { id: 'root', component: 'Text', text: '<img src=x onerror=alert(1)> **b**' },
    ])} />);
    expect(container.querySelector('img')).toBeNull();
    expect(container.textContent).toContain('<img src=x onerror=alert(1)> **b**');
  });

  it('draws a lone Stat as a one-tile row and speaks the trend in words', () => {
    render(<A2uiPicture ui={payload([
      { id: 'root', component: 'Stat', label: 'CI', value: '11.4', unit: 'm', delta: '1.2', trend: 'down' },
    ])} />);
    const row = screen.getByTestId('a2ui-stat-row');
    const tile = row.querySelector('[data-a2ui="Stat"]')!;
    expect(tile.getAttribute('role')).toBe('group');
    const label = tile.getAttribute('aria-label') ?? '';
    expect(label.startsWith('CI, 11.4m, 1.2 ')).toBe(true);
    expect(label).not.toContain('▼');
  });

  it('puts the empty text inside the table and marks header cells', () => {
    const { container } = render(<A2uiPicture ui={payload([{ id: 'root', component: 'Table', columns: ['a', 'b'], rows: [] }])} />);
    const empty = screen.getByTestId('a2ui-table-empty');
    expect(empty.tagName).toBe('TD');
    expect(empty.getAttribute('colspan')).toBe('2');
    expect(Array.from(container.querySelectorAll('th')).every((th) => th.getAttribute('scope') === 'col')).toBe(true);
  });

  it('names an unknown component in a code chip inside a note', () => {
    render(<A2uiPicture ui={payload([
      { id: 'root', component: 'Column', children: ['c'] },
      { id: 'c', component: 'Chart' } as unknown as A2uiComponent,
    ])} />);
    const box = screen.getByTestId('a2ui-rejected');
    expect(box.getAttribute('role')).toBe('note');
    expect(box.querySelector('code')?.textContent).toBe('Chart');
  });

  // security B1: 메시지 `ui` 는 언제나 에이전트 층이다. 서버 전용 컴포넌트가 섞이면 모양이 맞아도 트리 전체가 거절 상자다.
  // TextField 는 v10 부터 에이전트 층 입력이다({path} 없는 답 칸 꼴은 bad_binding 거절 — cases.json).
  it.each(['GrantButton', 'ScopeList', 'AccountSelect', 'BundleRow'] as const)('a server-only %s in a message ui is the named box, no button', (name) => {
    const c = table.cases.find((x) => x.name === `agent-refuses-${name.toLowerCase()}`);
    expect(c?.code).toBe('unsupported');
    expect(judgeUi(c?.ui)).toMatchObject({ ok: false, code: 'unsupported', unknownComponent: name });
    const { container } = render(<A2uiPicture ui={c?.ui as unknown[]} />);
    expect(screen.getByTestId('a2ui-rejected').querySelector('code')?.textContent).toBe(name);
    expect(container.querySelector('button')).toBeNull();
    expect(container.querySelector('input, textarea, select')).toBeNull();
  });

  it('the tier check runs before the schema (a malformed GrantButton is still unsupported, named)', () => {
    const c = table.cases.find((x) => x.name === 'agent-refuses-grantbutton-before-schema');
    expect(judgeUi(c?.ui)).toMatchObject({ ok: false, code: 'unsupported', unknownComponent: 'GrantButton' });
  });

  it('uses the same box without a name for a structure failure', () => {
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'Column', children: ['missing'] }])} />);
    const box = screen.getByTestId('a2ui-rejected');
    expect(box.getAttribute('role')).toBe('note');
    expect(box.querySelector('code')).toBeNull();
  });
});

// 판정이 둘이다(우리 계약 → @a2ui/web_core 처리기). 계약이 받는 견본은 라이브러리도 받아야 한다.
describe('A2uiPicture — @a2ui library agrees with cases.json', () => {
  it.each(table.cases.filter((c) => c.valid && !c.actions && !usesV10Ui(c.ui)).map((c) => [c.name, c] as const))('library accepts: %s', (_n, c) => {
    const r = loadIntoLibrary(c.ui as HarkroomUiPayload);
    expect(r.ok).toBe(true);
  });

  it('a library-only rejection shows the same box (no partial picture, no JSON)', () => {
    vi.spyOn(MessageProcessor.prototype, 'processMessagesWithErrors').mockReturnValue([
      { code: 'VALIDATION_FAILED', message: 'x' } as never,
    ]);
    const c = table.cases.find((x) => x.valid)!;
    const { container } = render(<A2uiPicture ui={c.ui as unknown[]} />);
    const box = screen.getByTestId('a2ui-rejected');
    expect(box.querySelector('code')).toBeNull();
    expect(screen.queryByTestId('a2ui-picture')).toBeNull();
    expect(container.textContent).not.toContain('{');
  });

  it('a library throw shows the same box', () => {
    vi.spyOn(MessageProcessor.prototype, 'processMessagesWithErrors').mockImplementation(() => {
      throw new Error('boom');
    });
    const c = table.cases.find((x) => x.valid)!;
    render(<A2uiPicture ui={c.ui as unknown[]} />);
    expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
  });
});

// P4 보고 성격: 판정 표(cases.json `shapes`)를 모바일과 같이 읽는다.
const shapeTable = JSON.parse(
  readFileSync(join(import.meta.dirname, '../../shared/a2ui/cases.json'), 'utf8'),
) as {
  shapes: {
    items: { name: string; component: Record<string, unknown>; shape: A2uiShape }[];
    runs: { name: string; children: A2uiShape[]; blocks: [A2uiShape, number][] }[];
  };
};

describe('A2uiPicture — report shapes (P4)', () => {
  it.each(shapeTable.shapes.items.map((c) => [c.name, c] as const))('shapeOf %s', (_n, c) => {
    expect(shapeOf(c.component)).toBe(c.shape);
  });

  it.each(shapeTable.shapes.runs.map((r) => [r.name, r] as const))('groupShapes %s', (_n, r) => {
    expect(groupShapes(r.children).map((b) => [b.shape, b.indexes.length])).toEqual(r.blocks);
  });

  it('draws only numbers as big tiles; word values become a list with small badges', () => {
    const { container } = render(<A2uiPicture ui={payload([
      { id: 'root', component: 'Column', children: ['r', 'w', 't1', 't2', 'm', 's1', 's2', 'x'] },
      { id: 'r', component: 'Text', text: '✅ #2677 머지 · 22:31' },
      { id: 'w', component: 'Text', text: '⚠️ rebase 필요' },
      { id: 't1', component: 'Text', text: '☐ 머지 승인 — 카드 위' },
      { id: 't2', component: 'Text', text: '☐ 캡처 확인' },
      { id: 'm', component: 'Stat', label: '올라온 PR', value: '2/3', delta: 'P3 아직' },
      { id: 's1', component: 'Stat', label: 'P1 · 줄 키', value: '#2677', delta: 'CI 10/11', trend: 'up' },
      { id: 's2', component: 'Stat', label: '소유자 할 일', value: '없음' },
      { id: 'x', component: 'Text', text: '원인은 줄 키다' },
    ] as A2uiComponent[])} />);
    // 숫자만 타일.
    const tiles = screen.getByTestId('a2ui-stat-row').querySelectorAll('[data-a2ui="Stat"]');
    expect(tiles).toHaveLength(1);
    expect(tiles[0]!.textContent).toContain('2/3');
    // 글 값은 한 목록, 값은 배지, trend 기호 없음.
    const list = screen.getByTestId('a2ui-status-list');
    expect(list.querySelectorAll('[data-shape="status"]')).toHaveLength(2);
    expect(screen.getAllByTestId('a2ui-status-badge').map((b) => b.textContent)).toEqual(['#2677', '없음']);
    // 배지는 줄의 반을 넘지 않고 긴 값은 말줄임(모바일 Flexible·ellipsis 와 같은 꼴).
    for (const b of screen.getAllByTestId('a2ui-status-badge')) expect(b.className).toMatch(/\bmin-w-0\b.*\bmax-w-\[50%\].*\btruncate\b/);
    expect(list.textContent).not.toContain('▲');
    // 할 일 상자 하나, 번호·동작·이유.
    const todo = screen.getByTestId('a2ui-todo');
    expect(todo.querySelectorAll('[data-shape="todo"]')).toHaveLength(2);
    expect(todo.textContent).toMatch(/할 일|To do/);
    expect(todo.querySelector('[data-shape="todo"]')!.getAttribute('aria-label')).toMatch(/^(할 일|To do), 머지 승인, 카드 위$/);
    // 결과 줄: 기호와 꼬리.
    const results = screen.getByTestId('a2ui-results');
    expect(Array.from(results.querySelectorAll('[data-result]')).map((e) => e.getAttribute('data-result'))).toEqual(['ok', 'warn']);
    expect(screen.getAllByTestId('a2ui-result-glyph').map((g) => g.textContent)).toEqual(['✓', '!']);
    expect(results.textContent).toContain('22:31');
    expect(results.textContent).not.toContain('✅');
    // 쓴 순서 유지: 결과 → 할 일 → 타일 → 목록 → 글.
    const order = Array.from(container.querySelectorAll('[data-testid="a2ui-results"],[data-testid="a2ui-todo"],[data-testid="a2ui-stat-row"],[data-testid="a2ui-status-list"],[data-variant="body"]'))
      .map((e) => e.getAttribute('data-testid') ?? 'text');
    expect(order).toEqual(['a2ui-results', 'a2ui-todo', 'a2ui-stat-row', 'a2ui-status-list', 'text']);
  });

  it('wraps a lone word-value Stat, todo or result root in its block', () => {
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'Stat', label: '상태', value: '검토 중' }] as A2uiComponent[])} />);
    expect(screen.getByTestId('a2ui-status-list')).toBeTruthy();
    expect(screen.queryByTestId('a2ui-stat-row')).toBeNull();
    cleanup();
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'Text', text: '☐ 머지 승인' }] as A2uiComponent[])} />);
    expect(screen.getByTestId('a2ui-todo')).toBeTruthy();
    cleanup();
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'Text', text: '❌ build-ios 실패 · a1b2c3d' }] as A2uiComponent[])} />);
    expect(screen.getByTestId('a2ui-result-glyph').textContent).toBe('✕');
  });
});

describe('v11 picture box size (createSurface width/height)', () => {
  function sized(size: { width?: unknown; height?: unknown }): unknown[] {
    const ui = payload([{ id: 'root', component: 'Text', text: 'Sized.' } as A2uiComponent]);
    (ui[0] as { createSurface: object }).createSurface = { ...(ui[0] as { createSurface: object }).createSurface, ...size };
    return ui;
  }

  it('without a size the picture keeps the v10 box (fit the content, no scroll box)', () => {
    render(<A2uiPicture ui={sized({})} />);
    const box = screen.getByTestId('a2ui-picture');
    expect(box.className).toContain('w-fit');
    expect(box.className).not.toContain('overflow-y-auto');
    expect(box.getAttribute('style')).toBeNull();
  });

  it('width caps at the column and height is a fixed box that scrolls inside', () => {
    render(<A2uiPicture ui={sized({ width: 480, height: 240 })} />);
    const box = screen.getByTestId('a2ui-picture');
    expect(box.style.width).toBe('480px');
    expect(box.style.height).toBe('240px');
    expect(box.className).toContain('max-w-full');
    expect(box.className).toContain('overflow-y-auto');
    expect(box.className).not.toContain('w-fit');
    expect(screen.getByText('Sized.')).toBeTruthy();
  });

  it('height alone keeps the content width', () => {
    render(<A2uiPicture ui={sized({ height: 120 })} />);
    const box = screen.getByTestId('a2ui-picture');
    expect(box.className).toContain('w-fit');
    expect(box.style.height).toBe('120px');
  });

  it('out of range is the rejection box', () => {
    render(<A2uiPicture ui={sized({ width: 1601 })} />);
    expect(screen.queryByTestId('a2ui-picture')).toBeNull();
  });
});

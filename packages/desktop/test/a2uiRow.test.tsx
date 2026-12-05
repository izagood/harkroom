// A2UI v6 Row(designer Row v1) — 데스크톱은 CSS flex-wrap 으로 그린다. jsdom 은 배치를 계산하지 않으므로 클래스·style 을 본다.
import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { A2UI_ROW_MIN_WIDTHS, HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { A2uiPicture } from '../src/components/A2uiPicture';
import { A2uiView } from '../src/components/A2uiView';
import type { PressDeps } from '../src/components/CardUi';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function payload(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}

const MIN = A2UI_ROW_MIN_WIDTHS.desktop;

function row(extra: Partial<A2uiComponent>, kids: A2uiComponent[]): A2uiComponent[] {
  return [{ id: 'root', component: 'Row', children: kids.map((k) => k.id), ...extra }, ...kids];
}
const text = (id: string, over: Partial<A2uiComponent> = {}): A2uiComponent => ({ id, component: 'Text', text: id, ...over });

function draw(components: A2uiComponent[]) {
  const r = render(<A2uiPicture ui={payload(components)} />);
  expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
  return r;
}
const rowEl = (c: HTMLElement) => c.querySelector('[data-a2ui="Row"]') as HTMLElement;
const cells = () => screen.getAllByTestId('a2ui-row-cell');

describe('Row — container', () => {
  it('draws children in order in a wrapping flex row with gap 8, no frame', () => {
    const { container } = draw(row({}, [text('a'), text('b'), text('c')]));
    const r = rowEl(container);
    expect(r.className).toContain('flex');
    expect(r.className).toContain('flex-wrap');
    expect(r.className).toContain('gap-2'); // 8px = A2UI_ROW_GAP
    expect(r.className).not.toMatch(/\bborder\b|\bbg-|\bp-|\bpx-|\bpy-/);
    expect(cells().map((c) => c.textContent)).toEqual(['a', 'b', 'c']);
  });

  it.each([
    [undefined, 'justify-start'],
    ['start', 'justify-start'],
    ['center', 'justify-center'],
    ['end', 'justify-end'],
    ['spaceBetween', 'justify-between'],
    ['spaceAround', 'justify-around'],
    ['spaceEvenly', 'justify-evenly'],
    ['stretch', 'justify-start'],
  ] as const)('justify %s → %s', (justify, cls) => {
    const { container } = draw(row(justify === undefined ? {} : { justify }, [text('a')]));
    expect(rowEl(container).className.split(' ')).toContain(cls);
  });

  it.each([
    [undefined, 'items-stretch'],
    ['start', 'items-start'],
    ['center', 'items-center'],
    ['end', 'items-end'],
    ['stretch', 'items-stretch'],
  ] as const)('align %s → %s', (align, cls) => {
    const { container } = draw(row(align === undefined ? {} : { align }, [text('a')]));
    expect(rowEl(container).className.split(' ')).toContain(cls);
  });

  it('empty children draws nothing (no box)', () => {
    const { container } = render(<A2uiPicture ui={payload([{ id: 'root', component: 'Row', children: [] }])} />);
    expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
    expect(container.innerHTML).toBe('');
  });

  it('an empty nested Row gets no cell (no gap)', () => {
    draw(row({}, [text('a'), { id: 'e', component: 'Row', children: [] }, text('b')]));
    expect(cells().map((c) => c.textContent)).toEqual(['a', 'b']);
  });
});

describe('Row — cells', () => {
  it('unweighted child: flex 0 1 auto, min = kind min, max 100%', () => {
    draw(row({}, [text('a')]));
    const s = cells()[0]!.style;
    expect([s.flexGrow, s.flexShrink, s.flexBasis]).toEqual(['0', '1', 'auto']);
    expect(s.minWidth).toBe(`${MIN.text}px`);
    expect(s.maxWidth).toBe('100%');
  });

  it('weight → flex-grow from the kind min', () => {
    draw(row({}, [text('a', { weight: 2 }), { id: 's', component: 'Stat', label: 'L', value: '12', weight: 1 }, text('c')]));
    const [a, s, c] = cells().map((x) => x.style);
    expect([a!.flexGrow, a!.flexShrink, a!.flexBasis]).toEqual(['2', '1', `${MIN.text}px`]);
    expect([s!.flexGrow, s!.flexBasis]).toEqual(['1', `${MIN.metric}px`]);
    expect(c!.flexGrow).toBe('0');
  });

  it('justify stretch gives unweighted children weight 1 and keeps explicit weights', () => {
    draw(row({ justify: 'stretch' }, [text('a'), text('b', { weight: 3 })]));
    const [a, b] = cells().map((x) => x.style);
    expect([a!.flexGrow, a!.flexBasis]).toEqual(['1', `${MIN.text}px`]);
    expect(b!.flexGrow).toBe('3');
  });

  it('min widths per kind: text 96 · metric 140 · status 160', () => {
    draw(row({}, [
      text('t'),
      { id: 'm', component: 'Stat', label: 'CI', value: '11.4' },
      { id: 's', component: 'Stat', label: 'Deploy', value: 'green' },
    ]));
    expect(cells().map((c) => c.style.minWidth)).toEqual([`${MIN.text}px`, `${MIN.metric}px`, `${MIN.status}px`]);
    expect(cells().map((c) => c.dataset.rowKind)).toEqual(['96', '140', '160']);
  });

  it('Table and Checklist take the whole line, weight ignored', () => {
    draw(row({}, [
      text('a'),
      { id: 'tb', component: 'Table', columns: ['k'], rows: [['v']], weight: 4 },
      { id: 'cl', component: 'Checklist', items: [{ id: 'i1', label: 'one' }] },
    ]));
    const [, tb, cl] = cells();
    for (const c of [tb!, cl!]) {
      expect(c.style.flexBasis).toBe('100%');
      expect(c.style.flexGrow).toBe('0');
      expect(c.dataset.rowKind).toBe('full');
    }
  });

  it('nested Column min = largest child min, full if any child is full', () => {
    draw([
      { id: 'root', component: 'Row', children: ['c1', 'c2'] },
      { id: 'c1', component: 'Column', children: ['x', 'y'] },
      text('x'),
      { id: 'y', component: 'Stat', label: 'S', value: 'ok-ish' },
      { id: 'c2', component: 'Column', children: ['z', 'tb'] },
      text('z'),
      { id: 'tb', component: 'Table', columns: ['k'], rows: [] },
    ]);
    expect(cells().map((c) => c.dataset.rowKind)).toEqual(['160', 'full']);
  });

  it('a metric Stat directly in a Row is not wrapped in StatRow and has no 220 cap', () => {
    const { container } = draw(row({}, [
      { id: 'a', component: 'Stat', label: 'A', value: '1' },
      { id: 'b', component: 'Stat', label: 'B', value: '2' },
    ]));
    expect(screen.queryByTestId('a2ui-stat-row')).toBeNull();
    const tiles = Array.from(container.querySelectorAll('[data-a2ui="Stat"]'));
    expect(tiles).toHaveLength(2);
    for (const t of tiles) {
      expect(t.className).not.toContain('max-w-[220px]');
      expect(t.getAttribute('data-in-row')).toBe('true');
      // 타일 모양은 그대로
      expect(t.className).toContain('border-border-strong');
    }
    expect(cells()).toHaveLength(2);
  });

  it('a Column inside a Row still groups its Stats with the 220 cap', () => {
    draw([
      { id: 'root', component: 'Row', children: ['c'] },
      { id: 'c', component: 'Column', children: ['a', 'b'] },
      { id: 'a', component: 'Stat', label: 'A', value: '1' },
      { id: 'b', component: 'Stat', label: 'B', value: '2' },
    ]);
    const sr = screen.getByTestId('a2ui-stat-row');
    const tiles = Array.from(sr.querySelectorAll('[data-a2ui="Stat"]'));
    expect(tiles).toHaveLength(2);
    expect(tiles[0]!.className).toContain('max-w-[220px]');
  });
});

describe('Row — Column grouping elsewhere is unchanged', () => {
  it('Column with consecutive Stats still groups into one StatRow; a Row child is never merged', () => {
    const { container } = draw([
      { id: 'root', component: 'Column', children: ['a', 'b', 'r', 'c'] },
      { id: 'a', component: 'Stat', label: 'A', value: '1' },
      { id: 'b', component: 'Stat', label: 'B', value: '2' },
      { id: 'r', component: 'Row', children: ['t'] },
      text('t'),
      { id: 'c', component: 'Stat', label: 'C', value: '3' },
    ]);
    const rows = screen.getAllByTestId('a2ui-stat-row');
    expect(rows).toHaveLength(2);
    expect(rows[0]!.querySelectorAll('[data-a2ui="Stat"]')).toHaveLength(2);
    expect(rowEl(container)).toBeTruthy();
    expect(rows[0]!.contains(rowEl(container))).toBe(false);
  });
});

function msg(ui: unknown): MessageRow {
  return {
    id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: '22222222-2222-4222-8222-222222222222', threadRootId: null,
    authorId: 'a1', body: 'hi', kind: 'user', meta: {}, createdAt: '2026-01-01T00:00:00Z', editedAt: null,
    reactions: [], attachments: [], ui,
  } as unknown as MessageRow;
}
function deps(): PressDeps {
  return {
    uiAction: vi.fn(async () => ({})), answerAsk: vi.fn(async () => null), answerAskText: vi.fn(async () => null),
    openMessage: vi.fn(async () => undefined), planStart: vi.fn(async () => undefined),
    grantFromMergeDenial: vi.fn(async () => ({})), approvePermissionOnce: vi.fn(async () => ({})),
    getMergeAccounts: vi.fn(async () => ({ report: { logins: ['x'] } })),
  };
}

describe('Row — card (Buttons)', () => {
  it('Buttons in a Row keep label width (never shrink) and Stats are not grouped', () => {
    render(<A2uiView tier="agent" deps={deps()} message={msg(payload([
      { id: 'root', component: 'Column', children: ['r'] },
      { id: 'r', component: 'Row', children: ['s1', 's2', 'b1', 'b2'], justify: 'end' },
      { id: 's1', component: 'Stat', label: 'A', value: '1' },
      { id: 's2', component: 'Stat', label: 'B', value: '2' },
      { id: 'b1', component: 'Button', label: 'Retry', value: 'retry' },
      { id: 'b2', component: 'Button', label: 'Log', value: 'log', weight: 1 },
    ]))} />);
    expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
    expect(screen.queryByTestId('a2ui-stat-row')).toBeNull();
    const cs = cells();
    expect(cs).toHaveLength(4);
    expect(cs.map((c) => c.dataset.rowKind)).toEqual(['140', '140', 'button', 'button']);
    expect([cs[2]!.style.flexGrow, cs[2]!.style.flexShrink, cs[2]!.style.flexBasis]).toEqual(['0', '0', 'auto']);
    expect(cs[2]!.style.minWidth).toBe('auto');
    expect([cs[3]!.style.flexGrow, cs[3]!.style.flexBasis]).toEqual(['1', '0px']);
    expect(screen.getAllByTestId('card-button')).toHaveLength(2);
  });
});

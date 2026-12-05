// A2UI v7 — Column justify·align, Divider, Card(표준 기본 카탈로그). jsdom 은 배치를 계산하지 않으므로 클래스·구조를 본다.
import { describe, it, expect, afterEach } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { A2uiPicture } from '../src/components/A2uiPicture';
import { rowKindOf } from '../src/components/A2uiRow';

afterEach(cleanup);

function payload(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}
function draw(components: A2uiComponent[]) {
  const r = render(<A2uiPicture ui={payload(components)} />);
  expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
  return r;
}
const text = (id: string): A2uiComponent => ({ id, component: 'Text', text: `t-${id}` });

describe('Column justify·align (v7)', () => {
  it('defaults keep the v6 classes (no justify/items class)', () => {
    const { container } = draw([{ id: 'root', component: 'Column', children: ['a'] }, text('a')]);
    const col = container.querySelector('[data-a2ui="Column"]') as HTMLElement;
    expect(col.className).not.toMatch(/justify-|items-/);
  });
  it('maps the standard values to flex classes', () => {
    const { container } = draw([
      { id: 'root', component: 'Column', justify: 'spaceBetween', align: 'center', children: ['a'] },
      text('a'),
    ]);
    const col = container.querySelector('[data-a2ui="Column"]') as HTMLElement;
    expect(col.className).toContain('justify-between');
    expect(col.className).toContain('items-center');
  });
});

describe('Divider (v7)', () => {
  it('horizontal by default, vertical on axis', () => {
    const { container } = draw([
      { id: 'root', component: 'Column', children: ['a', 'd', 'r'] },
      text('a'),
      { id: 'd', component: 'Divider' },
      { id: 'r', component: 'Row', children: ['x', 'v', 'y'] },
      text('x'),
      { id: 'v', component: 'Divider', axis: 'vertical' },
      text('y'),
    ]);
    expect(container.querySelector('[data-a2ui="Divider"][data-axis="horizontal"]')).not.toBeNull();
    expect(container.querySelector('[data-a2ui="Divider"][data-axis="vertical"]')).not.toBeNull();
  });
  it('takes almost no room when Row breaks lines', () => {
    expect(rowKindOf({ component: 'Divider' }, () => undefined, () => 'text')).toEqual({ full: false, min: 1, button: false });
  });
});

describe('Card (v7)', () => {
  it('is a plain bordered box around its one child — no header, badge or buttons', () => {
    const { container } = draw([{ id: 'root', component: 'Card', child: 'a' }, text('a')]);
    const card = container.querySelector('[data-a2ui="Card"]') as HTMLElement;
    expect(card).not.toBeNull();
    expect(card.textContent).toBe('t-a');
    expect(card.querySelector('button')).toBeNull();
    expect(card.className).toContain('border');
  });
  it('a status Stat inside a Card gets its own box (like a Row cell)', () => {
    const { container } = draw([
      { id: 'root', component: 'Card', child: 's' },
      { id: 's', component: 'Stat', label: 'state', value: 'waiting on review' },
    ]);
    expect(container.querySelector('[data-a2ui="Card"] [data-testid="a2ui-status-list"]')).not.toBeNull();
  });
  it('Row min width follows the Card child', () => {
    const lookup = (id: string) => (id === 't' ? { component: 'Table' } : undefined);
    expect(rowKindOf({ component: 'Card', child: 't' }, lookup, () => 'text')).toEqual({ full: true });
  });
});

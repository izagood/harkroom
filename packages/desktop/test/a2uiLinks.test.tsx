// 카탈로그 v4 링크 — 누르면 어디로 가는가, 무엇을 거절하는가.
import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';

const openMessage = vi.fn(async (_id: string) => {});
const openThread = vi.fn(async () => {});
vi.mock('../src/state/controller', () => ({ getController: () => ({ openMessage, openThread }) }));

import { A2uiPicture } from '../src/components/A2uiPicture';
import { setExternalOpener } from '../src/lib/openExternal';

const MID = 'abcdef12-2222-4333-8444-555555555555';

function payload(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  setExternalOpener(null);
});

describe('A2uiPicture — v4 links', () => {
  it('Text spans: https link opens externally and shows the host next to it', () => {
    const open = vi.fn(async () => {});
    setExternalOpener({ open });
    render(
      <A2uiPicture
        ui={payload([
          { id: 'root', component: 'Text', spans: [{ text: 'see ' }, { text: 'the doc', href: 'https://Docs.Example.com/x?y=1' }] },
        ])}
      />,
    );
    const a = screen.getByText('the doc');
    expect(a.tagName).toBe('A');
    expect(a.getAttribute('data-a2ui-link')).toBe('https');
    expect(screen.getByTestId('a2ui-link-host').textContent).toContain('(docs.example.com)');
    // host 는 방향 격리 — 같은 문단의 방향 글자가 host 표시를 뒤집지 못하게(security #1 겹 방어).
    expect(screen.getByTestId('a2ui-link-host').querySelector('bdi[dir="ltr"]')?.textContent).toBe('(docs.example.com)');
    fireEvent.click(a);
    expect(open).toHaveBeenCalledWith('https://Docs.Example.com/x?y=1');
    expect(openMessage).not.toHaveBeenCalled();
  });

  it('Table link cell: harkroom://message opens inside the app, no host line', () => {
    const open = vi.fn(async () => {});
    setExternalOpener({ open });
    render(
      <A2uiPicture
        ui={payload([{ id: 'root', component: 'Table', columns: ['PR', 'post'], rows: [['#1', { text: 'report', href: `harkroom://message/${MID}` }]] }])}
      />,
    );
    fireEvent.click(screen.getByText('report'));
    expect(openMessage).toHaveBeenCalledWith(MID);
    expect(open).not.toHaveBeenCalled();
    expect(screen.queryByTestId('a2ui-link-host')).toBeNull();
  });

  it('Table link cell: https host goes on the next line, no parentheses (body spans keep it inline)', () => {
    setExternalOpener({ open: vi.fn(async () => {}) });
    render(
      <A2uiPicture
        ui={payload([{ id: 'root', component: 'Table', columns: ['PR'], rows: [[{ text: '#101', href: 'https://github.example.com/o/r/pull/101' }]] }])}
      />,
    );
    const host = screen.getByTestId('a2ui-link-host');
    expect(host.textContent).toBe('github.example.com');
    expect(host.className).toContain('block');
    expect(host.querySelector('bdi[dir="ltr"]')?.textContent).toBe('github.example.com');
  });

  it.each(['javascript:alert(1)', 'http://example.com/x', 'https://good.example.com@evil.example.net/', `harkroom://channel/${MID}`])(
    'bad target %s rejects the whole picture — nothing to click',
    (href) => {
      const { container } = render(<A2uiPicture ui={payload([{ id: 'root', component: 'Text', spans: [{ text: 'click', href }] }])} />);
      expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
      expect(container.querySelector('a')).toBeNull();
    },
  );
});

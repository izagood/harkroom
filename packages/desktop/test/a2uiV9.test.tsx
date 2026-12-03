// A2UI v9 렌더러(R1d) — List·Tabs·Modal·Icon·Video·AudioPlayer. 미디어는 누르기 전에 받지 않는다.
import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import { A2UI_ICON_NAMES, HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { A2uiPicture } from '../src/components/A2uiPicture';
import { A2UI_ICON_DRAWN, A2uiIcon } from '../src/components/A2uiV9';
import { setController, type Controller } from '../src/state/controller';

const VID = '3f2a9c1e-5b7d-4e8f-a1b2-c3d4e5f60718';
const PID = '4f2a9c1e-5b7d-4e8f-a1b2-c3d4e5f60719';

function payload(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}

let fetchAttachment: ReturnType<typeof vi.fn>;
beforeEach(() => {
  fetchAttachment = vi.fn(async () => new Blob([new Uint8Array([1, 2, 3])], { type: 'video/mp4' }));
  setController({ fetchAttachment } as unknown as Controller);
  let n = 0;
  globalThis.URL.createObjectURL = vi.fn(() => `blob:test/${++n}`);
  globalThis.URL.revokeObjectURL = vi.fn();
});
afterEach(cleanup);

describe('List (v9)', () => {
  it('vertical by default, horizontal scrolls sideways without wrapping', () => {
    render(
      <A2uiPicture
        ui={payload([
          { id: 'root', component: 'Column', children: ['v', 'h'] },
          { id: 'v', component: 'List', children: ['a', 'b'] },
          { id: 'h', component: 'List', direction: 'horizontal', children: ['c', 'd'] },
          { id: 'a', component: 'Text', text: 'A' },
          { id: 'b', component: 'Text', text: 'B' },
          { id: 'c', component: 'Text', text: 'C' },
          { id: 'd', component: 'Text', text: 'D' },
        ])}
      />,
    );
    const lists = document.querySelectorAll('[data-a2ui="List"]');
    expect(lists).toHaveLength(2);
    expect(lists[0]!.getAttribute('data-direction')).toBe('vertical');
    expect(lists[0]!.textContent).toBe('AB');
    expect(lists[1]!.className).toContain('flex-nowrap');
    expect(lists[1]!.className).toContain('overflow-x-auto');
    expect(screen.getAllByRole('listitem')).toHaveLength(4);
  });
});

describe('Tabs (v9)', () => {
  it('shows the first tab only and switches locally', () => {
    render(
      <A2uiPicture
        ui={payload([
          { id: 'root', component: 'Tabs', tabs: [{ title: 'One', child: 'a' }, { title: 'Two', child: 'b' }] },
          { id: 'a', component: 'Text', text: 'first' },
          { id: 'b', component: 'Text', text: 'second' },
        ])}
      />,
    );
    expect(screen.getByTestId('a2ui-tabpanel').textContent).toBe('first');
    expect(screen.getByTestId('a2ui-tab-0').getAttribute('aria-selected')).toBe('true');
    fireEvent.click(screen.getByTestId('a2ui-tab-1'));
    expect(screen.getByTestId('a2ui-tabpanel').textContent).toBe('second');
    fireEvent.keyDown(screen.getByTestId('a2ui-tab-1'), { key: 'ArrowRight' });
    expect(screen.getByTestId('a2ui-tabpanel').textContent).toBe('first');
  });
});

describe('Modal (v9)', () => {
  it('draws the trigger in place; content only after opening, in an in-app window naming the sender', () => {
    render(
      <A2uiPicture
        message={{ authorId: 'agent-1234567890' }}
        ui={payload([
          { id: 'root', component: 'Modal', trigger: 't', content: 'c' },
          { id: 't', component: 'Text', text: 'Details' },
          { id: 'c', component: 'Text', text: 'inside' },
        ])}
      />,
    );
    expect(screen.getByTestId('a2ui-modal-trigger').textContent).toBe('Details');
    expect(screen.queryByText('inside')).toBeNull();
    fireEvent.click(screen.getByTestId('a2ui-modal-trigger'));
    expect(screen.getByRole('dialog')).toBeTruthy();
    expect(screen.getByText('inside')).toBeTruthy();
    // 계정 목록에 없으면 id 앞 8자 — 늘 누가 띄운 창인지 머리에 적힌다.
    expect(screen.getByTestId('a2ui-modal-from').textContent).toContain('agent-12');
    fireEvent.click(screen.getByTestId('a2ui-modal-close'));
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});

describe('Icon (v9)', () => {
  it('every standard name has an app-drawn glyph', () => {
    expect([...A2UI_ICON_DRAWN].sort()).toEqual([...A2UI_ICON_NAMES].sort());
  });

  it('draws a standard name with the app glyph and an svgPath inline with no fetch', () => {
    render(
      <A2uiPicture
        ui={payload([
          { id: 'root', component: 'Row', children: ['i', 'p'] },
          { id: 'i', component: 'Icon', name: 'search' },
          { id: 'p', component: 'Icon', name: { svgPath: 'M4 4h16v16H4z' } },
        ])}
      />,
    );
    expect(document.querySelector('[data-icon="search"]')).toBeTruthy();
    expect(document.querySelector('[data-icon="svgPath"] path')?.getAttribute('d')).toBe('M4 4h16v16H4z');
    expect(fetchAttachment).not.toHaveBeenCalled();
  });

  it('refuses to draw an svgPath that slipped past the checks (defence in depth)', () => {
    const { container } = render(<A2uiIcon name={{ svgPath: 'url(https://x.test/a)' }} />);
    expect(container.innerHTML).toBe('');
  });
});

describe('Video·AudioPlayer (v9)', () => {
  it('Video fetches nothing but the poster until pressed, then the video through the attachment route', async () => {
    render(
      <A2uiPicture
        ui={payload([{ id: 'root', component: 'Video', attachmentId: VID, posterAttachmentId: PID, description: 'Demo run' }])}
      />,
    );
    await waitFor(() => expect(fetchAttachment).toHaveBeenCalledTimes(1));
    expect(fetchAttachment.mock.calls[0]![0]).toBe(PID);
    expect(document.querySelector('video')).toBeNull();
    fireEvent.click(screen.getByTestId('a2ui-media-play'));
    await waitFor(() => expect(document.querySelector('video')).toBeTruthy());
    expect(fetchAttachment.mock.calls.map((c) => c[0])).toContain(VID);
    const v = document.querySelector('video')!;
    expect(v.hasAttribute('autoplay')).toBe(false);
    expect(v.getAttribute('src')).toMatch(/^blob:/);
    expect(v.getAttribute('aria-label')).toBe('Demo run');
  });

  it('AudioPlayer fetches only after pressing play', async () => {
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'AudioPlayer', attachmentId: VID, description: 'Standup recap' }])} />);
    expect(screen.getByText('Standup recap')).toBeTruthy();
    expect(fetchAttachment).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('a2ui-media-play'));
    await waitFor(() => expect(document.querySelector('audio')).toBeTruthy());
    expect(fetchAttachment.mock.calls[0]![0]).toBe(VID);
    expect(document.querySelector('audio')!.hasAttribute('autoplay')).toBe(false);
  });

  it('a failed fetch shows a muted line instead of a broken player', async () => {
    fetchAttachment.mockRejectedValue(new Error('nope'));
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'AudioPlayer', attachmentId: VID }])} />);
    fireEvent.click(screen.getByTestId('a2ui-media-play'));
    await waitFor(() => expect(screen.getByTestId('a2ui-media-failed')).toBeTruthy());
  });
});

// A2UI v9 렌더러(R1d) — List·Tabs·Modal·Icon·Video·AudioPlayer. 미디어는 누르기 전에 받지 않는다.
import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import { A2UI_ICON_NAMES, HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import type { MessageRow } from '@harkroom/shared';
import { A2uiPicture } from '../src/components/A2uiPicture';
import { A2uiView } from '../src/components/A2uiView';
import type { PressDeps } from '../src/components/CardUi';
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
    expect(screen.getByTestId('a2ui-modal-trigger').textContent).toBe('Details⧉');
    expect(screen.queryByText('inside')).toBeNull();
    fireEvent.click(screen.getByTestId('a2ui-modal-trigger'));
    expect(screen.getByRole('dialog')).toBeTruthy();
    expect(screen.getByText('inside')).toBeTruthy();
    // 계정 목록에 없으면 id 조각 대신 「에이전트가 보낸 창」(designer n6).
    expect(screen.getByTestId('a2ui-modal-from').textContent).toBe('Window from an agent');
    expect(screen.getByTestId('a2ui-modal-from').textContent).not.toContain('agent-12');
    fireEvent.click(screen.getByTestId('a2ui-modal-close'));
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});

function agentMsg(components: A2uiComponent[]): MessageRow {
  return {
    id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: '22222222-2222-4222-8222-222222222222', threadRootId: null,
    authorId: 'a1', body: 'hi', kind: 'user', meta: {}, createdAt: '2026-01-01T00:00:00Z', editedAt: null,
    reactions: [], attachments: [], ui: payload(components),
  } as unknown as MessageRow;
}

function pressDeps(): PressDeps {
  return {
    uiAction: vi.fn(async () => ({})), answerAsk: vi.fn(async () => null), answerAskText: vi.fn(async () => null),
    openMessage: vi.fn(async () => undefined), planStart: vi.fn(async () => undefined),
    grantFromMergeDenial: vi.fn(async () => ({})), approvePermissionOnce: vi.fn(async () => ({})),
    getMergeAccounts: vi.fn(async () => ({ report: { logins: ['x'] } })),
  };
}

describe('Modal trigger — 열기만 한다(designer #2794 1·2번)', () => {
  it('a Button trigger only opens: label borrowed, no <button> inside, no press sent, no "sends to agent" caption', () => {
    const d = pressDeps();
    render(
      <A2uiView
        tier="agent"
        deps={d}
        message={agentMsg([
          { id: 'root', component: 'Modal', trigger: 'b', content: 'c' },
          { id: 'b', component: 'Button', label: 'Open details', value: 'open' },
          { id: 'c', component: 'Text', text: 'inside' },
        ])}
      />,
    );
    const trig = screen.getByTestId('a2ui-modal-trigger');
    expect(trig.querySelector('button')).toBeNull();
    expect(screen.queryByTestId('card-button')).toBeNull();
    expect(screen.getByTestId('a2ui-modal-open-button').textContent).toContain('Open details');
    expect(screen.queryByTestId('card-caption')).toBeNull();
    fireEvent.click(screen.getByTestId('a2ui-modal-open-button'));
    expect(screen.getByText('inside')).toBeTruthy();
    expect(d.uiAction).not.toHaveBeenCalled();
    // 닫고 다시 열 수 있다 — 접히지 않는다.
    fireEvent.click(screen.getByTestId('a2ui-modal-close'));
    fireEvent.click(screen.getByTestId('a2ui-modal-trigger'));
    expect(screen.getByText('inside')).toBeTruthy();
    expect(d.uiAction).not.toHaveBeenCalled();
  });

  it('a ChoicePicker trigger is the same open control; a real Button elsewhere still presses and keeps its caption', async () => {
    const d = pressDeps();
    render(
      <A2uiView
        tier="agent"
        deps={d}
        message={agentMsg([
          { id: 'root', component: 'Column', children: ['m', 'go'] },
          { id: 'm', component: 'Modal', trigger: 'p', content: 'c' },
          { id: 'p', component: 'ChoicePicker', label: 'Pick in window', options: [{ label: 'A', value: 'a' }, { label: 'B', value: 'b' }] },
          { id: 'c', component: 'Text', text: 'inside' },
          { id: 'go', component: 'Button', label: 'Go', value: 'go' },
        ])}
      />,
    );
    expect(screen.queryByTestId('card-choice')).toBeNull();
    expect(screen.getByTestId('a2ui-modal-open-button').textContent).toContain('Pick in window');
    expect(screen.getByTestId('card-caption')).toBeTruthy();
    fireEvent.click(screen.getByTestId('card-button'));
    await waitFor(() => expect(d.uiAction).toHaveBeenCalledTimes(1));
    // 다른 버튼 누름으로 카드가 접혀도 trigger 는 남아 다시 열 수 있다.
    await waitFor(() => expect(screen.queryByTestId('card-button')).toBeNull());
    expect(screen.getByTestId('a2ui-modal-trigger')).toBeTruthy();
  });

  it('a text trigger carries an open mark; a button-like trigger does not double it', () => {
    render(
      <A2uiPicture
        ui={payload([
          { id: 'root', component: 'Modal', trigger: 't', content: 'c' },
          { id: 't', component: 'Text', text: 'Details' },
          { id: 'c', component: 'Text', text: 'inside' },
        ])}
      />,
    );
    const trig = screen.getByTestId('a2ui-modal-trigger');
    expect(trig.querySelectorAll('[data-testid="a2ui-modal-open-mark"]').length).toBe(1);
    expect(trig.className).toContain('hover:bg-surface-hover');
  });

  it('a Modal nested in a trigger: only its trigger counts — a real Button in its content still presses and keeps the caption (security n1)', async () => {
    const d = pressDeps();
    render(
      <A2uiView
        tier="agent"
        deps={d}
        message={agentMsg([
          { id: 'root', component: 'Modal', trigger: 'inner', content: 'c' },
          { id: 'inner', component: 'Modal', trigger: 't', content: 'ic' },
          { id: 't', component: 'Text', text: 'Details' },
          { id: 'ic', component: 'Button', label: 'Approve', value: 'ok' },
          { id: 'c', component: 'Text', text: 'outer' },
        ])}
      />,
    );
    // 안쪽 창 content 의 진짜 버튼이 있으니 「보냄」 캡션이 남는다.
    expect(screen.getByTestId('card-caption')).toBeTruthy();
    const triggers = screen.getAllByTestId('a2ui-modal-trigger');
    fireEvent.click(triggers[triggers.length - 1]!);
    fireEvent.click(screen.getByTestId('card-button'));
    await waitFor(() => expect(d.uiAction).toHaveBeenCalledTimes(1));
  });

  it('a Column trigger holding a Button carries one open mark, not two (designer n8)', () => {
    render(
      <A2uiView
        tier="agent"
        deps={pressDeps()}
        message={agentMsg([
          { id: 'root', component: 'Modal', trigger: 'col', content: 'c' },
          { id: 'col', component: 'Column', children: ['h', 'b'] },
          { id: 'h', component: 'Text', text: 'Plan' },
          { id: 'b', component: 'Button', label: 'View', value: 'v' },
          { id: 'c', component: 'Text', text: 'inside' },
        ])}
      />,
    );
    const trig = screen.getByTestId('a2ui-modal-trigger');
    expect(trig.getAttribute('data-button-like')).toBe('true');
    expect(trig.querySelectorAll('[data-testid="a2ui-modal-open-mark"]').length).toBe(1);
  });

  it('an unlabeled ChoicePicker trigger reads 「열기」/Open, not its first option (designer n9)', () => {
    render(
      <A2uiView
        tier="agent"
        deps={pressDeps()}
        message={agentMsg([
          { id: 'root', component: 'Modal', trigger: 'p', content: 'c' },
          { id: 'p', component: 'ChoicePicker', options: [{ label: 'A', value: 'a' }, { label: 'B', value: 'b' }] },
          { id: 'c', component: 'Text', text: 'inside' },
        ])}
      />,
    );
    const label = screen.getByTestId('a2ui-modal-open-button').textContent ?? '';
    expect(label).toMatch(/열기|Open/);
    expect(label).not.toContain('A');
  });
});

describe('Tabs keys (v9, designer n5)', () => {
  it('Home/End jump; tabs control the panel', () => {
    render(
      <A2uiPicture
        ui={payload([
          { id: 'root', component: 'Tabs', tabs: [{ title: 'One', child: 'a' }, { title: 'Two', child: 'b' }, { title: 'Three', child: 'c' }] },
          { id: 'a', component: 'Text', text: 'first' },
          { id: 'b', component: 'Text', text: 'second' },
          { id: 'c', component: 'Text', text: 'third' },
        ])}
      />,
    );
    fireEvent.keyDown(screen.getByTestId('a2ui-tab-0'), { key: 'End' });
    expect(screen.getByTestId('a2ui-tabpanel').textContent).toBe('third');
    fireEvent.keyDown(screen.getByTestId('a2ui-tab-2'), { key: 'Home' });
    expect(screen.getByTestId('a2ui-tabpanel').textContent).toBe('first');
    const panel = screen.getByTestId('a2ui-tabpanel');
    expect(screen.getByTestId('a2ui-tab-1').getAttribute('aria-controls')).toBe(panel.id);
    expect(panel.getAttribute('aria-labelledby')).toBe(screen.getByTestId('a2ui-tab-0').id);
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
    expect(document.querySelector('[data-icon="search"]')?.getAttribute('aria-hidden')).toBe('true');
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

  it('shows a spinner in the play circle while fetching (designer n3)', async () => {
    fetchAttachment.mockImplementation(() => new Promise(() => {}));
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'Video', attachmentId: VID }])} />);
    expect(screen.queryByTestId('a2ui-media-spin')).toBeNull();
    fireEvent.click(screen.getByTestId('a2ui-media-play'));
    await waitFor(() => expect(screen.getByTestId('a2ui-media-spin')).toBeTruthy());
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

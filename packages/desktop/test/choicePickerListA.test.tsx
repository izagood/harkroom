import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, act } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { A2uiView } from '../src/components/A2uiView';
import type { PressDeps } from '../src/components/CardUi';
import { hideMyPressLinesUnderCards, myPressOf } from '../src/lib/cardPressLine';
import { systemRecordIcon } from '../src/lib/systemLine';
import { useActiveStore } from '../src/state/communities';

/** 선택지 A안(목록형 라디오 줄) — ① 에이전트 그림 카드의 머리·목록·꼬리·접힘, 누름 줄 감추기. 모바일과 같은 판정. */

const CH = '22222222-2222-4222-8222-222222222222';
const CARD = '11111111-1111-4111-8111-111111111111';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useActiveStore.setState({ messages: {}, me: null });
});

const ui = [
  { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
  {
    version: '1.0',
    updateComponents: {
      surfaceId: 's1',
      components: [
        { id: 'root', component: 'Column', children: ['q', 'p'] },
        { id: 'q', component: 'Text', text: 'Which?' },
        { id: 'p', component: 'ChoicePicker', options: [{ label: 'Red', value: 'r' }, { label: 'Blue', value: 'b' }] },
      ] as A2uiComponent[],
    },
  },
];

function row(over: Partial<MessageRow>): MessageRow {
  return {
    id: CARD, seq: 1, channelId: CH, threadRootId: null, authorId: 'bot', body: 'hi', kind: 'user', meta: {},
    createdAt: '2026-01-01T00:00:00Z', editedAt: null, reactions: [], attachments: [], ...over,
  } as MessageRow;
}

const card = row({ ui } as Partial<MessageRow>);
const pressLine = (by: string, over: Record<string, unknown> = {}) => row({
  id: `line-${by}`, seq: 2, threadRootId: CARD, authorId: by, kind: 'system', body: '「Red」', createdAt: '2026-01-01T00:05:00Z',
  meta: { uiAction: { messageId: CARD, componentId: 'p', label: 'Red', value: 'r', uiRev: 0, ...over } },
});

function deps(): PressDeps {
  return { uiAction: vi.fn(async () => ({})) } as unknown as PressDeps;
}

describe('선택지 A안 — ① 그림', () => {
  it('#1·#4: 머리 없이 목록 한 덩이, 선택지 아래 꼬리 한 줄', () => {
    render(<A2uiView tier="agent" message={card} deps={deps()} />);
    expect(screen.queryByTestId('card-head')).toBeNull();
    expect(screen.queryByTestId('card-choice-hint')).toBeNull();
    expect(screen.getByTestId('card-choice-list').querySelectorAll('[data-testid="card-choice"]')).toHaveLength(2);
    const cap = screen.getByTestId('card-caption');
    expect(cap.textContent).toMatch(/opens no permission|권한은 열리지 않음/);
    // 꼬리는 목록 뒤에 온다.
    expect(screen.getByTestId('card-choice-list').compareDocumentPosition(cap) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('#5: 같은 스레드에 내가 누른 줄이 있으면 접는다 — 남이 누른 줄로는 접지 않는다', () => {
    useActiveStore.setState({ me: { id: 'me' } as never, messages: { [CH]: [card, pressLine('other')] } });
    const { unmount } = render(<A2uiView tier="agent" message={card} deps={deps()} />);
    expect(screen.getByTestId('card-choice-list')).toBeTruthy();
    expect(screen.queryByTestId('card-status')).toBeNull();
    unmount();
    useActiveStore.setState({ messages: { [CH]: [card, pressLine('other'), pressLine('me')] } });
    render(<A2uiView tier="agent" message={card} deps={deps()} />);
    expect(screen.queryByTestId('card-choice-list')).toBeNull();
    expect(screen.queryByTestId('card-caption')).toBeNull();
    expect(screen.getByTestId('card-status').textContent).toContain('✓Red');
  });

  it('#3: 누름이 실패하면 목록을 남기고 꼬리에 한 줄', async () => {
    const d = { uiAction: vi.fn(async () => { throw new Error('net'); }) } as unknown as PressDeps;
    render(<A2uiView tier="agent" message={card} deps={d} />);
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-choice')[1]!); });
    expect(screen.getByTestId('card-choice-list')).toBeTruthy();
    expect(screen.getByTestId('card-press-error')).toBeTruthy();
    expect(screen.queryByTestId('card-status')).toBeNull();
  });

  it('누른 것을 서버에 보낸 뒤 ✓ 줄로 접는다', async () => {
    const d = deps();
    render(<A2uiView tier="agent" message={card} deps={d} />);
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-choice')[1]!); });
    expect(d.uiAction).toHaveBeenCalledWith(CARD, { componentId: 'p', value: 'b', uiRev: 0 });
    expect(screen.queryByTestId('card-choice-list')).toBeNull();
    expect(screen.getByTestId('card-status').textContent).toContain('✓Blue');
  });
});

describe('누름 줄(선택지 A안 #6)', () => {
  it('myPressOf — 이 카드·이 판·나만', () => {
    expect(myPressOf([pressLine('me')], card, 'me')?.label).toBe('Red');
    expect(myPressOf([pressLine('other')], card, 'me')).toBeNull();
    expect(myPressOf([pressLine('me', { messageId: 'x' })], card, 'me')).toBeNull();
    expect(myPressOf([pressLine('me', { uiRev: 5 })], card, 'me')).toBeNull();
    expect(myPressOf([pressLine('me')], card, null)).toBeNull();
  });

  it('카드가 목록에 있으면 내 누름 줄만 감추고, 아이콘은 ✓', () => {
    const far = pressLine('me', { messageId: 'far' });
    const rows = [card, pressLine('me'), pressLine('other'), { ...far, id: 'line-far' }];
    expect(hideMyPressLinesUnderCards(rows, 'me').map((m) => m.id)).toEqual([CARD, 'line-other', 'line-far']);
    expect(hideMyPressLinesUnderCards(rows, null)).toBe(rows);
    expect(systemRecordIcon(pressLine('me'))).toBe('✓');
  });
});

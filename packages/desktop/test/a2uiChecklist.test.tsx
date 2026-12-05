// 카탈로그 v5 Checklist — 읽기 전용 판정, 낙관 체크, 거절 되돌림, 실시간 이벤트, 모르는 체크한 사람.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor, act } from '@testing-library/react';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import type { MessageRow } from '@harkroom/shared';
import { A2uiPicture } from '../src/components/A2uiPicture';
import type { ChecklistDeps } from '../src/components/A2uiChecklist';
import { useActiveStore } from '../src/state/communities';
import { Controller } from '../src/state/controller';
import { ApiError } from '../src/lib/api';
import { checkedAtLabel } from '../src/lib/uiChecklist';
import { systemLineShape, systemRecordIcon } from '../src/lib/systemLine';
import { acc, fakeApi, msg } from './helpers/fakeApi';

const checklist = {
  id: 'root',
  component: 'Checklist',
  title: '배포 전',
  items: [
    { id: 'a', label: '마이그레이션 확인' },
    { id: 'b', label: 'Averyveryveryverylongunbrokenlabelthatmustwrapinsidethecard' },
  ],
} as unknown as A2uiComponent;

const ui = [
  { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
  { version: '1.0', updateComponents: { surfaceId: 's1', components: [checklist] } },
];

const base = (uiState?: unknown): MessageRow =>
  ({ ...msg('m1', 'c1', 1, '체크리스트', 'agent1'), ui, ...(uiState === undefined ? {} : { uiState }) }) as MessageRow;

function deps(impl: ChecklistDeps['uiCheck']): ChecklistDeps & { uiCheck: ReturnType<typeof vi.fn>; apply: ReturnType<typeof vi.fn> } {
  return { uiCheck: vi.fn(impl), apply: vi.fn() } as never;
}

/** 스토어의 글을 구독해 그린다 — 이벤트가 화면까지 닿는지 본다. */
function FromStore({ d }: { d?: ChecklistDeps }) {
  const m = useActiveStore((s) => s.messages['c1']?.[0]);
  return m ? <A2uiPicture ui={m.ui} message={m} checklistDeps={d} /> : null;
}

beforeEach(() => {
  useActiveStore.getState().reset();
  useActiveStore.getState().set({
    me: acc('u1', 'me'),
    accounts: { u1: { ...acc('u1', 'me'), displayName: 'Me Person' }, u2: { ...acc('u2', 'kim'), displayName: '김하나' } },
    activeChannelId: 'c1',
  });
});
afterEach(() => cleanup());

describe('Checklist (A2UI v5)', () => {
  it('is read-only when the message has no uiState (old server / switch off)', () => {
    const d = deps(async () => ({ componentId: 'root', itemId: 'a', checked: true, actorId: 'u1', updatedAt: new Date().toISOString() }));
    render(<A2uiPicture ui={ui} message={base()} checklistDeps={d} />);
    const row = screen.getByTestId('checklist-item-a');
    expect(row.getAttribute('role')).toBe('checkbox');
    expect(row.getAttribute('aria-disabled')).toBe('true');
    fireEvent.click(row);
    fireEvent.keyDown(row, { key: ' ' });
    expect(d.uiCheck).not.toHaveBeenCalled();
    expect(row.getAttribute('aria-checked')).toBe('false');
    expect(screen.getByTestId('checklist-readonly')).toBeTruthy();
    expect(screen.getByText('배포 전')).toBeTruthy();
    expect(screen.getByTestId('checklist-progress').textContent).toBe('0/2');
  });

  it('click posts ui-check and checks optimistically (uiState present, even empty)', async () => {
    let resolve!: (v: Awaited<ReturnType<ChecklistDeps['uiCheck']>>) => void;
    const d = deps(() => new Promise((r) => { resolve = r; }));
    render(<A2uiPicture ui={ui} message={base({})} checklistDeps={d} />);
    expect(screen.queryByTestId('checklist-readonly')).toBeNull();
    const row = screen.getByTestId('checklist-item-a');
    fireEvent.click(row);
    expect(d.uiCheck).toHaveBeenCalledWith('m1', { componentId: 'root', itemId: 'a', checked: true });
    expect(row.getAttribute('aria-checked')).toBe('true');
    expect(row.getAttribute('data-pending')).toBe('true');
    expect(screen.getByTestId('checklist-progress').textContent).toBe('1/2');
    const at = new Date().toISOString();
    await act(async () => resolve({ componentId: 'root', itemId: 'a', checked: true, actorId: 'u1', updatedAt: at }));
    expect(row.getAttribute('data-pending')).toBeNull();
    expect(row.getAttribute('aria-checked')).toBe('true');
    expect(screen.getByTestId('checklist-meta-a').textContent).toContain('Me Person');
    expect(d.apply).toHaveBeenCalledWith({ messageId: 'm1', componentId: 'root', itemId: 'a', checked: true, actorId: 'u1', updatedAt: at });
  });

  it('keyboard Space/Enter toggles', () => {
    const d = deps(() => new Promise(() => {}));
    render(<A2uiPicture ui={ui} message={base({})} checklistDeps={d} />);
    fireEvent.keyDown(screen.getByTestId('checklist-item-b'), { key: 'Enter' });
    expect(d.uiCheck).toHaveBeenCalledWith('m1', { componentId: 'root', itemId: 'b', checked: true });
  });

  it('403 reverts and says it cannot be checked', async () => {
    const d = deps(async () => { throw new ApiError(403, 'forbidden', 'no'); });
    render(<A2uiPicture ui={ui} message={base({})} checklistDeps={d} />);
    const row = screen.getByTestId('checklist-item-a');
    fireEvent.click(row);
    await waitFor(() => expect(screen.getByTestId('checklist-problem')).toBeTruthy());
    expect(row.getAttribute('aria-checked')).toBe('false');
    expect(screen.getByTestId('checklist-problem').textContent).toContain('can’t check');
  });

  it('404 reverts and turns the checklist read-only from then on', async () => {
    const d = deps(async () => { throw new ApiError(404, 'not_found', 'no'); });
    render(<A2uiPicture ui={ui} message={base({})} checklistDeps={d} />);
    fireEvent.click(screen.getByTestId('checklist-item-a'));
    await waitFor(() => expect(screen.getByTestId('checklist-readonly')).toBeTruthy());
    expect(screen.getByTestId('checklist-item-a').getAttribute('aria-checked')).toBe('false');
    fireEvent.click(screen.getByTestId('checklist-item-a'));
    expect(d.uiCheck).toHaveBeenCalledTimes(1);
  });

  it('message.ui_state event applies to the stored message and the picture', () => {
    useActiveStore.getState().upsertMessages('c1', [base({})]);
    render(<FromStore />);
    const c = new Controller(fakeApi());
    const now = new Date().toISOString();
    act(() => {
      (c as unknown as { handleEvent: (e: unknown) => void }).handleEvent({
        type: 'message.ui_state', messageId: 'm1', componentId: 'root', itemId: 'b', checked: true, actorId: 'u2', updatedAt: now,
      });
    });
    expect((useActiveStore.getState().messages['c1']![0] as { uiState?: unknown }).uiState).toEqual({
      root: { b: { checked: true, actorId: 'u2', updatedAt: now } },
    });
    expect(screen.getByTestId('checklist-item-b').getAttribute('aria-checked')).toBe('true');
    expect(screen.getByTestId('checklist-meta-b').textContent).toContain('김하나');
  });

  it('event is ignored for messages without uiState (feature off stays read-only)', () => {
    useActiveStore.getState().upsertMessages('c1', [base()]);
    const c = new Controller(fakeApi());
    (c as unknown as { handleEvent: (e: unknown) => void }).handleEvent({
      type: 'message.ui_state', messageId: 'm1', componentId: 'root', itemId: 'b', checked: true, actorId: 'u2', updatedAt: new Date().toISOString(),
    });
    expect('uiState' in useActiveStore.getState().messages['c1']![0]!).toBe(false);
  });

  it('message.updated without uiState keeps the stored check state (not read-only)', () => {
    const at = new Date().toISOString();
    useActiveStore.getState().upsertMessages('c1', [base({ root: { a: { checked: true, actorId: 'u1', updatedAt: at } } })]);
    const c = new Controller(fakeApi());
    const edited = { ...base(), body: 'edited' };
    (c as unknown as { handleEvent: (e: unknown) => void }).handleEvent({ type: 'message.updated', message: edited });
    const row = useActiveStore.getState().messages['c1']![0] as { body: string; uiState?: unknown };
    expect(row.body).toBe('edited');
    expect(row.uiState).toEqual({ root: { a: { checked: true, actorId: 'u1', updatedAt: at } } });
  });

  it('all-done system line is a ☑ record line with a translated text', () => {
    const m = { kind: 'system' as const, meta: { i18n: { key: 'system.uiCheck.allDone', args: { total: 3 } } } };
    expect(systemLineShape(m)).toBe('record');
    expect(systemRecordIcon(m)).toBe('☑');
  });

  it('unknown actor shows a neutral label, never the raw id', () => {
    const rawId = 'zz999999-aaaa-bbbb-cccc-dddddddddddd';
    render(
      <A2uiPicture
        ui={ui}
        message={base({ root: { a: { checked: true, actorId: rawId, updatedAt: new Date().toISOString() } } })}
      />,
    );
    const meta = screen.getByTestId('checklist-meta-a').textContent ?? '';
    expect(meta).toContain('Unknown user');
    expect(meta).not.toContain(rawId.slice(0, 8));
  });

  it('all done shows the done accent', () => {
    const at = new Date().toISOString();
    render(
      <A2uiPicture
        ui={ui}
        message={base({ root: { a: { checked: true, actorId: 'u1', updatedAt: at }, b: { checked: true, actorId: 'u2', updatedAt: at } } })}
      />,
    );
    expect(screen.getByTestId('checklist-progress').textContent).toBe('All done · 2/2');
  });

  it('time label: today HH:mm, yesterday, older MM/DD', () => {
    const now = new Date(2026, 11, 2, 15, 0);
    const y = (t: string) => `Y ${t}`;
    expect(checkedAtLabel(new Date(2026, 11, 2, 9, 5).toISOString(), y, now)).toBe('09:05');
    expect(checkedAtLabel(new Date(2026, 11, 1, 23, 40).toISOString(), y, now)).toBe('Y 23:40');
    expect(checkedAtLabel(new Date(2026, 10, 7, 8, 0).toISOString(), y, now)).toBe('11/07');
  });
});

// 카탈로그 v10(R2d) — 입력 4종, {path} 바인딩, 표시 함수, checks, 누름 values, 링크 버튼.
import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';

const openMessage = vi.fn(async (_id: string) => {});
vi.mock('../src/state/controller', () => ({ getController: () => ({ openMessage, openThread: vi.fn() }) }));

import { A2uiView } from '../src/components/A2uiView';
import { judgeTree } from '../src/components/A2uiPicture';
import type { PressDeps } from '../src/components/CardUi';
import { setExternalOpener } from '../src/lib/openExternal';
import { setPath } from '../src/components/A2uiV10';

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  setExternalOpener(null);
});

function tree(components: A2uiComponent[], data?: Record<string, unknown>): unknown[] {
  const ui: unknown[] = [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
  if (data) ui.push({ version: '1.0', updateDataModel: { surfaceId: 's1', path: '/', value: data } });
  return ui;
}

function msg(ui: unknown[]): MessageRow {
  // 시험 트리가 계약을 지키는지 먼저 본다 — 판정이 거절하면 렌더러 시험이 뜻이 없다.
  expect(judgeTree(ui, 'agent')).toMatchObject({ ok: true });
  return {
    id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: '22222222-2222-4222-8222-222222222222', threadRootId: null,
    authorId: 'a1', body: 'hi', kind: 'user', meta: {}, createdAt: '2026-01-01T00:00:00Z', editedAt: null,
    reactions: [], attachments: [], ui,
  } as unknown as MessageRow;
}

function deps(): PressDeps & { uiAction: ReturnType<typeof vi.fn> } {
  return {
    uiAction: vi.fn(async () => ({})), answerAsk: vi.fn(async () => null), answerAskText: vi.fn(async () => null),
    openMessage: vi.fn(async () => undefined), planStart: vi.fn(async () => undefined),
    grantFromMergeDenial: vi.fn(async () => ({})), approvePermissionOnce: vi.fn(async () => ({})),
    getMergeAccounts: vi.fn(async () => ({ report: { logins: ['x'] } })),
  } as PressDeps & { uiAction: ReturnType<typeof vi.fn> };
}

const C = (c: Record<string, unknown>) => c as unknown as A2uiComponent;

describe('A2UI v10 inputs', () => {
  it('draws each of the 4 inputs with a label tied to the control', () => {
    render(<A2uiView tier="agent" deps={deps()} message={msg(tree([
      C({ id: 'root', component: 'Column', children: ['cb', 'tf', 'dt', 'sl'] }),
      C({ id: 'cb', component: 'CheckBox', label: 'Agree', value: { path: '/f/agree' } }),
      C({ id: 'tf', component: 'TextField', label: 'Note', value: { path: '/f/note' }, placeholder: 'write', maxLength: 50 }),
      C({ id: 'dt', component: 'DateTimeInput', label: 'When', value: { path: '/f/when' }, enableDate: true, min: '2026-01-01' }),
      C({ id: 'sl', component: 'Slider', label: 'Level', value: { path: '/f/level' }, min: 1, max: 5, step: 1 }),
    ], { f: { agree: true, note: 'hello', when: '2026-02-03', level: 3 } }))} />);
    expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
    const cb = screen.getByLabelText('Agree') as HTMLInputElement;
    expect(cb.type).toBe('checkbox');
    expect(cb.checked).toBe(true);
    const tf = screen.getByLabelText('Note') as HTMLInputElement;
    expect(tf.value).toBe('hello');
    expect(tf.maxLength).toBe(50);
    expect(tf.placeholder).toBe('write');
    expect(tf.type).toBe('text');
    const dt = screen.getByLabelText('When') as HTMLInputElement;
    expect(dt.type).toBe('date');
    expect(dt.value).toBe('2026-02-03');
    expect(dt.min).toBe('2026-01-01');
    const sl = screen.getByLabelText('Level') as HTMLInputElement;
    expect(sl.type).toBe('range');
    expect(sl.value).toBe('3');
    expect(document.querySelector('input[type="password"]')).toBeNull();
  });

  it('a binding updates a bound Text and formatString', () => {
    render(<A2uiView tier="agent" deps={deps()} message={msg(tree([
      C({ id: 'root', component: 'Column', children: ['tf', 't1', 't2', 'sl', 't3'] }),
      C({ id: 'tf', component: 'TextField', label: 'Name', value: { path: '/name' } }),
      C({ id: 't1', component: 'Text', text: { path: '/name' } }),
      C({ id: 't2', component: 'Text', text: { call: 'formatString', args: { value: 'Hi ${/name}!' } } }),
      C({ id: 'sl', component: 'Slider', label: 'N', value: { path: '/n' }, min: 0, max: 10, step: 1 }),
      C({ id: 't3', component: 'Text', text: { call: 'pluralize', args: { value: { path: '/n' }, zero: 'none', one: 'one item', other: 'many items' } } }),
    ], { name: 'Kim', n: 0 }))} />);
    expect(screen.getByText('Kim')).toBeTruthy();
    expect(screen.getByText('Hi Kim!')).toBeTruthy();
    expect(screen.getByText('none')).toBeTruthy();
    fireEvent.change(screen.getByLabelText('Name'), { target: { value: '<b>Lee</b>' } });
    // 평문으로만 — HTML 해석 없음.
    expect(screen.getByText('Hi <b>Lee</b>!')).toBeTruthy();
    expect(document.querySelector('[data-a2ui="Text"] b')).toBeNull();
    fireEvent.change(screen.getByLabelText('N'), { target: { value: '1' } });
    expect(screen.getByText('one item')).toBeTruthy();
  });

  it('a failing check shows its message and disables the button; fixing it enables the press', () => {
    const d = deps();
    render(<A2uiView tier="agent" deps={d} message={msg(tree([
      C({ id: 'root', component: 'Column', children: ['tf', 'b'] }),
      C({
        id: 'tf', component: 'TextField', label: 'Email', value: { path: '/email' },
        checks: [{ condition: { call: 'email', args: { value: { path: '/email' } } }, message: 'Need an email' }],
      }),
      C({
        id: 'b', component: 'Button', label: 'Send', value: 'send', context: { email: { path: '/email' } },
        checks: [{ condition: { call: 'email', args: { value: { path: '/email' } } }, message: 'Need an email' }],
      }),
    ]))} />);
    const btn = screen.getByTestId('card-button') as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    // 버튼 아래 까닭은 처음부터, 입력 칸 문구는 건드리기 전엔 없다(designer #2).
    expect(screen.getByTestId('card-button-check').textContent).toContain('Need an email');
    expect(screen.queryByTestId('a2ui-check-message')).toBeNull();
    expect(screen.getByLabelText('Email').getAttribute('aria-invalid')).toBe('false');
    fireEvent.change(screen.getByLabelText('Email'), { target: { value: 'nope' } });
    expect(screen.getByTestId('a2ui-check-message').textContent).toContain('Need an email');
    expect(screen.getByLabelText('Email').getAttribute('aria-invalid')).toBe('true');
    fireEvent.click(btn);
    expect(d.uiAction).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('Email'), { target: { value: 'a@example.com' } });
    expect(btn.disabled).toBe(false);
    expect(screen.queryByTestId('a2ui-check-message')).toBeNull();
  });

  it('a press sends context values with the press payload, and shows the visibility hint', () => {
    const d = deps();
    render(<A2uiView tier="agent" deps={d} message={msg(tree([
      C({ id: 'root', component: 'Column', children: ['cb', 'tf', 'sl', 'b'] }),
      C({ id: 'cb', component: 'CheckBox', label: 'Ok', value: { path: '/ok' } }),
      C({ id: 'tf', component: 'TextField', label: 'Qty', variant: 'number', value: { path: '/qty' } }),
      C({ id: 'sl', component: 'Slider', label: 'Lv', value: { path: '/lv' }, min: 2, max: 8 }),
      C({ id: 'b', component: 'Button', label: 'Submit', value: 'submit', context: { ok: { path: '/ok' }, qty: { path: '/qty' }, lv: { path: '/lv' } } }),
    ]))} />);
    expect(screen.getByTestId('a2ui-values-hint')).toBeTruthy();
    fireEvent.click(screen.getByLabelText('Ok'));
    fireEvent.change(screen.getByLabelText('Qty'), { target: { value: '12' } });
    fireEvent.click(screen.getByTestId('card-button'));
    expect(d.uiAction).toHaveBeenCalledTimes(1);
    expect(d.uiAction).toHaveBeenCalledWith('11111111-1111-4111-8111-111111111111', {
      componentId: 'b', values: { ok: true, qty: '12', lv: 2 }, uiRev: 0,
    });
  });

  it('a button without context sends no values and shows no hint', () => {
    const d = deps();
    render(<A2uiView tier="agent" deps={d} message={msg(tree([
      C({ id: 'root', component: 'Column', children: ['b'] }),
      C({ id: 'b', component: 'Button', label: 'Go', value: 'go' }),
    ]))} />);
    expect(screen.queryByTestId('a2ui-values-hint')).toBeNull();
    fireEvent.click(screen.getByTestId('card-button'));
    expect(d.uiAction).toHaveBeenCalledWith('11111111-1111-4111-8111-111111111111', { componentId: 'b', uiRev: 0 });
  });

  it('an openUrl link button opens locally with the host shown and never calls the press route', () => {
    const d = deps();
    const open = vi.fn(async () => {});
    setExternalOpener({ open });
    render(<A2uiView tier="agent" deps={d} message={msg(tree([
      C({ id: 'root', component: 'Column', children: ['b'] }),
      C({ id: 'b', component: 'Button', label: 'Docs', action: { functionCall: { call: 'openUrl', args: { url: 'https://example.com/docs' } } } }),
    ]))} />);
    expect(screen.getByTestId('card-link-host').textContent).toBe('example.com');
    fireEvent.click(screen.getByTestId('card-link-button'));
    expect(open).toHaveBeenCalledWith('https://example.com/docs');
    expect(d.uiAction).not.toHaveBeenCalled();
  });
});


describe('v10 regex 평가 — 안전한 부분집합만', () => {
  it('부분집합 패턴은 평가하고, 밖의 패턴·예외는 검사 실패(false)', async () => {
    const { evalCall } = await import('../src/components/A2uiV10');
    const ctx = { data: { v: 'abc' }, set: () => {}, byId: new Map() } as never;
    const call = (pattern: string) => evalCall(ctx, { call: 'regex', args: { value: 'aaa', pattern } }, 'en', 0);
    expect(call('^a+$')).toBe(true);
    expect(call('^b+$')).toBe(false);
    expect(call('^(a+)+$')).toBe(false);
    expect(call('(?i)A')).toBe(false);
    expect(call('a+')).toBe(false);
    expect(call('^a|b')).toBe(false);
  });

  it('같은 (패턴, 값)은 메모에서 꺼낸다 — 값이 바뀔 때만 다시 평가', async () => {
    const { regexTest } = await import('../src/components/A2uiV10');
    const spy = vi.spyOn(RegExp.prototype, 'test');
    try {
      expect(regexTest('^[a-z]{1,9}$', 'memo')).toBe(true);
      expect(regexTest('^[a-z]{1,9}$', 'memo')).toBe(true);
      expect(spy).toHaveBeenCalledTimes(1);
      expect(regexTest('^[a-z]{1,9}$', 'Memo')).toBe(false);
      expect(spy).toHaveBeenCalledTimes(2);
    } finally {
      spy.mockRestore();
    }
  });
});

describe('v10 데이터 모델 경로 예약어', () => {
  it('setPath ignores reserved path segments', () => {
    const base = { a: 'x' };
    for (const p of ['/__proto__/polluted', '/constructor', '/a/prototype']) {
      expect(setPath(base, p, 'y')).toBe(base);
    }
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
    expect(setPath(base, '/b', 'y')).toEqual({ a: 'x', b: 'y' });
  });
});

import { describe, it, expect, beforeAll, afterAll, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { Workspace } from '../src/components/Workspace';
import { acc, chan, fakeApi } from './helpers/fakeApi';
import { usePrefsStore } from '../src/state/prefsStore';
import { sidebarStorage } from '../src/lib/prefs';
import { appChordYields } from '../src/lib/appChord';

const windowActions = vi.hoisted(() => ({ popOutChannel: vi.fn().mockResolvedValue(undefined) }));
vi.mock('../src/lib/windowActions', async (orig) => ({
  ...(await orig<typeof import('../src/lib/windowActions')>()),
  popOutChannel: windowActions.popOutChannel,
}));

/**
 * **작성창에 커서가 있어도 앱 단축키가 먹는다.**
 *
 * 결함: `Workspace`·`Rail` 의 전역 keydown 처리기가 "입력 요소에 포커스가 있으면 돌아간다" 가드를 ⌘ 조합에도 걸어,
 * 작성창(CodeMirror contentEditable)에 커서가 있는 동안 ⌘1~5·⌘,·⌘\·⌘⇧O 와 (작성창 밖 입력칸의) ⌘K 가 아무 일도
 * 하지 않았다. 여기서는 **사람이 누르는 자리 그대로** — 작성창 `.cm-content` 에 포커스를 두고 키를 그 요소에서
 * 보낸다. 데스크톱 창과 웹(같은 React 코드, Tauri 분기 없음) 둘 다 이 처리기 하나를 지난다.
 */

/*
 * **jsdom 에는 `isContentEditable` 이 없다**(undefined). 실제 브라우저(WebKit·Chromium)에서 작성칸 `.cm-content`
 * (contenteditable="true")는 `isContentEditable === true` 이고, 결함의 가드가 바로 그 값을 봤다. 이 폴리필이 없으면
 * 옛 코드도 jsdom 에서는 초록이라(가드가 작성칸을 입력 요소로 못 알아본다) 이 시험은 이빨이 없다 — 실측 모양을 맞춘다.
 */
const ceDescriptor = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'isContentEditable');
beforeAll(() => {
  Object.defineProperty(HTMLElement.prototype, 'isContentEditable', {
    configurable: true,
    get(this: HTMLElement) {
      const host = this.closest('[contenteditable]');
      if (!host) return false;
      const v = host.getAttribute('contenteditable');
      return v === '' || v === 'true' || v === 'plaintext-only';
    },
  });
});
afterAll(() => {
  if (ceDescriptor) Object.defineProperty(HTMLElement.prototype, 'isContentEditable', ceDescriptor);
  else delete (HTMLElement.prototype as { isContentEditable?: boolean }).isContentEditable;
});

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => usePrefsStore.getState().setLocale('system'));

const fakeController = () => {
  const api = fakeApi();
  const c = {
    api,
    openChannel: vi.fn().mockResolvedValue(undefined),
    openThread: vi.fn(),
    closeThread: vi.fn(),
    startDm: vi.fn(),
    logout: vi.fn(),
    createChannel: vi.fn(),
    updateChannel: vi.fn(),
    setChannelNotifyLevel: vi.fn(),
    toggleChannelStar: vi.fn(),
    notifyTyping: vi.fn(),
    refreshAccounts: vi.fn(),
    send: vi.fn(),
    loadOlder: vi.fn(),
    goBack: vi.fn().mockResolvedValue(false),
    goForward: vi.fn().mockResolvedValue(false),
  };
  setController(c as unknown as Controller);
  return c;
};

beforeEach(() => {
  localStorage.clear();
  windowActions.popOutChannel.mockClear();
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent') },
    channels: [chan('c1', 'general'), chan('c2', 'dev')],
    dms: [],
    connected: true,
    activeChannelId: 'c1',
  });
});

afterEach(() => cleanup());

/** 작성칸에 커서를 둔다 — 테스트가 그 상태에서 시작한다는 것부터 단언한다. */
const focusComposer = (): HTMLElement => {
  const box = document.querySelector<HTMLElement>('.cm-content');
  expect(box, '작성칸이 있어야 이 테스트가 뜻이 있다').toBeTruthy();
  box!.focus();
  expect(document.activeElement).toBe(box);
  return box!;
};

const mount = () => {
  const onOpenSettings = vi.fn();
  fakeController();
  render(<Workspace onLogout={vi.fn()} onOpenSettings={onOpenSettings} />);
  return { onOpenSettings };
};

describe('작성창에 커서가 있어도 앱 단축키가 먹는다', () => {
  it('⌘1~5 — 레일 칸이 바뀐다', () => {
    mount();
    const box = focusComposer();
    fireEvent.keyDown(box, { key: '2', code: 'Digit2', metaKey: true });
    expect(screen.getByTestId('rail-dm').getAttribute('aria-current')).toBe('page');
    fireEvent.keyDown(box, { key: '3', code: 'Digit3', metaKey: true });
    expect(screen.getByTestId('rail-agents').getAttribute('aria-current')).toBe('page');
  });

  it('⌘, — 설정을 연다', () => {
    const { onOpenSettings } = mount();
    fireEvent.keyDown(focusComposer(), { key: ',', code: 'Comma', metaKey: true });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  it('⌘\\ — 사이드바를 접고 편다', () => {
    mount();
    const box = focusComposer();
    expect(sidebarStorage.loadCollapsed()).toBe(false);
    fireEvent.keyDown(box, { key: '\\', code: 'Backslash', metaKey: true });
    expect(sidebarStorage.loadCollapsed()).toBe(true);
    fireEvent.keyDown(box, { key: '\\', code: 'Backslash', metaKey: true });
    expect(sidebarStorage.loadCollapsed()).toBe(false);
  });

  it('⌘⇧O — 지금 채널을 새 창으로 뗀다', () => {
    mount();
    fireEvent.keyDown(focusComposer(), { key: 'O', code: 'KeyO', metaKey: true, shiftKey: true });
    expect(windowActions.popOutChannel).toHaveBeenCalledWith('c1');
  });

  it('Ctrl 조합(Windows·Linux)도 같다', () => {
    const { onOpenSettings } = mount();
    fireEvent.keyDown(focusComposer(), { key: ',', code: 'Comma', ctrlKey: true });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  it('작성창 밖(사이드바 찾기 줄)에서 ⌘K — 검색이 열리고 포커스가 검색어 칸으로 옮겨 간다', () => {
    mount();
    const find = screen.getByTestId('sidebar-find');
    find.focus();
    expect(document.activeElement).toBe(find);
    fireEvent.keyDown(find, { key: 'k', code: 'KeyK', metaKey: true });
    const q = screen.getByLabelText('찾을 낱말');
    expect(document.activeElement).toBe(q);
  });

  it('작성칸은 실제로 contentEditable 이다 — 위 단언들이 입력 요소 위에서 잰 것임을 못 박는다', () => {
    mount();
    expect(focusComposer().isContentEditable).toBe(true);
  });

  it('작성창의 ⌘K 는 작성창 것(링크)이다 — 검색을 열지 않는다', () => {
    mount();
    fireEvent.keyDown(focusComposer(), { key: 'k', code: 'KeyK', metaKey: true });
    expect(screen.queryByLabelText('찾을 낱말')).toBeNull();
  });

  it('조합키 없는 글자는 그대로 글자다 — 칸·설정이 바뀌지 않는다', () => {
    const { onOpenSettings } = mount();
    const box = focusComposer();
    fireEvent.keyDown(box, { key: '2', code: 'Digit2' });
    fireEvent.keyDown(box, { key: ',', code: 'Comma' });
    expect(screen.getByTestId('rail-home').getAttribute('aria-current')).toBe('page');
    expect(onOpenSettings).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(box);
  });

  it('입력기 조합 중인 키는 입력기 것이다 — 가로채지 않는다', () => {
    const { onOpenSettings } = mount();
    const box = focusComposer();
    fireEvent.keyDown(box, { key: ',', code: 'Comma', metaKey: true, isComposing: true });
    fireEvent.keyDown(box, { key: '2', code: 'Digit2', metaKey: true, isComposing: true });
    expect(onOpenSettings).not.toHaveBeenCalled();
    expect(screen.getByTestId('rail-home').getAttribute('aria-current')).toBe('page');
  });
});

describe('appChordYields — 양보하는 경우', () => {
  const key = (target: Element, init: KeyboardEventInit = {}): KeyboardEvent => {
    const e = new KeyboardEvent('keydown', { key: '2', metaKey: true, bubbles: true, cancelable: true, ...init });
    Object.defineProperty(e, 'target', { value: target });
    return e;
  };

  it('보통 입력칸·contentEditable 에서는 양보하지 않는다', () => {
    const input = document.createElement('input');
    const ce = document.createElement('div');
    ce.setAttribute('contenteditable', 'true');
    expect(appChordYields(key(input))).toBe(false);
    expect(appChordYields(key(ce))).toBe(false);
  });

  it('터미널 안·겹창 입력칸·이미 처리된 키·조합 중이면 양보한다', () => {
    const term = document.createElement('div');
    term.className = 'xterm';
    const ta = document.createElement('textarea');
    term.appendChild(ta);
    const dialog = document.createElement('div');
    dialog.setAttribute('aria-modal', 'true');
    const inModal = document.createElement('input');
    dialog.appendChild(inModal);
    const plain = document.createElement('input');
    const prevented = key(plain);
    prevented.preventDefault();

    expect(appChordYields(key(ta))).toBe(true);
    expect(appChordYields(key(inModal))).toBe(true);
    expect(appChordYields(prevented)).toBe(true);
    expect(appChordYields(key(plain, { isComposing: true }))).toBe(true);
  });

  it('겹창 안이라도 입력칸이 아니면 양보하지 않는다(예전과 같다)', () => {
    const dialog = document.createElement('div');
    dialog.setAttribute('aria-modal', 'true');
    const btn = document.createElement('button');
    dialog.appendChild(btn);
    expect(appChordYields(key(btn))).toBe(false);
  });
});

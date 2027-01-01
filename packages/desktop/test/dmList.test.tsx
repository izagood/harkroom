/** DM 목록의 줄(대화 쪽 시안 11판): 마지막 글·쓴 사람, 옛 서버, 지운 글, 새 대화 고르기, 로그인 만료 띠. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { DmView } from '@harkroom/shared';
import { useActiveStore as store } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { useAuthWarningsStore } from '../src/state/authWarningsStore';
import { useOperatorLinkStore } from '../src/state/operatorLinkStore';
import { usePrefsStore } from '../src/state/prefsStore';
import { takeClaudeReauthRequest } from '../src/lib/claudeAccounts';
import { dmTime } from '../src/lib/dmList';
import { DmList } from '../src/components/DmList';
import { DmLoginNotice } from '../src/components/DmLoginNotice';
import { acc, msg } from './helpers/fakeApi';

const accounts = Object.fromEntries([acc('me', 'alice'), acc('nari', 'nari'), acc('dan', 'dan'), acc('forge', 'forge', 'agent')].map((a) => [a.id, a]));
const last = (text: string, authorId = 'nari', kind = 'user', id = 'm1') => ({ id, authorId, kind, text });
const dm = (id: string, peers: string[], lastMessageAt: string | null, lastMessage?: DmView['lastMessage']): DmView =>
  ({ id, memberIds: ['me', ...peers], lastMessageAt, ...(lastMessage === undefined ? {} : { lastMessage }) });
const AT = '2026-09-05 03:00:00.123456+00';
const setup = (dms: DmView[], more: object = {}) => {
  const c = { openChannel: vi.fn(async () => undefined), startDm: vi.fn(async (_id: string) => undefined) };
  setController(c as unknown as Controller);
  store.getState().set({ me: accounts.me, accounts, connected: true, online: ['nari', 'forge'], dms, ...more });
  render(<DmList onOpenClaudeReauth={() => undefined} />);
  return c;
};
const preview = (id: string) => screen.queryByTestId(`dm-preview-${id}`)?.textContent ?? null;
const order = () => [...document.querySelectorAll('[data-channel-row]')].map((el) => el.getAttribute('data-channel-row'));

// 올해 글은 해 없이 「9월 5일」로 적는다 — 해가 바뀌어도 같게 날짜만 고정한다(타이머는 진짜라 `waitFor` 가 돈다).
beforeEach(() => {
  vi.useFakeTimers({ now: new Date('2026-09-10T03:00:00.000Z'), toFake: ['Date'] });
  store.getState().reset(); usePrefsStore.getState().setLocale('ko');
});
afterEach(() => {
  vi.useRealTimers();
  cleanup(); usePrefsStore.getState().setLocale('system'); takeClaudeReauthRequest();
  useAuthWarningsStore.setState({ warnings: [] }); useOperatorLinkStore.setState({ phase: 'ok', localAgentIds: [] });
});

describe('마지막 글', () => {
  it('상대 글은 글만, 내 글은 「나:」, 여럿이면 쓴 사람, 작업 줄과 첨부만 있는 글은 그렇다고 적는다', () => {
    setup([
      dm('peer', ['nari'], AT, last('**내일** 보자')), dm('mine', ['dan'], AT, last('응', 'me')),
      dm('many', ['nari', 'dan'], AT, last('토요일 2시', 'dan')), dm('work', ['forge'], AT, last('세는 중', 'forge', 'progress')),
      dm('file', ['nari'], AT, last('')), dm('self', [], AT, last('메모', 'me')),
    ]);
    expect(['peer', 'mine', 'many', 'work', 'file', 'self'].map(preview)).toEqual(
      ['내일 보자', '나: 응', 'dan: 토요일 2시', '작업 기록 · 세는 중', '파일을 보냈다', '메모']);
    expect(screen.getByText('2명')).toBeTruthy();
    expect(screen.getByText('나만 보는 메모')).toBeTruthy();
  });

  it('글자로만 그리고, 300자 끝에 걸린 멘션 토큰 조각은 버린다', () => {
    setup([dm('d', ['nari'], AT, last(`<img src=x onerror=alert(1)> 봐 줘${' '.repeat(270)}<@2c8c1910-da9c`)), dm('short', ['dan'], AT, last('좋아 <3', 'dan'))]);
    expect(preview('d')).toBe('<img src=x onerror=alert(1)> 봐 줘');
    expect(preview('short')).toBe('좋아 <3');
    expect(document.querySelector('[data-testid="dm-list"] img')).toBeNull();
  });

  it('옛 서버라 값이 없으면 글 줄만 빠지고 이름과 시각은 남는다', () => {
    setup([dm('d', ['nari'], AT)]);
    expect(preview('d')).toBeNull();
    expect(screen.getByText('nari', { selector: '.truncate' })).toBeTruthy();
    expect(screen.getByText('9월 5일')).toBeTruthy();
  });

  it('글이 한 번도 없던 DM 은 그렇다고 적는다', () => {
    setup([dm('d', ['nari'], null, null)]);
    expect(preview('d')).toBe('아직 글이 없다');
  });

  it('지운 계정은 난수 이름 대신 지웠다고 적는다', () => {
    const gone = { ...acc('gone', 'deleted-6e73a89f', 'agent'), deleted: true };
    setup([dm('d', ['gone'], AT, last('마지막 말', 'gone'))], { accounts: { ...accounts, gone } });
    expect(screen.getByText('지운 에이전트', { selector: '.truncate' })).toBeTruthy();
    expect(screen.queryByText(/^deleted-/, { selector: '.truncate' })).toBeNull();
    expect(preview('d')).toBe('마지막 말');
  });

  it('새로 온 글이 서버 값을 이기고, 같은 날의 더 이른 글은 못 이긴다', () => {
    setup([dm('d', ['nari'], AT, last('서버 글'))]);
    act(() => { store.getState().upsertMessages('d', [msg('m0', 'd', 1, '이른 글', 'nari', { createdAt: '2026-09-05T01:00:00.000Z' })]); });
    expect(preview('d')).toBe('서버 글');
    act(() => { store.getState().upsertMessages('d', [msg('m2', 'd', 3, '새 글', 'nari', { createdAt: '2026-09-05T04:00:00.000Z' })]); });
    expect(preview('d')).toBe('새 글');
  });

  it('고친 글은 고친 대로, 지운 글은 곧바로 사라진다', () => {
    setup([dm('d', ['nari'], AT, last('비밀 얘기'))]);
    act(() => { store.getState().upsertMessages('d', [msg('m1', 'd', 2, '고친 글', 'nari', { createdAt: '2026-09-05T03:00:00.123Z' })]); });
    expect(preview('d')).toBe('고친 글');
    act(() => { store.getState().removeMessage('d', 'm1'); store.getState().set({ dms: [dm('d', ['nari'], AT, null)] }); });
    expect(preview('d')).toBeNull();
  });

  it('목록을 묻기 전에 받아 둔 글은 서버 값을 못 이긴다 — 그 뒤 리액션이 붙어도', () => {
    const { upsertMessages, applyReaction, liveMark } = store.getState();
    upsertMessages('d', [msg('m1', 'd', 2, '고치기 전 비밀', 'nari', { createdAt: '2026-09-05T03:00:00.123Z' })]);
    setup([dm('d', ['nari'], AT, last('고친 글'))], { dmsAsOf: liveMark() });
    expect(preview('d')).toBe('고친 글');
    act(() => { applyReaction('d', 'm1', '👀', 'dan', true); });
    expect(preview('d')).toBe('고친 글');
  });

  it('차례는 두 시각 꼴(Postgres·ISO)이 섞여도 시간순이다', () => {
    expect(dmTime(AT)).toBe(Date.parse('2026-09-05T03:00:00.123Z'));
    expect(dmTime('nope')).toBeNull();
    setup([dm('none', ['dan'], null), dm('iso', ['nari'], '2026-09-05T02:00:00.000Z'), dm('pg', ['forge'], AT)]);
    expect(order()).toEqual(['pg', 'iso', 'none']);
  });
});

describe('새 대화 고르기', () => {
  it('이름으로 찾아 고르면 그 대화를 열고 닫는다', async () => {
    const c = setup([]);
    expect(screen.getByTestId('dm-empty')).toBeTruthy();
    fireEvent.click(screen.getByTestId('add-dm'));
    fireEvent.change(screen.getByTestId('dm-picker-find'), { target: { value: 'FOR' } });
    expect(screen.queryByRole('button', { name: /nari/ })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /forge/ }));
    expect(c.startDm).toHaveBeenCalledWith('forge');
    await waitFor(() => expect(screen.queryByTestId('dm-picker')).toBeNull());
  });

  it('Enter 는 첫 결과를 열고, Esc 로 닫으면 포커스가 연 버튼으로 돌아온다. 사용 중지한 에이전트는 없다', async () => {
    const c = setup([], { accounts: { ...accounts, off: { ...acc('off', 'forgotten', 'agent'), disabled: true } } });
    c.startDm.mockReturnValueOnce(new Promise(() => undefined));
    fireEvent.click(screen.getByTestId('add-dm'));
    expect(screen.queryByRole('button', { name: /forgotten/ })).toBeNull();
    fireEvent.keyDown(screen.getByTestId('dm-picker-find'), { key: 'Escape' });
    expect(document.activeElement).toBe(screen.getByTestId('add-dm'));
    fireEvent.click(screen.getByTestId('add-dm'));
    fireEvent.keyDown(screen.getByTestId('dm-picker-find'), { key: 'Enter' });
    expect(c.startDm).not.toHaveBeenCalled();
    fireEvent.change(screen.getByTestId('dm-picker-find'), { target: { value: 'for' } });
    fireEvent.keyDown(screen.getByTestId('dm-picker-find'), { key: 'Enter' });
    expect(c.startDm).toHaveBeenCalledWith('forge');
    expect(screen.getByRole('status').textContent).toBe('여는 중');
    // 꼬리표 자리에 서고, 이름은 온전한 글을 `title` 로도 말한다.
    const row = screen.getByRole('button', { name: /forge/ });
    expect(row.textContent).not.toContain('에이전트');
    expect(screen.getByTitle('forge')).toBeTruthy();
  });

  it('열지 못하면 고르는 칸이 그대로 남고 까닭을 말한다', async () => {
    const c = setup([]);
    c.startDm.mockRejectedValueOnce(new Error());
    fireEvent.click(screen.getByTestId('add-dm'));
    fireEvent.click(screen.getByRole('button', { name: /nari/ }));
    expect((await screen.findByRole('alert')).textContent).toContain('대화를 열지 못했다');
    expect(screen.getByTestId('dm-picker')).toBeTruthy();
  });
});

describe('멈춘 에이전트', () => {
  const s2 = { kind: 's2' as const, pool: 'work', account: 'a', total: 1, agentIds: ['forge'], atMs: 1 };

  it('서버와 끊긴 것은 이 기기의 에이전트에만 적는다', () => {
    useOperatorLinkStore.setState({ phase: 'long', localAgentIds: ['forge'] });
    setup([dm('d', ['forge'], AT)], { online: [] });
    expect(screen.getByTestId('runner-link-forge').textContent).toBe('멈춤 · 서버와 연결이 끊겼다');
    const seq = useOperatorLinkStore.getState().focusSeq;
    fireEvent.click(screen.getByTestId('runner-link-why-forge'));
    expect(useOperatorLinkStore.getState().focusSeq).toBe(seq + 1);
    act(() => { useOperatorLinkStore.setState({ localAgentIds: [] }); });
    expect(screen.queryByTestId('runner-link-forge')).toBeNull();
  });

  it('로그인 만료 띠는 아는 에이전트에만 서고, 모르면 아무 말도 하지 않는다', () => {
    setup([dm('d', ['forge'], AT)], { activeChannelId: 'd' });
    const open = vi.fn();
    render(<DmLoginNotice onOpenSettings={open} />);
    expect(screen.queryByTestId('dm-login-notice')).toBeNull();
    act(() => { useAuthWarningsStore.setState({ warnings: [s2] }); });
    const band = screen.getByTestId('dm-login-notice');
    expect(band.textContent).toContain('AI 연결 「work」의 로그인이 만료됐다');
    fireEvent.click(band.querySelector('button')!);
    expect(open).toHaveBeenCalledWith('claude-accounts');
    expect(takeClaudeReauthRequest()).toEqual({ pool: 'work', account: 'a' });
    act(() => { store.getState().set({ activeChannelId: 'other' }); });
    expect(screen.queryByTestId('dm-login-notice')).toBeNull();
  });
});

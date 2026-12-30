// 실패 카드의 AI 서비스 오류 — 영어 원문 대신 까닭·할 일을 말하고, 같은 오류를 글과 카드에 두 번 적지 않는다.
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { MessageItem } from '../src/components/MessageItem';
import { bodyRepeatsHarnessError, readHarnessError } from '../src/lib/harnessError';
import { acc, msg } from './helpers/fakeApi';

const RAW = "Claude Code can't use your Claude subscription, usually because your organization's payment is past due, its plan has ended, or you don't have a…";
const REASON = `harness API 에러: ${RAW}`;
const BODY = `(답하지 못하고 끝나 다시 시도합니다 — 1회째, 원인: ${REASON})`;
const fail = (body: string, reason: string, over: Partial<MessageRow> = {}): MessageRow => msg('m-f', 'c1', 1, body, 'a-bot', {
  meta: { kind: 'failure', failure: { retryable: true, what: '멘션에 답하지 못하고 턴이 끝났다', reason } }, ...over,
});

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().reset();
  setController({} as unknown as Controller);
  useActiveStore.getState().set({ me: acc('u-me', 'alice'), accounts: { 'u-me': acc('u-me', 'alice'), 'a-bot': acc('a-bot', 'bot', 'agent') } });
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('readHarnessError', () => {
  it.each([
    [RAW, 'subscription'],
    ['Invalid API key · Please run /login', 'login'],
    ['API Error: 401 {"type":"authentication_error"}', 'login'],
    ["You've hit your session limit", 'limit'],
    ['API Error: 429 slow down', 'busy'],
    ['API Error: Request rejected (429)', 'busy'],
    ['API Error: 429 {"type":"rate_limit_error"}', 'busy'],
    ['API Error: 429 You exceeded your current quota', 'limit'],
    ['API Error: 429 Extra usage is required', 'limit'],
    ['API Error: 529 Overloaded', 'busy'],
    ['API Error: Unable to connect to API (ECONNREFUSED)', 'network'],
    ['something new', 'other'],
  ])('%s → %s', (raw, kind) => {
    expect(readHarnessError(`harness API 에러: ${raw}`)).toEqual({ kind, raw });
    expect(readHarnessError(`harness API 오류(하네스 기록): ${raw}`)?.kind).toBe(kind);
  });

  it('앞말이 없으면 다른 실패다', () => {
    expect(readHarnessError('한도가 풀리는 시각을 읽지 못했다')).toBeNull();
    expect(readHarnessError(null)).toBeNull();
  });
});

describe('실패 카드의 AI 서비스 오류', () => {
  it('까닭과 할 일을 우리말로 적고, 원문은 접힌 칸에 한 번만 있다', () => {
    const { container } = render(<MessageItem message={fail(BODY, REASON)} />);
    const box = screen.getByTestId('harness-error');
    expect(box.dataset.kind).toBe('subscription');
    expect(box.textContent).toContain('AI 구독을 쓸 수 없다');
    expect(box.textContent).toContain('저절로 다시 시도한다');
    const raw = screen.getByTestId('harness-error-raw') as HTMLDetailsElement;
    expect(raw.open).toBe(false);
    expect(raw.textContent).toContain(RAW);
    expect(container.textContent!.split(RAW)).toHaveLength(2);
    expect(container.textContent).not.toContain('harness');
    expect(container.textContent).not.toContain('답하지 못하고 끝나');
  });

  it('영어 화면은 영어로 말한다', () => {
    usePrefsStore.getState().setLocale('en');
    render(<MessageItem message={fail(BODY, REASON)} />);
    expect(screen.getByTestId('harness-error').textContent).toContain('subscription can’t be used');
    expect(screen.getByTestId('failure-card').textContent!.replace(RAW, '')).not.toMatch(/[가-힣]/);
  });

  it('본문에 카드에 없는 말이 있으면 지우지 않는다', () => {
    const trail = `${BODY}\n계정별 이유:\n- 계정 1: 로그인이 풀림`;
    expect(bodyRepeatsHarnessError(fail(trail, REASON))).toBe(false);
    expect(bodyRepeatsHarnessError(fail('에이전트가 직접 쓴 글', REASON))).toBe(false);
    expect(bodyRepeatsHarnessError(fail(BODY, 'harness 정지 1ms'))).toBe(false);
    render(<MessageItem message={fail(trail, REASON)} />);
    expect(screen.getByText(/로그인이 풀림/)).toBeTruthy();
    expect(screen.getByTestId('harness-error').textContent).not.toContain('저절로');
  });

  it('오래 이어지는 기다림의 알림(`waitNote`)은 보통 글이다 — 실패 카드가 없다', () => {
    render(<MessageItem message={msg('m-w', 'c1', 1, '한 시간 넘게 이어지고 있습니다', 'a-bot', { meta: { kind: 'waitNote' } })} />);
    expect(screen.getByText('한 시간 넘게 이어지고 있습니다')).toBeTruthy();
    expect(screen.queryByTestId('failure-card')).toBeNull();
  });

  it.each(['canceled', 'provider_lane', 'account_gate', 'slow_start', 'folder_trust'])('표지 %s 가 붙으면 본문을 숨기지 않는다', (code) => {
    const m = fail(BODY, REASON);
    const failure = (m.meta as { failure: object }).failure;
    expect(bodyRepeatsHarnessError({ ...m, meta: { kind: 'failure', failure: { ...failure, code } } } as MessageRow)).toBe(false);
  });

  it.each([
    ['API Error: 529 Overloaded', ''],
    ["You've hit your session limit", '급하면 다른 AI 연결을 쓴다. '],
  ])('%s: 저절로 다시 시도할 때는 다시 부르라고 하지 않는다', (raw, todo) => {
    const reason = `harness API 에러: ${raw}`;
    const { unmount } = render(<MessageItem message={fail(`(답하지 못하고 끝나 다시 시도합니다 — 1회째, 원인: ${reason})`, reason)} />);
    expect(screen.getByTestId('harness-error').querySelectorAll('p')[1]!.textContent).toBe(`${todo}조금 뒤 저절로 다시 시도한다.`);
    unmount();
    render(<MessageItem message={fail('못 했다', reason)} />);
    expect(screen.getByTestId('harness-error').textContent).toMatch(/다시 부[르른]/);
  });

  it('다른 실패의 까닭은 적힌 그대로다', () => {
    render(<MessageItem message={fail('못 했다', '서버가 허가를 주지 않았다')} />);
    expect(screen.queryByTestId('harness-error')).toBeNull();
    expect(screen.getByText('서버가 허가를 주지 않았다')).toBeTruthy();
  });
});

describe('이름줄', () => {
  it('지운 에이전트는 난수 이름 대신 지웠다고 적는다', () => {
    const gone = { ...acc('gone', 'deleted-6e73a89f', 'agent'), deleted: true };
    useActiveStore.getState().set({ accounts: { gone } });
    render(<MessageItem message={msg('m-g', 'c1', 3, '안녕', 'gone')} onOpenProfile={() => {}} />);
    const name = screen.getByTestId('author-name');
    expect(name.textContent).toBe('지운 에이전트');
    expect(name.getAttribute('aria-label')).not.toContain('deleted-');
    expect(name.className).toContain('text-left');
  });
});

describe('좁은 칸의 이름줄', () => {
  it('줄을 바꾸고, 날짜와 시각은 각각 쪼개지지 않는다', () => {
    render(<MessageItem message={msg('m-a', 'c1', 2, '안녕', 'a-bot', { createdAt: '2025-12-07T03:00:00.000Z', meta: { automation: { id: 'x', name: '야간 정리', trigger: 'schedule' } } })} />);
    const time = screen.getByTestId('message-time');
    expect(time.parentElement!.className).toContain('flex-wrap');
    expect(time.textContent!.match(/[^\S\u00a0]/g)).toHaveLength(1);
    expect(time.className).toContain('break-keep');
    expect(screen.getByTestId('automation-chip').className).toContain('whitespace-nowrap');
  });
});

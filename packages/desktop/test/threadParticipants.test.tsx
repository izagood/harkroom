// Task 8 Step 3·4 — 참여자 얼굴과 터미널 목록.
//
// 세션은 **(에이전트, 스레드)당 하나**이므로 문은 스레드에 달리고, 여럿이 일하면 문도
// 여럿이라 손잡이는 버튼이 아니라 선택자여야 한다. 소유자가 아닌 에이전트는 그 목록에
// **아예 없다** — 비활성이 아니라 부재다(규칙 06).
import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { act, render, renderHook, screen, cleanup } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { ThreadParticipants, useThreadTerminals } from '../src/components/ThreadParticipants';
import type { ThreadTurn } from '../src/lib/threadProgress';
import { acc, msg } from './helpers/fakeApi';

const ME = 'u-me';
const MINE = 'a-mine';      // 내가 소유자 — 터미널을 열 수 있다
const THEIRS = 'a-theirs';  // 남이 소유자 — 목록에 없어야 한다

const thread = [
  msg('m1', 'c1', 1, '부탁', ME),
  msg('m2', 'c1', 2, '맡는다', MINE),
  msg('m3', 'c1', 3, '나도', THEIRS),
  msg('m4', 'c1', 4, '끝났다', MINE),
];

const setup = (isAdmin = false) => {
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc(ME, 'alice', 'human', isAdmin),
    accounts: {
      [ME]: acc(ME, 'alice'),
      [MINE]: acc(MINE, 'mine', 'agent', false, { ownerAccountId: ME }),
      [THEIRS]: acc(THEIRS, 'theirs', 'agent', false, { ownerAccountId: 'someone-else' }),
    },
  });
};

beforeEach(() => setup());
afterEach(() => cleanup());

describe('ThreadParticipants — 참여자 줄', () => {
  it('사람은 빼고 에이전트만, 등장 순서대로 선다', () => {
    render(<ThreadParticipants messages={thread} live={new Set([MINE, THEIRS])} />);
    expect(screen.getByTestId('participant-mine')).toBeTruthy();
    expect(screen.getByTestId('participant-theirs')).toBeTruthy();
    expect(screen.queryByTestId('participant-alice')).toBeNull();
  });

  it('응답 없는 에이전트는 흐리다', () => {
    render(<ThreadParticipants messages={thread} live={new Set([MINE])} />);
    expect(screen.getByTestId('participant-mine').dataset.alive).toBe('true');
    expect(screen.getByTestId('participant-theirs').dataset.alive).toBe('false');
  });

  it('생존을 모르면 흐리게 하지 않는다 — 모른다는 이유로 죽은 것처럼 보이면 안 된다', () => {
    render(<ThreadParticipants messages={thread} live={null} />);
    for (const h of ['mine', 'theirs']) {
      expect(screen.getByTestId(`participant-${h}`).dataset.alive).toBe('unknown');
    }
  });

  it('에이전트가 없으면 줄 자체가 없다', () => {
    render(<ThreadParticipants messages={[msg('m1', 'c1', 1, '혼잣말', ME)]} live={null} />);
    expect(screen.queryByTestId('thread-participants')).toBeNull();
  });
});

describe('useThreadTerminals — ⋯ 메뉴의 「터미널 보기」', () => {
  const handles = (messages = thread, running: string[] = []) => {
    const turns: ThreadTurn[] = running.map((agentAccountId) => ({ agentAccountId, startedAt: null }));
    return renderHook(() => useThreadTerminals(messages, 'm1', turns)).result.current;
  };

  it('내가 소유자인 에이전트만 든다 — 남의 것은 부재다', () => {
    // 남의 러너 셸이 여기 있다는 사실 자체가 새면 안 된다.
    expect(handles().map((x) => x.handle)).toEqual(['mine']);
  });

  it('admin 도 남의 것은 못 연다 — 소유자 본인만이다', () => {
    setup(true);
    expect(handles().map((x) => x.handle)).toEqual(['mine']);
  });

  it('고를 것이 하나도 없으면 비어 있다', () => {
    expect(handles([msg('m1', 'c1', 1, 'a', THEIRS)])).toEqual([]);
  });

  it('고르면 그 에이전트의 마지막 메시지로 세션 키를 낸다', () => {
    const [mine] = handles();
    act(() => mine!.open());
    // #98 앵커식: threadRootId 가 null 인 채널 최상위 메시지는 그 자신이 루트다.
    expect(useAppStore.getState().terminalTarget).toEqual({
      agentAccountId: MINE, channelId: 'c1', threadRootId: 'm4',
    });
  });

  it('아직 말하지 않았어도 지금 도는 내 에이전트는 들고, 이 스레드 자리로 연다', () => {
    const [mine, ...rest] = handles([msg('m1', 'c1', 1, '부탁', ME)], [MINE]);
    expect(rest).toEqual([]);
    act(() => mine!.open());
    expect(useAppStore.getState().terminalTarget).toEqual({
      agentAccountId: MINE, channelId: 'c1', threadRootId: 'm1',
    });
  });

  it('도는 남의 에이전트와 모르는 계정은 들지 않는다', () => {
    expect(handles([msg('m1', 'c1', 1, '부탁', ME)], [THEIRS, 'a-unknown'])).toEqual([]);
  });

  it('말도 했고 돌기도 하는 에이전트는 한 번만 든다', () => {
    expect(handles(thread, [MINE, MINE]).map((x) => x.handle)).toEqual(['mine']);
  });
});

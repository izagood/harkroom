// Task 7 — 대기 사슬과 교착(규칙 04).
//
// 사람이 **"왜 아무것도 안 움직이지"**를 묻지 않게 하는 것이 이 계산의 목적이다.
// 가장 위험한 부분은 순환이다 — 방문 집합이 없으면 렌더에서 무한 루프가 터진다.
import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';
import type { AskMeta, MessageRow, OpenAskLink } from '@harkroom/shared';
import { waitChain, waitChainFromLinks, chainSentences } from '../src/lib/waitChain';
import type { Liveness } from '../src/lib/threadState';
import { msg, acc } from './helpers/fakeApi';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { translator } from '../src/i18n';
import { WaitChainLine } from '../src/components/WaitChain';

const ME = 'u-me';
const FORGE = 'a-forge';
const CODEX = 'a-codex';
const LINT = 'a-lint';
const ALIVE = new Set([FORGE, CODEX, LINT]);

/** `author` 가 낸 물음. `to` 가 null 이면 '사람 아무나'. */
const ask = (id: string, seq: number, author: string, to: string | null, answered = false): MessageRow => msg(
  id, 'c1', seq, '고를까?', author,
  {
    meta: {
      kind: 'ask',
      ask: {
        options: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }],
        to: to === null ? { kind: 'human' } : { kind: 'account', accountId: to },
        ...(answered ? { answeredWith: 'a', answeredBy: ME } : {}),
      },
    } as unknown as Record<string, unknown>,
  },
);

/** 위임 하나(050 · 3-3). `open` 이 아직 답하지 않은 팀원들이다. */
const delegate = (id: string, seq: number, lead: string, open: string[]): MessageRow => msg(
  id, 'c1', seq, '이렇게 나눴다', lead,
  {
    meta: {
      kind: 'delegation',
      delegation: {
        to: open, open, unreachable: [], deadlineAt: '2026-09-11T09:00:00.000Z',
      },
    } as unknown as Record<string, unknown>,
  },
);

const chain = (messages: MessageRow[], live: Liveness = ALIVE) =>
  waitChain({ messages, myAccountId: ME, live });

describe('waitChain — 사슬을 잇는다', () => {
  it('지목된 다른 사람을 기다리는 것은 교착이 아니다 — 사람에게는 러너가 없다', () => {
    const isPerson = (id: string) => id === 'u-bob';
    expect(waitChain({ messages: [ask('m1', 1, FORGE, 'u-bob')], myAccountId: ME, live: ALIVE, isPerson }).end).toBe('other');
    const links = [{ waiter: FORGE, blockedBy: 'u-bob', askedAt: '2026-01-01T00:00:00Z' }];
    expect(waitChainFromLinks({ links, myAccountId: ME, live: ALIVE, isPerson })!.end).toBe('other');
  });

  it('기다리는 것이 없으면 사슬도 없다', () => {
    const c = chain([msg('m1', 'c1', 1, '안녕', ME)]);
    expect(c.end).toBe('none');
    expect(c.links).toHaveLength(0);
  });

  it('이미 답한 물음은 사슬에 들지 않는다', () => {
    expect(chain([ask('a1', 1, FORGE, ME, true)]).end).toBe('none');
  });

  it('답 없이 닫힌 물음도 사슬에 들지 않는다', () => {
    const m = ask('a1', 1, FORGE, ME);
    (m.meta as { ask: { closedAt?: string } }).ask.closedAt = '2026-10-09T00:00:00.000Z';
    expect(chain([m]).end).toBe('none');
  });

  it('나에게 온 물음 하나 → 내 차례, 하나가 풀린다', () => {
    const c = chain([ask('a1', 1, FORGE, ME)]);
    expect(c.end).toBe('me');
    expect(c.unblocks).toBe(1);
  });

  it("'사람 아무나'도 내 차례다", () => {
    expect(chain([ask('a1', 1, FORGE, null)]).end).toBe('me');
  });

  /**
   * **이 테스트가 이 계산의 값어치다** — 내가 한 번 답하면 몇 개가 풀리는지.
   * "골라 줘"보다 "답하면 codex 도 풀린다"가 사람을 움직인다.
   */
  it('3단 사슬 — codex → forge → 나. 한 번 답하면 둘이 풀린다', () => {
    const c = chain([
      ask('a1', 1, CODEX, FORGE),   // codex 가 forge 를 기다린다
      ask('a2', 2, FORGE, ME),      // forge 가 나를 기다린다
    ]);
    expect(c.end).toBe('me');
    // 사슬은 답할 지점까지 앞으로 탄 것이고(forge → 나), 풀리는 개수는 그 지점을 **거꾸로**
    // 훑어 센다 — codex 도 forge 를 기다리고 있었으므로 내 답 하나로 둘이 풀린다.
    expect(c.links.map((l) => l.waiter)).toEqual([FORGE]);
    expect(c.unblocks).toBe(2);
  });

  it('남을 기다리는 사슬은 나를 막지 않는다', () => {
    const c = chain([ask('a1', 1, FORGE, CODEX)]);
    expect(c.end).toBe('other');
    expect(c.unblocks).toBe(0);
  });
});

describe('waitChain — 교착', () => {
  /**
   * **없으면 렌더에서 무한 루프가 터진다.** 이 파일에서 가장 중요한 한 줄을 지킨다.
   */
  it('순환(A→B→A)은 즉시 교착으로 끊는다', () => {
    const c = chain([
      ask('a1', 1, FORGE, CODEX),
      ask('a2', 2, CODEX, FORGE),
    ]);
    expect(c.end).toBe('deadlock');
    expect(c.deadlockReason).toBe('cycle');
    expect(c.unblocks).toBe(0);
  });

  it('3자 순환도 끊는다', () => {
    const c = chain([
      ask('a1', 1, FORGE, CODEX),
      ask('a2', 2, CODEX, LINT),
      ask('a3', 3, LINT, FORGE),
    ]);
    expect(c.end).toBe('deadlock');
    expect(c.deadlockReason).toBe('cycle');
  });

  it('죽은 러너를 기다리면 교착이다 — 사슬이 아무 데도 안 닿는다', () => {
    // lint 가 응답 없는 상태에서 forge 가 그것을 기다린다.
    const c = chain([ask('a1', 1, FORGE, LINT)], new Set([FORGE, CODEX]));
    expect(c.end).toBe('deadlock');
    expect(c.deadlockReason).toBe('dead-runner');
  });

  it('생존을 모르면 교착으로 부르지 않는다 — 모른다는 이유로 붉게 칠하지 않는다', () => {
    // `threadState` 와 같은 규약: null 은 '아무도 없다'가 아니라 '모른다'.
    const c = chain([ask('a1', 1, FORGE, LINT)], null);
    expect(c.end).toBe('other');
    expect(c.deadlockReason).toBeUndefined();
  });

  it('교착이면 풀리는 개수가 0이다 — 답할 데가 없다', () => {
    expect(chain([ask('a1', 1, FORGE, CODEX), ask('a2', 2, CODEX, FORGE)]).unblocks).toBe(0);
  });
});

describe('WaitChainLine — 화면', () => {
  beforeEach(() => {
    useAppStore.getState().reset();
    // **한국어라고 말한다.** 기본값은 이제 영어(원본)다 — 아래 축들이 재는 것은
    // 언어가 아니라 그 문장이 지키는 규율(교착의 두 이유가 다른 문장인 것 등)이고,
    // 두 언어로 다 뜨는지는 `i18n.test.tsx` 가 잰다.
    usePrefsStore.getState().setLocale('ko');
    useAppStore.getState().set({
      accounts: {
        [ME]: acc(ME, 'alice'),
        [FORGE]: acc(FORGE, 'forge', 'agent'),
        [CODEX]: acc(CODEX, 'codex', 'agent'),
        [LINT]: acc(LINT, 'lint', 'agent'),
      },
    });
  });
  afterEach(() => {
    cleanup();
    usePrefsStore.getState().setLocale('system');
  });

  it('기다리는 것이 없으면 아무것도 그리지 않는다 — 0 을 그리지 않는다', () => {
    render(<WaitChainLine chain={chain([msg('m1', 'c1', 1, '안녕', ME)])} />);
    expect(screen.queryByTestId('wait-chain')).toBeNull();
  });

  it('내 차례면 몇 개가 풀리는지 말한다 — 그것이 답할 이유다', () => {
    render(<WaitChainLine chain={chain([ask('a1', 1, CODEX, FORGE), ask('a2', 2, FORGE, ME)])} />);
    const el = screen.getByTestId('wait-chain');
    expect(el.dataset.end).toBe('me');
    expect(screen.getByText(/답하면 2개가 풀린다/)).toBeTruthy();
  });

  it('하나뿐이면 개수를 말하지 않는다 — 잡음이다', () => {
    render(<WaitChainLine chain={chain([ask('a1', 1, FORGE, ME)])} />);
    expect(screen.queryByText(/개가 풀린다/)).toBeNull();
  });

  it('교착은 강조와 함께 이유를 말한다', () => {
    render(<WaitChainLine chain={chain([ask('a1', 1, FORGE, CODEX), ask('a2', 2, CODEX, FORGE)])} />);
    const el = screen.getByTestId('wait-chain');
    expect(el.dataset.end).toBe('deadlock');
    expect(el.dataset.reason).toBe('cycle');
    expect(screen.getByText('교착')).toBeTruthy();
  });

  it('응답 없는 러너를 기다리는 교착은 다른 문장이다 — 사람이 할 일이 다르다', () => {
    render(<WaitChainLine chain={chain([ask('a1', 1, FORGE, LINT)], new Set([FORGE, CODEX]))} />);
    expect(screen.getByTestId('wait-chain').dataset.reason).toBe('dead-runner');
    expect(screen.getByText(/응답이 없다/)).toBeTruthy();
  });
});

/**
 * 조사 — 화면에 `forge 가 사람 의 답을 기다린다` 처럼 나오던 것을 고친 회귀선(실측).
 * 이름 자리에 보통명사('사람')를 끼워 넣으면 조사가 어긋난다.
 */
describe('WaitChainLine — 한국어 조사', () => {
  beforeEach(() => {
    useAppStore.getState().reset();
    // 이 묶음은 **한국어 문법 그 자체**를 잰다 — 언어를 고정하지 않으면 잴 대상이 없다.
    usePrefsStore.getState().setLocale('ko');
    useAppStore.getState().set({
      accounts: {
        [ME]: acc(ME, 'alice'),
        [FORGE]: acc(FORGE, 'forge', 'agent'),
        [CODEX]: acc(CODEX, 'codex', 'agent'),
        'a-han': acc('a-han', '민수', 'agent'),
      },
    });
  });
  afterEach(() => {
    cleanup();
    usePrefsStore.getState().setLocale('system');
  });

  it("'사람 아무나'를 기다릴 때 조사가 어긋나지 않는다", () => {
    render(<WaitChainLine chain={chain([ask('a1', 1, FORGE, null)])} />);
    expect(screen.getByTestId('wait-chain').textContent).toContain('forge 가 사람의 답을 기다린다');
  });

  it('받침 있는 이름은 이, 없는 이름은 가', () => {
    cleanup();
    render(<WaitChainLine chain={chain([ask('a1', 1, 'a-han', CODEX)])} />);
    // '민수' 는 받침이 없다 → 가.
    expect(screen.getByTestId('wait-chain').textContent).toContain('민수가 codex의 답을');
  });
});

/**
 * **집계로 만든 사슬**(#488 A3-b).
 *
 * 채널 목록에는 답글이 없으므로(`controller.openThread` 로 열 때만 로드된다) 서버가
 * 마디를 미리 만들어 실어 준다. 이 묶음이 지키는 것은 **두 진입점이 같은 말을 하는
 * 것**이다 — 사슬이 스레드 안과 사이드바에서 다르면 어느 쪽을 믿어야 할지 알 수 없다.
 */
describe('waitChainFromLinks — 스레드를 열지 않고 낸다', () => {
  const link = (waiter: string, blockedBy: string | null): OpenAskLink =>
    ({ waiter, blockedBy, askedAt: '2024-01-01T00:00:00.000Z' });

  const from = (links: OpenAskLink[] | null, live: Liveness = ALIVE) =>
    waitChainFromLinks({ links, myAccountId: ME, live });

  /**
   * **모르는 것을 안다고 말하지 않는다.** 재료가 없는 것(옛 서버·답글 행)과 기다리는
   * 것이 없는 것은 다른 사실이다 — 슬라이스 1 의 `threadStateFromFacts` 와 같은 규약.
   */
  it('재료가 없으면 null 이다 — 기다리는 것이 없다가 아니다', () => {
    expect(from(null)).toBeNull();
    // 빈 배열은 정말로 없는 것이다.
    expect(from([])!.end).toBe('none');
  });

  it('내 차례를 가려낸다', () => {
    const c = from([link(FORGE, ME)])!;
    expect(c.end).toBe('me');
  });

  /**
   * **사슬은 가장 최근 물음에서 출발한다.** "지금 무엇이 멈춰 있는가"를 묻는 것이므로
   * 마지막에 난 물음이 시작점이고, 나에게 닿으면 거기서 멈춘다. 그래서 마디는 하나다 —
   * codex 는 사슬에 없지만 `unblocks` 가 그를 센다(내가 답하면 함께 풀린다).
   * 메시지 경로도 똑같이 낸다(실측으로 확인했고, 아래 동치 검사가 그것을 고정한다).
   */
  it('나에게 닿으면 거기서 멈춘다 — 뒤엣것은 unblocks 가 센다', () => {
    const c = from([link(CODEX, FORGE), link(FORGE, ME)])!;
    expect(c.end).toBe('me');
    expect(c.links.map((l) => l.waiter)).toEqual([FORGE]);
    expect(c.unblocks).toBe(2);
  });

  it('순환을 끊는다 — 없으면 렌더에서 무한 루프가 터진다', () => {
    const c = from([link(FORGE, CODEX), link(CODEX, FORGE)])!;
    expect(c.end).toBe('deadlock');
    expect(c.deadlockReason).toBe('cycle');
  });

  it('죽은 러너를 기다리는 것도 교착이다', () => {
    const c = from([link(FORGE, LINT)], new Set([FORGE]))!;
    expect(c.end).toBe('deadlock');
    expect(c.deadlockReason).toBe('dead-runner');
  });

  it('생존을 모르면 교착이라 부르지 않는다', () => {
    expect(from([link(FORGE, LINT)], null)!.end).not.toBe('deadlock');
  });

  it('경과를 말할 시각이 마디에 있다 — 메시지가 없어도', () => {
    const c = from([link(FORGE, ME)])!;
    expect(c.links[0]!.askedAt).toBe('2024-01-01T00:00:00.000Z');
    expect(c.links[0]!.message).toBeUndefined();
  });

  /**
   * **이 파일에서 가장 중요한 검사.** 두 진입점이 같은 `walk()` 를 지나는지를 결과로
   * 묻는다 — 구현이 갈라지면 여기서 먼저 터진다.
   */
  it('메시지로 낸 사슬과 집계로 낸 사슬이 같다', () => {
    const messages = [ask('m1', 1, CODEX, FORGE), ask('m2', 2, FORGE, ME)];
    const fromMessages = chain(messages);
    const fromFacts = from([link(CODEX, FORGE), link(FORGE, ME)])!;

    expect(fromFacts.end).toBe(fromMessages.end);
    expect(fromFacts.unblocks).toBe(fromMessages.unblocks);
    expect(fromFacts.links.map((l) => [l.waiter, l.blockedBy]))
      .toEqual(fromMessages.links.map((l) => [l.waiter, l.blockedBy]));
    // 사슬이 하나로 멈추는 것까지 같다 — 길이가 갈리면 여기서 잡힌다.
    expect(fromFacts.links).toHaveLength(fromMessages.links.length);
  });

  it('내가 답하면 몇 개가 풀리는지도 같은 방식으로 센다', () => {
    // codex 와 lint 가 둘 다 forge 를 기다리고, forge 는 나를 기다린다.
    const c = from([link(CODEX, FORGE), link(LINT, FORGE), link(FORGE, ME)])!;
    expect(c.end).toBe('me');
    expect(c.unblocks).toBe(3);
  });
});

/**
 * **위임도 마디다**(050 · 3-3).
 *
 * 이것이 없으면 사람은 *"왜 조용한지"* 를 볼 수 없다: 팀원이 죽어 기한(기본 10분)을
 * 기다리는 동안 스레드에는 팀장의 "이렇게 나눴다" 한 줄뿐이고, 그 침묵이 정상인지 막힌
 * 것인지 구별되지 않는다.
 *
 * 되돌려 RED: `waitChain` 의 위임 분기를 지우면 1번이 `none` 이 된다.
 */
describe('waitChain — 위임 마디 (3-3)', () => {
  it('1. 팀장이 팀원을 기다리면 사슬이 선다 — 나를 막지는 않는다', () => {
    const c = chain([delegate('d1', 1, FORGE, [CODEX])]);
    expect(c.links).toHaveLength(1);
    expect(c.links[0]).toMatchObject({ waiter: FORGE, blockedBy: CODEX });
    // 남을 기다리는 것은 내 차례가 아니다(규칙 04) — 그래도 진행은 막혀 있다.
    expect(c.end).toBe('other');
  });

  /**
   * **여럿을 기다리면 수로 말한다**(2026-09-14 · 나무로 바꾸기 전에는 하나만 서고 나머지는
   * 아예 사라졌다).
   *
   * 사슬은 화면에서 한 줄로 읽히므로 갈래를 전부 그리면 명단이 된다 — 그래서 고른 갈래
   * 하나를 그리되 `siblings` 로 나머지가 **있다는 사실**을 남긴다.
   */
  it('2. 팀원 둘을 기다리면 한 갈래를 그리고 나머지는 수로 남는다', () => {
    const c = chain([delegate('d1', 1, FORGE, [CODEX, LINT])]);
    expect(c.links).toHaveLength(1);
    expect([CODEX, LINT]).toContain(c.links[0]!.blockedBy);
    expect(c.links[0]!.waiter).toBe(FORGE);
    // 가려진 갈래가 하나 있다 — 화면은 이 수로 "외 1명" 을 말한다.
    expect(c.links[0]!.siblings).toBe(1);
  });

  it('3. 다 답한 위임은 사슬에 들지 않는다', () => {
    // 서버가 닫을 때마다 `open` 을 줄인다 — 전부 닫히면 빈 배열이다.
    expect(chain([delegate('d1', 1, FORGE, [])]).end).toBe('none');
  });

  it('4. 죽은 팀원을 기다리면 교착이다 — 이 판정이 공짜로 따라온다', () => {
    const c = chain([delegate('d1', 1, FORGE, [CODEX])], new Set([FORGE]));
    expect(c.end).toBe('deadlock');
    expect(c.deadlockReason).toBe('dead-runner');
  });

  it('5. 모르는 생존에는 교착이라 말하지 않는다', () => {
    // `live === null` 은 "모른다"다 — 모른다는 이유로 붉게 칠하는 것도 거짓말이다.
    expect(chain([delegate('d1', 1, FORGE, [CODEX])], null).end).toBe('other');
  });

  it('6. 위임과 물음이 이어진다 — 팀원이 나에게 묻고 있으면 내 차례다', () => {
    // 팀장 → 팀원 → 나. 한 번 답하면 둘이 풀린다: 사람을 움직이는 것은 그 수다(규칙 05).
    const c = chain([delegate('d1', 1, FORGE, [CODEX]), ask('a1', 2, CODEX, ME)]);
    expect(c.end).toBe('me');
    expect(c.unblocks).toBe(2);
  });

  it('7. `open` 이 없는 옛 위임 메시지는 마디를 만들지 않는다', () => {
    // 3-3 이전에 만들어진 위임에는 그 배열이 없다. "전부 미결"로 읽으면 이미 끝난 옛
    // 위임이 영원히 사슬에 선다(`readDelegationMeta` 가 빈 배열로 읽는 이유).
    const old = msg('d1', 'c1', 1, '옛 위임', FORGE, {
      meta: {
        kind: 'delegation',
        delegation: { to: ['codex'], unreachable: [], deadlineAt: '2026-09-11T09:00:00.000Z' },
      } as unknown as Record<string, unknown>,
    });
    expect(chain([old]).end).toBe('none');
  });
});

/**
 * **나무 판정**(2026-09-14) — 한 가지가 죽었다고 교착이 아니다.
 *
 * 전에는 `pendingByWaiter` 가 계정마다 **마디 하나**만 남겨서, 덮여서 남은 그 하나가 죽은
 * 러너이면 다른 갈래가 멀쩡해도 교착이라고 말했다. 화면이 사람에게 "손쓸 수 없다"고
 * 거짓말하는 쪽이라 가장 나쁜 방향이다.
 */
describe('waitChain — 갈래가 여럿일 때의 판정', () => {
  it('한 가지가 죽어도 다른 가지가 나에게 닿으면 내 차례다', () => {
    // forge 는 둘을 기다린다: codex(죽었다)와 lint(나에게 묻고 있다).
    const c = chain(
      [delegate('d1', 1, FORGE, [CODEX, LINT]), ask('a1', 2, LINT, ME)],
      new Set([FORGE, LINT]),
    );
    expect(c.end).toBe('me');
    // 내가 답하면 lint 가 풀리고 forge 도 풀린다.
    expect(c.unblocks).toBeGreaterThanOrEqual(2);
  });

  it('모든 가지가 죽어야 교착이다', () => {
    const c = chain([delegate('d1', 1, FORGE, [CODEX, LINT])], new Set([FORGE]));
    expect(c.end).toBe('deadlock');
    expect(c.deadlockReason).toBe('dead-runner');
  });

  it('한 가지가 죽고 다른 가지가 살아 있으면 남을 기다리는 것이다', () => {
    // codex 는 죽었고 lint 는 살아서 일하는 중이다(아무것도 안 기다린다) — 나를 막지
    // 않으므로 `other` 다. 교착이라고 말하면 사람에게 "손쓸 수 없다"는 거짓말이 된다.
    const c = chain([delegate('d1', 1, FORGE, [CODEX, LINT])], new Set([FORGE, LINT]));
    expect(c.end).toBe('other');
    // 그린 갈래는 살아 있는 쪽이다 — 죽은 쪽을 골라 놓고 "기다리는 중" 이라 하면 안 된다.
    expect(c.links[0]!.blockedBy).toBe(LINT);
  });

  it('순환은 여전히 끊는다 — 갈래가 여럿이어도', () => {
    // forge → codex → forge. 렌더에서 무한 루프가 터지는 자리라 갈래가 늘어도 지켜야 한다.
    const c = chain([ask('a1', 1, FORGE, CODEX), ask('a2', 2, CODEX, FORGE)]);
    expect(c.end).toBe('deadlock');
    expect(c.deadlockReason).toBe('cycle');
  });

  it('문장이 "외 N명" 으로 나온다', () => {
    const c = chain([delegate('d1', 1, FORGE, [CODEX, LINT])]);
    const names = (id: string | null) => (id === null ? '사람' : id);
    const sentences = chainSentences(c, names, translator('ko'));
    expect(sentences[0]).toContain('외 1명');
  });
});

/**
 * 닫힌 위임은 마디가 아니다(R2 띠·서랍 후속). `meta.delegation.open` 은 올릴 때 적힌 값으로 남을 수 있다 —
 * 그 뒤의 글이 그 의무를 닫았으면 사슬에서 뺀다. 안 빼면 닫힌 위임이 「외 N명」을 부풀리고 가짜 교착을 세운다.
 */
describe('waitChain — 닫힌 위임은 뺀다', () => {
  const said = (id: string, seq: number, author: string, meta?: Record<string, unknown>, kind?: string): MessageRow =>
    msg(id, 'c1', seq, '말', author, { ...(meta ? { meta } : {}), ...(kind ? { kind } : {}) } as never);
  const report = { kind: 'report', report: { checks: ['봤다'] } };
  const failure = { kind: 'failure', failure: { retryable: true } };

  it('담당이 그 뒤에 완료 보고를 올렸으면 그 마디는 없다', () => {
    const c = chain([delegate('d1', 1, FORGE, [CODEX, LINT]), said('r1', 2, CODEX, report)]);
    expect(c.links.map((l) => l.blockedBy)).toEqual([LINT]);
    expect(c.links[0]!.siblings).toBeUndefined();
  });

  it('담당이 실패로 끝냈어도 닫힌 것이다', () => {
    expect(chain([delegate('d1', 1, FORGE, [CODEX]), said('f1', 2, CODEX, failure)]).end).toBe('none');
  });

  it('위임보다 앞선 보고나 보통 답글·진행 줄은 닫지 않는다', () => {
    const c = chain([
      said('r0', 1, CODEX, report), delegate('d1', 2, FORGE, [CODEX]),
      said('p1', 3, CODEX), said('p2', 4, CODEX, undefined, 'progress'),
    ]);
    expect(c.links.map((l) => l.blockedBy)).toEqual([CODEX]);
  });

  it('닫는 조건이 답글인 부름은 담당의 보통 답글로 닫힌다 — 진행 줄로는 아니다', () => {
    const call = delegate('d1', 1, FORGE, [CODEX]);
    (call.meta!.delegation as Record<string, unknown>).closeOn = 'reply';
    expect(chain([call, said('p1', 2, CODEX, undefined, 'progress')]).links).toHaveLength(1);
    expect(chain([call, said('p1', 2, CODEX)]).end).toBe('none');
  });

  it('같은 담당에게 다시 넘기면 앞 위임은 대체된 것이다 — handle 을 풀 수 있을 때만 판정한다', () => {
    const messages = [delegate('d1', 1, FORGE, [CODEX, LINT]), delegate('d2', 2, FORGE, [CODEX])];
    // helper 는 `to` 에 계정 id 를 그대로 넣는다 — handle 이 곧 id 인 풀이를 준다.
    const c = waitChain({ messages, myAccountId: ME, live: ALIVE, handleOf: (id) => id });
    expect(c.links[0]!.siblings).toBe(1);
    expect(chain(messages).links[0]!.siblings).toBe(2);
  });

  it('닫힌 위임의 죽은 담당으로 교착을 세우지 않는다', () => {
    const live = new Set([FORGE, CODEX]);
    expect(chain([delegate('d1', 1, FORGE, [LINT])], live).end).toBe('deadlock');
    expect(chain([delegate('d1', 1, FORGE, [LINT]), said('r1', 2, LINT, report)], live).end).toBe('none');
  });
});

describe('WaitChainLine — 줄 끝의 시간은 기다린 시간이다', () => {
  beforeEach(() => {
    useAppStore.getState().reset();
    useAppStore.getState().set({ accounts: { [FORGE]: acc(FORGE, 'forge', 'agent') } });
  });
  afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });
  const old = (): MessageRow => {
    const m = ask('a1', 1, FORGE, null);
    return { ...m, createdAt: new Date(Date.now() - 4 * 3600_000 - 60_000).toISOString() };
  };

  it('한국어: 「4시간째 기다림」', () => {
    usePrefsStore.getState().setLocale('ko');
    render(<WaitChainLine chain={chain([old()])} />);
    expect(screen.getByTestId('wait-chain').textContent).toContain('4시간째 기다림');
  });

  it('1분이 안 됐으면 시간 조각을 그리지 않는다 — 「0분째 기다림」은 나오지 않는다', () => {
    const fresh = { ...ask('a1', 1, FORGE, null), createdAt: new Date(Date.now() - 20_000).toISOString() };
    usePrefsStore.getState().setLocale('ko');
    render(<WaitChainLine chain={chain([fresh])} />);
    const ko = screen.getByTestId('wait-chain').textContent ?? '';
    expect(ko).not.toContain('기다림');
    expect(ko).not.toContain('0분');
    cleanup();
    usePrefsStore.getState().setLocale('en');
    render(<WaitChainLine chain={chain([fresh])} />);
    expect(screen.getByTestId('wait-chain').textContent).not.toMatch(/waiting \d|0m/);
  });

  it('영어: running 이라 하지 않는다', () => {
    usePrefsStore.getState().setLocale('en');
    render(<WaitChainLine chain={chain([old()])} />);
    const text = screen.getByTestId('wait-chain').textContent ?? '';
    expect(text).toContain('waiting 4h');
    expect(text).not.toContain('running');
  });
});


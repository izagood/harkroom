/**
 * `lib/scrollAnchor.ts` 의 계산만 잰다 — 부호 하나로 뒤집히는 자리라 순수 함수로 떼어 뒀다
 * (`stickyBottom.test.ts` 와 같은 이유).
 */
import { describe, it, expect } from 'vitest';
import { pickAnchor, anchoredScrollTop, anchorShiftedScrollTop, needsAnchorFix } from '../src/lib/scrollAnchor';

const rows = [{ top: 0 }, { top: 100 }, { top: 250 }, { top: 600 }];

describe('pickAnchor', () => {
  it('시야에 걸친 첫 줄을 고른다', () => {
    // 120 을 보고 있으면 100 짜리 줄은 반쯤 지나갔다 — 다음 줄(250)이 시야의 첫 줄이다.
    expect(pickAnchor(rows, 120)).toEqual({ top: 250, offset: 130 });
  });

  it('줄의 맨 위에 정확히 서 있으면 그 줄을 고른다', () => {
    expect(pickAnchor(rows, 250)).toEqual({ top: 250, offset: 0 });
  });

  it('전부 위로 지나갔으면 마지막 줄을 고른다', () => {
    // 긴 메시지 하나가 화면을 다 채운 경우다. 붙잡을 것이 없다고 답하면 정작 가장 흔한
    // 자리에서 보정이 죽는다 — 그때도 그 줄이 기준이고, 음수 offset 이 그 사실을 담는다.
    expect(pickAnchor(rows, 900)).toEqual({ top: 600, offset: -300 });
  });

  it('줄이 없으면 붙잡지 않는다', () => {
    expect(pickAnchor([], 0)).toBeNull();
  });
});

describe('anchoredScrollTop', () => {
  it('그 줄이 같은 자리에 오도록 되돌린다', () => {
    // 위쪽에 30px 이 끼어들어 줄이 250 → 280 으로 밀렸다. 보던 자리를 지키려면 30 만큼 더 내린다.
    expect(anchoredScrollTop({ top: 250, offset: 130 }, 280)).toBe(150);
  });

  it('음수로 내려가지 않는다', () => {
    expect(anchoredScrollTop({ top: 100, offset: 300 }, 100)).toBe(0);
  });
});

describe('needsAnchorFix', () => {
  it('1px 미만은 건드리지 않는다', () => {
    expect(needsAnchorFix(100, 100.4)).toBe(false);
    expect(needsAnchorFix(100, 101)).toBe(true);
  });
});

/**
 * S2(증상 3, 관성 스크롤이 멈춘다): 기준 줄이 **움직인 만큼만** 고친다. 마지막 scroll 이벤트 뒤에
 * 관성으로 바뀐 `scrollTop` 은 사람의 몫이라 되감지 않는다.
 */
describe('anchorShiftedScrollTop', () => {
  it('줄 위치가 그대로면 scrollTop 이 스크롤로 바뀌었어도 쓰지 않는다', () => {
    // 400 에서 적어 둔 뒤 관성으로 460 까지 굴렀다. 줄(400)은 그대로다 — 옛 방식은 400 으로 되감았다.
    expect(anchorShiftedScrollTop({ top: 400, offset: 0 }, 400, 460)).toBeNull();
  });

  it('위에 줄이 끼어 offsetTop 이 +N 이면 scrollTop 에 N 을 더한다', () => {
    // 굴러간 거리(460)는 그대로 두고 밀린 30 만 더한다.
    expect(anchorShiftedScrollTop({ top: 400, offset: 0 }, 430, 460)).toBe(490);
  });

  it('위쪽이 줄면 그만큼 뺀다 — 음수로 내려가지 않는다', () => {
    expect(anchorShiftedScrollTop({ top: 400, offset: 0 }, 380, 460)).toBe(440);
    expect(anchorShiftedScrollTop({ top: 400, offset: 0 }, 100, 50)).toBe(0);
  });

  it('1px 미만의 움직임은 건드리지 않는다', () => {
    expect(anchorShiftedScrollTop({ top: 400, offset: 0 }, 400.4, 460)).toBeNull();
  });
});

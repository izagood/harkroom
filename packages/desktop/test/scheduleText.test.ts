import { describe, expect, it } from 'vitest';
import { translator } from '../src/i18n';
import { scheduleFailText, scheduleTimeText } from '../src/lib/scheduleText';

const NOW = new Date(2026, 11, 26, 11, 0);
const at = (...a: [number, number, number, number, number]) => new Date(...a).toISOString();

describe('예약 줄의 말', () => {
  it('오늘·내일은 상대어, 그 밖은 월·일, 해가 다르면 연도까지', () => {
    expect(scheduleTimeText(at(2026, 11, 26, 15, 5), 'ko', NOW)).toBe('오늘 오후 3:05');
    expect(scheduleTimeText(at(2026, 11, 27, 12, 45), 'ko', NOW)).toBe('내일 오후 12:45');
    expect(scheduleTimeText(at(2026, 11, 30, 9, 0), 'ko', NOW)).toBe('12월 30일 오전 9:00');
    expect(scheduleTimeText(at(2027, 0, 2, 9, 0), 'ko', NOW)).toBe('2027년 1월 2일 오전 9:00');
    expect(scheduleTimeText(at(2026, 11, 27, 12, 45), 'en', NOW)).toMatch(/^tomorrow 12:45/);
  });
  it('서버 코드는 사람 말로, 모르는 코드는 그대로 보이지 않는다', () => {
    const t = translator('ko');
    expect(scheduleFailText('forbidden', t)).toBe('이 채널에 글을 쓸 수 없다');
    expect(scheduleFailText('some_new_code', t)).toBe('까닭을 알 수 없다');
    expect(scheduleFailText('toString', t)).toBe('까닭을 알 수 없다');
  });
});

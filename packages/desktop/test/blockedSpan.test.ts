import { describe, expect, it } from 'vitest';
import { blockedSpanLabel } from '../src/lib/threadPlan';

describe('blockedSpanLabel', () => {
  it('큰 단위 둘까지 적고 0 은 뺀다', () => {
    expect([31, 60, 95, 1440, 1500].map((m) => blockedSpanLabel(m, 'ko'))).toEqual(['31분', '1시간', '1시간 35분', '1일', '1일 1시간']);
    expect(blockedSpanLabel(95, 'en')).toBe('1 hour 35 minutes');
  });
});

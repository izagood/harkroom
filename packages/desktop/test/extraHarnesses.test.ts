import { EXTRA_HARNESSES, RUNNABLE_HARNESSES } from '@harkroom/shared';
import { describe, expect, it } from 'vitest';

import { harnessChoices } from '../src/lib/extraHarnesses';

describe('harnessChoices', () => {
  it('꺼져 있으면 안 쓰는 하네스를 빼고, 켜면 전부 돌아온다', () => {
    expect(harnessChoices('claude-code', false).map((c) => c.value)).toEqual(['claude-code', 'codex']);
    expect(harnessChoices('claude-code', true)).toEqual(RUNNABLE_HARNESSES.map((value) => ({ value, off: false })));
  });

  it('이미 그 하네스면 꺼짐 표지를 달고 남긴다', () => {
    for (const h of EXTRA_HARNESSES) {
      expect(harnessChoices(h, false).filter((c) => c.off)).toEqual([{ value: h, off: true }]);
    }
  });

  it('러너가 못 돌리는 이름이 저장돼 있어도 첫 줄인 척하지 않고 남긴다', () => {
    expect(harnessChoices('gemini', false)).toEqual([
      { value: 'claude-code', off: false }, { value: 'codex', off: false }, { value: 'gemini', off: true },
    ]);
  });
});

import { describe, expect, it } from 'vitest';
import { readObjectiveMeta } from '../src/index.js';

describe('readObjectiveMeta', () => {
  it('두 값만 읽는다', () => {
    expect(readObjectiveMeta({ objective: 'done' })).toBe('done');
    expect(readObjectiveMeta({ objective: 'waiting', kind: 'report' })).toBe('waiting');
  });
  it('칸이 없거나 모르는 값이면 null', () => {
    for (const meta of [null, undefined, {}, { objective: 'Done' }, { objective: true }, { objective: null }]) {
      expect(readObjectiveMeta(meta)).toBeNull();
    }
  });
});

import { describe, expect, it } from 'vitest';
import { formatModelValue, pickedHarness } from './threadModels';

/** H8b — 스레드 칩은 기본 하네스 밖 하네스를 골랐을 때만 하네스를 맨 앞에 적는다. */
describe('thread model value with harness', () => {
  it('names a non-default harness first', () => {
    expect(formatModelValue({ model: 'gpt-5', effort: 'high', harness: 'codex', currentHarness: 'claude-code' })).toBe('codex · gpt-5 · high');
    expect(formatModelValue({ model: null, effort: null, harness: 'codex', currentHarness: 'claude-code' })).toBe('codex');
  });
  it('keeps the old label on the default harness', () => {
    expect(formatModelValue({ model: 'opus', effort: null, harness: 'claude-code', currentHarness: 'claude-code' })).toBe('opus');
    expect(pickedHarness({ model: null, effort: null, harness: 'claude-code', currentHarness: 'claude-code' })).toBeNull();
    expect(formatModelValue({ model: null, effort: null })).toBeNull();
  });
});

import { describe, it, expect } from 'vitest';
import { translator } from '../src/i18n';

describe('외부 도구 문구', () => {
  it('쓰는 에이전트가 하나면 영어도 단수다', () => {
    expect(translator('en')('mcpLogin.agents', { count: 1 })).toBe('Used by 1 agent');
    expect(translator('en')('mcpLogin.agents', { count: 2 })).toBe('Used by 2 agents');
    expect(translator('ko')('mcpLogin.agents', { count: 1 })).toBe('쓰는 에이전트 1');
  });
});

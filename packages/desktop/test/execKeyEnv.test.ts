/**
 * 추가 설정(env) 판정 — 앱이 보내기 전에 보는 규칙과 서버·러너의 정본(`exec_key_env.rs`)이 같은지 재고, 거절되는 입력을 재현한다.
 * 갈리면 앱이 되는 이름을 막거나, 안 되는 이름을 보내 까닭 모를 거절로 돌아간다.
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { ENV_ALLOWED, ENV_MAX, ENV_VALUE_MAX, keyValueOk, MODEL_MAX, modelOk, parseEnvLines } from '../src/lib/execKeyEnv';

const RS = readFileSync(path.resolve(import.meta.dirname, '../../../crates/harkroom-proto/src/exec_key_env.rs'), 'utf8');
const list = (name: string): string[] => {
  const body = new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\];`).exec(RS)?.[1];
  if (body === undefined) throw new Error(`${name} 을 못 읽었다 — 선언 모양이 바뀌었나`);
  return [...body.matchAll(/"([^"]+)"/g)].map((m) => m[1]!);
};
const num = (name: string): number => Number(new RegExp(`pub const ${name}: usize = (\\d+);`).exec(RS)?.[1]);

describe('서버 정본과 같은 규칙', () => {
  it('받는 이름과 상한이 같다', () => {
    expect([...ENV_ALLOWED]).toEqual(list('ENV_ALLOWED'));
    expect([ENV_MAX, ENV_VALUE_MAX, MODEL_MAX]).toEqual([num('ENV_MAX'), num('ENV_VALUE_MAX'), num('MODEL_MAX')]);
  });

  it('금지 이름과 비밀 꼴은 하나도 지나지 않는다', () => {
    for (const n of [...list('ENV_DENIED'), ...list('ENV_SECRET_SUFFIXES').map((s) => `X${s}`)]) {
      expect(parseEnvLines(`${n}=1`).problems, n).toHaveLength(1);
    }
  });
});

describe('parseEnvLines', () => {
  it('빈 줄·# 줄은 건너뛰고 따옴표와 export 머리를 뗀다', () => {
    expect(parseEnvLines('MAX_THINKING_TOKENS=16000\n\n# note\nexport CLAUDE_CODE_AUTO_MODE_SERVER="0"')).toEqual({
      env: { MAX_THINKING_TOKENS: '16000', CLAUDE_CODE_AUTO_MODE_SERVER: '0' }, problems: [],
    });
  });

  it.each([
    ['nope', { kind: 'format', line: 1 }],
    ['lower=1', { kind: 'format', line: 1 }],
    ['=1', { kind: 'format', line: 1 }],
    ['ANTHROPIC_BASE_URL=https://gw.example.com', { kind: 'address', line: 1, name: 'ANTHROPIC_BASE_URL' }],
    ['ANTHROPIC_API_KEY=x', { kind: 'key', line: 1, name: 'ANTHROPIC_API_KEY' }],
    ['ANTHROPIC_AUTH_TOKEN=x', { kind: 'key', line: 1, name: 'ANTHROPIC_AUTH_TOKEN' }],
    ['OTHER_SECRET=x', { kind: 'secret', line: 1, name: 'OTHER_SECRET' }],
    ['API_TIMEOUT_MS=600000', { kind: 'unknown', line: 1, name: 'API_TIMEOUT_MS' }],
    [`ANTHROPIC_MODEL=${'가'.repeat(86)}`, { kind: 'value', line: 1, name: 'ANTHROPIC_MODEL' }],
    ['ANTHROPIC_MODEL=a\tb', { kind: 'value', line: 1, name: 'ANTHROPIC_MODEL' }],
  ])('%s 는 까닭과 함께 막힌다', (text, problem) => {
    expect(parseEnvLines(text)).toEqual({ env: {}, problems: [problem] });
  });

  it('문제가 여럿이면 전부 돌려준다', () => {
    expect(parseEnvLines('A=1\nMAX_THINKING_TOKENS=1\nB=2').problems.map((p) => 'line' in p && p.line)).toEqual([1, 3]);
  });
});

it('모델과 키는 빈칸 없는 한 낱말, 빈 칸은 탓하지 않는다', () => {
  for (const ok of [modelOk, keyValueOk]) {
    expect(ok('')).toBe(true);
    expect(ok(' a-b/c ')).toBe(true);
    expect(ok('a b')).toBe(false);
  }
  expect(modelOk('m'.repeat(MODEL_MAX + 1))).toBe(false);
});

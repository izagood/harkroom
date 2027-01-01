/**
 * 추가 설정(env) 판정 — 이름은 자유이고, 앱이 보내기 전에 막는 것이 서버·러너의 정본(`exec_key_env.rs`)과 같은지 잰다.
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { ENV_TOTAL_MAX, ENV_VALUE_MAX, KEYLESS_ENV, keyValueOk, MODEL_MAX, modelOk, parseEnvLines } from '../src/lib/execKeyEnv';

const RS = readFileSync(path.resolve(import.meta.dirname, '../../../crates/harkroom-proto/src/exec_key_env.rs'), 'utf8');
const num = (name: string): number => {
  const body = new RegExp(`pub const ${name}: usize = ([\\d *]+);`).exec(RS)?.[1];
  if (body === undefined) throw new Error(`${name} 을 못 읽었다 — 선언 모양이 바뀌었나`);
  return body.split('*').reduce((n, x) => n * Number(x), 1);
};

it('상한과 막는 이름이 서버 정본과 같다', () => {
  expect([ENV_TOTAL_MAX, ENV_VALUE_MAX, MODEL_MAX]).toEqual([num('ENV_TOTAL_MAX'), num('ENV_VALUE_MAX'), num('MODEL_MAX')]);
  expect(RS).toContain('name == "CLAUDE_CONFIG_DIR" || name.starts_with("HARKROOM_")');
});

it('키 없이 고칠 수 있는 이름이 서버와 같다', () => {
  const rs = readFileSync(path.resolve(import.meta.dirname, '../../../crates/harkroom-server/src/core/exec_key_edit.rs'), 'utf8');
  const list = /pub const KEYLESS_ENV: &\[&str\] = &\[([^\]]+)\];/.exec(rs)?.[1] ?? '';
  expect([...list.matchAll(/"(\w+)"/g)].map((m) => m[1])).toEqual(KEYLESS_ENV);
});

describe('parseEnvLines', () => {
  it('빈 줄·# 줄은 건너뛰고 따옴표와 export 머리를 뗀다', () => {
    expect(parseEnvLines('MAX_THINKING_TOKENS=16000\n\n# note\nexport CLAUDE_CODE_AUTO_MODE_SERVER="0"')).toEqual({
      env: { MAX_THINKING_TOKENS: '16000', CLAUDE_CODE_AUTO_MODE_SERVER: '0' }, problems: [],
    });
  });

  it.each([
    ['API_TIMEOUT_MS=600000', 'API_TIMEOUT_MS', '600000'],
    ['HTTPS_PROXY=http://proxy.example.com:8080', 'HTTPS_PROXY', 'http://proxy.example.com:8080'],
    ['my_lower=a b=c', 'my_lower', 'a b=c'],
    ['MY_CUSTOM_KEY=v', 'MY_CUSTOM_KEY', 'v'],
    ['ANTHROPIC_BASE_URL=https://gw.example.com', 'ANTHROPIC_BASE_URL', 'https://gw.example.com'],
    ['TABBED=a\tb', 'TABBED', 'a\tb'],
    ['EMPTY=', 'EMPTY', ''],
    [`LONG=${'가'.repeat(2000)}`, 'LONG', '가'.repeat(2000)],
  ])('%s 는 된다', (text, name, value) => {
    expect(parseEnvLines(text)).toEqual({ env: { [name]: value }, problems: [] });
  });

  it.each([
    ['nope', { kind: 'format', line: 1 }],
    ['=1', { kind: 'format', line: 1 }],
    ['HARKROOM_TURN_ID=x', { kind: 'reserved', line: 1, name: 'HARKROOM_TURN_ID' }],
    ['CLAUDE_CONFIG_DIR=/x', { kind: 'reserved', line: 1, name: 'CLAUDE_CONFIG_DIR' }],
    [`BIG=${'a'.repeat(ENV_VALUE_MAX + 1)}`, { kind: 'value', line: 1, name: 'BIG' }],
  ])('성립하지 않는 줄은 까닭과 함께 막힌다(%#)', (text, problem) => {
    expect(parseEnvLines(text)).toEqual({ env: {}, problems: [problem] });
  });

  it('개수로는 막지 않고, 합계가 넘치면 막는다', () => {
    const many = Array.from({ length: 200 }, (_, i) => `N${i}=v`).join('\n');
    expect(parseEnvLines(many).problems).toEqual([]);
    const big = ['A', 'B', 'C', 'D'].map((n) => `${n}=${'a'.repeat(ENV_VALUE_MAX)}`).join('\n');
    expect(parseEnvLines(big).problems).toEqual([{ kind: 'tooBig' }]);
  });

  it('문제가 여럿이면 전부 돌려준다', () => {
    expect(parseEnvLines('a\nOK=1\nb').problems.map((p) => 'line' in p && p.line)).toEqual([1, 3]);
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

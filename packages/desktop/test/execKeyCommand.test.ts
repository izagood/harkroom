/** claude 명령 판정 — 앱이 보내기 전에 막는 것이 정본(`exec_key_command.rs`)과 같은지, 줄마다 까닭을 대는지 잰다. */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  ARG_VALUE_MAX, AUTO_MODEL_ENV, AUTO_SERVER_ENV, commandOf, envConflicts, envNameRefused, ISOLATION_ENV, isolationOn, LOCKED_ALIASES, parseArgLines,
  REFUSED_ENV_NAMES, REFUSED_ENV_PARTS, sameCommand,
} from '../src/lib/execKeyCommand';

const RS = readFileSync(path.resolve(import.meta.dirname, '../../../crates/harkroom-proto/src/exec_key_command.rs'), 'utf8');
const list = (re: RegExp): string[] => {
  const body = re.exec(RS)?.[1];
  if (body === undefined) throw new Error(`${re} 를 못 읽었다 — 선언 모양이 바뀌었나`);
  return [...body.matchAll(/"([^"]+)"/g)].map((m) => m[1]!);
};
const RULES = {
  permissionModes: ['auto'],
  args: [...(/pub const ARGS: [^=]+= &\[([\s\S]*?)\n\];/.exec(RS)?.[1] ?? '').matchAll(/\("([^"]+)", (true|false)\)/g)].map((m) => ({ name: m[1]!, value: m[2] === 'true' })),
  lockedArgs: list(/pub const LOCKED_ARGS: [^=]+= &\[([^\]]+)\];/),
};

it('목록으로 오지 않는 규칙이 정본과 같다', () => {
  expect(RULES.args.length).toBeGreaterThan(0);
  expect(LOCKED_ALIASES).toEqual(list(/const LOCKED_ALIASES: [^=]+= &\[([^\]]+)\];/));
  expect(REFUSED_ENV_PARTS).toEqual(list(/const PARTS: [^=]+= &\[([^\]]+)\];/));
  expect(REFUSED_ENV_NAMES).toEqual(list(/matches!\(n\.as_str\(\), ([^)]+)\)/));
  expect([ISOLATION_ENV, AUTO_SERVER_ENV, AUTO_MODEL_ENV]).toEqual(['ISOLATION_ENV', 'AUTO_SERVER_ENV', 'AUTO_MODEL_ENV'].map((n) => list(new RegExp(`pub const ${n}: &str = ([^;]+);`))[0]));
  expect(ARG_VALUE_MAX).toBe(Number(/pub const ARG_VALUE_MAX: usize = (\d+);/.exec(RS)?.[1]));
});

describe('parseArgLines', () => {
  it('한 줄에 하나씩 `--이름=값` 으로 고친다', () => {
    expect(parseArgLines('--verbose\n\n --fallback-model  m-1 \n--tools=Read Edit', RULES)).toEqual({ args: ['--verbose', '--fallback-model=m-1', '--tools=Read Edit'], problems: [] });
  });
  it.each([
    ['--permission-mode bypassPermissions', 'bypass', '--permission-mode'],
    ['--dangerously-skip-permissions', 'bypass', '--dangerously-skip-permissions'],
    ['--tools=bypass_permissions', 'bypass', '--tools'],
    ['--permission-mode auto', 'locked', '--permission-mode'],
    ['--mcp-config=/x.json', 'locked', '--mcp-config'],
    ['-r', 'locked', '-r'],
    ['--add-dri /x', 'unknown', '--add-dri'],
    ['secret-looking-word', 'unknown', ''],
    ['--api-key:sk-abc', 'unknown', ''],
    ['--fallback-model', 'value', '--fallback-model'],
    ['--fallback-model --verbose', 'value', '--fallback-model'],
    ['--verbose=1', 'value', '--verbose'],
    [`--tools ${'a'.repeat(ARG_VALUE_MAX + 1)}`, 'value', '--tools'],
  ])('막는 줄: %s', (line, kind, name) => {
    expect(parseArgLines(`\n${line}`, RULES)).toEqual({ args: [], problems: [{ kind, line: 2, name }] });
  });
  it('같은 인자가 두 번이면 뒤의 줄을 짚는다', () => {
    expect(parseArgLines('--verbose\n--verbose', RULES).problems).toEqual([{ kind: 'twice', line: 2, name: '--verbose' }]);
  });
});

describe('환경변수와 함께', () => {
  it('경계를 바꾸는 이름은 모드와 상관없이 막는다', () => {
    expect(envNameRefused('claude_code_permission_x')).toBe(true);
    expect(envNameRefused('MY_PERMISSION')).toBe(false);
    expect(envConflicts({ BUN_OPTIONS: null }, false, true)).toEqual([{ kind: 'refused', name: 'BUN_OPTIONS' }]);
  });
  it('auto 에서만 격리·안내 화면·빈 판정 모델을 막는다', () => {
    const env = { [ISOLATION_ENV]: '1', [AUTO_SERVER_ENV]: 'true', [AUTO_MODEL_ENV]: ' ' };
    expect(envConflicts(env, false, true)).toEqual([]);
    expect(envConflicts(env, true, true).map((c) => c.kind)).toEqual(['isolation', 'server', 'model']);
    expect(envConflicts({ [ISOLATION_ENV]: 'off', [AUTO_SERVER_ENV]: '0', [AUTO_MODEL_ENV]: 'm' }, true, true)).toEqual([]);
  });
  it('가려진 격리 값은 서버가 읽어 준 것으로 판정한다', () => {
    expect(envConflicts({ [ISOLATION_ENV]: null }, true, true).map((c) => c.kind)).toEqual(['isolation']);
    expect(envConflicts({ [ISOLATION_ENV]: null }, true, false)).toEqual([]);
    expect([isolationOn({}, false, true), isolationOn({ [ISOLATION_ENV]: null }, false, false), isolationOn({ [ISOLATION_ENV]: '0' }, false, true), isolationOn({}, true, true)]).toEqual([true, false, false, false]);
  });
});

it('둘 다 기본값이면 null 이고, 같은 명령을 가려낸다', () => {
  expect(commandOf(false, [])).toBeNull();
  expect(sameCommand(null, commandOf(false, []))).toBe(true);
  expect(sameCommand(commandOf(true, []), null)).toBe(false);
  expect(sameCommand(commandOf(true, ['--verbose']), commandOf(true, ['--verbose']))).toBe(true);
});

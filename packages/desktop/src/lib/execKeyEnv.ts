/**
 * 커스텀 키 줄의 추가 설정(env)·모델·키 값 — **보내기 전에** 보는 판정.
 *
 * 정본은 서버·오퍼레이터·러너가 쓰는 `crates/harkroom-proto/src/exec_key_env.rs` 다. 이름은 자유다. 환경변수로 성립하지 않는
 * 줄과 harkroom 이 턴마다 직접 채우는 이름만 막는다. 보낸 뒤에는 키 칸이 비어 있으므로 여기서 먼저 봐서 어느 줄이 왜 안 되는지
 * 말한다. 상한과 막는 이름이 정본과 갈리면 `test/execKeyEnv.test.ts` 가 빨개진다.
 */

/** 이름·값을 모두 더한 상한(바이트). */
export const ENV_TOTAL_MAX = 256 * 1024;
/** 값 하나의 상한(바이트). */
export const ENV_VALUE_MAX = 64 * 1024;
export const MODEL_MAX = 120;

/**
 * 넣은 키를 고칠 때 키를 다시 넣지 않고 더하거나 바꿀 수 있는 이름. 서버 `core/exec_key_edit.rs` 의 `KEYLESS_ENV` 와 같다(시험이 견준다).
 */
export const KEYLESS_ENV: readonly string[] = [
  'ANTHROPIC_MODEL',
  'ANTHROPIC_DEFAULT_HAIKU_MODEL',
  'ANTHROPIC_DEFAULT_SONNET_MODEL',
  'ANTHROPIC_DEFAULT_OPUS_MODEL',
  'CLAUDE_CODE_AUTO_MODE_MODEL',
  'CLAUDE_CODE_AUTO_COMPACT_WINDOW',
  'CLAUDE_CODE_AUTO_MODE_SERVER',
  'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC',
  'CLAUDE_CODE_MAX_OUTPUT_TOKENS',
  'CLAUDE_CODE_SUBAGENT_MODEL',
  'MAX_THINKING_TOKENS',
  'DISABLE_TELEMETRY',
  'DISABLE_ERROR_REPORTING',
  'DISABLE_AUTOUPDATER',
  'DISABLE_PROMPT_CACHING',
];

/** harkroom 이 턴마다 직접 채우는 이름 — 덮으면 턴이 서지 않는다. */
export const envNameReserved = (name: string): boolean => name === 'CLAUDE_CONFIG_DIR' || name.startsWith('HARKROOM_');

/** 받지 않는 줄 하나. 값은 싣지 않는다 — 이름과 줄 번호(1부터)만. */
export type EnvProblem =
  /** `이름=값` 꼴이 아니다. 무엇을 적었는지 모르므로(값일 수도 있다) 줄 번호만 준다. */
  | { kind: 'format'; line: number }
  /** harkroom 이 채우는 이름 · 값이 너무 길다. */
  | { kind: 'reserved' | 'value'; line: number; name: string }
  | { kind: 'tooBig' };

const bytes = (s: string): number => new TextEncoder().encode(s).length;

/** 모델 이름 — 러너가 받는 꼴(서버 `thread_model_set.rs` 의 `axis_valid`). 빈 칸은 「안 정함」이라 된다. */
export function modelOk(raw: string): boolean {
  const m = raw.trim();
  return m === '' || (m.length <= MODEL_MAX && /^[A-Za-z0-9][A-Za-z0-9._:/[\]-]*$/.test(m));
}

/** 키 값 — 빈칸 없는 한 줄(서버 `key_line` 과 같다). 빈 칸은 아직 안 적은 것이라 탓하지 않는다. */
export function keyValueOk(raw: string): boolean {
  return !/[\p{Cc}\s]/u.test(raw.trim());
}

/**
 * `이름=값` 한 줄씩 → env 와 받지 않는 줄 전부. 빈 줄·`#` 줄은 건너뛰고, 셸에서 옮긴 `export ` 머리와 감싼 따옴표는 뗀다.
 * `problems` 가 비었을 때만 보낸다.
 */
export function parseEnvLines(text: string): { env: Record<string, string>; problems: EnvProblem[] } {
  // 이름이 자유라 `__proto__` 도 보통 이름이다.
  const env = new Map<string, string>();
  const problems: EnvProblem[] = [];
  text.split('\n').forEach((raw, i) => {
    const line = raw.trim().replace(/^export\s+/, '');
    if (line === '' || line.startsWith('#')) return;
    const at = i + 1;
    const eq = line.indexOf('=');
    const name = eq > 0 ? line.slice(0, eq).trim() : '';
    if (name === '' || line.includes('\0')) { problems.push({ kind: 'format', line: at }); return; }
    let value = line.slice(eq + 1).trim();
    if (value.length >= 2 && ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'")))) {
      value = value.slice(1, -1);
    }
    if (envNameReserved(name)) problems.push({ kind: 'reserved', line: at, name });
    else if (bytes(value) > ENV_VALUE_MAX) problems.push({ kind: 'value', line: at, name });
    else env.set(name, value);
  });
  if ([...env].reduce((n, [k, v]) => n + bytes(k) + bytes(v), 0) > ENV_TOTAL_MAX) problems.push({ kind: 'tooBig' });
  return { env: Object.fromEntries(env), problems };
}

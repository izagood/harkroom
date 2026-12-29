/**
 * 커스텀 키 줄의 추가 설정(env)·모델·키 값 — **보내기 전에** 보는 판정.
 *
 * 정본은 서버·러너가 쓰는 `crates/harkroom-proto/src/exec_key_env.rs` 다. 서버는 하나라도 어긋나면 칸 이름만 돌려주고
 * 전부 거절하며, 보낸 뒤에는 키 칸이 비어 있다. 그래서 같은 규칙을 여기서 먼저 봐서 어느 줄의 무엇이 왜 안 되는지 말한다.
 * 이름 목록과 상한이 정본과 갈리면 `test/execKeyEnv.test.ts` 가 빨개진다. 여기서 이름을 더해도 서버는 받지 않는다.
 */

export const ENV_ALLOWED: readonly string[] = [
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
export const ENV_MAX = 16;
export const ENV_VALUE_MAX = 256;
export const MODEL_MAX = 120;
const SECRET_SUFFIXES = ['_KEY', '_TOKEN', '_SECRET', '_PASSWORD'];

/** 받지 않는 줄 하나. 값은 싣지 않는다 — 이름과 줄 번호(1부터)만. */
export type EnvProblem =
  /** `이름=값` 꼴이 아니다. 무엇을 적었는지 모르므로(값일 수도 있다) 줄 번호만 준다. */
  | { kind: 'format'; line: number }
  /** 다른 칸에 넣을 것 — 주소 칸 · 키 칸. */
  | { kind: 'address' | 'key'; line: number; name: string }
  /** 비밀로 읽히는 이름 · 목록에 없는 이름 · 값이 길거나 제어 문자가 있다. */
  | { kind: 'secret' | 'unknown' | 'value'; line: number; name: string }
  | { kind: 'tooMany' };

function nameProblem(name: string): 'address' | 'key' | 'secret' | 'unknown' | null {
  if (ENV_ALLOWED.includes(name)) return null;
  if (name === 'ANTHROPIC_BASE_URL') return 'address';
  if (name === 'ANTHROPIC_AUTH_TOKEN' || name === 'ANTHROPIC_API_KEY') return 'key';
  return SECRET_SUFFIXES.some((s) => name.endsWith(s)) ? 'secret' : 'unknown';
}

const envValueOk = (v: string): boolean => new TextEncoder().encode(v).length <= ENV_VALUE_MAX && !/\p{Cc}/u.test(v);

/** 모델 이름 — 빈칸 없는 한 낱말. 빈 칸은 「안 정함」이라 된다. */
export function modelOk(raw: string): boolean {
  const m = raw.trim();
  return [...m].length <= MODEL_MAX && !/[\p{Cc}\s]/u.test(m);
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
  const env: Record<string, string> = {};
  const problems: EnvProblem[] = [];
  text.split('\n').forEach((raw, i) => {
    const line = raw.trim().replace(/^export\s+/, '');
    if (line === '' || line.startsWith('#')) return;
    const at = i + 1;
    const eq = line.indexOf('=');
    const name = eq > 0 ? line.slice(0, eq).trim() : '';
    if (!/^[A-Z][A-Z0-9_]{0,63}$/.test(name)) { problems.push({ kind: 'format', line: at }); return; }
    let value = line.slice(eq + 1).trim();
    if (value.length >= 2 && ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'")))) {
      value = value.slice(1, -1);
    }
    const bad = nameProblem(name) ?? (envValueOk(value) ? null : 'value');
    if (bad) problems.push({ kind: bad, line: at, name });
    else env[name] = value;
  });
  if (Object.keys(env).length > ENV_MAX) problems.push({ kind: 'tooMany' });
  return { env, problems };
}

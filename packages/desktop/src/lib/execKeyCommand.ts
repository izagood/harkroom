/**
 * API 키의 claude 명령(권한 모드·추가 인자) — **보내기 전에** 보는 판정.
 *
 * 정본은 `crates/harkroom-proto/src/exec_key_command.rs` 다. 받는 인자와 잠긴 인자는 서버가 `commandRules` 로 준 목록을 쓰고,
 * 여기에는 목록으로 오지 않는 것(다른 표기·막는 환경변수 이름·격리 스위치)만 적는다. 정본과 갈리면 `test/execKeyCommand.test.ts` 가
 * 빨개진다. 여기서 놓친 것은 서버가 저장할 때 거절한다.
 */
import type { ExecKeyCommand, ExecKeyCommandRules } from './api';

/** 인자 값 하나의 상한(글자). */
export const ARG_VALUE_MAX = 500;
/** 잠긴 인자의 다른 표기. */
export const LOCKED_ALIASES: readonly string[] = ['-r', '-c', '--allowed-tools', '--disallowed-tools'];
/** 하위 프로세스의 키 격리 스위치. */
export const ISOLATION_ENV = 'CLAUDE_CODE_SUBPROCESS_ENV_SCRUB';
/** auto 의 안내 화면 스위치. */
export const AUTO_SERVER_ENV = 'CLAUDE_CODE_AUTO_MODE_SERVER';
/** auto 가 명령을 판정할 때 쓰는 모델. */
export const AUTO_MODEL_ENV = 'CLAUDE_CODE_AUTO_MODE_MODEL';
/** 권한 검사·설정의 경계를 바꾸는 이름의 조각 — `CLAUDE_` 로 시작하는 이름에서만 본다. */
export const REFUSED_ENV_PARTS: readonly string[] = [
  'PERMISSION', 'BYPASS', 'DANGEROUS', 'MANAGED_SETTINGS', 'SERVE_SETTINGS', 'REMOTE_SETTINGS', 'SAFE_MODE', 'MCP_CONFIG', 'PLUGIN_DIR', 'PLUGIN_SEED_DIR',
];
export const REFUSED_ENV_NAMES: readonly string[] = ['BUN_OPTIONS', 'CLAUDE_CODE_SIMPLE'];

/** 받지 않는 줄. 값은 싣지 않는다 — 이름과 줄 번호(1부터)만. */
export interface CommandProblem {
  kind: 'bypass' | 'locked' | 'unknown' | 'value' | 'twice';
  line: number;
  name: string;
}

/** 이름으로 보일 수 있는 꼴. `--이름:값` 처럼 붙여 적은 값이 이름으로 읽혀 화면에 나오지 않게 한다. */
const ARG_NAME = /^--?[A-Za-z0-9][A-Za-z0-9-]*$/;

const saysBypass = (s: string): boolean => /bypasspermission|skippermission|dangerously/.test(s.replace(/[-_]/g, '').toLowerCase());

/**
 * 한 줄에 인자 하나(`--이름`·`--이름=값`·`--이름 값`) → 보낼 낱말과 받지 않는 줄. 값은 그 줄의 나머지 전부다.
 * `problems` 가 비었을 때만 보낸다.
 */
export function parseArgLines(text: string, rules: ExecKeyCommandRules): { args: string[]; problems: CommandProblem[] } {
  const args: string[] = [];
  const problems: CommandProblem[] = [];
  const seen = new Set<string>();
  text.split('\n').forEach((raw, i) => {
    const line = raw.trim();
    if (line === '') return;
    const cut = /^([^\s=]+)(?:=|\s+|$)([\s\S]*)$/.exec(line);
    const name = cut?.[1] ?? '';
    const value = (cut?.[2] ?? '').trim();
    const bad = (kind: CommandProblem['kind']) => { problems.push({ kind, line: i + 1, name: ARG_NAME.test(name) ? name.slice(0, 64) : '' }); };
    if (saysBypass(line)) { bad('bypass'); return; }
    if (rules.lockedArgs.includes(name) || LOCKED_ALIASES.includes(name)) { bad('locked'); return; }
    const rule = rules.args.find((a) => a.name === name);
    if (!rule) { bad('unknown'); return; }
    if (seen.has(name)) { bad('twice'); return; }
    seen.add(name);
    if (!rule.value) {
      if (line !== name) { bad('value'); return; }
      args.push(name);
      return;
    }
    if (value === '' || value.startsWith('-') || [...value].length > ARG_VALUE_MAX || /\p{Cc}/u.test(value)) { bad('value'); return; }
    args.push(`${name}=${value}`);
  });
  return { args, problems };
}

/** 추가 설정에 적을 수 없는 이름인가 — 권한 검사와 설정의 경계를 바꾼다. */
export function envNameRefused(name: string): boolean {
  const n = name.toUpperCase();
  return REFUSED_ENV_NAMES.includes(n) || (n.startsWith('CLAUDE_') && REFUSED_ENV_PARTS.some((p) => n.includes(p)));
}

const isOff = (v: string): boolean => ['0', 'false', 'no', 'off'].includes(v.trim().toLowerCase());

export type EnvConflict = { kind: 'refused' | 'isolation' | 'server' | 'model'; name: string };

/**
 * 명령과 추가 설정을 함께 본다. 값이 `null` 이면 저장된 값을 그대로 쓴다는 뜻이라 내용을 모른다 — 격리 스위치만 서버가 읽어 준
 * `storedIsolation` 으로 판정하고, 나머지는 서버에 맡긴다.
 */
export function envConflicts(env: Readonly<Record<string, string | null>>, auto: boolean, storedIsolation: boolean): EnvConflict[] {
  const out: EnvConflict[] = Object.keys(env).filter(envNameRefused).map((name) => ({ kind: 'refused', name }));
  if (!auto) return out;
  const at = (n: string): string | null | undefined => (Object.hasOwn(env, n) ? env[n] : undefined);
  const iso = at(ISOLATION_ENV);
  if (typeof iso === 'string' ? !isOff(iso) : iso === null && storedIsolation) out.push({ kind: 'isolation', name: ISOLATION_ENV });
  const server = at(AUTO_SERVER_ENV);
  if (typeof server === 'string' && !isOff(server)) out.push({ kind: 'server', name: AUTO_SERVER_ENV });
  if (at(AUTO_MODEL_ENV)?.trim() === '') out.push({ kind: 'model', name: AUTO_MODEL_ENV });
  return out;
}

/** 격리가 켜진 채 도는가 — 고친 명령이 auto 면 늘 꺼진다. */
export function isolationOn(env: Readonly<Record<string, string | null>>, auto: boolean, storedIsolation: boolean): boolean {
  if (auto) return false;
  const iso = Object.hasOwn(env, ISOLATION_ENV) ? env[ISOLATION_ENV] : undefined;
  return iso === undefined || (iso === null ? storedIsolation : !isOff(iso));
}

/** 둘 다 기본값이면 `null`(되돌린 것과 같다). */
export function commandOf(auto: boolean, args: readonly string[]): ExecKeyCommand | null {
  return auto || args.length > 0 ? { permissionMode: auto ? 'auto' : null, args: [...args] } : null;
}

export function sameCommand(a: ExecKeyCommand | null, b: ExecKeyCommand | null): boolean {
  return (a?.permissionMode ?? null) === (b?.permissionMode ?? null) && (a?.args ?? []).join('\n') === (b?.args ?? []).join('\n');
}

import { desktopOs, type DesktopOs } from './platform';

/**
 * 설정 › Operators 가 보여 주는 등록 명령.
 *
 * 앱은 PATH 에 아무것도 깔지 않으므로 맨 이름(`harkroom-operator`)은 첫 설치 기기에서 `command not found` 다(10-27).
 * 앱이 지금 오퍼레이터를 띄우는 실제 경로(Tauri `operator_cli_path`)를 앞에 쓰고, 그 경로를 모르거나 임시 경로면
 * **그 OS 의 기본 설치 경로**로 물러선다(L1a — 전에는 OS 와 무관하게 맥 경로였다).
 *
 * - macOS·Linux: POSIX 셸. 공백이 든 경로는 작은따옴표로 감싼다. Linux 기본은 deb 이 사이드카를 까는 `/usr/bin`.
 *   AppImage 는 실행 중에만 있는 마운트 경로를 `operator_cli_path` 가 주는데, `register` 는 한 번 돌고 끝나는 명령이라
 *   앱이 떠 있는 동안 붙여 넣으면 그대로 돈다.
 * - Windows: 기본 터미널인 PowerShell 꼴. 따옴표로 감싼 경로는 `&` 를 앞에 둬야 실행된다. 기본은 NSIS 사용자별 설치
 *   자리(`%LOCALAPPDATA%\Harkroom`).
 */
export const DEFAULT_OPERATOR_CLI_PATH = '/Applications/Harkroom.app/Contents/MacOS/harkroom-operator';
export const DEFAULT_OPERATOR_CLI_PATH_LINUX = '/usr/bin/harkroom-operator';
/** PowerShell 이 펼치는 꼴 그대로 쓴다 — 큰따옴표 안에서만 `$env:` 가 펼쳐진다. */
export const DEFAULT_OPERATOR_CLI_PATH_WINDOWS = '$env:LOCALAPPDATA\\Harkroom\\harkroom-operator.exe';

export function shellQuote(arg: string): string {
  return /^[A-Za-z0-9_./:@%+=,-]+$/.test(arg) ? arg : `'${arg.replace(/'/g, `'\\''`)}'`;
}

/** PowerShell 한 낱말. 작은따옴표 안에서는 아무것도 펼쳐지지 않고 `'` 만 `''` 로 적는다. */
export function powershellQuote(arg: string): string {
  return /^[A-Za-z0-9_./:@%+=,\\-]+$/.test(arg) ? arg : `'${arg.replace(/'/g, "''")}'`;
}

export function defaultOperatorCliPath(os: DesktopOs): string {
  if (os === 'linux') return DEFAULT_OPERATOR_CLI_PATH_LINUX;
  if (os === 'windows') return DEFAULT_OPERATOR_CLI_PATH_WINDOWS;
  return DEFAULT_OPERATOR_CLI_PATH;
}

export function operatorRegisterCommand(cliPath: string | null, baseUrl: string, code: string, os: DesktopOs = desktopOs()): string {
  if (os === 'windows') {
    const head = cliPath ? `& ${powershellQuote(cliPath)}` : `& "${DEFAULT_OPERATOR_CLI_PATH_WINDOWS}"`;
    return `${head} register ${powershellQuote(baseUrl)} ${powershellQuote(code)}`;
  }
  return `${shellQuote(cliPath ?? defaultOperatorCliPath(os))} register ${shellQuote(baseUrl)} ${shellQuote(code)}`;
}

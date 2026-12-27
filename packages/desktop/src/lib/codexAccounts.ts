/**
 * codex 로그인 진행 이벤트의 **웹뷰 쪽 얇은 표면**. 계정·풀 요청은 하네스 공통 `harnessAccounts.ts`
 * (`harness_accounts_request`)로 가고, 옛 활성 계정 하나 요청(`codex_account*`)은 H11d 에서 걷었다.
 * 타입은 프로토콜의 한 벌을 그대로 쓴다(베끼지 않는다).
 */
import type { CodexAuthStatus, CodexLoginEvent } from '@harkroom/shared/daemonProtocol';

export type { CodexAuthStatus, CodexLoginEvent };

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
interface TauriInternals {
  invoke?: Invoke;
  transformCallback?: (cb: (payload: unknown) => void) => number;
}
function internals(): TauriInternals | null {
  return (globalThis as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__ ?? null;
}

/** Rust 가 쓰는 이벤트 이름. `main.rs::CODEX_LOGIN_EVENT` 와 **같은 값**이어야 한다. */
export const CODEX_LOGIN_EVENT = 'harkroom://codex-login';

/** 로그인 진행을 듣는다(`listenClaudeLogin` 과 같은 경로). 표면이 없으면 아무것도 안 하는 해제 함수. */
export async function listenCodexLogin(cb: (e: CodexLoginEvent) => void): Promise<() => void> {
  const api = internals();
  if (typeof api?.invoke !== 'function' || typeof api.transformCallback !== 'function') return () => undefined;
  const invoke = api.invoke;
  const handlerId = api.transformCallback((payload) => {
    const body = (payload as { payload?: unknown })?.payload as CodexLoginEvent | undefined;
    if (body && typeof body.loginId === 'string') cb(body);
  });
  const eventId = await invoke('plugin:event|listen', {
    event: CODEX_LOGIN_EVENT, target: { kind: 'Any' }, handler: handlerId,
  });
  return () => { void invoke('plugin:event|unlisten', { event: CODEX_LOGIN_EVENT, eventId }); };
}

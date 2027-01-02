import type { MessageRow } from '@harkroom/shared';
import { en } from '../i18n/en';
import type { MessageKey, Translate } from '../i18n';

const STATES = ['waiting', 'answered', 'noAnswer', 'failed', 'canceled'] as const;

/** 외부 봇이 일하지 않은 까닭. 모르는 코드는 코드 그대로 보인다 — 서버가 준 고정 코드라 바깥 글자가 아니다. */
export function externalWhy(reason: string, t: Translate): string {
  const key = `external.why.${reason}`;
  return Object.hasOwn(en, key) ? t(key as MessageKey) : reason;
}

/** 외부 봇을 부른 줄(`meta.externalCall`)의 글. 표지가 없거나 모르는 상태면 `null` — 그때 화면은 서버 본문을 그린다. */
export function externalCallText(
  message: Pick<MessageRow, 'kind' | 'meta'>, accounts: Record<string, { handle: string; displayName?: string }>, t: Translate,
): string | null {
  const c = (message.meta as Record<string, unknown> | undefined)?.externalCall as
    { agentId?: unknown; state?: unknown; reason?: unknown; seconds?: unknown } | null | undefined;
  if (message.kind !== 'system' || !c || typeof c !== 'object' || typeof c.agentId !== 'string') return null;
  const state = STATES.find((s) => s === c.state);
  if (!state) return null;
  const a = Object.hasOwn(accounts, c.agentId) ? accounts[c.agentId] : undefined;
  if (!a) return null;
  return t(`external.call.${state}` as MessageKey, {
    name: a.displayName || a.handle,
    seconds: typeof c.seconds === 'number' ? Math.max(0, Math.round(c.seconds)) : 0,
    why: externalWhy(typeof c.reason === 'string' ? c.reason : '', t),
  });
}

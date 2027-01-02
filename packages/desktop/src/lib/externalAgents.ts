import type { ApiClient } from './api';

/** 바깥 서비스가 돌리는 봇 하나의 설정. 비밀 값(웹훅 주소 전체·키·토큰)은 서버가 주지 않는다. */
export interface ExternalAgentView {
  id: string; handle: string; displayName: string; ownerAccountId: string | null;
  state: 'off' | 'on' | 'paused';
  pausedReason: 'key_rejected' | 'repeated_failure' | null;
  webhookHost: string | null;
  tokens: { id: string; createdAt: string; expiresAt: string; lastUsedAt: string | null }[];
  channel: { channelId: string; name: string; allowedAt: string } | null;
  lastSuccessAt: string | null; lastFailureAt: string | null; lastFailureReason: string | null;
  botUrl: string | null;
  /** 소유자인가. 다른 관리자는 끄기·토큰 폐기·채널 거두기만 한다. */
  canManage: boolean;
  test: { eventId: string; status: ExternalTestStatus; reason: string | null; createdAt: string; answeredAt: string | null } | null;
}
export type ExternalTestStatus = 'queued' | 'sending' | 'accepted' | 'uncertain' | 'no_answer' | 'answered' | 'failed' | 'canceled';
export type ExternalAgentsApi = Pick<ApiClient, 'listExternalAgents' | 'externalAgent' | 'createExternalAgent' | 'setExternalWebhook'
  | 'createExternalToken' | 'revokeExternalToken' | 'testExternalAgent' | 'allowExternalChannel' | 'endExternalChannel' | 'switchExternalAgent'>;

export const MAX_EXTERNAL_TOKENS = 2;

export const testRunning = (s: ExternalTestStatus | undefined): boolean =>
  s === 'queued' || s === 'sending' || s === 'accepted' || s === 'uncertain';

/** 봇이 접속할 주소를 보여도 되나. 평문 주소로는 토큰이 드러나므로 https 만 내준다. */
export const safeBotUrl = (url: string | null): string | null => (url?.startsWith('https://') ? url : null);

/** 켜기 전에 남은 것. 비면 켤 수 있다. */
export function missingToTurnOn(v: ExternalAgentView): ('token' | 'webhook' | 'channel')[] {
  return [
    ...(v.tokens.length === 0 ? ['token' as const] : []),
    ...(v.webhookHost === null ? ['webhook' as const] : []),
    ...(v.channel === null ? ['channel' as const] : []),
  ];
}

/** 남은 날 — 올림. 지났으면 0. */
export const daysLeft = (expiresAt: string, now: number): number => Math.max(0, Math.ceil((Date.parse(expiresAt) - now) / 86_400_000));

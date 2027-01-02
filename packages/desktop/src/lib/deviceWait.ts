import { UNKNOWN_ACCOUNT_LABEL, readDeviceWaitCard, readDeviceWaitEnded, type MessageRow } from '@harkroom/shared';
import type { MessageKey, Translate } from '../i18n';
import { ApiError, type PickDevice } from './api';
import { errorText } from './errorText';

/** 고를 수 있는 기기인가 — 칸이 없으면(옛 서버) 고를 수 있다. */
export const usable = (d: PickDevice): boolean => d.usable !== false;

/** 고를 수 없는 까닭. 모르는 코드는 일반 문구다. */
export function deviceWhy(d: PickDevice, t: Translate): string {
  return t(d.why === 'no_connection' ? 'devicePick.why.noConnection' : 'devicePick.why.other');
}

const ENDED: Record<string, MessageKey> = {
  gone: 'deviceWait.why.gone',
  agent_off: 'deviceWait.why.agentOff',
  requester: 'deviceWait.why.requester',
  closed: 'deviceWait.why.closed',
  canceled: 'deviceWait.why.canceled',
  unknown: 'deviceWait.why.unknown',
  devices: 'deviceWait.why.devices',
  stopped: 'deviceWait.why.stopped',
};

/** 시작하지 않은 까닭을 앱 언어로. 모르는 코드는 `null`. */
export function endedWhy(why: string | undefined, t: Translate): string | null {
  const key = why !== undefined && Object.hasOwn(ENDED, why) ? ENDED[why] : undefined;
  return key ? t(key) : null;
}

/** 「시작하지 않습니다」 줄의 글 — 서버 본문에는 에이전트 이름이 없고 링크가 글자로 들어 있다. 표지가 없으면 `null`. */
export function deviceWaitEndedText(message: Pick<MessageRow, 'kind' | 'meta' | 'authorId'>, accounts: Record<string, { handle: string; displayName?: string }>, t: Translate): string | null {
  const ended = readDeviceWaitEnded(message);
  if (!ended) return null;
  const a = Object.hasOwn(accounts, message.authorId) ? accounts[message.authorId] : undefined;
  return t('deviceWait.endedLine', { name: a?.displayName || a?.handle || UNKNOWN_ACCOUNT_LABEL, why: endedWhy(ended.why, t) ?? t('deviceWait.why.other') });
}

/** 7일 카드의 본문. 표지가 없으면 `null`. */
export function deviceWaitCardText(message: Pick<MessageRow, 'meta'>, t: Translate): string | null {
  const card = readDeviceWaitCard(message.meta);
  return card ? t('deviceWait.card.body', { days: card.days }) : null;
}

/** 7일 카드 선택지의 이름과 설명. 이 카드가 아니거나 모르는 선택지면 `null`. */
export function deviceWaitChoice(meta: Record<string, unknown>, id: string, t: Translate): { label: string; hint: string } | null {
  if (!readDeviceWaitCard(meta)) return null;
  switch (id) {
    case 'keep': return { label: t('deviceWait.card.keep'), hint: t('deviceWait.card.keepHint') };
    case 'release': return { label: t('deviceWait.card.release'), hint: t('deviceWait.card.releaseHint') };
    case 'stop': return { label: t('deviceWait.card.stop'), hint: t('deviceWait.card.stopHint') };
    default: return null;
  }
}

/** 옮기기·멈추기가 거절된 까닭. `over` 면 이미 끝난 일이라 단추를 거둔다. */
export function lineRefusal(e: unknown, t: Translate): { text: string; over: boolean } {
  const code = e instanceof ApiError ? e.code : '';
  if (code === 'already_started') return { text: t('deviceWait.refused.started'), over: true };
  if (code === 'wait_over') return { text: t('deviceWait.refused.over'), over: true };
  if (code === 'device_off') return { text: t('deviceWait.refused.off'), over: false };
  if (code === 'device_fixed') return { text: t('deviceWait.refused.fixed'), over: false };
  return { text: t('devicePick.failed', { reason: errorText(e, t) }), over: false };
}

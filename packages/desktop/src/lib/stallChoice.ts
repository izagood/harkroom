import { readLoopStall, readStuckCard } from '@harkroom/shared';
import type { useT } from '../i18n/useT';
import { deviceWaitChoice } from './deviceWait';

/**
 * 멈춤 카드(`meta.loopStall`) 선택지의 앱 문구 — 서버 글자는 한국어 고정이라 선택지 id 로 사전을 찾는다(옛 AskCard 와 같다).
 * 막힘 카드(`meta.stuckCard`)와 꺼진 기기를 기다리는 일의 물음(`meta.deviceWaitCard`)도 여기서 찾는다. 모두 아니거나 모르는 id 면 `null` — 그때는 서버 글자 그대로 그린다.
 */
export function stallChoiceText(meta: Record<string, unknown>, id: string, t: ReturnType<typeof useT>): { label: string; hint: string | null } | null {
  const device = deviceWaitChoice(meta, id, t);
  if (device) return device;
  if (readStuckCard(meta) !== null) {
    switch (id) {
      case 'wait': return { label: t('ask.stuck.wait'), hint: t('ask.stuck.waitHint') };
      case 'detour': return { label: t('ask.stuck.detour'), hint: t('ask.stuck.detourHint') };
      case 'stop': return { label: t('ask.stuck.stop'), hint: t('ask.stuck.stopHint') };
      default: return null;
    }
  }
  const stall = readLoopStall(meta);
  if (stall === null) return null;
  switch (id) {
    // 회차 상한 카드의 [계속]은 회차를 0 으로 돌린다 — 그 뜻을 이름에 적는다.
    case 'continue': return { label: stall.cap ? t('ask.loopStall.capContinue') : t('ask.loopStall.continue'), hint: null };
    case 'redirect': return { label: t('ask.loopStall.redirect'), hint: t('ask.loopStall.redirectHint') };
    case 'close': return { label: t('ask.loopStall.close'), hint: t('ask.loopStall.closeHint') };
    case 'wrap_up': return { label: t('ask.loopStall.wrapUp'), hint: t('ask.loopStall.wrapUpHint') };
    default: return null;
  }
}

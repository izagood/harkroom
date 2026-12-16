import { readLoopStall } from '@harkroom/shared';
import type { useT } from '../i18n/useT';

/**
 * 멈춤 카드(`meta.loopStall`) 선택지의 앱 문구 — 서버 글자는 한국어 고정이라 선택지 id 로 사전을 찾는다(옛 AskCard 와 같다).
 * 멈춤 카드가 아니거나 모르는 id 면 `null` — 그때는 서버 글자 그대로 그린다.
 */
export function stallChoiceText(meta: Record<string, unknown>, id: string, t: ReturnType<typeof useT>): { label: string; hint: string | null } | null {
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

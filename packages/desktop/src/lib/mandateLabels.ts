import { PERMISSION_CARD_OPTION, type PermissionCardLineLimits } from '@harkroom/shared';
import type { Translate } from '../i18n';

export function untilText(ms: number, t: Translate): string {
  return ms >= 86_400_000 ? t('mandateCard.limit.days', { n: String(Math.round(ms / 86_400_000)) }) : t('mandateCard.limit.hours', { n: String(Math.max(1, Math.round(ms / 3_600_000))) });
}

/**
 * 오래 가는 허락 버튼의 이름 — 카드가 기간을 알면 「최대 7일 허락」. 머지는 위임장이 먼저 끝나면 허락도 끝난다. 명령·도구(`tool`)는
 * 그 **채널 전체**에 걸리고 위임장이 끝나도 남으므로, 다른 자리에서는 「원 스레드」가 아니라 「원 채널」이라고 적는다.
 */
export function standingLabel(option: string, limits: PermissionCardLineLimits | undefined, elsewhere: boolean, t: Translate, cap?: string): string {
  if (option === PERMISSION_CARD_OPTION.approveWork) {
    const ms = limits?.untilMs;
    return typeof ms === 'number' && ms > 0 ? t('mandateCard.work.addUpTo', { span: untilText(ms, t) }) : t('mandateCard.work.add');
  }
  const fresh = option === PERMISSION_CARD_OPTION.approveNewMandate;
  const ms = limits?.untilMs;
  if (typeof ms === 'number' && Number.isFinite(ms) && ms > 0) {
    const span = untilText(ms, t);
    if (fresh) return t(elsewhere ? 'mandateCard.allowNewUpToElsewhere' : 'mandateCard.allowNewUpTo', { span });
    if (elsewhere && cap === 'tool') return t('mandateCard.allowUpToElsewhereChannel', { span });
    return t(elsewhere ? 'mandateCard.allowUpToElsewhere' : 'mandateCard.allowUpTo', { span });
  }
  if (fresh) return t(elsewhere ? 'mandateCard.approveNewElsewhere' : 'mandateCard.approveNew');
  return t(elsewhere ? 'mandateCard.approveMandateElsewhere' : 'mandateCard.approveMandate');
}

/** 카드 meta 에서 그 선택지의 한도. 모양이 아니면 없음. */
export function optionLimits(meta: Record<string, unknown> | undefined, option: string): PermissionCardLineLimits | undefined {
  const line = (meta?.permissionRequest as { line?: { limits?: Record<string, PermissionCardLineLimits | undefined> } } | null | undefined)?.line;
  return line?.limits?.[option] ?? undefined;
}

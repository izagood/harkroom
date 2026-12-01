/**
 * 실험 기능 플래그 — 기기 로컬. 기본값은 플래그마다 `DEFAULTS` 에 적는다(cardUiB 는 Q4 부터 켜짐).
 * 끄려면 개발자 도구에서 `localStorage.setItem('harkroom.flag.cardUiB', '0')`(또는 'off') 후 다시 연다.
 * 저장소를 못 읽으면(사생활 창 등) 기본값이다.
 */
export type FeatureFlag = 'cardUiB';

const DEFAULTS: Record<FeatureFlag, boolean> = { cardUiB: true };

export function isFlagOn(flag: FeatureFlag): boolean {
  try {
    const v = globalThis.localStorage?.getItem(`harkroom.flag.${flag}`);
    if (v === '1' || v === 'on' || v === 'true') return true;
    if (v === '0' || v === 'off' || v === 'false') return false;
    return DEFAULTS[flag];
  } catch {
    return DEFAULTS[flag];
  }
}

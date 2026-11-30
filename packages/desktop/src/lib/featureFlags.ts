/**
 * 실험 기능 플래그 — 기기 로컬, 기본 꺼짐. 켜려면 개발자 도구에서
 * `localStorage.setItem('harkroom.flag.cardUiB', '1')` 후 다시 연다.
 * 저장소를 못 읽으면(사생활 창 등) 언제나 꺼짐이다.
 */
export type FeatureFlag = 'cardUiB';

export function isFlagOn(flag: FeatureFlag): boolean {
  try {
    return globalThis.localStorage?.getItem(`harkroom.flag.${flag}`) === '1';
  } catch {
    return false;
  }
}

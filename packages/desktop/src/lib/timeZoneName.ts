import type { MessageKey, Translate } from '../i18n';

/** 목록 위에 먼저 세우는 도시. 화면 언어의 이름이 있는 것도 이들뿐이다 — 브라우저는 도시 이름을 옮겨 주지 않는다. */
const COMMON: Readonly<Record<string, MessageKey>> = {
  'Asia/Seoul': 'tz.city.seoul', 'Asia/Tokyo': 'tz.city.tokyo', 'Asia/Shanghai': 'tz.city.shanghai',
  'Asia/Singapore': 'tz.city.singapore', 'Australia/Sydney': 'tz.city.sydney', 'Europe/London': 'tz.city.london',
  'Europe/Paris': 'tz.city.paris', 'Europe/Berlin': 'tz.city.berlin', 'America/New_York': 'tz.city.newYork',
  'America/Chicago': 'tz.city.chicago', 'America/Los_Angeles': 'tz.city.losAngeles',
};
export const COMMON_ZONES: readonly string[] = Object.keys(COMMON);

/** `Asia/Seoul` → 「서울 시간」. 이름을 모르는 도시는 시간대 이름의 끝 조각을 쓴다(`America/Port-au-Prince` → 「Port-au-Prince 시간」). */
export function timeZoneName(tz: string, t: Translate): string {
  if (tz === 'UTC') return 'UTC';
  // 이름의 부호가 실제 차이와 반대다 — 도시 이름처럼 적지 않고 차이로 적는다.
  const etc = /^Etc\/GMT(?:([+-])(\d+))?/.exec(tz);
  if (etc) return etc[2] && etc[2] !== '0' ? `GMT${etc[1] === '-' ? '+' : '-'}${etc[2]}` : 'GMT';
  const key = COMMON[tz];
  return t('tz.name', { city: key ? t(key) : tz.slice(tz.lastIndexOf('/') + 1).replaceAll('_', ' ') });
}

/** 지금의 UTC 차이(`GMT+9`). 엔진이 모르는 시간대면 빈 글자. */
export function timeZoneOffset(tz: string, now: number): string {
  try {
    return new Intl.DateTimeFormat('en-US', { timeZone: tz, timeZoneName: 'shortOffset' })
      .formatToParts(now).find((p) => p.type === 'timeZoneName')?.value ?? '';
  } catch { return ''; }
}

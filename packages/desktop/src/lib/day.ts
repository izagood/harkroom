// 날짜 구분선의 날짜 계산(#220). 경계는 **로컬 시간대** 기준이다 — UTC 로 자르면
// 사용자가 보는 "오늘"과 어긋난다(UTC+9 에서는 오전 9시 이전 메시지가 전날로 밀린다).

import type { Locale } from '../i18n';

const pad = (n: number): string => `${n}`.padStart(2, '0');

/** 로컬 달력 하루를 가리키는 키. 같은 키면 같은 날이다. */
const keyOf = (d: Date): string => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** ISO 타임스탬프가 속한 로컬 하루의 키. */
export function localDayKey(iso: string): string {
  return keyOf(new Date(iso));
}

/**
 * 구분선에 적을 날짜 표기. 가까운 날은 상대어가 더 빨리 읽히고, 먼 날은 상대어가
 * 오히려 세어 봐야 하는 값이 되므로 절대 날짜로 넘어간다.
 *
 * ## 로캘을 비워 두던 것을 **앱 언어로 바꿨다**(`#619` 후속)
 *
 * 원래 주석은 이렇게 적혀 있었다 — *"로캘을 비워(`[]`) 사용자의 것을 따른다 —
 * 하드코딩하면 날짜 순서(Y/M/D)가 남의 관습이 된다."* 그 판단의 **근거는 지금도
 * 맞다**: 날짜 순서를 우리가 정하면 안 된다. 바뀐 것은 *"사용자의 것"이 무엇인가* 다.
 *
 * 그때는 앱에 언어 설정이 없었으므로 사용자의 뜻을 물을 곳이 브라우저뿐이었다. 이제
 * 사용자가 앱 언어를 **직접 고른다.** 그 상태에서 브라우저 로캘을 계속 따르면 화면이
 * 이렇게 갈린다:
 *
 * ```
 * 앱 언어 English · 시스템 ko-KR
 *   구분선:  2026. 9. 8.        ← 브라우저 로캘
 *   그 위:   Waiting on (2)     ← 앱 언어
 * ```
 *
 * 한 화면이 두 언어가 된다. 그리고 `오늘`·`어제` 는 이 함수가 **이미 사전에서** 가져오는
 * 말이라(아래), 그 둘만 영어이고 절대 날짜만 한국식인 화면이 나온다 — 같은 구분선
 * 안에서도 갈린다.
 *
 * **하드코딩이 아니다.** 넘기는 것은 사용자가 고른 값이고, `'system'` 을 고르면
 * `useLocale()` 이 브라우저에게 물어 원래 동작으로 돌아간다(`useT.ts`). 옛 주석이 막으려던
 * 것은 *우리가* 로캘을 정하는 것이었고, 그것은 지금도 안 한다.
 *
 * 남는 어긋남 하나를 적어 둔다: 앱 언어가 `en` 이면 지역이 없어 `M/D/YYYY`(미국식)로
 * 나온다. `en-GB` 사용자에게는 그것이 남의 관습이다. **그것은 사전이 언어까지만 갖고
 * 지역을 안 갖기 때문**이고(`CATALOGS` 가 `en`·`ko` 다), 지역을 나눌 이유가 생기면
 * 그때 사전이 아니라 이 인자가 먼저 지역을 받게 하면 된다.
 *
 * ## `오늘`·`어제` 는 `Intl` 이 낸다 — 사전에 없다
 *
 * `RelativeTimeFormat(locale, { numeric: 'auto' })` 가 `format(0, 'day')` 에 `오늘`,
 * `format(-1, 'day')` 에 `어제` 를 낸다(실측 O — `lib/time.ts` 의 표). 그래서 이 두
 * 말은 사전에서 빠진다: 세 번째 언어가 공짜로 얻는 자리다.
 *
 * `agoLabel` 이 같은 API 를 `numeric: 'always'` 로 부르는 것과 **일부러 다르다.** 저쪽이
 * 재는 것은 길이라 `어제` 가 25시간 전과 47시간 전을 같은 말로 만들면 안 되고, 여기서
 * 재는 것은 **달력의 하루**라 `어제` 가 정확히 그 뜻이다. 같은 함수의 두 뜻이고, 각
 * 부르는 자리가 자기 뜻을 고른다.
 */
export function dayLabel(iso: string, locale: Locale, now: Date = new Date()): string {
  const d = new Date(iso);
  const key = keyOf(d);
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: 'auto' });
  if (key === keyOf(now)) return relative.format(0, 'day');
  // 로컬 자정 기준으로 하루를 빼야 DST 로 23시간·25시간이 되는 날에도 어제가 어제다.
  if (key === keyOf(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1))) {
    return relative.format(-1, 'day');
  }
  return d.toLocaleDateString(locale);
}

/** 시각 부분. `stampLabel` 의 두 갈래가 **같은 시각 표기**를 쓰도록 한 곳에 둔다. */
const TIME_PARTS = { hour: '2-digit', minute: '2-digit' } as const;

/**
 * 말 한 마디에 붙는 **시각 도장**. 오늘의 것은 시각만, 다른 날의 것은 연·월·일까지 함께
 * 낸다(`오후 11:26` / `2026. 9. 9. 오후 11:26`).
 *
 * ## 왜 시각만으로는 부족한가
 *
 * 원래 이 자리는 어디서나 `toLocaleTimeString(…, {hour, minute})` 이었다. 그 표기는
 * **오늘 안에서만 참이다** — 하루가 지나면 `오후 11:26` 은 어제 밤인지 그제 밤인지
 * 말하지 않고, 읽는 사람은 그것을 알 방법이 없다(2026-09-10 보고). 날짜 구분선(`dayLabel`)
 * 이 채널 목록에는 있지만 그것은 **목록 안에서 위로 거슬러 올라가야** 읽히는 정보이고,
 * 저장한 메시지·접힌 교환·답글 요약처럼 구분선이 없는 자리에서는 아예 답이 없다.
 *
 * ## 왜 `어제` 가 없나 — 구분선과 일부러 다르다
 *
 * `dayLabel` 은 가까운 날을 `오늘`·`어제` 로 낸다. 여기서는 **내지 않는다.** 구분선은
 * 아래 묶음이 언제인지를 한 번 말하는 제목이라 상대어가 빨리 읽히지만, 도장은 말 한 마디
 * 옆에 붙어 *"이게 정확히 언제 것인가"* 에 답하는 자리다 — 그 물음에 `어제 오후 11:26` 은
 * 다시 달력을 세게 만든다. 오늘이 아니면 **날짜를 그냥 적는 것**이 짧은 길이다.
 *
 * ## 날짜 어휘는 구분선과 같다
 *
 * 날짜 부분은 `dayLabel` 의 절대 날짜(`toLocaleDateString(locale)`)와 **같은 옵션**이다
 * (연·월·일 숫자). 두 자리가 다른 모양으로 날짜를 적으면 한 화면에 날짜 어휘가 둘이 된다.
 * 로캘을 앱 언어로 받는 이유도 `dayLabel` 과 같다 — 위 주석 참고.
 */
export function stampLabel(iso: string, locale: Locale, now: Date = new Date()): string {
  const d = new Date(iso);
  const sameDay = keyOf(d) === keyOf(now);
  return new Intl.DateTimeFormat(
    locale,
    sameDay ? TIME_PARTS : { year: 'numeric', month: 'numeric', day: 'numeric', ...TIME_PARTS },
  ).format(d);
}

/** 도장이 좁은 칸에서 **날짜와 시각 사이에서만** 꺾이게 나머지 빈칸을 안 꺾이는 빈칸으로 바꾼다. */
export function wrapBeforeClock(stamp: string, clock: string): string {
  const keep = (s: string) => s.replace(/\s/g, '\u00a0');
  if (stamp === clock || !stamp.endsWith(clock)) return keep(stamp);
  return `${keep(stamp.slice(0, -clock.length).trimEnd())} ${keep(clock)}`;
}

/** `stampLabel` 과 같되 올해면 연도를 뺀다 — 시각이 둘 서는 좁은 자리(채널의 작업 기록 단추)용. */
export function stampNoYearLabel(iso: string, locale: Locale, now: Date = new Date()): string {
  const d = new Date(iso);
  if (d.getFullYear() !== now.getFullYear() || keyOf(d) === keyOf(now)) return stampLabel(iso, locale, now);
  return new Intl.DateTimeFormat(locale, { month: 'numeric', day: 'numeric', ...TIME_PARTS }).format(d);
}

/**
 * 시각만(`오후 11:26`). 작업 로그 한 줄 목록처럼 **줄마다 도장이 서는 자리**는 날짜를 줄마다
 * 되풀이하면 칸 폭을 먹으므로 시각만 쓰고, 날짜는 부르는 자리가 날이 바뀌는 줄에만 붙인다.
 */
export function timeLabel(iso: string, locale: Locale): string {
  return new Intl.DateTimeFormat(locale, TIME_PARTS).format(new Date(iso));
}

/**
 * 목록 안 **날짜 구분 줄**의 이름표(`12. 7. (월)`, 올해가 아니면 `2025. 12. 7. (일)`). 「여기서 날이
 * 바뀐다」를 말하는 자리라 그날이 오늘이어도 날짜를 낸다 — `stampLabel` 은 오늘이면 시각만 내서
 * 어제 밤 → 오늘 새벽 경계가 보이지 않았다. 시각은 싣지 않는다(줄마다 `timeLabel` 이 있다).
 */
export function dayDividerLabel(iso: string, locale: Locale, now: Date = new Date()): string {
  const d = new Date(iso);
  const sameYear = d.getFullYear() === now.getFullYear();
  return new Intl.DateTimeFormat(locale, {
    ...(sameYear ? {} : { year: 'numeric' as const }),
    month: 'numeric', day: 'numeric', weekday: 'short',
  }).format(d);
}

/**
 * 좁은 자리(사이드바의 저장한 메시지 줄)에 서는 **짧은 도장**. 오늘이면 시각만, 올해면
 * 월·일만, 그 전이면 연·월·일이다(`오후 11:26` / `10. 14.` / `2025. 10. 14.`).
 *
 * `stampLabel` 의 긴 꼴은 사이드바 폭에서 줄의 절반을 먹어 채널 칩과 작성자가 `#..` 로
 * 잘렸다(2026-10-15 사이드바 칸 캡처). 정확한 시각이 필요한 사람을 위해 부르는 자리가
 * 긴 꼴을 `title` 로 함께 단다 — 여기서는 날짜를 버리지 않고 **줄일** 뿐이다.
 */
export function shortStampLabel(iso: string, locale: Locale, now: Date = new Date()): string {
  const d = new Date(iso);
  if (keyOf(d) === keyOf(now)) return new Intl.DateTimeFormat(locale, TIME_PARTS).format(d);
  const sameYear = d.getFullYear() === now.getFullYear();
  return new Intl.DateTimeFormat(
    locale,
    sameYear ? { month: 'numeric', day: 'numeric' } : { year: 'numeric', month: 'numeric', day: 'numeric' },
  ).format(d);
}

/**
 * 목록 줄에 서는 **말로 읽는 날짜** — 오늘은 시각, 올해는 `12월 19일`, 그 밖은 해까지(`2025년 12월 19일`).
 * 폭이 `shortStampLabel` 보다 조금 넓은 자리에 쓴다. 정확한 도장은 `title` 의 `stampLabel` 이 진다.
 */
export function monthDayLabel(iso: string, locale: Locale, now: Date = new Date()): string {
  const d = new Date(iso);
  if (keyOf(d) === keyOf(now)) return new Intl.DateTimeFormat(locale, TIME_PARTS).format(d);
  return new Intl.DateTimeFormat(locale, {
    month: 'short', day: 'numeric', ...(d.getFullYear() === now.getFullYear() ? {} : { year: 'numeric' as const }),
  }).format(d);
}

/**
 * 기간 이름표 `{from}–{to}` 의 두 시각(작업 로그 띠, 시안 s350 ④).
 * - 앞뒤가 같은 오전·오후면 **뒤쪽의 오전·오후를 뺀다**(`오전 12:10–02:16`) — 같은 말이 두 번 서면
 *   읽는 사람이 둘을 견주게 된다(designer #2954 n3). 12시간제가 아닌 언어는 그대로다.
 * - 24시간을 넘는 구간이면 **앞쪽에 날짜를 붙인다**(`stampLabel`) — `01:00–03:00 (26시간)` 은 어느 날
 *   01:00 인지 말하지 않는다(n4).
 */
export function timeRangeLabels(fromIso: string, toIso: string, locale: Locale, now: Date = new Date()): { from: string; to: string } {
  const a = new Date(fromIso);
  const b = new Date(toIso);
  const fmt = new Intl.DateTimeFormat(locale, TIME_PARTS);
  const from = b.getTime() - a.getTime() > 24 * 60 * 60_000 ? stampLabel(fromIso, locale, now) : fmt.format(a);
  const pa = fmt.formatToParts(a);
  const pb = fmt.formatToParts(b);
  const period = (ps: Intl.DateTimeFormatPart[]): string | undefined => ps.find((p) => p.type === 'dayPeriod')?.value;
  const same = period(pa) !== undefined && period(pa) === period(pb) && localDayKey(fromIso) === localDayKey(toIso);
  const to = same
    ? pb.filter((p) => p.type !== 'dayPeriod').map((p) => p.value).join('').trim()
    : fmt.format(b);
  return { from, to };
}

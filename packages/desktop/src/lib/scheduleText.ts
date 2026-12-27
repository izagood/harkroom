import type { Locale, MessageKey, Translate } from '../i18n';

/** 예약 시각 — 「내일 오후 12:45」. 오늘·내일은 상대어, 그 밖은 월·일이고 해가 다르면 연도까지. */
export function scheduleTimeText(iso: string, locale: Locale, now: Date = new Date()): string {
  const d = new Date(iso);
  // 한국어인데 「PM 12:45」로 주는 엔진이 있다(`mergeCardText` 와 같은 까닭) — 어디서든 「오전·오후」로 적는다.
  const ko: Record<string, string> = locale === 'ko' ? { AM: '오전', PM: '오후' } : {};
  const time = new Intl.DateTimeFormat(locale, { hour: 'numeric', minute: '2-digit' }).formatToParts(d)
    .map((p) => (p.type === 'dayPeriod' ? ko[p.value] ?? p.value : p.value)).join('');
  const dayAt = (n: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate() + n).toDateString();
  const near = [0, 1].find((n) => dayAt(n) === d.toDateString());
  const day = near !== undefined
    ? new Intl.RelativeTimeFormat(locale, { numeric: 'auto' }).format(near, 'day')
    : new Intl.DateTimeFormat(locale, {
      ...(d.getFullYear() === now.getFullYear() ? {} : { year: 'numeric' as const }), month: 'long', day: 'numeric',
    }).format(d);
  return `${day} ${time}`;
}

/** 서버가 적는 코드(`loops/scheduled.rs`) → 사람 말. 모르는 코드는 까닭을 모른다고 말한다. */
const REASON: Record<string, MessageKey> = {
  forbidden: 'composer.schedule.reason.forbidden',
  not_a_member: 'composer.schedule.reason.forbidden',
  channel_archived: 'composer.schedule.reason.archived',
  channel_deleted: 'composer.schedule.reason.deleted',
  bad_thread: 'composer.schedule.reason.badThread',
  bad_attachment: 'composer.schedule.reason.badAttachment',
};
export function scheduleFailText(code: string | null | undefined, t: Translate): string {
  return t((code && Object.hasOwn(REASON, code) ? REASON[code] : undefined) ?? 'composer.schedule.reason.unknown');
}

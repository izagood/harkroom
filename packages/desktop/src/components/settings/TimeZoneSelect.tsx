import { useMemo } from 'react';
import { timeZones } from '../../lib/memoryCleanupSettings';
import { COMMON_ZONES, timeZoneName, timeZoneOffset } from '../../lib/timeZoneName';
import { useLocale, useT } from '../../i18n/useT';

/** 시간대를 이름으로 고르는 칸. `saved` 는 목록에 없어도(별칭·옛 이름) 맨 위에 세운다 — 빼면 고른 것이 비어 보인다. */
export function TimeZoneSelect({ value, saved, onChange, className, invalid, ariaLabel }: {
  value: string;
  saved: string | null;
  onChange: (tz: string) => void;
  className: string;
  invalid?: boolean;
  ariaLabel?: string;
}) {
  const t = useT();
  const locale = useLocale();
  const zones = useMemo(() => {
    const now = Date.now();
    const option = (z: string) => ({ z, label: [timeZoneName(z, t), timeZoneOffset(z, now)].filter((s, i, a) => s && a.indexOf(s) === i).join(' · ') });
    const common = saved && !COMMON_ZONES.includes(saved) ? [saved, ...COMMON_ZONES] : COMMON_ZONES;
    return {
      common: common.map(option),
      rest: timeZones().filter((z) => !common.includes(z)).map(option).sort((a, b) => a.label.localeCompare(b.label, locale)),
    };
  }, [saved, t, locale]);
  return (
    <select className={`app-select ${className}`} value={value} aria-label={ariaLabel} aria-invalid={invalid} onChange={(e) => onChange(e.target.value)}>
      <optgroup label={t('tz.common')}>{zones.common.map((o) => <option key={o.z} value={o.z}>{o.label}</option>)}</optgroup>
      <optgroup label={t('tz.all')}>{zones.rest.map((o) => <option key={o.z} value={o.z}>{o.label}</option>)}</optgroup>
    </select>
  );
}

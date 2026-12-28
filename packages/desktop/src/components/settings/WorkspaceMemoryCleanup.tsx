import { useCallback, useEffect, useId, useMemo, useState } from 'react';
import { getController } from '../../state/controller';
import { ApiError } from '../../lib/api';
import { nextWindow, timeZones, validTime, type CleanupSchedule } from '../../lib/memoryCleanupSettings';
import { COMMON_ZONES, timeZoneName, timeZoneOffset } from '../../lib/timeZoneName';
import { useLocale, useT } from '../../i18n/useT';
import { Button, Emphasis } from './primitives';
import { ChevronGlyph, LoadError, SettingBox, SettingRow, Skeleton, SwitchRow } from './rows';

type Load = CleanupSchedule | 'loading' | 'failed' | 'unsupported';

/**
 * 설정 › 일반 「매일 기억 정리」. 스위치는 바로 저장하고 시각·시간대는 [저장]으로만 나간다(잘못된 값이 바로 나가지 않게).
 * 스위치는 저장된 시각·시간대로 보낸다 — 적던 값이 함께 나가지 않는다.
 * 이 설정이 없는 옛 서버(404)에서는 묶음을 그리지 않는다.
 */
export function WorkspaceMemoryCleanup({ isAdmin }: { isAdmin: boolean }) {
  const t = useT();
  const locale = useLocale();
  const ids = useId();
  const [load, setLoad] = useState<Load>('loading');
  const [time, setTime] = useState('');
  const [tz, setTz] = useState('');
  const [busy, setBusy] = useState(false);
  const [how, setHow] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<'bad_time' | 'bad_tz' | 'rejected' | 'failed' | null>(null);

  const read = useCallback(() => {
    if (!isAdmin) return;
    setLoad('loading');
    void Promise.resolve()
      .then(() => getController().memoryCleanupSchedule())
      .then((s) => { setLoad(s); setTime(s.time); setTz(s.tz); })
      .catch((e: unknown) => setLoad(e instanceof ApiError && e.status === 404 ? 'unsupported' : 'failed'));
  }, [isAdmin]);
  useEffect(read, [read]);

  const savedTz = typeof load === 'object' ? load.tz : null;
  const zones = useMemo(() => {
    const now = Date.now();
    const option = (z: string) => ({ z, label: [timeZoneName(z, t), timeZoneOffset(z, now)].filter((s, i, a) => s && a.indexOf(s) === i).join(' · ') });
    // 저장된 이름이 이 엔진의 목록에 없을 수 있다(별칭) — 빼면 고른 것이 비어 보인다.
    const common = savedTz && !COMMON_ZONES.includes(savedTz) ? [savedTz, ...COMMON_ZONES] : COMMON_ZONES;
    return {
      common: common.map(option),
      rest: timeZones().filter((z) => !common.includes(z)).map(option).sort((a, b) => a.label.localeCompare(b.label, locale)),
    };
  }, [savedTz, t, locale]);

  if (load === 'unsupported') return null;
  const box = t('memoryCleanup.ws.box');
  if (!isAdmin) {
    return <SettingBox title={box}><SettingRow label={t('memoryCleanup.ws.title')} note={t('memoryCleanup.ws.adminOnly')} /></SettingBox>;
  }
  if (load === 'loading') return <Skeleton label={t('memoryCleanup.loading')} rows={2} />;
  if (load === 'failed') return <LoadError title={t('memoryCleanup.ws.loadFailed')} note={t('memoryCleanup.ws.loadFailedNote')} onRetry={read} />;

  const put = (next: CleanupSchedule, fields: boolean) => {
    const before = load;
    setBusy(true); setSaved(false); setError(null);
    if (!fields) setLoad(next);
    void getController().setMemoryCleanupSchedule(next)
      .then((s) => {
        setLoad(s);
        setSaved(true);
        if (fields) { setTime(s.time); setTz(s.tz); }
      })
      .catch((e: unknown) => {
        setLoad(before);
        const code = e instanceof ApiError ? e.code : '';
        setError(!fields ? 'failed' : code === 'bad_time' || code === 'bad_tz' ? code
          : e instanceof ApiError && e.status === 400 ? 'rejected' : 'failed');
      })
      .finally(() => setBusy(false));
  };

  const timeBad = !validTime(time);
  const dirty = time !== load.time || tz !== load.tz;
  const next = load.enabled ? nextWindow(load, Date.now()) : null;
  const when = next && `${new Intl.DateTimeFormat(locale, { timeZone: 'UTC', month: 'short', day: 'numeric' }).format(next.day)} ${next.text}`;
  const input = (bad: boolean) => `rounded-row border bg-surface px-2 py-1 text-body text-fg ${bad ? 'border-danger-border' : 'border-border'}`;
  const edited = () => { setSaved(false); setError(null); };
  const tzError = error === 'bad_tz';
  const timeError = timeBad || error === 'bad_time';

  return (
    <>
      <SettingBox title={box}>
        <SwitchRow
          testId="ws-memory-cleanup"
          label={t('memoryCleanup.ws.title')}
          note={t('memoryCleanup.ws.toggleDesc')}
          checked={load.enabled}
          disabled={busy}
          onChange={(enabled) => put({ ...load, enabled }, false)}
        />
        <div className="space-y-2 px-3.5 py-3">
          <div className="flex flex-wrap items-start gap-3">
            <label className="flex flex-col gap-1 text-meta text-fg-muted">
              {t('memoryCleanup.ws.time')}
              <input
                className={`${input(timeError)} w-24`}
                value={time}
                aria-invalid={timeError}
                onChange={(e) => { edited(); setTime(e.target.value.trim()); }}
              />
            </label>
            <label className="flex min-w-44 flex-1 flex-col gap-1 text-meta text-fg-muted">
              {t('memoryCleanup.ws.tz')}
              <select
                className={`app-select ${input(tzError)}`}
                value={tz}
                aria-invalid={tzError}
                onChange={(e) => { edited(); setTz(e.target.value); }}
              >
                <optgroup label={t('tz.common')}>{zones.common.map((o) => <option key={o.z} value={o.z}>{o.label}</option>)}</optgroup>
                <optgroup label={t('tz.all')}>{zones.rest.map((o) => <option key={o.z} value={o.z}>{o.label}</option>)}</optgroup>
              </select>
            </label>
            {dirty && (
              <span className="mt-6">
                <Button variant="solid" disabled={busy || timeBad} onClick={() => put({ ...load, time, tz }, true)}>
                  {t('memoryCleanup.save')}
                </Button>
              </span>
            )}
            {saved && <span role="status" className="mt-7 text-meta text-fg-muted">{t('memoryCleanup.saved')}</span>}
          </div>
          {timeBad && <p className="text-meta text-danger">{t('memoryCleanup.ws.timeBad')}</p>}
          {error && (
            <p role="alert" className="text-meta text-danger">
              {t(error === 'failed' ? 'memoryCleanup.ws.saveFailed' : 'memoryCleanup.ws.saveRejected')}
            </p>
          )}
          {!load.enabled && <p className="text-meta text-fg-muted">{t('memoryCleanup.ws.offFields')}</p>}
          {next && when && (
            <p data-testid="ws-memory-cleanup-next" className="text-meta text-fg-muted">
              <Emphasis
                part={when}
                text={next.local
                  ? t('memoryCleanup.ws.nextOther', { when, local: next.local })
                  : t('memoryCleanup.ws.next', { when, tz: timeZoneName(load.tz, t) })}
              />{' '}
              {t('memoryCleanup.f.spread')}
            </p>
          )}
        </div>
      </SettingBox>
      <div className="-mt-3 mb-6">
        <button type="button" aria-expanded={how} aria-controls={`${ids}how`} className="rounded-row px-1 py-0.5 text-fg-muted hover:text-fg" onClick={() => setHow((v) => !v)}>
          <ChevronGlyph open={how} /> {t('memoryCleanup.ws.how')}
        </button>
        <ul id={`${ids}how`} hidden={!how} className="mt-2 list-disc space-y-0.5 rounded-card border border-border bg-surface-raised py-3 pr-4 pl-8 text-meta text-fg-muted">
          <li>{t('memoryCleanup.f.offline')}</li>
          <li>{t('memoryCleanup.f.skip')}</li>
          <li>{t('memoryCleanup.f.result')}</li>
          <li>{t('memoryCleanup.f.scope')}</li>
          <li>{t('memoryCleanup.ws.perAgent')}</li>
        </ul>
      </div>
    </>
  );
}

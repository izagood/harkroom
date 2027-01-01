/**
 * 「AI 연결」 맨 위의 사용량 글들 — 올리기 전 안내(시안 v6 ⓪), 확인 직후 한 줄, 새로고침 진행과 실패 띠.
 *
 * 안내는 사람마다 커뮤니티마다 한 번 확인한다. 접는 것([나중에])은 확인이 아니다 — 같은 자리에 한 줄이 남는다.
 */
import type { ReactNode } from 'react';

import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n/en';
import type { AllUsage, RefreshView } from '../../lib/allUsage';
import { Button } from './primitives';
import { RowNote } from './rows';
import { deviceName, usageTime } from './UsageRows';
import { saveReason, type AllUsageState } from './useAllUsage';

export function UsageNotice({ state, usage, here, onOpenDevices }: { state: AllUsageState; usage: AllUsage; here: string | null; onOpenDevices?(): void }) {
  const t = useT();
  if (state.collapsed) return (
    <div data-testid="usage-notice-collapsed" className="mb-4 flex flex-wrap items-center justify-between gap-2 break-keep rounded-card border border-dashed border-border-strong px-3.5 py-2">
      <span className="min-w-0 flex-[1_1_260px] text-fg">{t('allUsage.notice.collapsed')}</span>
      <Button testId="usage-notice-show" onClick={() => state.setCollapsed(false)}>{t('allUsage.notice.show')}</Button>
    </div>
  );
  const names = (on: boolean) => usage.devices.filter((d) => d.upload === on).map((d) => deviceName(d, here, t)).join(', ');
  const [on, off] = [names(true), names(false)];
  const row = (label: string, body: ReactNode) => (
    <div className="grid gap-x-4 gap-y-0.5 border-t border-border py-2.5 @md:grid-cols-[7.5rem_minmax(0,1fr)]">
      <dt className="font-semibold text-fg">{label}</dt><dd className="min-w-0 text-fg [overflow-wrap:anywhere]">{body}</dd>
    </div>
  );
  return (
    <section data-testid="usage-notice" aria-label={t('allUsage.notice.title')} className="mb-4 break-keep rounded-card border border-state-active bg-surface-raised px-4 py-3.5">
      <h3 className="font-semibold text-fg">{t('allUsage.notice.title')}</h3>
      <p className="mb-2.5 mt-1 text-fg-muted">{t('allUsage.notice.lead')}</p>
      <dl>
        {row(t('allUsage.notice.what'), t('allUsage.notice.whatBody'))}
        {row(t('allUsage.notice.who'), t('allUsage.notice.whoBody'))}
        {row(t('allUsage.notice.devices'), <>
          {t('allUsage.notice.devicesBody')}
          {on && <div className="text-meta text-fg-muted">{t('allUsage.notice.devicesOn', { devices: on })}</div>}
          {off && <div className="text-meta text-fg-muted"><span aria-hidden="true">○ </span>{t('allUsage.notice.devicesOff', { devices: off })}</div>}
        </>)}
        {row(t('allUsage.notice.off'), <>
          {t('allUsage.notice.offBody')}
          {onOpenDevices && <div className="mt-1.5"><Button testId="usage-notice-devices" onClick={onOpenDevices}>{t('allUsage.openDevices')}</Button></div>}
        </>)}
      </dl>
      {state.saveError !== null && !state.saving && <RowNote testId="usage-notice-error" className="mt-1"><span aria-hidden="true">✕ </span>{t('allUsage.notice.failed', { reason: saveReason(state.saveError, t) })}</RowNote>}
      <div className="mt-2.5 flex flex-wrap gap-2">
        <Button variant="solid" testId="usage-notice-confirm" ariaDisabled={state.saving} ariaBusy={state.saving} onClick={() => { if (!state.saving) void state.confirm(); }}>
          {t(state.saving ? 'allUsage.notice.saving' : 'allUsage.notice.confirm')}
        </Button>
        <Button testId="usage-notice-later" onClick={() => state.setCollapsed(true)}>{t('allUsage.notice.later')}</Button>
      </div>
    </section>
  );
}

export function UsageConfirmed() {
  const t = useT();
  return <p role="status" data-testid="usage-confirmed" className="mb-4 break-keep rounded-card border border-state-active px-3.5 py-2 font-medium text-state-active"><span aria-hidden="true">✓ </span>{t('allUsage.notice.done')}</p>;
}

const NOTE: Record<NonNullable<AllUsageState['note']>, MessageKey> = {
  noneOnline: 'allUsage.press.noneOnline', noneReadable: 'allUsage.press.noneReadable', justRead: 'allUsage.press.justRead',
  soon: 'allUsage.press.soon', startFailed: 'allUsage.press.failed',
};

/** 새로고침의 진행과 결과. 한 기기는 띠에 한 번만 나온다. */
export function UsageProgress({ view, state, here, onReread, onRetry }: {
  view: RefreshView; state: AllUsageState; here: string | null; onReread(id: string): void; onRetry(): void;
}) {
  const t = useT();
  const locale = useLocale();
  const { total, done, reading, bands, outdated } = view;
  const lastRead = ({ device, kind }: RefreshView['bands'][number]) => {
    // 모두 실패한 기기에서 로그인 풀린 계정의 시각을 쓰면 실패한 값이 실제보다 새것처럼 보인다.
    const at = device.pools.flatMap((p) => p.accounts).filter((a) => kind !== 'all' || a.failure !== 'signed_out').map((a) => a.readAt).filter((x) => x !== null);
    return at.length ? usageTime(Math.max(...at), state.now, locale, t) : null;
  };
  // 새로 읽은 기기가 하나도 없는 것과 일부가 빠진 것을 갈라 말한다. 계정만 빠진 기기는 읽은 것이다.
  const result = reading || total === 0 || done === total ? null : done === 0 ? t('allUsage.noneUpdated') : t('allUsage.someUpdated', { total, done });
  return (
    <>
      {reading && <p role="status" data-testid="usage-progress" className="mb-3 font-medium text-state-active"><span aria-hidden="true">◌ </span>{t('allUsage.progress', { done, total })}</p>}
      {result && <p role="status" data-testid="usage-result" className="mb-2 text-meta text-fg">{result}</p>}
      {bands.map((band) => {
        const { device, kind, count } = band;
        const name = deviceName(device, here, t);
        const at = kind === 'accounts' ? null : lastRead(band);
        return (
          <div key={device.id} data-testid={`usage-band-${device.id}`} className="mb-2 flex flex-wrap items-center justify-between gap-2 break-keep rounded-card border border-warning-border px-3.5 py-2">
            <span className="min-w-0 flex-[1_1_220px] text-fg [overflow-wrap:anywhere]">
              <span className="font-medium text-warning"><span aria-hidden="true">✕ </span>
                {kind === 'accounts' ? `${name} · ${t('allUsage.band.accounts', { count })}`
                  : t(kind === 'all' ? 'allUsage.band.all' : kind === 'failed' ? 'allUsage.band.failed' : 'allUsage.band.noResponse', { device: name })}
              </span>
              {at && <span className="text-meta text-fg-muted"> · {t('allUsage.band.from', { time: at })}</span>}
            </span>
            <Button ariaLabel={`${name} — ${t('allUsage.reread')}`} onClick={() => onReread(device.id)}>{t('allUsage.reread')}</Button>
          </div>
        );
      })}
      {outdated.map((d) => <p key={d.id} data-testid={`usage-outdated-${d.id}`} className="mb-2 break-keep text-meta text-fg-muted">{t('allUsage.outdated', { device: deviceName(d, here, t) })}</p>)}
      {state.note && (
        <p role="status" data-testid="usage-press-note" className="mb-3 flex flex-wrap items-center gap-2 break-keep text-meta text-fg">
          {t(NOTE[state.note])}{state.note === 'startFailed' && <Button onClick={onRetry}>{t('common.retry')}</Button>}
        </p>
      )}
      {state.failed && (
        <div role="alert" data-testid="usage-load-failed" className="mb-4 flex flex-wrap items-center justify-between gap-2 break-keep rounded-card border border-accent px-3.5 py-2">
          <div className="min-w-0 flex-[1_1_220px]"><div className="font-medium text-fg"><span aria-hidden="true">✕ </span>{t('allUsage.loadFailed')}</div>{!state.usage && <div className="text-meta text-fg-muted">{t('allUsage.loadFailedNote')}</div>}</div>
          <Button onClick={state.reload}>{t('common.retry')}</Button>
        </div>
      )}
    </>
  );
}

/**
 * 기기의 「사용량 올리기」(시안 v6 ⑤) — 설정 › 실행 기기에서 기기를 펼친 칸의 맨 위. 내 기기에만 서고, 끊긴 기기도 여기서 끈다.
 * 옛 버전 기기는 켤 수 없지만 끌 수는 있다 — 업데이트하자마자 올리기 시작하지 않게 미리 뺄 수 있어야 한다.
 * 안내를 확인하기 전이거나 옛 버전이면 켜 둔 스위치가 속이 빈 테두리와 「아직 올리지 않음」으로 선다 — 색 없이도 「켜짐」과 갈린다.
 */
import { useId, useState } from 'react';

import { useT } from '../../i18n/useT';
import type { UsageDevice } from '../../lib/allUsage';
import { Button, Switch } from './primitives';
import { RowNote } from './rows';
import { saveReason } from './useAllUsage';

const HOLLOW = 'checked:!bg-transparent checked:ring-2 checked:ring-inset checked:ring-state-active checked:before:!bg-state-active';

export function UploadSwitch({ device, needsNotice, onChange, onShowNotice }: {
  device: UsageDevice; needsNotice: boolean; onChange(on: boolean): Promise<void>; onShowNotice?(): void;
}) {
  const t = useT();
  const id = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ why: unknown; want: boolean } | null>(null);
  const old = device.online && device.canReport === false;
  const on = device.upload;
  const locked = old && !on;
  /** 켜 두었지만 아직 올라가지 않는다. */
  const waiting = on && (needsNotice || old);
  // 지금은 Claude 값만 올린다 — ChatGPT 만 있는 기기에 「받은 값이 없다」고 하면 고장으로 읽힌다.
  const silent = on && !needsNotice && device.online && !old && device.pools.some((p) => p.harness === 'claude-code' && p.accountCount !== 0)
    && device.pools.every((p) => p.accounts.length === 0);
  const notes = locked ? [t('usageUpload.oldOff')]
    : needsNotice ? [t(!on ? 'usageUpload.beforeOff' : old ? 'usageUpload.oldBeforeOn' : 'usageUpload.beforeOn')]
      : old ? [t('usageUpload.oldOn1'), t('usageUpload.oldOn2')]
      : on ? [t('usageUpload.on1'), t('usageUpload.on2')] : [t('usageUpload.off1'), t('usageUpload.off2')];
  // 늦게라도 바뀐 것이 보이면 실패가 아니었다 — 지운다. 숨기기만 하면 스위치가 되돌아갈 때 옛 글이 다시 뜬다.
  if (error && on === error.want) setError(null);
  const change = async (next: boolean) => {
    if (busy) return;
    setBusy(true); setError(null);
    try { await onChange(next); } catch (e) { setError({ why: e, want: next }); } finally { setBusy(false); }
  };
  return (
    <div data-testid={`usage-upload-${device.id}`} className="mb-3 flex flex-wrap items-start gap-x-4 gap-y-2 border-b border-border pb-3">
      <div className="order-1 flex basis-full items-center gap-2 @2xl:order-2 @2xl:ml-auto @2xl:basis-auto">
        <span className="font-medium text-fg @2xl:hidden">{t('usageUpload.name')}</span>
        <span data-testid={`usage-upload-state-${device.id}`} className="ml-auto whitespace-nowrap text-meta text-fg-muted">{t(!on ? 'usageUpload.stateOff' : waiting ? 'usageUpload.stateWaiting' : 'usageUpload.stateOn')}</span>
        <Switch ariaLabel={t('usageUpload.name')} ariaDescribedBy={id} testId={`usage-upload-switch-${device.id}`} checked={on} disabled={locked}
          className={waiting ? HOLLOW : ''} onChange={(next) => void change(next)} />
      </div>
      <div className="order-2 min-w-0 basis-full @2xl:order-1 @2xl:flex-1 @2xl:basis-0">
        <div className="hidden font-medium text-fg @2xl:block">{t('usageUpload.name')}</div>
        <div id={id} className="space-y-1 text-meta text-fg-muted">
          {notes.map((n) => <p key={n}>{n}</p>)}
          {silent && <p data-testid={`usage-upload-silent-${device.id}`} className="text-fg">{t('usageUpload.silent')}</p>}
        </div>
        {needsNotice && onShowNotice && <div className="mt-1.5"><Button testId={`usage-upload-notice-${device.id}`} onClick={onShowNotice}>{t('allUsage.notice.show')}</Button></div>}
        {error && <RowNote className="mt-1" testId={`usage-upload-error-${device.id}`}>{t('usageUpload.failed', { reason: saveReason(error.why, t) })}</RowNote>}
      </div>
    </div>
  );
}

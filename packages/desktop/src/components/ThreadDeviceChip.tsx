import { useCallback, useEffect, useId, useState } from 'react';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import type { AgentDeviceView, DevicePref } from '../lib/api';
import { errorText } from '../lib/errorText';
import { useT } from '../i18n/useT';
import { DeviceChoice, DeviceOption } from './DeviceOptions';
import { ActionButton } from './ui/ActionButton';
import { Switch } from './settings/primitives';

/**
 * 이 스레드에서 에이전트가 도는 기기 — 「상세」 안에만, 그 에이전트의 주인에게만 선다. 기능이 꺼진 서버면 아무것도 그리지 않는다.
 * 에이전트가 「여기서만」이면 스레드에서는 바꿀 수 없어 에이전트 설정으로 가는 길을 보인다.
 */
export function ThreadDeviceChip({ rootId, agentId, handle, inPanel = false, onOpenSettings }: {
  rootId: string; agentId: string; handle: string; onOpenSettings?: () => void;
  /** 에이전트 표 안 — 줄에 이름이 이미 있어 칩에는 적지 않는다. */
  inPanel?: boolean;
}) {
  const t = useT();
  const group = useId();
  const mine = useActiveStore((s) => s.me?.kind === 'human' && s.accounts[agentId]?.ownerAccountId === s.me.id);
  const [view, setView] = useState<AgentDeviceView | 'failed' | null>(null);
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<DevicePref | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const read = useCallback(async (): Promise<AgentDeviceView | 'failed' | null> => {
    const c = getController();
    if (!mine || typeof c.agentDevice !== 'function') return null;
    try { const v = await c.agentDevice(agentId, rootId); return Array.isArray(v?.devices) ? v : null; } catch { return 'failed'; }
  }, [agentId, rootId, mine]);
  useEffect(() => {
    let live = true;
    setView(null); setOpen(false);
    void read().then((v) => { if (live) setView(v); });
    return () => { live = false; };
  }, [read]);
  if (!mine || view === null) return null;
  const chip = 'inline-flex min-w-0 max-w-full items-center gap-1 rounded-row border px-1.5 py-0.5 text-left text-meta';
  const who = !inPanel && <span data-testid="thread-device-who" className="min-w-0 max-w-[12rem] truncate font-medium" title={`@${handle}`}>@{handle}</span>;
  if (view === 'failed') {
    return (
      <button type="button" data-testid="thread-device-chip" className={`${chip} border-warning-border bg-warning-surface text-fg`} onClick={() => void read().then(setView)}>
        {who} {t('threadDevice.label')} <span aria-hidden="true">?</span> {t('devicePick.unread')} · {t('devicePick.retry')}
      </button>
    );
  }
  const nameOf = (id: string) => view.devices.find((d) => d.id === id)?.name ?? t('devicePick.gone');
  const fixed = view.agentDevice?.only === true ? view.agentDevice : null;
  const own = view.threadDevice;
  const agentSays = view.agentDevice ? nameOf(view.agentDevice.deviceId) : t('threadDevice.agentNone');
  if (fixed) {
    return (
      <span data-testid="thread-device-fixed" className="flex min-w-0 max-w-full flex-wrap items-center gap-x-2 gap-y-1 text-meta">
        <span className={`${chip} border-state-active bg-state-active-surface text-fg`}>{who}<span className="shrink-0 text-fg-muted">{t('threadDevice.label')}</span><span className="min-w-0 truncate" title={nameOf(fixed.deviceId)}>{nameOf(fixed.deviceId)}</span><span className="shrink-0">· {t('devicePick.only')}</span></span>
        <span className="text-fg-muted">{t('threadDevice.fixed')}</span>
        {onOpenSettings && <button type="button" data-testid="thread-device-settings" className="font-medium text-link hover:underline" onClick={onOpenSettings}>{t('threadDevice.openSettings')}</button>}
      </span>
    );
  }
  const same = (draft?.deviceId ?? null) === (own?.deviceId ?? null) && (draft?.only ?? false) === (own?.only ?? false);
  const save = async () => {
    setBusy(true); setFailed(null);
    try {
      await getController().setAgentDevice(agentId, draft, rootId);
      setView(await read());
      setOpen(false);
    } catch (e) { setFailed(t('devicePick.failed', { reason: errorText(e, t) })); } finally { setBusy(false); }
  };
  const label = own ? nameOf(own.deviceId) : t('threadDevice.default');
  return (
    <>
      <button type="button" data-testid="thread-device-chip" aria-expanded={open} title={label}
        aria-label={t('threadDevice.chip', { handle, value: own?.only ? `${label} · ${t('devicePick.only')}` : label })}
        className={`${chip} ${own ? 'border-state-active bg-state-active-surface' : 'border-border bg-surface-raised'} text-fg hover:bg-surface-hover`}
        onClick={() => { setDraft(own); setFailed(null); setOpen(!open); }}>
        {who}<span className="shrink-0 text-fg-muted">{t('threadDevice.label')}</span>
        <span className="min-w-0 truncate">{label}</span>
        {own?.only && <span className="shrink-0">· {t('devicePick.only')}</span>}
        <span aria-hidden="true" className="shrink-0 text-fg-subtle">{open ? '▴' : '▾'}</span>
      </button>
      {open && (
        <div role="dialog" aria-label={t('threadDevice.title', { handle })} data-testid="thread-device-picker"
          onKeyDown={(e) => { if (e.key === 'Escape') { e.stopPropagation(); setOpen(false); } }}
          className="my-1 w-full max-w-[460px] basis-full rounded-card border border-border bg-surface-raised p-3 shadow-float">
          <p className="text-body font-semibold text-fg">{t('threadDevice.title', { handle })}</p>
          <ul className="mt-2 flex flex-col gap-1.5">
            <DeviceOption name={group} title={t('threadDevice.asAgent')} note={agentSays} checked={draft === null} disabled={busy} onPick={() => setDraft(null)} />
            {view.devices.map((d) => <DeviceChoice key={d.id} device={d} name={group} checked={draft?.deviceId === d.id} disabled={busy} onPick={() => setDraft({ deviceId: d.id, only: draft?.only ?? false })} />)}
          </ul>
          {draft && (
            <div className="mt-2 flex items-center gap-3 rounded-row border border-border px-2.5 py-2">
              <div className="min-w-0 flex-1"><p className="text-body font-medium text-fg">{t('threadDevice.only')}</p><p className="text-meta text-fg-muted">{t(draft.only ? 'devicePick.onlyOn' : 'devicePick.onlyOff')}</p></div>
              <Switch testId="thread-device-only" ariaLabel={t('threadDevice.only')} checked={draft.only} disabled={busy} onChange={(only) => setDraft({ ...draft, only })} />
            </div>
          )}
          <p className="mt-2 rounded-row border border-warning-border bg-warning-surface px-2.5 py-1.5 text-meta text-fg"><span aria-hidden="true">⚠ </span>{t('threadDevice.warning')}</p>
          {failed && <p role="alert" className="mt-2 text-meta text-warning"><span aria-hidden="true">⚠ </span>{failed}</p>}
          <div className="mt-2 flex justify-end gap-2">
            <ActionButton size="sm" variant="quiet" disabled={busy} onClick={() => setOpen(false)}>{t('devicePick.cancel')}</ActionButton>
            <ActionButton size="sm" variant="solid" data-testid="thread-device-save" disabled={busy || same} onClick={() => void save()}>{t('threadDevice.apply')}</ActionButton>
          </div>
        </div>
      )}
    </>
  );
}

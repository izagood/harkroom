/**
 * API 키 줄의 「기기 고르기」 — 이 에이전트가 그 키를 쓸 기기를 더하고 뺀다(시안 v1 4절). 키 값·부여는 건드리지 않는다.
 *
 * - 서버가 줄 상태에 `keyDevices` 를 실을 때만 선다(옛 서버에서는 줄도 버튼도 지금 그대로다).
 * - `null` = 아직 안 고른 줄(고를 때까지 전처럼 돈다) · `[]` = 쓸 기기가 없다. 둘을 같은 말로 적지 않는다.
 * - 서버가 아직 막지 않으면(`keyDevicesEnforced` 가 참이 아님) 「고른 기기에서만」이라고 적지 않는다.
 * - 저장은 목록을 통째로 바꾼다. 서버는 하나라도 내 기기가 아니면 아무것도 바꾸지 않는다.
 */
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { getController } from '../../state/controller';
import { ApiError, type ExecLineStatus } from '../../lib/api';
import { useT } from '../../i18n/useT';
import type { Translate } from '../../i18n';

/** 고를 수 있는 기기 하나 — 내 기기만. */
export interface KeyDeviceChoice {
  id: string; name: string;
  /** 켜져 있나. 모르면 null. */
  live: boolean | null;
  /** 에이전트가 도는 기기(칩의 「이 기기」와 같은 뜻). */
  current: boolean;
  /** 이 에이전트를 돌릴 수 있는 기기인가. 아니면 골라도 그 기기에서 돌지 않는다. */
  runsAgent: boolean;
}

/** 고른 기기인데 키의 허락이 다른 기기에 묶여 열리지 않는 것. 고르기는 허락을 넓히지 않는다. */
export function boundElsewhere(status: ExecLineStatus | undefined): string[] {
  const chosen = status?.keyDevices;
  if (!chosen) return [];
  return status.devices.filter((d) => d.why === 'grant_other_device' && chosen.includes(d.operatorId)).map((d) => d.operatorId);
}

function failReason(err: unknown, t: Translate): string {
  if (err instanceof ApiError) {
    if (err.status === 400) return t('execKey.devices.fail.device');
    if (err.status === 403) return t('execKey.fail.forbidden');
    if (err.status === 404 || err.status === 405) return t('execKey.fail.oldServer');
    if (err.status === 429) return t('execKey.fail.rate');
    return t('execKey.devices.fail.server');
  }
  return t('execKey.fail.network');
}

/** 줄 아래 한두 줄 — 안 골랐다 · 쓸 기기가 없다 · 아직 막지 않는다 · 허락이 다른 기기에 묶였다. 적을 것이 없으면 null. */
export function KeyDevicesNote({ rowId, status, nameOf }: { rowId: string; status: ExecLineStatus | undefined; nameOf: (id: string) => string }) {
  const t = useT();
  const chosen = status?.keyDevices;
  if (chosen === undefined) return null;
  const on = status?.keyDevicesEnforced === true;
  const bound = boundElsewhere(status);
  const names = (ids: readonly string[]) => ids.map(nameOf).join(' · ');
  const warn = 'text-meta text-warning [overflow-wrap:anywhere]';
  return (
    <div data-testid={`exec-key-devices-note-${rowId}`} className="space-y-1">
      {chosen === null && <div data-kind="pick" className={warn}><span aria-hidden>! </span>{t('execKey.devices.pick')}</div>}
      {chosen?.length === 0 && <div data-kind="none" className={warn}><span aria-hidden>✕ </span>{t(on ? 'execKey.devices.none' : 'execKey.devices.noneNotYet')}</div>}
      {chosen && chosen.length > 0 && !on && <div data-kind="not-yet" className="text-meta text-fg-muted [overflow-wrap:anywhere]">{t('execKey.devices.notYet', { names: names(chosen) })}</div>}
      {bound.length > 0 && <div data-kind="bound" className={warn}><span aria-hidden>✕ </span>{t('execKey.devices.bound', { names: names(bound) })}</div>}
    </div>
  );
}

export function KeyDevicesForm({ agentId, credentialId, name, status, choices, onDone }: {
  agentId: string; credentialId: string; name: string; status: ExecLineStatus;
  /** 내 기기. 읽지 못했으면 null — 그때는 고를 수 없다. */
  choices: readonly KeyDeviceChoice[] | null;
  onDone: (saved: boolean) => void;
}) {
  const t = useT();
  const formRef = useRef<HTMLFormElement>(null);
  const [before] = useState<readonly string[] | null>(status.keyDevices ?? null);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set(before ?? []));
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const enforced = status.keyDevicesEnforced === true;
  const bound = boundElsewhere(status);
  useEffect(() => {
    const form = formRef.current;
    form?.querySelector<HTMLElement>('input, button')?.focus({ preventScroll: true });
    if (typeof form?.scrollIntoView === 'function') form.scrollIntoView({ block: 'nearest' });
  }, []);
  const ids = (choices ?? []).filter((c) => picked.has(c.id)).map((c) => c.id);
  const dropped = (before ?? []).some((id) => !picked.has(id));
  const changed = before === null ? ids.length > 0 : dropped || ids.some((id) => !before.includes(id));
  const ready = choices !== null && changed && !busy;
  const toggle = (id: string) => setPicked((cur) => { const next = new Set(cur); if (!next.delete(id)) next.add(id); return next; });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    setBusy(true);
    setFailed(null);
    void (async () => {
      try {
        await getController().api.setExecKeyDevices(credentialId, agentId, ids);
        onDone(true);
      } catch (err) {
        setFailed(failReason(err, t));
        setBusy(false);
      }
    })();
  };
  return (
    <form ref={formRef} data-testid={`exec-key-devices-form-${credentialId}`} aria-label={t('execKey.devices.title', { name })}
      className="basis-full space-y-2 rounded-row border border-border bg-surface px-3 py-2" onSubmit={submit}
      onKeyDown={(e) => { if (e.key !== 'Escape' || busy) return; e.preventDefault(); e.stopPropagation(); onDone(false); }}>
      <div className="text-meta font-semibold text-fg [overflow-wrap:anywhere]">{t('execKey.devices.title', { name })}</div>
      <p data-testid="exec-key-devices-hint" className="text-meta text-fg-muted">{t(enforced ? 'execKey.devices.hint' : 'execKey.devices.hintNotYet')} {t('execKey.devices.mineOnly')}</p>
      {choices === null ? <p role="alert" className="text-meta text-warning">{t('execKey.devices.loadFailed')}</p>
        : choices.length === 0 ? <p className="text-meta text-fg-muted">{t('execKey.devices.noMine')}</p> : (
          <ul className="space-y-1">
            {choices.map((c) => {
              const says = [
                ...(c.current ? [t('deviceChip.thisDevice')] : []),
                ...(c.live === false ? [t('deviceChip.run.offline')] : []),
              ];
              const warns = [
                ...(c.runsAgent ? [] : [t('execKey.devices.notRunning')]),
                ...(bound.includes(c.id) ? [t('execKey.devices.boundHere')] : []),
              ];
              const on = picked.has(c.id);
              return (
                <li key={c.id}>
                  <label data-testid={`exec-key-device-${c.id}`} className={`flex flex-wrap items-baseline gap-x-2 rounded-row border px-2 py-1 text-body text-fg ${on ? 'border-state-active bg-state-active-surface' : 'border-border'}`}>
                    <input type="checkbox" className="self-center accent-accent" checked={on} disabled={busy} onChange={() => toggle(c.id)} />
                    <span className="min-w-0 [overflow-wrap:anywhere]">{c.name}</span>
                    {says.length > 0 && <span className="text-meta text-fg-muted">{says.join(' · ')}</span>}
                    {warns.length > 0 && <span className="text-meta text-warning">{warns.join(' · ')}</span>}
                  </label>
                </li>
              );
            })}
          </ul>
        )}
      {before !== null && changed && ids.length === 0 && <p data-testid="exec-key-devices-empty" className="text-meta text-warning">{t('execKey.devices.emptyWarn')}</p>}
      {dropped && <p data-testid="exec-key-devices-dropped" className="text-meta text-warning">{t('execKey.devices.dropWarn')}</p>}
      {failed && <p role="alert" data-testid="exec-key-devices-failed" className="text-meta text-danger">{t('execKey.devices.failed', { reason: failed })}</p>}
      <div className="flex justify-end gap-2">
        <button type="button" disabled={busy} className="rounded-row border border-border-strong px-3 py-1 text-meta" onClick={() => onDone(false)}>{t('execKey.cancel')}</button>
        <button type="submit" disabled={!ready} className="rounded-row bg-fg px-3 py-1 text-meta font-medium text-surface hover:opacity-90 disabled:opacity-50">{t('execKey.devices.save')}</button>
      </div>
    </form>
  );
}

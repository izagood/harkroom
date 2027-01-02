import { useCallback, useEffect, useId, useRef, useState } from 'react';
import type { MergeAccountsView } from '@harkroom/shared/operatorProtocol';
import { getController } from '../../state/controller';
import type { AgentDeviceView, DevicePref, PickDevice } from '../../lib/api';
import { errorText } from '../../lib/errorText';
import { refusalNote, type DeviceRunner } from '../../lib/deviceRunner';
import { useT } from '../../i18n/useT';
import { ActionButton } from '../ui/ActionButton';
import { DeviceChoice, DeviceOption, DeviceState } from '../DeviceOptions';
import { Switch } from './primitives';

/**
 * 에이전트가 도는 기기 — 평소에는 한 줄, 누르면 펼쳐 하나를 고른다. 정하지 않아도 돈다.
 *
 * 서버가 기기 고르기를 켰고 보는 사람이 그 에이전트의 주인일 때만 선다(`onReady(true)`). 그 밖에는 아무것도 그리지 않아 지금 화면
 * 그대로다. 읽지 못했으면 「정하지 않음」이 아니라 「확인하지 못함」이라 적는다.
 */
export function AgentDevicePick({ agentId, agentName, disabled, runnerOf, onReady, flash }: {
  agentId: string;
  agentName: string;
  disabled?: boolean;
  /** 그 기기(지금 등록의 id)에서 러너가 어떤가 — 시작을 거절했으면 까닭을 적는다. */
  runnerOf?: (operatorId: string) => DeviceRunner | undefined;
  /** 이 칸이 서 있나 — 부모는 그동안 옛 기기 목록과 고르개를 접는다. */
  onReady?: (ready: boolean) => void;
  flash?: boolean;
}) {
  const t = useT();
  const group = useId();
  const [view, setView] = useState<AgentDeviceView | 'failed' | null>(null);
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<DevicePref | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ bad: boolean; text: string } | null>(null);
  const [menu, setMenu] = useState<string | null>(null);
  const [merge, setMerge] = useState<{ id: string; data: MergeAccountsView | 'loading' | 'failed' } | null>(null);
  const agentRef = useRef(agentId);
  agentRef.current = agentId;

  const load = useCallback(async () => {
    const c = getController();
    if (typeof c.agentDevice !== 'function') return;
    let next: AgentDeviceView | 'failed' | null;
    try { next = await c.agentDevice(agentId); } catch { next = 'failed'; }
    if (agentRef.current !== agentId) return;
    setView(next === 'failed' || Array.isArray(next?.devices) ? next : null);
    if (next && next !== 'failed') setDraft(next.agentDevice ?? null);
  }, [agentId]);
  useEffect(() => { setView(null); setOpen(false); setNote(null); setMenu(null); setMerge(null); void load(); }, [load]);
  const ready = view !== null && view !== 'failed';
  useEffect(() => { onReady?.(ready); }, [ready, onReady]);
  useEffect(() => () => onReady?.(false), [onReady]);

  if (view === null) return null;
  const line = (value: React.ReactNode, action: React.ReactNode) => (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
      <span className="text-body text-fg-muted">{t('devicePick.label')}</span>
      <span data-testid="agent-device-value" className="flex min-w-0 flex-wrap items-baseline gap-x-2 text-body font-semibold text-fg">{value}</span>
      <span className="ml-auto">{action}</span>
    </div>
  );
  const box = `rounded-row border p-3 transition-shadow ${flash ? 'border-state-active ring-2 ring-state-active' : 'border-border'}`;
  if (view === 'failed') {
    return (
      <div data-testid="agent-device" className={box}>
        {line(<span className="text-warning"><span aria-hidden="true">? </span>{t('devicePick.unread')}</span>,
          <ActionButton size="sm" variant="quiet" onClick={() => void load()}>{t('devicePick.retry')}</ActionButton>)}
      </div>
    );
  }

  const saved = view.agentDevice;
  const savedDevice = view.devices.find((d) => d.id === saved?.deviceId);
  const nameOf = (d: PickDevice | undefined) => d?.name ?? t('devicePick.gone');
  const off = busy || disabled === true;
  const same = (draft?.deviceId ?? null) === (saved?.deviceId ?? null) && (draft?.only ?? false) === (saved?.only ?? false);
  const restartable = view.devices.filter((d) => d.live && d.usable !== false);

  const save = async () => {
    setBusy(true); setNote(null);
    try {
      await getController().setAgentDevice(agentId, draft);
      await load();
      setNote({ bad: false, text: t('devicePick.saved') });
    } catch (e) {
      setNote({ bad: true, text: t('devicePick.failed', { reason: errorText(e, t) }) });
    } finally { setBusy(false); }
  };
  const restart = async (d?: PickDevice) => {
    setBusy(true); setNote(null); setMenu(null);
    try {
      const res = await getController().restartAgent(agentId, d?.operatorId);
      const sent = String(res.operatorIds?.length ?? 1);
      setNote({ bad: false, text: d ? t('agents.devices.sentOne', { name: d.name }) : t('devicePick.sentAll', { n: sent }) });
    } catch {
      setNote({ bad: true, text: t('agents.restart.failed') });
    } finally { setBusy(false); }
  };
  const showMerge = async (d: PickDevice) => {
    setMenu(null); setMerge({ id: d.id, data: 'loading' });
    try { setMerge({ id: d.id, data: await getController().getMergeAccounts(agentId, d.operatorId) }); }
    catch { setMerge({ id: d.id, data: 'failed' }); }
  };
  const menuOf = (d: PickDevice) => menu === d.id && (
          <div role="menu" className="absolute right-0 top-full z-10 mt-1 w-max min-w-[180px] rounded-row border border-border bg-surface text-meta shadow-md">
            <button type="button" role="menuitem" disabled={off || !d.live || !d.operatorId} onClick={() => void restart(d)}
              className="block w-full px-3 py-1.5 text-left text-fg hover:bg-surface-sunken disabled:opacity-50">{t('agents.devices.restartOne')}</button>
            <button type="button" role="menuitem" disabled={!d.operatorId} onClick={() => void showMerge(d)}
              className="block w-full border-t border-border px-3 py-1.5 text-left text-fg hover:bg-surface-sunken disabled:opacity-50">{t('agents.devices.mergeLine')}</button>
          </div>
        );
  const below = (d: PickDevice) => {
    const runner = d.operatorId ? runnerOf?.(d.operatorId) : undefined;
    const scopes = merge?.id === d.id && typeof merge.data === 'object' ? Object.entries(merge.data.report?.byScope ?? {}) : [];
    return (
      <>
        {runner?.state === 'refused' && <p data-testid="agent-device-refused-why" className="mt-1 pl-6 text-meta text-fg-muted [overflow-wrap:anywhere]">{refusalNote(runner.reason ?? '', t)}</p>}
        {(runner?.missingMcp?.length ?? 0) > 0 && <p className="mt-1 pl-6 text-meta text-warning [overflow-wrap:anywhere]">{t('agents.devices.missingMcp', { names: runner!.missingMcp!.join(', ') })}</p>}
        {merge?.id === d.id && (
          <div data-testid="agent-device-merge" className="mt-1.5 rounded-row bg-surface-sunken px-2 py-1.5 text-meta text-fg">
            {merge.data === 'loading' ? '…' : merge.data === 'failed' ? t('agents.devices.failed', { reason: t('operators.listFailed') })
              : scopes.length > 0 ? <ul>{scopes.map(([scope, login]) => <li key={scope} className="font-mono [overflow-wrap:anywhere]">{`${scope} → ${login}`}</li>)}</ul>
                : t('agents.devices.mergeNone')}
          </div>
        )}
      </>
    );
  };

  return (
    <div data-testid="agent-device" className={box}>
      {line(
        saved ? <><span className="min-w-0 [overflow-wrap:anywhere]">{nameOf(savedDevice)}</span>{savedDevice && <DeviceState live={savedDevice.live} />}{saved.only && <span className="text-meta font-medium text-state-active">· {t('devicePick.only')}</span>}</> : t('devicePick.none'),
        <button type="button" data-testid="agent-device-toggle" aria-expanded={open} className="rounded-row px-1 text-meta font-medium text-link hover:underline"
          onClick={() => { setOpen(!open); setDraft(saved); setNote(null); setMenu(null); }}>{t(open ? 'devicePick.fold' : 'devicePick.change')} <span aria-hidden="true">{open ? '▴' : '▾'}</span></button>,
      )}
      {open && (
        <div className="mt-3 border-t border-border pt-3">
          <div className="mb-2 flex flex-wrap items-center gap-2">
            <h4 className="min-w-0 text-body font-semibold text-fg [overflow-wrap:anywhere]">{t('devicePick.title', { name: agentName })}</h4>
            <span className="ml-auto"><ActionButton size="sm" variant="normal" disabled={off || restartable.length === 0} onClick={() => void restart()}>{t('agents.devices.restartAll')}</ActionButton></span>
          </div>
          <ul role="radiogroup" aria-label={t('devicePick.title', { name: agentName })} className="flex flex-col gap-1.5">
            <DeviceOption name={group} title={t('devicePick.none')} note={t('devicePick.noneNote')} checked={draft === null} disabled={off} onPick={() => setDraft(null)} />
            {view.devices.map((d) => (
              <DeviceChoice key={d.id} device={d} name={group} checked={draft?.deviceId === d.id} disabled={off}
                onPick={() => setDraft({ deviceId: d.id, only: draft?.only ?? false })}
                chip={d.operatorId && runnerOf?.(d.operatorId)?.state === 'refused'
                  ? <span data-testid="agent-device-refused" className="shrink-0 rounded-full border border-warning-border bg-warning-surface px-1.5 text-meta text-warning"><span aria-hidden="true">✕ </span>{t('deviceChip.run.refused')}</span> : undefined}
                aside={<span className="relative shrink-0"><button type="button" aria-haspopup="menu" aria-expanded={menu === d.id} aria-label={t('agents.devices.menu', { name: d.name })}
                  className="shrink-0 rounded-row px-1.5 text-body text-fg-muted hover:bg-surface-sunken" onClick={() => setMenu(menu === d.id ? null : d.id)}>⋯</button>{menuOf(d)}</span>}
                below={below(d)} />
            ))}
          </ul>
          {draft && (
            <div className="mt-2 flex items-center gap-3 rounded-row border border-border bg-surface-raised px-2.5 py-2">
              <div className="min-w-0 flex-1">
                <p className="text-body font-medium text-fg">{t('devicePick.only')}</p>
                <p id={`${group}-only`} data-testid="agent-device-only-note" className="text-meta text-fg-muted">{t(draft.only ? 'devicePick.onlyOn' : 'devicePick.onlyOff')}</p>
              </div>
              <Switch testId="agent-device-only" ariaLabel={t('devicePick.only')} ariaDescribedBy={`${group}-only`} checked={draft.only} disabled={off} onChange={(only) => setDraft({ ...draft, only })} />
            </div>
          )}
          <div className="mt-2 flex flex-wrap items-center gap-2">
            <span className="min-w-0 flex-1 text-meta text-fg-muted">{t('devicePick.next')}</span>
            <ActionButton size="sm" variant="solid" data-testid="agent-device-save" disabled={off || same} onClick={() => void save()}>{t('devicePick.save')}</ActionButton>
          </div>
        </div>
      )}
      {note && <p role={note.bad ? 'alert' : 'status'} data-testid="agent-device-note" className={`mt-2 text-meta ${note.bad ? 'text-warning' : 'text-state-active'}`}><span aria-hidden="true">{note.bad ? '⚠ ' : '✓ '}</span>{note.text}</p>}
    </div>
  );
}

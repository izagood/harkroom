import { useCallback, useEffect, useId, useState } from 'react';
import { readDeviceWait, type DeviceWaitPhase, type MessageRow, type WakeMeta } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { selectAccountNames, shownHandle } from '../lib/accountNames';
import type { DeviceLineView } from '../lib/api';
import { endedWhy, lineRefusal, usable } from '../lib/deviceWait';
import { stampLabel } from '../lib/day';
import { durationLabel } from '../lib/time';
import { displayBody } from '../lib/mention';
import { useLocale, useT } from '../i18n/useT';
import { DeviceChoice, DeviceState } from './DeviceOptions';
import { ActionButton } from './ui/ActionButton';

/**
 * 이 줄이 기다리는 기기 — 그 에이전트의 주인에게만 온다. 주인이 아니면 묻지도 않는다.
 * 읽을 수 없으면(403·404·409) `view` 가 `null` 이고, 못 읽었으면 `failed` 다. 그때 화면에는 기기 이름이 없다.
 */
export function useDeviceLine(lineId: string | null, agentId: string, stamp: string): { view: DeviceLineView | null; failed: boolean; mine: boolean; reload: () => void } {
  const mine = useActiveStore((s) => s.me?.kind === 'human' && s.accounts[agentId]?.ownerAccountId === s.me.id);
  const [view, setView] = useState<DeviceLineView | null>(null);
  const [failed, setFailed] = useState(false);
  const [tick, setTick] = useState(0);
  const reload = useCallback(() => setTick((n) => n + 1), []);
  useEffect(() => {
    if (!mine || !lineId) { setView(null); setFailed(false); return; }
    let live = true;
    const got = (v: DeviceLineView | null, bad: boolean) => { if (live) { setView(v); setFailed(bad); } };
    getController().deviceLine(lineId).then((v) => got(v, false), () => got(null, true));
    return () => { live = false; };
  }, [mine, lineId, stamp, tick]);
  return { view, failed, mine, reload };
}

/** 주인인데 기기를 읽지 못했을 때 — 칸이 말없이 사라지지 않게 한다. */
export function DevicesUnread({ onRetry }: { onRetry: () => void }) {
  const t = useT();
  return (
    <p data-testid="device-wait-unread" className="flex flex-wrap items-baseline gap-x-2 text-meta text-fg">
      <span><span aria-hidden="true">? </span>{t('deviceWait.unread')}</span>
      <button type="button" data-testid="device-wait-retry" className="font-medium text-link hover:underline" onClick={onRetry}>{t('devicePick.retry')}</button>
    </p>
  );
}

/** 「나에게만」 칸 — 기다리는 기기와 켜짐. */
export function PickedDevices({ view }: { view: DeviceLineView }) {
  const t = useT();
  const picked = view.devices.filter((d) => d.picked).sort((a, b) => (a.order ?? 0) - (b.order ?? 0));
  if (picked.length === 0) return null;
  return (
    <p data-testid="device-wait-picked" className="flex flex-wrap items-baseline gap-x-2 gap-y-1 text-meta text-fg">
      <span className="shrink-0 rounded-full border border-state-active px-1.5 text-state-active">{t('deviceWait.onlyMe')}</span>
      {picked.map((d) => (
        <span key={d.id} className="inline-flex min-w-0 max-w-full flex-wrap items-baseline gap-x-1.5"><span className="min-w-0 [overflow-wrap:anywhere]">{d.name}</span><DeviceState live={d.live} /></span>
      ))}
    </p>
  );
}

const DONE: Record<Exclude<DeviceWaitPhase, 'waiting'>, { mark: string; key: 'deviceWait.started' | 'deviceWait.moved' | 'deviceWait.stopped' | 'deviceWait.ended' }> = {
  started: { mark: '✓', key: 'deviceWait.started' },
  moved: { mark: '✓', key: 'deviceWait.moved' },
  stopped: { mark: '–', key: 'deviceWait.stopped' },
  ended: { mark: '–', key: 'deviceWait.ended' },
};

/** 고른 기기가 켜지기를 기다리는 줄. 끝난 뒤에는 한 줄만 남는다.
 * 줄의 `wakeAt` 은 주인에게 묻는 날이라 적지 않는다. 그날이 지났으면 답하기 전에는 켜져도 시작하지 않는다. */
export function DeviceWaitRow({ message, wake }: { message: MessageRow; wake: WakeMeta['wake'] }) {
  const t = useT();
  const locale = useLocale();
  const author = useActiveStore((s) => s.accounts[message.authorId]);
  const wait = readDeviceWait(wake);
  const waiting = wait?.phase === 'waiting';
  const { view, failed, mine, reload } = useDeviceLine(waiting ? message.id : null, message.authorId, `${wake.wakeAt}`);
  const [open, setOpen] = useState(false);
  const [pick, setPick] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ text: string; over: boolean } | null>(null);
  const group = useId();
  if (!wait) return null;

  if (wait.phase !== 'waiting') {
    const done = DONE[wait.phase];
    const at = typeof wake.firedAt === 'string' ? wake.firedAt : wake.canceledAt;
    const why = wait.phase === 'ended' ? endedWhy(wait.mark.ended, t) : null;
    return (
      <div data-testid="device-wait-row" data-phase={wait.phase} className="px-4 py-0.5">
        <p className="flex flex-wrap items-baseline gap-x-1.5 text-meta text-fg-muted">
          <span aria-hidden="true">{done.mark}</span>
          <span className="font-medium text-fg-agent">{shownHandle(author, t)}</span>
          <span className="font-medium text-fg">{t(done.key)}</span>
          {why && <span>· {why}</span>}
          {at && !Number.isNaN(Date.parse(at)) && <span className="text-fg-subtle">· {stampLabel(at, locale)}</span>}
        </p>
      </div>
    );
  }

  const targets = (view?.devices ?? []).filter((d) => !(d.picked && !d.live));
  const can = view?.canMove === true && targets.some((d) => usable(d) && d.live);
  const chosen = targets.find((d) => d.id === pick && usable(d) && d.live) ?? targets.find((d) => usable(d) && d.live);
  const elsewhere = (view?.devices ?? []).some((d) => !d.picked && usable(d) && d.live);
  const asked = Date.parse(wake.wakeAt) <= Date.now();
  const act = async (run: () => Promise<void>, ok: string) => {
    setBusy(true); setNote(null);
    try {
      await run();
      setOpen(false);
      setNote({ text: ok, over: true });
    } catch (e) {
      const r = lineRefusal(e, t);
      setNote(r);
      if (r.over) setOpen(false); else reload();
    } finally { setBusy(false); }
  };
  return (
    <div data-testid="device-wait-row" data-phase="waiting" className="px-4 py-1">
      <div className="max-w-[560px] rounded-row border border-warning-border bg-warning-surface px-3 py-2">
        <p className="text-body font-semibold text-fg"><span aria-hidden="true">⏳ </span>{t('deviceWait.waiting', { name: shownHandle(author, t) })}</p>
        <p className="text-meta text-fg">{t(asked ? 'deviceWait.asked' : 'deviceWait.starts')} · {t('deviceWait.waited', { duration: durationLabel(Math.max(0, Date.now() - Date.parse(message.createdAt)), locale, 'coarse') })}</p>
        {mine && failed && <div className="mt-2 border-t border-warning-border pt-2"><DevicesUnread onRetry={reload} /></div>}
        {mine ? view && (
          <div className="mt-2 flex flex-col gap-2 border-t border-warning-border pt-2">
            <PickedDevices view={view} />
            {!can && <p data-testid="device-wait-cannot" className="text-meta text-fg-muted">{t(!view.canMove && elsewhere ? 'deviceWait.onlyHere' : 'deviceWait.noOther')}</p>}
            {!note?.over && (
              <div className="flex flex-wrap gap-2">
                {can && <ActionButton size="sm" variant="normal" data-testid="device-wait-move" aria-expanded={open} disabled={busy} onClick={() => setOpen(!open)}>{t('deviceWait.move')} <span aria-hidden="true">{open ? '▴' : '▾'}</span></ActionButton>}
                <ActionButton size="sm" variant="normal" data-testid="device-wait-stop" disabled={busy} onClick={() => void act(() => getController().stopDeviceLine(message.id), t('deviceWait.stopSent'))}><span aria-hidden="true">■ </span>{t('deviceWait.stop')}</ActionButton>
              </div>
            )}
          </div>
        ) : <p className="mt-1 text-meta text-fg-muted">{t('deviceWait.ownerMoves')}</p>}
        {open && can && (
          <fieldset data-testid="device-wait-picker" className="mt-2 rounded-row border border-border bg-surface-raised p-2.5">
            <legend className="sr-only">{t('deviceWait.which')}</legend>
            <p className="text-body font-semibold text-fg" aria-hidden="true">{t('deviceWait.which')}</p>
            <ul className="mt-1.5 flex flex-col gap-1.5">
              {targets.map((d) => <DeviceChoice key={d.id} device={d} name={group} needLive checked={chosen?.id === d.id} disabled={busy} onPick={() => setPick(d.id)} />)}
            </ul>
            <p className="mt-1.5 text-meta text-fg-muted">{t('deviceWait.onlyThis')}</p>
            <div className="mt-2 flex justify-end gap-2">
              <ActionButton size="sm" variant="quiet" disabled={busy} onClick={() => setOpen(false)}>{t('devicePick.cancel')}</ActionButton>
              <ActionButton size="sm" variant="solid" data-testid="device-wait-start" disabled={busy || !chosen}
                onClick={() => { if (chosen) void act(() => getController().startDeviceLine(message.id, chosen.id), t('deviceWait.startSent')); }}>{t('deviceWait.startHere')}</ActionButton>
            </div>
          </fieldset>
        )}
        {note && <p role="status" data-testid="device-wait-note" className="mt-1.5 text-meta text-fg">{note.text}</p>}
      </div>
    </div>
  );
}

/**
 * 기기를 옮겨 이어 가는 예약 — 시각이 아니라 이 턴의 끝을 기다린다. 기기 이름은 주인에게만 보인다.
 * 일을 잇지 못했으면 그 말을 앱 언어로 앞에 두고, 사유는 서버 머리말이 붙지 않은 것을 쓴다.
 */
export function DeviceMoveRow({ message, wake }: { message: MessageRow; wake: WakeMeta['wake'] }) {
  const t = useT();
  const locale = useLocale();
  const author = useActiveStore((s) => s.accounts[message.authorId]);
  const accounts = useActiveStore(selectAccountNames);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? undefined;
  const moving = wake.deviceMove !== undefined;
  const fired = typeof wake.firedAt === 'string';
  const canceled = !fired && typeof wake.canceledAt === 'string';
  const { view } = useDeviceLine(moving ? message.id : null, message.authorId, `${fired}`);
  const picked = view?.devices.filter((d) => d.picked).sort((a, b) => (a.order ?? 0) - (b.order ?? 0));
  const to = (picked?.find((d) => d.live) ?? picked?.[0])?.name ?? t('deviceMove.set');
  const own = typeof wake.notLinked?.reason === 'string' ? wake.notLinked.reason : null;
  const reason = displayBody(own === null ? message : { ...message, body: own }, accounts, groups, teams);
  const when = Number.isNaN(Date.parse(wake.wakeAt)) ? null : stampLabel(wake.wakeAt, locale);
  const status = !moving ? (when === null ? t('chat.wake.again') : t('chat.wake.againAt', { when }))
    : t(fired ? 'deviceMove.done' : canceled ? 'deviceMove.canceled' : 'deviceMove.next', { device: to });
  return (
    <div data-testid="device-move-row" className="px-4 py-0.5">
      <div className="flex flex-wrap items-baseline gap-x-1.5 text-meta text-fg-muted">
        <span aria-hidden="true">{moving ? (fired ? '✓' : canceled ? '–' : '⇢') : '🕐'}</span>
        <span className="font-medium text-fg-agent">{shownHandle(author, t)}</span>
        <span className="min-w-0 text-fg [overflow-wrap:anywhere]">{status}</span>
        {wake.notLinked !== undefined && <span data-testid="device-move-not-linked" className="text-warning"><span aria-hidden="true">⚠ </span>{t('deviceMove.notLinked')}</span>}
        {reason && <span className="min-w-0 max-w-full truncate text-fg-subtle" title={reason}>· {reason}</span>}
      </div>
    </div>
  );
}

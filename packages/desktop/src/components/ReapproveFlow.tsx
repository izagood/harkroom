import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';
import { ApiError, type PausedGrantView } from '../lib/api';
import { changedFieldsOf, grantState, movedDevice, type DefaultDevice, type GrantState } from '../lib/grantPause';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';
import { Overlay } from './Overlay';
import { FieldChip, readDefaultDevice, ReapproveDialog } from './ReapproveDialog';
import { Button } from './settings/primitives';
import { Mark } from './settings/rows';
import { useNames } from './settings/accountNames';

/** 카드가 센 정지 하나 — 허락 id 와 멈춘 시각. 지금 시각이 다르면 이 창에서 풀지 않는다. */
export interface PauseScope { id: string; at: string }

/** 다시 허락한 것 — `moved` 는 서버의 답에 적힌 기기가 허락의 기기와 다를 때 그 기기 id. */
interface Done { g: PausedGrantView; moved: string | null }

export type LeftWhy = Exclude<GrantState, 'paused' | 'done'> | 'changed' | 'failed';
export const WHY: Record<LeftWhy, MessageKey> = {
  off: 'pause.stateOff', owner: 'pause.stateOwner', expired: 'pause.stateExpired', noMachine: 'pause.stateNoMachine',
  gone: 'pause.stateGone', changed: 'pause.stateChanged', failed: 'pause.stateFailed',
  notThere: 'pause.stateNotThere', signedOut: 'pause.stateSignedOut',
};
const CODE_WHY: Record<string, LeftWhy> = {
  changed_since: 'changed', state_changed: 'changed', agent_disabled: 'off', secret_expired: 'expired', not_assigned: 'noMachine',
  not_own_agent: 'owner', not_found: 'gone', operator_not_allowed: 'notThere', device_signed_out: 'signedOut',
};

/**
 * 카드의 [다시 허락]이 여는 창(시안 v1 ③④). 열 때마다 최신 상태를 읽고, 다 읽기 전에는 잠근다. 허락마다 따로 보내고, 보내는 시각은
 * **이 창에 보인 줄의 `lastChangedAt`** 그대로다. 그 사이 또 바뀌었으면 다시 보내지 않고 새 내용을 보여 준다. 기기에 묶인 허락은
 * 기기 이름을 보인 뒤에만 보낸다.
 */
export function ReapproveFlow({ scope: asked, onClose, onOpenSettings }: {
  scope: PauseScope[];
  /** 닫혔다 — 카드가 지금 상태를 다시 읽는다. */
  onClose(): void;
  onOpenSettings?: (section: 'agents', targetId: string) => void;
}) {
  // 연 순간의 범위로 고정한다 — 창을 연 사이 카드에 더해진 허락이 이 창에 말없이 섞이지 않는다.
  const [scope] = useState(asked);
  const t = useT();
  const locale = useLocale();
  const nameOf = useNames();
  const me = useActiveStore((s) => s.me?.id);
  const channelLabel = useChannelLabel();
  const [rows, setRows] = useState<PausedGrantView[] | null>(null);
  /** 내 목록의 기기 이름. `null` 은 읽는 중. */
  const [machines, setMachines] = useState<Record<string, string> | 'failed' | null>(null);
  /** 에이전트마다 지금 기본 기기. 읽는 중이거나 읽지 못한 에이전트는 없다 — 그 줄에는 기본 기기 안내를 붙이지 않는다. */
  const [mains, setMains] = useState<Record<string, DefaultDevice | null>>({});
  const [off, setOff] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<{ done: Done[]; left: { g: PausedGrantView; why: LeftWhy }[] } | null>(null);
  /** 한 개짜리 창으로 보는 허락 — 처음부터 하나였거나, 결과에서 [바뀐 것 보기]를 눌렀다. */
  const [one, setOne] = useState<{ id: string; newSince: string | null; again: boolean } | null>(null);
  const live = useRef(true);
  useEffect(() => { live.current = true; return () => { live.current = false; }; }, []);

  const read = useCallback(async () => {
    const got = await getController().mySecretGrants(scope.map((s) => s.id));
    if (live.current) setRows(got);
    return got;
  }, [scope]);
  useEffect(() => {
    void read().catch(() => { if (live.current) setError(t('pause.loadFailed')); });
    void Promise.resolve().then(() => getController().operators())
      .then((ops) => { if (live.current) setMachines(Object.fromEntries(ops.map((o) => [o.id, o.name]))); })
      .catch(() => { if (live.current) setMachines('failed'); });
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [read]);

  useEffect(() => {
    // 하나짜리 창은 제가 읽는다.
    if (!rows || scope.length < 2) return;
    let on = true;
    setMains({});
    const bound = new Map(rows.filter((g) => g.operatorId).map((g) => [g.agentId, g.assignedOperatorId]));
    for (const [agentId, assigned] of bound) {
      void readDefaultDevice(agentId, () => assigned).then((d) => { if (on) setMains((m) => ({ ...m, [agentId]: d })); });
    }
    return () => { on = false; };
  }, [rows, scope]);

  const at = useMemo(() => new Map(scope.map((s) => [s.id, s.at])), [scope]);
  const open = (rows ?? []).filter((g) => grantState(g, at.get(g.id) ?? '', me) === 'paused');
  const openAgent = onOpenSettings ? (id: string) => { onClose(); onOpenSettings('agents', id); } : undefined;
  const send = (g: PausedGrantView) => getController().reapproveSecretGrant(g.secretId, g.id, g.lastChangedAt);

  const names = machines !== null && machines !== 'failed' ? machines : null;
  const single = result ? undefined : one ? open.find((g) => g.id === one.id) : scope.length === 1 || open.length === 1 ? open[0] : undefined;
  if (rows === null || (!single && open.length === 0 && !result)) {
    // 읽는 중이거나, 연 사이 다른 데서 이미 풀렸다.
    return (
      <Overlay label={t('secrets.reapprove')} onClose={onClose} align="center" className="w-[22rem]">
        <div className="flex flex-col gap-3 p-4 text-meta">
          <p className="text-name font-medium text-fg">{t('secrets.reapprove')}</p>
          {error ? <p role="alert" data-testid="reapprove-load-error" className="text-fg"><Mark kind="off">{error}</Mark></p>
            : <p className="text-fg-muted" data-testid="reapprove-loading">{rows === null ? t('secrets.loading') : t(nothingLeft(rows, scope, me))}</p>}
          <div className="flex justify-end gap-2">
            <Button onClick={onClose}>{t('pause.close')}</Button>
            {rows === null && <Button variant="solid" disabled testId="confirm-ok">{t('secrets.reapprove')}</Button>}
          </div>
        </div>
      </Overlay>
    );
  }

  if (single) {
    const confirm = async () => {
      setBusy(true); setError(null);
      try {
        const moved = movedDevice(single, await send(single));
        if (!live.current) return;
        // 기기가 바뀌었으면 닫지 않고 말한다 — 창에 보인 기기와 다르다.
        if (moved) setResult({ done: [{ g: single, moved }], left: [] }); else onClose();
      } catch (e) {
        const code = e instanceof ApiError ? e.code : '';
        if (code === 'not_suspended') { onClose(); return; }
        if (code === 'changed_since' || code === 'state_changed') {
          // 자동으로 다시 보내지 않는다 — 새 내용을 보여 주고 사람이 다시 누른다.
          const seen = single.lastChangedAt;
          setRows(null);
          setOne({ id: single.id, newSince: seen, again: true });
          try { await read(); } catch { setError(t('pause.loadFailed')); }
        } else {
          setError(code === 'secret_expired' ? t('secrets.reapproveErrExpired')
            : code === 'not_assigned' ? t('secrets.reapproveErrNotAssigned', { name: nameOf(single.agentId) })
            : code === 'operator_not_allowed' ? t('secrets.reapproveErrDevice', { name: nameOf(single.agentId) })
            : code === 'device_signed_out' ? t('secrets.reapproveErrSignedOut')
            : code === 'agent_disabled' ? t('secrets.reapproveErrDisabled') : t(WHY[CODE_WHY[code] ?? 'failed']));
        }
      } finally { if (live.current) setBusy(false); }
    };
    return (
      <ReapproveDialog
        secretName={single.secretName}
        grant={{ ...single, changedFields: changedFieldsOf(single) }}
        changes={single.changes}
        newSince={one?.newSince ?? null}
        again={one?.again ?? false}
        error={error}
        busy={busy}
        nameOf={nameOf}
        channelLabel={channelLabel}
        onOpenAgent={openAgent}
        onCancel={onClose}
        onConfirm={() => void confirm()}
      />
    );
  }

  if (result) {
    const n = result.left.length;
    const title = n ? t('pause.resultTitle', { done: String(result.done.length), left: String(n) }) : t('pause.resultAll', { n: String(result.done.length) });
    return (
      <Overlay label={title} onClose={onClose} align="center" className="w-[30rem]">
        <div className="flex min-h-0 flex-col gap-3 break-keep p-4 text-meta" data-testid="reapprove-result">
          <p className="text-name font-medium text-fg">{title}</p>
          <div className="min-h-0 overflow-y-auto">
            {n > 0 && (
              <>
                <div className="mb-1 text-fg-subtle">{t('pause.resultLeft')}</div>
                <ul className="mb-3 flex flex-col gap-2" data-testid="reapprove-left">
                  {result.left.map(({ g, why }) => (
                    <li key={g.id} className="flex flex-wrap items-center gap-x-2 gap-y-1">
                      <span className="font-medium text-fg">{nameOf(g.agentId)}</span>
                      <span className="font-mono text-fg-muted">{g.secretName}</span>
                      <Mark kind={why === 'changed' ? 'attention' : 'off'}>{t(WHY[why])}</Mark>
                      {why === 'changed'
                        ? <button type="button" className="ml-auto text-link hover:underline" data-testid={`reapprove-see-${g.id}`}
                            onClick={() => {
                              const seen = g.lastChangedAt;
                              setRows(null); setResult(null); setError(null);
                              setOne({ id: g.id, newSince: seen, again: true });
                              void read().catch(() => { if (live.current) setError(t('pause.loadFailed')); });
                            }}>{t('pause.seeChange')}</button>
                        : openAgent && why !== 'gone' && why !== 'expired' && <button type="button" className="ml-auto text-link hover:underline" onClick={() => openAgent(g.agentId)}>{t('secrets.openAgentSettings')}</button>}
                    </li>
                  ))}
                </ul>
              </>
            )}
            {result.done.length > 0 && (
              <>
                <div className="mb-1 text-fg-subtle">{t('pause.resultDone')}</div>
                <ul className="flex flex-col gap-1" data-testid="reapprove-done">
                  {result.done.map(({ g, moved }) => (
                    <li key={g.id}>
                      <Mark kind="ok">{nameOf(g.agentId)} · {g.secretName}</Mark>
                      {moved && <div role="alert" data-testid={`reapprove-moved-${g.id}`}><Mark kind="attention">{t('secrets.reapprovedMoved', { machine: names?.[moved] ?? t('secrets.machineOther') })}</Mark></div>}
                    </li>
                  ))}
                </ul>
              </>
            )}
          </div>
          <div className="flex justify-end"><Button variant="solid" onClick={onClose} testId="reapprove-result-close">{t('pause.close')}</Button></div>
        </div>
      </Overlay>
    );
  }

  /** 허락의 기기가 내 목록에 없다 — 이름을 보일 수 없어 이 줄은 고를 수 없다. */
  const hidden = (g: PausedGrantView) => !!g.operatorId && names !== null && names[g.operatorId] === undefined;
  const picked = open.filter((g) => !off.has(g.id) && !hidden(g));
  const machineLocked = names === null && picked.some((g) => g.operatorId);
  const groups = [...new Set(open.map((g) => g.secretId))].map((id) => open.filter((g) => g.secretId === id));
  const title = t('pause.bundleTitle', { n: String(new Set(open.map((g) => g.agentId)).size) });
  const confirmAll = async () => {
    setBusy(true);
    const done: Done[] = [];
    const left: { g: PausedGrantView; why: LeftWhy }[] = [];
    // 허락마다 따로 판정한다 — 하나가 거절돼도 나머지는 간다.
    for (const g of picked) {
      try { done.push({ g, moved: movedDevice(g, await send(g)) }); } catch (e) {
        const code = e instanceof ApiError ? e.code : '';
        if (code === 'not_suspended') done.push({ g, moved: null }); else left.push({ g, why: CODE_WHY[code] ?? 'failed' });
      }
    }
    if (!live.current) return;
    setBusy(false);
    setResult({ done, left });
  };
  return (
    <Overlay label={title} onClose={busy ? () => undefined : onClose} align="center" className="w-[32rem]">
      <div className="flex min-h-0 flex-col gap-3 break-keep p-4 text-meta">
        <p className="text-name font-medium text-fg">{title}</p>
        <div className="min-h-0 flex-1 overflow-y-auto" data-testid="reapprove-bundle">
          {groups.map((list) => (
            <div key={list[0]!.secretId} className="mb-3">
              <div className="mb-1 font-mono text-fg-subtle">{t('pause.bundleGroup', { name: list[0]!.secretName, n: String(list.length) })}</div>
              <ul className="flex flex-col gap-2">
                {list.map((g) => {
                  const who = g.changes[0];
                  const machine = machines === null ? '…' : names === null ? t('secrets.reapproveMachineUnknown')
                    : names[g.operatorId ?? ''] ?? t('secrets.reapproveMachineHidden');
                  const main = mains[g.agentId];
                  const otherDefault = names !== null && g.operatorId && main && main.operatorId !== g.operatorId
                    ? main.name ?? names[main.operatorId] ?? t('secrets.machineOther') : null;
                  const where = g.channelId ? channelLabel(g.channelId) : t('secrets.allChannels');
                  return (
                    <li key={g.id}>
                      <label className="flex items-start gap-2">
                        <input type="checkbox" className="mt-0.5" data-testid={`reapprove-pick-${g.id}`} checked={!off.has(g.id) && !hidden(g)} disabled={busy || hidden(g)}
                          onChange={() => setOff((o) => { const n = new Set(o); if (!n.delete(g.id)) n.add(g.id); return n; })} />
                        <span className="min-w-0 [overflow-wrap:anywhere]">
                          <span className="flex flex-wrap items-center gap-1.5">
                            <span className="font-medium text-fg">{nameOf(g.agentId)}</span>
                            {changedFieldsOf(g).map((f) => <FieldChip key={f} field={f} />)}
                          </span>
                          <span className="block text-fg-muted">
                            {who && <span title={new Date(who.at).toLocaleString(locale)}>{t('pause.changedBy', { who: who.actorId ? nameOf(who.actorId) : who.actorHandle ?? '?' })} · </span>}
                            {g.operatorId
                              ? t('secrets.reapproveBind', { channels: where, machine })
                              : t('secrets.reapproveAny', { channels: where })}
                          </span>
                          {otherDefault && <span className="block text-fg-muted" data-testid={`reapprove-default-differs-${g.id}`}>{t('secrets.reapproveDefaultDiffers', { machine: otherDefault })}</span>}
                          {hidden(g) && <span className="block text-fg" data-testid={`reapprove-hidden-${g.id}`}><Mark kind="off">{t('pause.machineHidden')}</Mark></span>}
                        </span>
                      </label>
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        </div>
        <p className="rounded-row bg-surface-sunken px-2.5 py-2 text-fg-muted">{t('secrets.reapproveNote')}</p>
        {machines === 'failed' && open.some((g) => g.operatorId) && <p role="alert" data-testid="reapprove-machine-error" className="text-fg"><Mark kind="off">{t('pause.loadFailed')}</Mark></p>}
        <div className="flex justify-end gap-2">
          <Button disabled={busy} onClick={onClose}>{t('secrets.cancel')}</Button>
          <Button variant="solid" disabled={busy || machineLocked || picked.length === 0} ariaBusy={busy} testId="reapprove-bundle-ok" onClick={() => void confirmAll()}>
            {t('pause.reapproveN', { n: String(picked.length) })}
          </Button>
        </div>
      </div>
    </Overlay>
  );
}

/** 풀 수 있는 것이 하나도 없을 때의 말 — 못 푸는 까닭이 있으면 첫 줄의 것, 모두 이미 풀렸으면 「다시 허락함」. */
function nothingLeft(rows: PausedGrantView[], scope: PauseScope[], me: string | undefined): MessageKey {
  for (const s of scope) {
    const st = grantState(rows.find((r) => r.id === s.id), s.at, me);
    if (st !== 'paused' && st !== 'done') return WHY[st];
  }
  return 'pause.doneOne';
}

/** 확인 창에 적을 채널 — 비공개면 자물쇠를 붙인다. 비밀 주인이 연 창에만 쓴다. */
export function useChannelLabel(): (id: string) => string {
  const channels = useActiveStore((s) => s.channels);
  return (id) => {
    const c = channels.find((x) => x.id === id);
    return `${c?.visibility === 'private' ? '🔒 ' : ''}#${c?.name ?? id.slice(0, 8)}`;
  };
}

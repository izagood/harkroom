import { useCallback, useEffect, useState, useRef } from 'react';
import type { OperatorView } from '@harkroom/shared';
import type { MergeAccountsView } from '@harkroom/shared/operatorProtocol';
import { getController } from '../../state/controller';
import { ApiError, type AllowedOperatorsView } from '../../lib/api';
import { useT } from '../../i18n/useT';
import type { Translate } from '../../i18n';
import { errorText } from '../../lib/errorText';
import { operatorNameOf, operatorPickerLabels } from '../../lib/operatorName';

/**
 * MO6 — 「어디서 돌리나」 절 아래의 **추가로 돌릴 기기**(시안 v1 A안, jaebin D1~D4 12-02).
 *
 * - **서버가 `mode: 'on'` 이라 말할 때만 그린다**(D1). 꺼짐·shadow·옛 서버(`mode` 없음)·404·403 은 `null` — 그러면
 *   이 절은 DOM 에 아무것도 남기지 않아 지금 화면과 글자 하나까지 같다. shadow 에서 더한 줄은 실제로 돌지 않으니 보여 주면 거짓이다.
 * - 허용 표 라우트가 관리자 전용이라 이 절도 관리자에게만 선다(D3). 소유자는 지금 화면 그대로다.
 * - 켜짐 점은 `GET /operators` 의 `online`(D4) — 배정 고르개와 같은 근거.
 * - 재시작은 API 와 1:1: 머리 [전부 재시작]=쿼리 없이, 줄 메뉴 [이 기기만]=`?operatorId=`. 보낸 대수는 202 의 `operatorIds` 로 센다.
 * - 409 `not_allowed_device` 면 안내를 띄우고 목록을 곧바로 다시 읽는다.
 * - 남의 기기는 「소유자 아님」(security n1) — 머지 줄은 읽기만 한다(로그인 이름은 서버가 가린다).
 * - RT6(AG6 끝 조각): 이 절은 실행 탭의 실행 줄 목록 안에 선다. 더하기가 `no_credential_on_operator` 로 거절되면
 *   거절 문구 대신 **그 기기에서 쓸 줄을 함께 고르게** 한다(`PUT … { credentialId }`, 서버 AG4 — 기기와 줄이 한 tx).
 *   고를 줄이 없거나 옛 서버(본문을 주면 404)면 전처럼 거절 문구다. 줄이 함께 바뀌는 조작 뒤에는 `onChanged` 로 목록을 다시 읽힌다.
 */
export type DevicesMode = 'off' | 'shadow' | 'on';

/** 응답의 `mode` 를 읽는다 — 모르는 값·없는 칸은 `off`(옛 서버). */
export function modeOf(view: Pick<AllowedOperatorsView, 'mode'> | null | undefined): DevicesMode {
  return view?.mode === 'on' || view?.mode === 'shadow' ? view.mode : 'off';
}

export interface DeviceRow {
  operatorId: string;
  base: boolean;
  online: boolean;
  effective: boolean;
  foreign: boolean;
}

/** 화면 줄 — 기본 기기(배정)를 맨 위에, 그다음 더한 순서. 기본 기기가 허용 표에 없어도(맞추기 전) 한 줄로 세운다. */
export function deviceRows(
  view: AllowedOperatorsView,
  assignedOperatorId: string | null,
  operators: OperatorView[],
  myId: string | undefined,
): DeviceRow[] {
  const byId = new Map(operators.map((o) => [o.id, o]));
  const ids = view.allowed.map((r) => r.operatorId);
  if (assignedOperatorId && !ids.includes(assignedOperatorId)) ids.unshift(assignedOperatorId);
  const ordered = assignedOperatorId ? [assignedOperatorId, ...ids.filter((i) => i !== assignedOperatorId)] : ids;
  return ordered.map((id) => {
    const op = byId.get(id);
    const row = view.allowed.find((r) => r.operatorId === id);
    return {
      operatorId: id,
      base: id === assignedOperatorId,
      online: op?.online === true,
      effective: row ? row.effective : true,
      foreign: !!op && !!myId && op.ownerAccountId !== myId,
    };
  });
}

/** 더하기 거절 → 문장. 모르는 코드는 서버 문장으로. */
export function addRefusalText(err: unknown, t: Translate): string {
  if (err instanceof ApiError) {
    if (err.code === 'personal_on_foreign_operator') return t('agents.devices.addRefusedPersonal');
    if (err.code === 'no_credential_on_operator') return t('agents.devices.addRefusedCredential');
    if (err.code === 'not_assigned') return t('agents.devices.addRefusedAssigned');
    // 고른 줄을 이 계정이 이 에이전트 목록에 넣을 수 없다(줄 주인 조건) — 일반 실패와 갈라 적는다(security n1).
    if (err.code === 'credential_not_allowed') return t('agents.devices.addRefusedLine');
  }
  return t('agents.devices.failed', { reason: errorText(err, t) });
}

/** 기기를 더할 때 함께 고를 수 있는 실행 줄 하나. 이름은 글자로만 그린다. */
export interface DeviceLineChoice { id: string; name: string; kind: string }

export function ExtraDevicesSection({ agentId, assignedOperatorId, operators, isAdmin, myId, disabled, lineChoices, newThread, lineless, onAddKey, onChanged }: {
  agentId: string;
  assignedOperatorId: string | null;
  operators: OperatorView[] | 'error' | null;
  isAdmin: boolean;
  myId: string | undefined;
  disabled?: boolean;
  /** 그 기기에 더할 때 함께 넣을 수 있는 줄(아직 목록에 없는 것). 없으면 「줄 함께 고르기」는 서지 않는다. */
  lineChoices?: (operatorId: string) => DeviceLineChoice[];
  /** 그 기기에서 새 스레드가 쓸 줄(서버 줄 상태 답) — 문구, 못 쓰면 `false`, 모르면 `null`. */
  newThread?: (operatorId: string) => string | false | null;
  /**
   * 아직 더하지 않은 기기에서 지금 목록의 줄을 하나도 못 쓰는 것이 이미 알려져 있나 — 그러면 거절을 한 번 거치지 않고
   * 처음부터 줄 고르기를 보인다(designer n4). 모르면 false 다(서버 거절이 여전히 줄 고르기를 연다).
   */
  lineless?: (operatorId: string) => boolean;
  /** 줄 고르기에서 「+ API 키」(시안 B3) — 키 한 칸 넣기를 연다. 넣은 줄은 목록 끝에 서고 그 뒤 [더하기]가 통한다. */
  onAddKey?: () => void;
  /** 기기를 더하거나 뺀 뒤 — 실행 줄도 함께 바뀌었을 수 있다(AG4). */
  onChanged?: () => void;
}) {
  const t = useT();
  const [view, setView] = useState<AllowedOperatorsView | null>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ tone: 'ok' | 'warn' | 'danger'; text: string } | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [merge, setMerge] = useState<{ operatorId: string; data: MergeAccountsView | 'loading' | 'error' } | null>(null);
  const [adding, setAdding] = useState(false);
  const [pick, setPick] = useState('');
  const [needLine, setNeedLine] = useState(false);
  const [line, setLine] = useState('');
  const firstLineRef = useRef<HTMLInputElement>(null);
  // 줄 고르기가 나타나면 [더하기]가 잠긴다 — 포커스가 본문으로 빠지지 않게 첫 줄로 옮긴다.
  useEffect(() => { if (needLine) firstLineRef.current?.focus(); }, [needLine]);

  const reload = useCallback(async () => {
    if (!isAdmin) { setView(null); return; }
    try {
      setView(await getController().listAllowedOperators(agentId));
    } catch {
      // 404(꺼짐)·403·옛 서버 — 지금 화면 그대로 둔다.
      setView(null);
    }
  }, [agentId, isAdmin]);

  useEffect(() => {
    setView(null); setNotice(null); setMenuFor(null); setMerge(null); setAdding(false); setPick(''); setNeedLine(false); setLine('');
    void reload();
  }, [reload, assignedOperatorId]);

  if (!view || modeOf(view) !== 'on' || !Array.isArray(operators)) return null;

  const rows = deviceRows(view, assignedOperatorId, operators, myId);
  const labels = operatorPickerLabels(operators);
  const nameOf = (id: string) => labels.get(id) ?? operatorNameOf(operators.find((o) => o.id === id)) ?? t('agents.assignment.unknownOperator');
  const running = rows.filter((r) => r.effective);
  const online = running.filter((r) => r.online).length;
  const addable = operators.filter((o) => !o.revokedAt && !rows.some((r) => r.operatorId === o.id));
  const off = busy || !!disabled;
  const choices = pick ? (lineChoices?.(pick) ?? []) : [];

  const notAllowed = async (operatorId: string) => {
    setNotice({ tone: 'warn', text: t('agents.devices.notAllowed', { name: nameOf(operatorId) }) });
    setMenuFor(null); setMerge(null);
    await reload();
  };

  const restart = async (operatorId?: string) => {
    setBusy(true); setNotice(null); setMenuFor(null);
    try {
      const res = await getController().restartAgent(agentId, operatorId);
      if (operatorId) {
        setNotice({ tone: 'ok', text: t('agents.devices.sentOne', { name: nameOf(operatorId) }) });
      } else {
        const sent = res.operatorIds?.length ?? 1;
        setNotice({ tone: 'ok', text: t('agents.devices.sentAll', { n: String(running.length), sent: String(sent) }) });
      }
    } catch (err) {
      if (operatorId && err instanceof ApiError && err.code === 'not_allowed_device') { await notAllowed(operatorId); return; }
      setNotice({ tone: 'danger', text: t('agents.restart.failed') });
    } finally { setBusy(false); }
  };

  const remove = async (operatorId: string) => {
    setBusy(true); setNotice(null); setMenuFor(null);
    try {
      await getController().removeAllowedOperator(agentId, operatorId);
      await reload();
      onChanged?.();
    } catch (err) {
      setNotice({ tone: 'danger', text: t('agents.devices.failed', { reason: errorText(err, t) }) });
    } finally { setBusy(false); }
  };

  const add = async () => {
    if (!pick || (needLine && !line)) return;
    setBusy(true); setNotice(null);
    try {
      if (needLine) await getController().addAllowedOperator(agentId, pick, line);
      else await getController().addAllowedOperator(agentId, pick);
      setPick(''); setAdding(false); setNeedLine(false); setLine('');
      await reload();
      onChanged?.();
    } catch (err) {
      // 「쓸 줄 없음」은 거절로 끝내지 않는다 — 그 자리에서 줄을 함께 고르게 한다(시안 B3). 고를 줄이 없으면 전처럼 문구다.
      if (!needLine && err instanceof ApiError && err.code === 'no_credential_on_operator' && (choices.length > 0 || !!onAddKey)) {
        setNeedLine(true); setLine('');
      } else {
        setNotice({ tone: 'danger', text: addRefusalText(err, t) });
      }
    } finally { setBusy(false); }
  };

  const showMerge = async (operatorId: string) => {
    setMenuFor(null);
    setMerge({ operatorId, data: 'loading' });
    try {
      const data = await getController().getMergeAccounts(agentId, operatorId);
      setMerge({ operatorId, data });
    } catch (err) {
      if (err instanceof ApiError && err.code === 'not_allowed_device') { await notAllowed(operatorId); return; }
      setMerge({ operatorId, data: 'error' });
    }
  };

  const toneClass = { ok: 'text-success', warn: 'text-warning', danger: 'text-danger' } as const;

  return (
    <div className="rounded-row border border-border p-3" data-testid="agent-extra-devices">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-meta font-medium text-fg-muted">{t('agents.devices.heading')}</span>
        <span className="text-meta text-fg-subtle" data-testid="agent-extra-devices-count">
          {t('agents.devices.count', { n: String(running.length), online: String(online) })}
        </span>
        <button
          type="button"
          className="ml-auto rounded-row border border-border px-2 py-1 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50 max-sm:order-last max-sm:ml-0 max-sm:w-full"
          disabled={off || running.length === 0}
          onClick={() => void restart()}
        >
          {t('agents.devices.restartAll')}
        </button>
      </div>
      <ul className="mt-2 rounded-row border border-border" aria-label={t('agents.devices.heading')}>
        {rows.map((r) => (
          <li key={r.operatorId} className="border-t border-border first:border-t-0" data-testid="agent-extra-device-row">
            <div className="grid grid-cols-[10px_minmax(0,1fr)_auto] items-center gap-2 px-2 py-1.5">
              <span
                aria-hidden="true"
                className={`h-2 w-2 rounded-full ${r.online ? 'bg-success' : 'border border-fg-subtle'}`}
              />
              <span className="flex min-w-0 items-center gap-1.5">
                <span className="truncate text-meta text-fg" title={nameOf(r.operatorId)}>{nameOf(r.operatorId)}</span>
                {r.base && <span className="shrink-0 rounded-full bg-success-surface px-1.5 text-meta text-success">{t('agents.devices.base')}</span>}
                {!r.online && <span className="shrink-0 rounded-full bg-surface-sunken px-1.5 text-meta text-fg-muted">{t('agents.devices.offline')}</span>}
                {!r.effective && <span className="shrink-0 rounded-full bg-warning-surface px-1.5 text-meta text-warning">{t('agents.devices.notEffective')}</span>}
                {r.foreign && <span className="shrink-0 rounded-full bg-surface-sunken px-1.5 text-meta text-fg-muted">{t('agents.devices.notOwner')}</span>}
                {(() => {
                  const nt = newThread?.(r.operatorId);
                  if (nt === null || nt === undefined) return null;
                  const text = nt === false ? t('agents.devices.newThreadNone') : t('agents.devices.newThread', { line: nt });
                  return (
                    <span data-testid="agent-extra-device-new-thread" title={text} className={`min-w-0 truncate text-meta ${nt === false ? 'text-warning' : 'text-fg-subtle'}`}>
                      {text}
                    </span>
                  );
                })()}
              </span>
              <button
                type="button"
                aria-haspopup="menu"
                aria-expanded={menuFor === r.operatorId}
                aria-label={t('agents.devices.menu', { name: nameOf(r.operatorId) })}
                className="rounded-row px-1.5 text-meta text-fg-muted hover:bg-surface-sunken disabled:opacity-50"
                disabled={off}
                onClick={() => setMenuFor(menuFor === r.operatorId ? null : r.operatorId)}
              >
                ⋯
              </button>
            </div>
            {menuFor === r.operatorId && (
              <div role="menu" className="mx-2 mb-2 w-fit min-w-[220px] rounded-row border border-border bg-surface text-meta shadow-md">
                <button type="button" role="menuitem" className="block w-full px-3 py-1.5 text-left text-fg hover:bg-surface-sunken disabled:opacity-50"
                  disabled={!r.online || !r.effective} onClick={() => void restart(r.operatorId)}>
                  {t('agents.devices.restartOne')}
                </button>
                <button type="button" role="menuitem" className="block w-full border-t border-border px-3 py-1.5 text-left text-fg hover:bg-surface-sunken"
                  onClick={() => void showMerge(r.operatorId)}>
                  {t('agents.devices.mergeLine')}
                </button>
                {!r.base && (
                  <button type="button" role="menuitem" className="block w-full border-t border-border px-3 py-1.5 text-left text-danger hover:bg-surface-sunken"
                    onClick={() => void remove(r.operatorId)}>
                    {t('agents.devices.remove')}
                  </button>
                )}
              </div>
            )}
            {merge?.operatorId === r.operatorId && (
              <div className="mx-2 mb-2 rounded-row bg-surface-sunken px-2 py-1.5 text-meta" data-testid="agent-extra-device-merge">
                {merge.data === 'loading' && <span className="text-fg-subtle">…</span>}
                {merge.data === 'error' && <span className="text-danger">{t('agents.devices.failed', { reason: t('operators.listFailed') })}</span>}
                {typeof merge.data === 'object' && (
                  <>
                    {merge.data.report && Object.keys(merge.data.report.byScope ?? {}).length > 0 ? (
                      <ul>
                        {Object.entries(merge.data.report.byScope ?? {}).map(([scope, login]) => (
                          <li key={scope} className="font-mono text-fg">{r.foreign ? scope : `${scope} → ${login}`}</li>
                        ))}
                      </ul>
                    ) : (
                      <p className="text-fg-subtle">{t('agents.devices.mergeNone')}</p>
                    )}
                    <p className="mt-1 text-fg-subtle">{t(r.foreign ? 'agents.devices.mergeForeign' : 'agents.devices.mergeOwner')}</p>
                  </>
                )}
              </div>
            )}
          </li>
        ))}
      </ul>
      {running.length >= 2 && (
        <p className="mt-1 text-meta text-fg-subtle" data-testid="agent-extra-devices-model-hint">
          {t('agents.devices.modelHint', { n: String(running.length) })}
        </p>
      )}
      <div className="mt-2 flex flex-wrap items-center gap-2">
        {!adding ? (
          <button type="button" className="rounded-row px-1 text-meta font-medium text-accent hover:underline disabled:opacity-50"
            disabled={off || addable.length === 0} onClick={() => setAdding(true)}>
            {t('agents.devices.add')}
          </button>
        ) : (
          <>
            <select
              aria-label={t('agents.devices.addPick')}
              className="min-w-0 max-w-full rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg"
              value={pick}
              disabled={off}
              onChange={(e) => {
                const next = e.target.value;
                setPick(next); setLine(''); setNotice(null);
                // 이 기기에서 쓸 줄이 없는 것을 이미 알면 거절을 기다리지 않고 바로 줄을 고르게 한다.
                setNeedLine(next !== '' && !!lineless?.(next) && ((lineChoices?.(next) ?? []).length > 0 || !!onAddKey));
              }}
            >
              <option value="">{t('agents.devices.addPick')}</option>
              {addable.map((o) => (
                <option key={o.id} value={o.id}>{labels.get(o.id)}{o.online ? '' : ` (${t('operators.offline')})`}</option>
              ))}
            </select>
            <button type="button" className="rounded-row border border-border px-2 py-1 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50"
              disabled={off || !pick || (needLine && !line)} onClick={() => void add()}>
              {t('agents.devices.addAction')}
            </button>
            <button type="button" className="rounded-row px-1 text-meta text-fg-muted hover:underline disabled:opacity-50"
              disabled={busy} onClick={() => { setAdding(false); setPick(''); setNeedLine(false); setLine(''); setNotice(null); }}>
              {t('agents.devices.addCancel')}
            </button>
          </>
        )}
      </div>
      {adding && needLine && (
        <fieldset className="mt-2 rounded-row bg-surface-sunken px-3 py-2 text-meta" data-testid="agent-extra-devices-need-line">
          <legend className="sr-only">{t('agents.devices.needLineTitle')}</legend>
          <p role="status" className="max-w-[68ch] text-fg [overflow-wrap:anywhere]">{t('agents.devices.needLine', { name: nameOf(pick) })}</p>
          <div className="mt-1.5 flex flex-col gap-1">
            {choices.map((c, i) => (
              <label key={c.id} className="flex min-w-0 items-center gap-2 text-fg">
                <input ref={i === 0 ? firstLineRef : undefined} type="radio" name={`device-line-${agentId}`} className="accent-accent" value={c.id}
                  checked={line === c.id} disabled={off} onChange={() => setLine(c.id)} />
                <span className="min-w-0 [overflow-wrap:anywhere]">{c.name}</span>
              </label>
            ))}
            {onAddKey && (
              <button type="button" data-testid="agent-extra-devices-add-key" disabled={off}
                className="w-fit rounded-row px-1 text-left text-meta font-medium text-accent hover:underline disabled:opacity-50"
                // 키 줄은 목록 끝에 바로 선다 — 줄을 따로 고를 것이 없으니 [더하기]를 다시 연다.
                onClick={() => { setNeedLine(false); setLine(''); onAddKey(); }}>
                {t('agents.devices.addKey')}
              </button>
            )}
          </div>
          {onAddKey && <p className="mt-1 max-w-[68ch] text-fg-subtle">{t('agents.devices.addKeyHint')}</p>}
        </fieldset>
      )}
      {notice && (
        <p role={notice.tone === 'danger' ? 'alert' : 'status'} className={`mt-2 max-w-[68ch] text-meta ${toneClass[notice.tone]}`} data-testid="agent-extra-devices-notice">
          {notice.text}
        </p>
      )}
      <p className="mt-2 max-w-[68ch] text-meta text-fg-subtle">{t('agents.devices.baseNote')}</p>
    </div>
  );
}

import { useCallback, useEffect, useState, useRef } from 'react';
import type { OperatorView } from '@harkroom/shared';
import type { MergeAccountsView } from '@harkroom/shared/operatorProtocol';
import { getController } from '../../state/controller';
import { ApiError, type AllowedOperatorsView } from '../../lib/api';
import { useT } from '../../i18n/useT';
import type { Translate } from '../../i18n';
import { errorText } from '../../lib/errorText';
import { ConfirmDialog } from '../ConfirmDialog';
import { refusalNote, type DeviceRunner } from '../../lib/deviceRunner';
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

/** 이 화면에서 기기를 더할 수 있나 — `unknown` = 읽는 중이거나 읽지 못함. */
export type AddDevicesMode = 'on' | 'off' | 'unknown';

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

/** 빼기를 막은 줄 하나 — 이름과, 기기를 따로 고르는 API 키인지. */
export interface HeldLine { name: string; isKey: boolean }

/**
 * 빼기 거절 → 문장. 줄 때문에 그 기기에서 돌 수 있으면 어느 연결인지와 종류마다 멈추는 방법을 말한다. 하나라도 모르는 줄이 있으면
 * 이름 없이 말한다. 「쓰는 차례」를 고칠 수 없는 사람에게는 방법 대신 누가 고치는지 말한다.
 */
export function removeRefusalText(err: unknown, t: Translate, device: string, lineOf?: (id: string) => HeldLine | undefined, canEditLines = true): string {
  if (!(err instanceof ApiError && err.code === 'device_held_by_lines')) return t('agents.devices.failed', { reason: errorText(err, t) });
  const raw = (err.payload as { error?: { credentialIds?: unknown } } | null)?.error?.credentialIds;
  const ids = Array.isArray(raw) ? raw.filter((x): x is string => typeof x === 'string') : [];
  const found = ids.map((id) => lineOf?.(id)).filter((l): l is HeldLine => l !== undefined);
  const known = found.length > 0 && found.length === ids.length;
  const names = (rows: HeldLine[]) => rows.map((l) => l.name).join(', ');
  const parts = [known ? t('agents.devices.held', { name: device, lines: names(found) }) : t('agents.devices.heldUnnamed', { name: device })];
  if (!canEditLines) parts.push(t('execCred.readOnly'));
  else if (!known) parts.push(t('agents.devices.heldUnnamedHow'));
  else {
    const [keys, others] = [found.filter((l) => l.isKey), found.filter((l) => !l.isKey)];
    if (others.length > 0) parts.push(t('agents.devices.heldLinesHow', { lines: names(others) }));
    if (keys.length > 0) parts.push(t('agents.devices.heldKeysHow', { keys: names(keys), name: device }));
  }
  return parts.join(' ');
}

/** 기기를 더할 때 함께 고를 수 있는 실행 줄 하나. 이름은 글자로만 그린다. */
export interface DeviceLineChoice { id: string; name: string; kind: 'pool' | 'local' | 'key'; service?: string; tag?: string | null; needsLogin?: boolean }

/** 고르는 목록의 묶음 순서. */
const CHOICE_KINDS = ['pool', 'local', 'key'] as const;

export function ExtraDevicesSection({ agentId, assignedOperatorId, operators, isAdmin, myId, disabled, lineChoices, lineOf, canEditLines, noLine, runnerOf, whyShownAbove, lineless, onAddKey, onChanged, statusUnknown = false, onAddMode, addRequest, onListed, onMakeBase, onUnassign, agentName, flash = false, onRunDevice }: {
  /** 도는 기기를 연결이 정하는 서버인가 — 그러면 기기를 더하고 빼고 기본으로 정하는 길을 두지 않는다. */
  onRunDevice?: (on: boolean) => void;
  agentId: string;
  /** 칸 제목에 적는 에이전트 이름 — 화면 일부만 보아도 누구의 목록인지 알게 한다. */
  agentName?: string;
  assignedOperatorId: string | null;
  operators: OperatorView[] | 'error' | null;
  isAdmin: boolean;
  myId: string | undefined;
  disabled?: boolean;
  /** 그 기기에 더할 때 함께 넣을 수 있는 줄(아직 목록에 없는 것). 없으면 「줄 함께 고르기」는 서지 않는다. */
  lineChoices?: (operatorId: string) => DeviceLineChoice[];
  /** 지금 「쓰는 차례」에 있는 줄 — 빼기가 줄 때문에 거절되면 그 줄을 이름으로 말한다. */
  lineOf?: (credentialId: string) => HeldLine | undefined;
  /** 보는 사람이 「쓰는 차례」를 고칠 수 있나. 비우면 고칠 수 있다고 본다. */
  canEditLines?: boolean;
  /**
   * 그 기기에서 쓸 줄이 하나도 없다고 서버 줄 상태 답이 말했나(그 기기가 일을 못 잡는 설정 실수). 「새 스레드가 쓸 줄」은
   * 그리지 않는다(P4, 시안 v3) — 단계 고르기 결과를 기기별로 다시 보여 주는 것이라 기기가 단계를 정하는 것처럼 읽힌다.
   */
  noLine?: (operatorId: string) => boolean;
  /** 그 기기에서 러너가 어떤가 — 시작을 거절했거나 꺼진 기기는 「돈다」로 세지 않는다. 모르면(옛 서버) undefined. */
  runnerOf?: (operatorId: string) => DeviceRunner | undefined;
  /** 거절 까닭·빠진 MCP 가 위 풀 줄에 이미 서 있는 기기인가 — 그러면 여기서는 칩만 남긴다. 풀 줄이 없는 에이전트는 여기가 유일한 자리다. */
  whyShownAbove?: (operatorId: string) => boolean;
  /**
   * 아직 더하지 않은 기기에서 지금 목록의 줄을 하나도 못 쓰는 것이 이미 알려져 있나 — 그러면 거절을 한 번 거치지 않고
   * 처음부터 줄 고르기를 보인다(designer n4). 모르면 false 다(서버 거절이 여전히 줄 고르기를 연다).
   */
  lineless?: (operatorId: string) => boolean;
  /** 줄 고르기에서 「+ API 키」(시안 B3) — 키 한 칸 넣기를 연다. 넣은 줄은 목록 끝에 서고 그 뒤 [더하기]가 통한다. */
  onAddKey?: () => void;
  /** 기기를 더하거나 뺀 뒤 — 실행 줄도 함께 바뀌었을 수 있다(AG4). */
  onChanged?: () => void;
  /** 기기 목록을 못 읽었거나 다시 읽지 못했다 — 켜짐·끊김 대신 「상태 모름」이고, 이름이 없으면 「이름을 불러오지 못함」이다. */
  statusUnknown?: boolean;
  /** 기기를 더할 수 있는지 알린다 — 목록의 [+ 기기 더하기] 가 이것으로 선다. */
  onAddMode?: (mode: AddDevicesMode) => void;
  /** 이 기기를 고른 채로 더하기를 연다(누를 때마다 `seq` 가 는다). */
  addRequest?: { operatorId: string; seq: number } | null;
  /** 이 목록이 기본 기기까지 보인다(`true`) — 부모는 같은 것을 말하는 「돌릴 기기」 고르개를 접는다. */
  onListed?: (listed: boolean) => void;
  /** 이 줄을 기본 기기로 바꾼다 — 못 바꿨으면 그 까닭을 돌려준다. */
  onMakeBase?: (operatorId: string) => Promise<string | null>;
  /** 기본 기기를 비운다 — 서버가 더한 기기도 함께 뺀다. 못 비웠으면 그 까닭을 돌려준다. */
  onUnassign?: () => Promise<string | null>;
  /** 다른 칸에서 이 목록으로 데려왔다 — 잠깐 강조한다. */
  flash?: boolean;
}) {
  const t = useT();
  const [view, setView] = useState<AllowedOperatorsView | null>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ tone: 'ok' | 'warn' | 'danger'; text: string } | null>(null);
  /** 기본 기기를 비우기 전에 묻는 창 — 더한 기기가 있을 때만. */
  const [clearing, setClearing] = useState<{ error: string | null } | null>(null);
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
      const v = await getController().listAllowedOperators(agentId);
      setView(v);
      onRunDevice?.(v.runDevice === true);
      onAddMode?.(modeOf(v) === 'on' ? 'on' : 'off');
    } catch (e) {
      // 404·403 만 「꺼짐」이다. 서버 오류·끊김은 꺼진 것이 아니라 모르는 것이다.
      onAddMode?.(e instanceof ApiError && e.status < 500 ? 'off' : 'unknown');
      // 404(꺼짐)·403·옛 서버 — 지금 화면 그대로 둔다.
      setView(null);
    }
  }, [agentId, isAdmin, onAddMode, onRunDevice]);

  useEffect(() => {
    setView(null); setNotice(null); setClearing(null); setMenuFor(null); setMerge(null); setAdding(false); setPick(''); setNeedLine(false); setLine('');
    void reload();
  }, [reload, assignedOperatorId]);

  const pickDevice = (next: string) => {
    setPick(next); setLine(''); setNotice(null);
    // 이 기기에서 쓸 줄이 없는 것을 이미 알면 거절을 기다리지 않고 바로 줄을 고르게 한다.
    setNeedLine(next !== '' && !!lineless?.(next) && ((lineChoices?.(next) ?? []).length > 0 || !!onAddKey));
  };
  const pickRef = useRef<HTMLSelectElement>(null);
  // [취소]로 닫으면 포커스를 [+ 기기 더하기]로 돌려준다.
  const addRef = useRef<HTMLButtonElement>(null);
  const cancelled = useRef(false);
  useEffect(() => { if (!adding && cancelled.current) { cancelled.current = false; addRef.current?.focus(); } }, [adding]);
  const requestSeq = addRequest?.seq ?? 0;
  const seenRequest = useRef(requestSeq);
  useEffect(() => {
    if (!addRequest || seenRequest.current === requestSeq) return;
    seenRequest.current = requestSeq;
    setAdding(true);
    pickDevice(addRequest.operatorId);
    // 더하기 칸이 그려진 다음에 화면 안으로 들인다.
    const id = setTimeout(() => { pickRef.current?.scrollIntoView?.({ block: 'nearest' }); pickRef.current?.focus(); }, 0);
    return () => clearTimeout(id);
    // 누를 때마다 한 번만 연다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [requestSeq]);

  // 처음부터 못 읽은 기기 목록은 줄째 숨기지 않는다 — 설정은 그대로이고 이름만 모르는 것이다.
  const list = Array.isArray(operators) ? operators : statusUnknown ? [] : null;
  const drawn = !!view && modeOf(view) === 'on' && list !== null;
  const listed = drawn && assignedOperatorId !== null;
  useEffect(() => { onListed?.(listed); }, [listed, onListed]);
  useEffect(() => () => onListed?.(false), [onListed]);
  if (!view || !drawn || list === null) return null;

  /** 기기는 연결을 따라간다 — 여기서는 보고 다시 시작하기만 한다. */
  const byLines = view.runDevice === true;
  const rows = deviceRows(view, assignedOperatorId, list, myId);
  const labels = operatorPickerLabels(list);
  const nameOf = (id: string) => labels.get(id) ?? operatorNameOf(list.find((o) => o.id === id)) ?? t(statusUnknown ? 'execCred.dev.name' : 'agents.assignment.unknownOperator');
  const runnerAt = (id: string) => (statusUnknown ? undefined : runnerOf?.(id));
  // 켜져 있고 시작을 거절한 기기. 다시 시작은 이 기기에도 보낸다 — 고친 뒤 다시 해 보는 길이다.
  const refusedOf = (id: string) => { const r = runnerAt(id); return r?.state === 'refused' ? r : undefined; };
  // 상태를 말하지 않는 기기(옛 서버·`unknown`)는 돌지 않는다고 단정하지 않는다 — 전처럼 센다.
  const notRunning = (id: string) => ['refused', 'offline'].includes(runnerAt(id)?.state ?? '');
  const allowed = rows.filter((r) => r.effective);
  const running = allowed.filter((r) => !notRunning(r.operatorId));
  const online = running.filter((r) => r.online).length;
  const addable = list.filter((o) => !o.revokedAt && !rows.some((r) => r.operatorId === o.id));
  const off = busy || !!disabled;
  const choices = pick ? (lineChoices?.(pick) ?? []) : [];
  const choiceGroups = CHOICE_KINDS.map((kind) => ({ kind, rows: choices.filter((c) => c.kind === kind) })).filter((g) => g.rows.length > 0);
  // 고른 뒤 다시 읽어 그 줄이 빠지거나 로그인이 풀리면 고른 것으로 치지 않는다.
  const chosen = choices.some((c) => c.id === line && !c.needsLogin) ? line : '';
  const firstChoice = choiceGroups.flatMap((g) => g.rows).find((c) => !c.needsLogin)?.id;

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
        setNotice({ tone: 'ok', text: t('agents.devices.sentAll', { n: String(allowed.length), sent: String(sent) }) });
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
      setNotice({ tone: 'danger', text: removeRefusalText(err, t, nameOf(operatorId), lineOf, canEditLines) });
    } finally { setBusy(false); }
  };

  const add = async () => {
    if (!pick || (needLine && !chosen)) return;
    setBusy(true); setNotice(null);
    try {
      if (needLine) await getController().addAllowedOperator(agentId, pick, chosen);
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

  const makeBase = async (operatorId: string) => {
    setBusy(true); setNotice(null); setMenuFor(null);
    try {
      const failed = await onMakeBase?.(operatorId);
      if (failed) setNotice({ tone: 'danger', text: failed });
      else { await reload(); onChanged?.(); }
    } finally { setBusy(false); }
  };

  const added = rows.filter((r) => !r.base);
  const clearBase = async () => {
    setBusy(true); setNotice(null);
    try {
      const failed = await onUnassign?.();
      if (!failed) { setClearing(null); onChanged?.(); }
      else if (added.length > 0) setClearing({ error: failed });
      else setNotice({ tone: 'danger', text: failed });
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

  // 고를 목록이 열리면 목록 아래에 선다 — 고르기 전에는 꺼져 있는 버튼이 목록보다 먼저 오지 않게.
  const addButtons = (
    <>
      <button type="button" className="rounded-row border border-border px-2 py-1 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50"
        disabled={off || !pick || (needLine && !chosen)} onClick={() => void add()}>
        {t('agents.devices.addAction')}
      </button>
      <button type="button" className="rounded-row px-1 text-meta text-fg-muted hover:underline disabled:opacity-50"
        disabled={busy} onClick={() => { cancelled.current = true; setAdding(false); setPick(''); setNeedLine(false); setLine(''); setNotice(null); }}>
        {t('agents.devices.addCancel')}
      </button>
    </>
  );

  return (
    <div data-flash={flash || undefined} data-testid="agent-extra-devices"
      className={`rounded-row border p-3 transition-shadow ${flash ? 'border-state-active ring-2 ring-state-active' : 'border-border'}`}>
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-meta font-medium text-fg-muted">{agentName ? t('agents.devices.headingOf', { name: agentName }) : t('agents.devices.heading')}</span>
        <span className="text-meta text-fg-subtle" data-testid="agent-extra-devices-count">
          {statusUnknown ? t('agents.devices.countOnly', { count: running.length }) : t('agents.devices.count', { n: String(running.length), online: String(online) })}
        </span>
        <button
          type="button"
          className="ml-auto rounded-row border border-border px-2 py-1 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50 max-sm:order-last max-sm:ml-0 max-sm:w-full"
          disabled={off || allowed.length === 0}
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
                className={`h-2 w-2 rounded-full ${statusUnknown ? 'border border-dashed border-fg-muted' : r.online ? 'bg-state-active' : 'border border-fg-subtle'}`}
              />
              <span className="flex min-w-0 items-center gap-1.5">
                <span className="truncate text-meta text-fg" title={nameOf(r.operatorId)}>{nameOf(r.operatorId)}</span>
                {r.base && !byLines && <span className="shrink-0 rounded-full border border-state-active px-1.5 text-meta font-medium text-state-active">{t('agents.devices.base')}</span>}
                {!statusUnknown && r.online && <span className="shrink-0 text-meta text-fg-muted">{t('agents.devices.online')}</span>}
                {(statusUnknown || !r.online) && <span className="shrink-0 rounded-full bg-surface-sunken px-1.5 text-meta text-fg-muted">{statusUnknown ? <><span aria-hidden>? </span>{t('execCred.dev.state')}</> : t('agents.devices.offline')}</span>}
                {!r.effective && <span className="shrink-0 rounded-full bg-warning-surface px-1.5 text-meta text-warning">{t('agents.devices.notEffective')}</span>}
                {r.foreign && <span className="shrink-0 rounded-full bg-surface-sunken px-1.5 text-meta text-fg-muted">{t('agents.devices.notOwner')}</span>}
                {refusedOf(r.operatorId) && (
                  <span data-testid="agent-extra-device-refused" title={refusedOf(r.operatorId)?.reason} className="shrink-0 rounded-full border border-warning-border bg-warning-surface px-1.5 text-meta text-warning">
                    <span aria-hidden>✕ </span>{t('deviceChip.run.refused')}
                  </span>
                )}
                {noLine?.(r.operatorId) && (
                  <span data-testid="agent-extra-device-no-line" title={t('agents.devices.newThreadNone')} className="min-w-0 truncate text-meta text-warning">
                    {t('agents.devices.newThreadNone')}
                  </span>
                )}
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
            {refusedOf(r.operatorId) && !whyShownAbove?.(r.operatorId) && (
              <p className="px-2 pb-1.5 pl-[26px] text-meta text-warning [overflow-wrap:anywhere]" data-testid="agent-extra-device-refused-why">{refusalNote(refusedOf(r.operatorId)?.reason ?? '', t)}</p>
            )}
            {(runnerAt(r.operatorId)?.missingMcp?.length ?? 0) > 0 && !whyShownAbove?.(r.operatorId) && (
              <p className="px-2 pb-1.5 pl-[26px] text-meta text-warning [overflow-wrap:anywhere]" data-testid="agent-extra-device-missing-mcp">
                {t('agents.devices.missingMcp', { names: runnerAt(r.operatorId)?.missingMcp?.join(', ') ?? '' })}
              </p>
            )}
            {menuFor === r.operatorId && (
              <div role="menu" className="mx-2 mb-2 w-fit min-w-[220px] rounded-row border border-border bg-surface text-meta shadow-md">
                <button type="button" role="menuitem" className="block w-full px-3 py-1.5 text-left text-fg hover:bg-surface-sunken disabled:opacity-50"
                  disabled={(!statusUnknown && !r.online) || !r.effective} onClick={() => void restart(r.operatorId)}>
                  {t('agents.devices.restartOne')}
                </button>
                <button type="button" role="menuitem" className="block w-full border-t border-border px-3 py-1.5 text-left text-fg hover:bg-surface-sunken"
                  onClick={() => void showMerge(r.operatorId)}>
                  {t('agents.devices.mergeLine')}
                </button>
                {!byLines && !r.base && r.effective && onMakeBase && (
                  <button type="button" role="menuitem" className="block w-full border-t border-border px-3 py-1.5 text-left text-fg hover:bg-surface-sunken"
                    onClick={() => void makeBase(r.operatorId)}>
                    {t('agents.devices.makeBase')}
                  </button>
                )}
                {!byLines && r.base && onUnassign && (
                  <button type="button" role="menuitem" className="block w-full border-t border-border px-3 py-1.5 text-left text-fg hover:bg-surface-sunken"
                    onClick={() => { setMenuFor(null); if (added.length > 0) setClearing({ error: null }); else void clearBase(); }}>
                    {t('agents.devices.clearBase')}
                  </button>
                )}
                {!byLines && !r.base && (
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
      {allowed.length >= 2 && (
        <p className="mt-1 text-meta text-fg-subtle" data-testid="agent-extra-devices-model-hint">
          {t(allowed.some((r) => refusedOf(r.operatorId)) ? 'agents.devices.modelHintRefused' : 'agents.devices.modelHint', { n: String(allowed.length) })}
        </p>
      )}
      {!byLines && <div className="mt-2 flex flex-wrap items-center gap-2">
        {!adding ? (
          <button ref={addRef} type="button" className="rounded-row px-1 text-meta font-medium text-link hover:underline disabled:opacity-50"
            disabled={off || addable.length === 0} onClick={() => setAdding(true)}>
            {t('agents.devices.add')}
          </button>
        ) : (
          <>
            <select
              ref={pickRef}
              aria-label={t('agents.devices.addPick')}
              className="app-select min-w-0 max-w-full rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg"
              value={pick}
              disabled={off}
              onChange={(e) => pickDevice(e.target.value)}
            >
              <option value="">{t('agents.devices.addPick')}</option>
              {addable.map((o) => (
                <option key={o.id} value={o.id}>{labels.get(o.id)}{o.online || statusUnknown ? '' : ` (${t('operators.offline')})`}</option>
              ))}
            </select>
            {!needLine && addButtons}
          </>
        )}
      </div>}
      {!byLines && adding && needLine && (
        <fieldset className="mt-2 rounded-row bg-surface-sunken px-3 py-2 text-meta" data-testid="agent-extra-devices-need-line">
          <legend className="sr-only">{t('agents.devices.needLineTitle')}</legend>
          <p role="status" className="max-w-[68ch] text-fg [overflow-wrap:anywhere]">{t(firstChoice ? 'agents.devices.needLine' : 'agents.devices.needLineNone', { name: nameOf(pick) })}</p>
          <div className="mt-1.5 flex flex-col gap-1">
            {choiceGroups.map((g) => (
              <div key={g.kind} role="group" aria-labelledby={`device-line-${agentId}-${g.kind}`} className="mb-1 flex flex-col gap-1" data-testid={`agent-extra-devices-lines-${g.kind}`}>
                <div id={`device-line-${agentId}-${g.kind}`} className="font-semibold text-fg-muted">
                  {t(g.kind === 'pool' ? 'execCred.kind.pool' : g.kind === 'local' ? 'agents.devices.lineLogins' : 'execCred.kind.key')}
                </div>
                {g.rows.map((c) => (
                  <label key={c.id} className="flex min-w-0 items-center gap-2 text-fg">
                    <input ref={c.id === firstChoice ? firstLineRef : undefined} type="radio" name={`device-line-${agentId}`} className="app-radio" value={c.id}
                      checked={chosen === c.id} disabled={off || c.needsLogin} onChange={() => setLine(c.id)} />
                    <span className="min-w-0 font-medium [overflow-wrap:anywhere]">{c.name}{c.tag && <span className="font-normal text-fg-subtle"> · {c.tag}</span>}</span>
                    {c.service && <span className="shrink-0 rounded-row border border-border px-1.5 text-fg-muted">{c.service}</span>}
                    {c.needsLogin && <span className="shrink-0 text-danger"><span aria-hidden>✗ </span>{t('agents.devices.needsLogin')}</span>}
                  </label>
                ))}
              </div>
            ))}
            {onAddKey && (
              <button type="button" data-testid="agent-extra-devices-add-key" disabled={off}
                className="w-fit rounded-row px-1 text-left text-meta font-medium text-link hover:underline disabled:opacity-50"
                // 키 줄은 목록 끝에 바로 선다 — 줄을 따로 고를 것이 없으니 [더하기]를 다시 연다.
                onClick={() => { setNeedLine(false); setLine(''); onAddKey(); }}>
                {t('agents.devices.addKey')}
              </button>
            )}
          </div>
          {onAddKey && <p className="mt-1 max-w-[68ch] text-fg-subtle">{t('agents.devices.addKeyHint')}</p>}
        </fieldset>
      )}
      {!byLines && adding && needLine && <div className="mt-2 flex flex-wrap items-center gap-2">{addButtons}</div>}
      {notice && (
        <p role={notice.tone === 'danger' ? 'alert' : 'status'} className={`mt-2 max-w-[68ch] text-meta ${toneClass[notice.tone]}`} data-testid="agent-extra-devices-notice">
          {notice.text}
        </p>
      )}
      <p className="mt-2 max-w-[68ch] break-keep text-meta text-fg-subtle">{t(byLines ? 'devicePick.byLines' : onMakeBase ? 'agents.devices.baseNoteMenu' : 'agents.devices.baseNote')}</p>
      {clearing && (
        <ConfirmDialog
          title={t('agents.devices.clearBaseTitle')}
          detail={t('agents.devices.clearBaseDetail', { devices: added.map((r) => nameOf(r.operatorId)).join(', ') })}
          detailKind="note"
          confirmLabel={t('agents.devices.clearBase')}
          cancelLabel={t('agents.devices.addCancel')}
          danger
          busy={busy}
          error={clearing.error}
          onConfirm={() => void clearBase()}
          onCancel={() => setClearing(null)}
        />
      )}
    </div>
  );
}

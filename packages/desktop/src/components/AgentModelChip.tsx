/**
 * 에이전트 모델 칩 + 고르개(스레드별 모델 지정, 서버 079 · 소유자 승인 결정 1~13).
 *
 * 두 자리에서 쓴다:
 * - **스레드 머리**(`mode: 'thread'`): 적용하면 곧바로 그 스레드의 지정이 바뀐다(다음 턴부터).
 * - **작성창 "부를 상대" 줄**(`mode: 'composer'`): 적용해도 아무것도 보내지 않는다 — 그 글과 함께
 *   간다(`agentModels[]`). 채널 작성창 값은 보낸 뒤 `기본` 으로 돌아간다(결정 12).
 *
 * 고르개의 재료는 `GET /agents/:id/model-options` 다. 오퍼레이터 능력은 operator.manage 전용이라
 * 그 길로는 일반 멤버의 고르개가 늘 자유 입력으로 떨어진다. 목록을 모르면(`models` 없음)
 * `ModelPicker` 가 직접 입력으로 물러선다 — "고를 것이 없다" 고 그리지 않는다.
 */
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useHostDocument } from '../lib/hostDocument';
import type { AgentModelOptions, HarnessModel } from '@harkroom/shared';
import { getController } from '../state/controller';
import { ApiError, type ThreadCredentialOption } from '../lib/api';
import { modelOk } from '../lib/execKeyEnv';
import { effortOk, lineModelFail } from './settings/LineModel';
import { ModelPicker } from './settings/ModelPicker';
import { formatModelValue, pickedHarness, type ModelValue } from '../lib/threadModels';
import { useT } from '../i18n/useT';
import { harnessOpen, useExtraHarnesses } from '../lib/extraHarnesses';

const FIELD = 'w-full rounded-row border border-border bg-surface px-2 py-1 text-meta';

export function AgentModelChip({
  agentId, handle, value, stale = false, inherited = false, setByAgent = null, highlight = false, mode, placement = 'below',
  open: openProp, onOpenChange, onApply, onReset, trigger, inPanel = false, thread, connectionId = null,
}: {
  agentId: string;
  handle: string;
  /** 지금 값. null 이면 `기본`. 스레드 작성창은 스레드 지정을 이어받아 여기 넣는다. */
  value: ModelValue | null;
  /** 지정 뒤 하네스가 바뀌어 쓰지 않는 값(결정 9). 취소선으로 그린다. */
  stale?: boolean;
  /**
   * 스레드 작성창이 **스레드 지정을 이어받아** 보이는 값이다(designer 검토 2). 새로 고른 값과 같은
   * 모양이면 사람은 "이 글이 바꾼다" 로 읽는다 — 옅게 칠하고 `스레드` 꼬리를 붙인다. 이때 되돌리기는
   * "스레드 지정 풀기" 이고, 그 글이 실제로 지정을 푼다.
   */
  inherited?: boolean;
  /**
   * 이 지정을 **에이전트가** 정했으면 그 에이전트의 handle(087, 결정 7). 꼬리가 `스레드 지정` 대신
   * `@lead 지정` 이 된다 — 사람이 정한 값과 같은 모양이면 "누가 이 스레드를 비싼 모델로 올렸나"를
   * 시스템 줄을 거슬러 찾아야 한다. 정한 계정이 지워졌으면 빈 문자열(`에이전트 지정`).
   */
  setByAgent?: string | null;
  /** 방금 부른 상대다 — 칩을 잠깐 강조해 고르는 길을 보인다(designer 검토 4). */
  highlight?: boolean;
  /** 칩 대신 다른 단추로 연다(실패 카드의 [모델 고르기]). */
  trigger?: string;
  mode: 'thread' | 'composer';
  placement?: 'below' | 'above';
  /** 바깥에서 열 수 있다(⌘⇧M). 없으면 칩이 스스로 연다. */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onApply: (next: ModelValue) => void | Promise<unknown>;
  onReset: () => void | Promise<unknown>;
  /**
   * 에이전트 표 패널의 행 안이다(스레드 머리 F, designer 검토 1·2). 이름은 행이 이미 보이니 칩에서 빼고,
   * 고르개는 칩 아래에 띄우지 않고 **행 아래 흐름 안에** 편다 — 패널 목록이 스크롤 상자라 띄우면 잘린다.
   */
  inPanel?: boolean;
  /** 스레드 칩이면 그 자리 — 연결마다 모델을 고르는 서버에서 연결 고르기를 연다. */
  thread?: { channelId: string; rootId: string };
  /** 고르개를 열 때 미리 골라 둘 연결(실패 카드의 그 연결 · 이 스레드가 먼저 쓰는 연결). */
  connectionId?: string | null;
}) {
  const t = useT();
  const [openSelf, setOpenSelf] = useState(false);
  const open = openProp ?? openSelf;
  const setOpen = (next: boolean) => { onOpenChange?.(next); if (openProp === undefined) setOpenSelf(next); };
  const label = formatModelValue(value);
  const set = label !== null;
  const style = trigger
    ? 'border border-border bg-surface-raised font-medium text-fg hover:bg-surface-hover'
    : stale
      // 무효는 실패가 아니다 — 빨강이 아니라 경고 색이다(designer 검토 3).
      ? 'border border-warning-border bg-warning-surface text-warning'
      : set && inherited
        ? 'bg-accent-surface/50 text-fg-muted'
        : set
          ? 'bg-accent-surface font-medium text-fg'
          : 'border border-dashed border-border text-fg-subtle';

  const tail = set && (mode === 'thread' || inherited) && !stale
    ? (setByAgent === null ? t('threadModel.threadSet')
      : setByAgent ? t('threadModel.agentSet', { handle: setByAgent }) : t('threadModel.agentSetUnknown'))
    : null;
  return (
    // 패널 안에서는 감싸개를 `contents` 로 풀어 칩과 고르개가 행(flex-wrap)의 항목이 되게 한다 — 고르개가 다음 줄을 통째로 쓴다.
    <span className={inPanel ? 'contents' : 'relative inline-flex'}>
      <button
        type="button"
        data-testid={trigger ? `model-trigger-${handle}` : `model-chip-${handle}`}
        data-stale={stale || undefined}
        aria-haspopup="dialog"
        aria-expanded={open}
        data-inherited={(inherited && set) || undefined}
        // 패널 안에서는 꼬리가 칩에 안 보이니 스크린리더용 이름 끝에 붙인다(designer 검토 F 접근성 메모).
        aria-label={trigger ?? `${t('threadModel.chipLabel', { handle, value: label ?? t('threadModel.default') })}${
          inPanel && tail !== null ? ` · ${tail}` : ''
        }`}
        // 단축키는 칩에 적는다 — 줄 끝의 힌트는 부른 직후에만 선다(designer 검토 4).
        // 패널 안에서는 「스레드 지정」 꼬리를 빼고(지정은 accent 바탕이 보여 준다) 누가 정했는지는 title 로 넘긴다(designer 검토 F#1).
        title={mode === 'composer' ? t('threadModel.chipHint') : inPanel && tail !== null ? tail : undefined}
        onClick={() => setOpen(!open)}
        className={`inline-flex items-center gap-1 rounded-row px-1.5 py-0.5 text-meta ${style} ${
          highlight ? 'ring-2 ring-accent' : ''
        } hover:bg-surface-sunken`}
      >
        {trigger ? trigger : (
          <>
            {mode === 'thread' && !inPanel && <span className="text-fg-muted">@{handle} ·</span>}
            <span className={stale ? 'line-through' : undefined}>{label ?? t('threadModel.default')}</span>
            {tail !== null && !inPanel && (
              <span className="text-fg-subtle" data-testid={setByAgent !== null ? 'model-chip-agent-set' : undefined}>{tail}</span>
            )}
            <span aria-hidden className="text-fg-subtle">▾</span>
          </>
        )}
      </button>
      {open && (
        <AgentModelPicker
          agentId={agentId}
          handle={handle}
          value={value}
          stale={stale}
          mode={mode}
          placement={placement}
          clearsThread={inherited && set}
          inPanel={inPanel}
          thread={mode === 'thread' ? thread : undefined}
          // 스레드가 먼저 쓰는 연결이 이긴다 — 모델을 고른 뒤 연결만 바꿨으면 그 모델의 연결은 지금 연결이 아니다.
          connectionId={connectionId ?? value?.credentialId ?? null}
          blockedLine={trigger !== undefined && connectionId !== null}
          onClose={() => setOpen(false)}
          onApply={onApply}
          onReset={onReset}
        />
      )}
    </span>
  );
}

/** 지금 연결 — 먼저 쓰는 연결, 없으면 기본 연결. 다른 도구로 정한 스레드에서는 기본 연결을 지금 연결로 보지 않는다. */
function currentLine(lines: readonly ThreadCredentialOption[], first: string | null, harness: string | null): ThreadCredentialOption | undefined {
  if (first !== null) return lines.find((o) => o.id === first);
  return lines.find((o) => o.isDefault && (harness === null || o.harness === harness));
}

/** 연결을 골랐을 때 칸에 채울 값 — 서버가 턴에 쓰는 차례와 같다: 이 연결용으로 고른 것 → 연결의 것 → 연결을 모르는 스레드 지정. */
function startValue(line: ThreadCredentialOption | null, value: ModelValue | null): { model: string; effort: string } {
  const loose = value && !value.credentialId && (!line?.harness || !value.harness || line.harness === value.harness) ? value : null;
  if (line === null) return { model: loose?.model ?? '', effort: loose?.effort ?? '' };
  const here = value?.credentialId === line.id ? value : null;
  return { model: here?.model || line.model || loose?.model || '', effort: here?.effort || line.effort || loose?.effort || '' };
}

type PickerOptions = Omit<AgentModelOptions, 'harness'> & { harness: AgentModelOptions['harness'] | null };

function AgentModelPicker({ agentId, handle, value, stale, mode, placement, clearsThread, inPanel = false, thread, connectionId, blockedLine = false, onClose, onApply, onReset }: {
  agentId: string; handle: string; value: ModelValue | null; stale: boolean; mode: 'thread' | 'composer';
  placement: 'below' | 'above'; clearsThread: boolean; inPanel?: boolean; thread?: { channelId: string; rootId: string }; connectionId: string | null; /** 실패 카드가 연 고르개 — `connectionId` 는 지금 연결이 아니라 막힌 연결이다. */ blockedLine?: boolean; onClose: () => void;
  onApply: (next: ModelValue) => void | Promise<unknown>;
  onReset: () => void | Promise<unknown>;
}) {
  // 새 창 안이면 그 창의 문서를 듣는다(`lib/hostDocument`).
  const hostDoc = useHostDocument();
  const t = useT();
  const extraOn = useExtraHarnesses();
  const ref = useRef<HTMLDivElement>(null);
  const [options, setOptions] = useState<PickerOptions | null>(null);
  // 칩이 오른쪽에 있으면 왼쪽 맞춤으로는 패널 밖으로 넘친다 — 열 때 재서 오른쪽 맞춤으로 바꾼다.
  const [alignRight, setAlignRight] = useState(false);
  useLayoutEffect(() => {
    const el = ref.current;
    const parent = el?.parentElement;
    if (!el || !parent || inPanel) return;
    const pane = el.closest('section') ?? hostDoc.body;
    const room = pane.getBoundingClientRect().right - parent.getBoundingClientRect().left;
    setAlignRight(room < el.offsetWidth);
  }, []);
  const [model, setModel] = useState(value?.model ?? '');
  const [effort, setEffort] = useState(value?.effort ?? '');
  /**
   * H8b — 고른 하네스. null 이면 기본 하네스. 스레드 칩에서만 고른다(작성창 `agentModels[]` 는 하네스를 싣지 않는다).
   * 낡은(stale) 지정의 옛 하네스로 시작하지 않는다 — 그대로 적용하면 서버가 403 `harness_not_allowed` 로 막는다
   * (designer #3048 #1). 지금 쓸 수 있는 하네스(`harnesses[]`)인지는 답이 와야 알므로 받은 뒤 한 번 더 거른다.
   */
  const [harness, setHarness] = useState<string | null>(mode === 'thread' && !stale ? pickedHarness(value) : null);
  const harnessRef = useRef(harness);
  harnessRef.current = harness;
  /** 연결마다 모델을 고를 수 있는 연결들. null = 모름·옛 서버(연결 칸을 그리지 않는다). */
  const [lines, setLines] = useState<ThreadCredentialOption[] | null>(null);
  const [lineId, setLineId] = useState<string | null>(null);
  /** 이 스레드가 먼저 쓰는 연결. 모델을 되돌려도 이것은 남는다. */
  const [preferred, setPreferred] = useState<string | null>(null);
  /** 사람이 이미 손댔다 — 연결을 늦게 읽어도 고른 값을 덮지 않는다. */
  const touched = useRef(false);
  const [keyModels, setKeyModels] = useState<string[] | null>(null);
  const channelId = thread?.channelId;
  const rootId = thread?.rootId;
  useEffect(() => {
    if (!channelId || !rootId) return;
    let live = true;
    const { api } = getController();
    const given = blockedLine ? null : connectionId;
    void Promise.all([
      Promise.resolve().then(() => api.threadAgentCredentialOptions(channelId, rootId, agentId)),
      Promise.resolve().then(() => api.threadAgentCredentials(channelId, rootId))
        .then((rows) => rows.find((r) => r.agentId === agentId)?.credentialId ?? null, () => given),
    ]).then(([got, first]) => {
      if (!live || !got.some((o) => o.pickable !== undefined)) return;
      setLines(got);
      setPreferred(first);
      if (touched.current) return;
      const open = currentLine(got, blockedLine ? connectionId : first, harnessRef.current);
      if (!open?.pickable) return;
      const start = startValue(open, stale ? null : value);
      setLineId(open.id); setHarness(null); setModel(start.model); setEffort(start.effort);
    }, () => undefined);
    return () => { live = false; };
  }, [agentId, channelId, rootId, connectionId]);
  const line = lines?.find((o) => o.id === lineId) ?? null;
  // 직접 정한 주소의 목록은 키 주인만 읽는다. 저장된 것을 읽을 뿐 제공사를 부르지 않는다.
  const customLine = line?.custom ? line.id : null;
  useEffect(() => {
    setKeyModels(null);
    if (!customLine) return;
    let live = true;
    Promise.resolve().then(() => getController().api.execKeyModels(customLine)).then(
      (m) => { if (live && m && m.models.length > 0) setKeyModels(m.models); }, () => undefined);
    return () => { live = false; };
  }, [customLine]);
  const pickLine = (next: ThreadCredentialOption | null) => {
    if ((next?.id ?? null) === lineId) return;
    touched.current = true;
    const start = startValue(next, stale ? null : value);
    setLineId(next?.id ?? null); setHarness(next === null && !stale ? pickedHarness(value) : null); setModel(start.model); setEffort(start.effort);
  };
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    getController().agentModelOptions(agentId)
      .then((o) => {
        if (!alive) return;
        setOptions(o);
        // 집합 밖 하네스(권한 없음·옛 서버로 `harnesses` 없음 포함)면 기본 하네스로 되돌린다.
        // 실제로 되돌렸으면 모델·effort 도 비운다 — 라디오로 하네스를 바꿀 때와 같다(옛 하네스 모델이 기본 하네스로 실리지 않게, designer #3048 n3).
        const h = harnessRef.current;
        if (h && !(o.harnesses ?? []).some((g) => g.harness === h)) {
          setHarness(null); setModel(''); setEffort('');
        }
      })
      // 못 받으면 "모른다" 로 둔다 — 직접 입력은 그대로 된다. 하네스는 기본으로 둔다.
      .catch(() => { if (alive) { setOptions({ harness: null, model: null, effort: null }); setHarness(null); } });
    return () => { alive = false; };
  }, [agentId]);

  // 바깥을 누르면 닫는다. 고르개 안의 select 가 띄운 목록은 이 상자 안의 클릭으로 온다.
  useEffect(() => {
    const onDown = (e: MouseEvent) => { if (ref.current && !ref.current.contains(e.target as Node)) onClose(); };
    hostDoc.addEventListener('mousedown', onDown);
    return () => hostDoc.removeEventListener('mousedown', onDown);
  }, [onClose]);

  // H8b(H0 D4·D10) — 에이전트가 하네스 여럿을 쓰면 하네스별로 묶는다: 하네스를 고르면 그 하네스의 기본 모델·기기 목록으로 바뀐다
  // (모델 이름이 하네스마다 다르다). 서버가 `harnesses` 를 안 실으면(옛 서버·권한 없음) 기본 하네스 하나뿐이다.
  // 서버에서 꺼 둔 하네스는 빼되, 이 스레드가 이미 그것으로 정해져 있으면 남긴다.
  const others = mode === 'thread' ? (options?.harnesses ?? []).filter((h) => harnessOpen(h.harness, extraOn) || h.harness === harness) : [];
  const group = harness ? others.find((h) => h.harness === harness) ?? null : null;
  const base = group ?? (options && { model: options.model, effort: options.effort, models: options.models });
  const lineModels: HarnessModel[] | undefined = line?.custom ? keyModels?.map((id) => ({ id }))
    : line && options && line.harness && line.harness !== options.harness ? options.harnesses?.find((h) => h.harness === line.harness)?.models
      : undefined;
  const models = line?.custom || (line?.harness && options && line.harness !== options.harness) ? lineModels
    : options === null ? null : base?.models;
  // effort 목록은 **이 턴이 쓸 모델**의 것이다 — 모델을 안 골랐으면 그 하네스의 기본 모델.
  const target = model || base?.model || null;
  const efforts = target ? models?.find((m) => m.id === target)?.efforts : undefined;
  const agentDefault = formatModelValue({ model: base?.model ?? null, effort: base?.effort ?? null })
    ?? t('threadModel.picker.harnessDefault');
  const pickHarness = (next: string | null) => {
    if (next === harness) return;
    touched.current = true;
    // 다른 하네스의 모델 이름은 이 하네스가 모른다 — 고른 모델·effort 는 비운다.
    setHarness(next); setModel(''); setEffort('');
  };

  const run = async (fn: () => void | Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      onClose();
    } catch (err: unknown) {
      setError(err instanceof ApiError && err.code === 'line_not_saved' ? t('lineModel.thread.notSaved')
        : lineId !== null && err instanceof ApiError ? lineModelFail(err, t)
        : err instanceof Error && err.message ? err.message : t('threadModel.picker.failed'));
    } finally {
      setBusy(false);
    }
  };
  // 연결을 고르면 그 연결에 모델이 있어야 한다(서버도 같은 것을 거절한다).
  const blocked = lineId !== null && (model.trim() === '' || !modelOk(model) || !effortOk(effort));
  const apply = () => (blocked ? undefined : run(() => onApply({ model: model.trim() || null, effort: effort.trim() || null, harness, ...(lineId !== null && { credentialId: lineId }) })));
  const nowId = blockedLine || !lines ? undefined : currentLine(lines, preferred, !stale ? pickedHarness(value) : null)?.id;
  const kept = lines?.find((o) => o.id === preferred) ?? null;
  const lineName = (o: ThreadCredentialOption) => (o.kind === 'local' ? t('execCred.localName') : o.name);
  const lineChoices = lines ? [...lines].filter((o) => o.pickable).sort((a, b) => Number(b.id === nowId) - Number(a.id === nowId) || (a.tier ?? 0) - (b.tier ?? 0)) : [];

  return (
    <div
      ref={ref}
      role="dialog"
      aria-label={t(mode === 'thread' ? 'threadModel.picker.title' : 'threadModel.picker.composerTitle', { handle })}
      data-testid="model-picker"
      onKeyDown={(e) => {
        if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onClose(); }
        // select 안의 Enter 는 목록을 닫는 데 쓰인다 — 버튼·입력에서만 적용한다.
        if (e.key === 'Enter' && (e.target as HTMLElement).tagName !== 'SELECT' && !busy) { e.preventDefault(); void apply(); }
      }}
      className={inPanel
        ? 'order-last mt-1 w-full basis-full rounded-card border border-border bg-surface p-3'
        : `absolute ${alignRight ? 'right-0' : 'left-0'} z-30 w-80 rounded-card bg-surface-raised p-3 shadow-float ${
          placement === 'above' ? 'bottom-full mb-1' : 'top-full mt-1'
        }`}
      style={{ maxHeight: 'min(26rem, 60vh)', overflowY: 'auto' }}
    >
      <p className="mb-2 font-medium">
        {t(mode === 'thread' ? 'threadModel.picker.title' : 'threadModel.picker.composerTitle', { handle })}
      </p>
      {lineChoices.length > 0 && (
        <fieldset className="mb-2" data-testid="model-connection-group">
          <legend className="mb-1 text-meta text-fg-muted">{t('lineModel.thread.connection')}</legend>
          <div role="radiogroup" className="flex flex-col gap-1">
            {[null, ...lineChoices].map((o) => {
              const on = (o?.id ?? null) === lineId;
              return (
                <button key={o?.id ?? ''} type="button" role="radio" aria-checked={on} data-testid={`model-connection-${o?.id ?? 'any'}`}
                  onClick={() => pickLine(o)}
                  className={`flex flex-wrap items-baseline gap-x-2 rounded-row border px-2 py-1 text-left text-meta ${
                    on ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border text-fg hover:bg-surface-sunken'
                  }`}>
                  <span className="min-w-0 [overflow-wrap:anywhere]">{on && <span aria-hidden>✓ </span>}{o === null ? t('lineModel.thread.any') : lineName(o)}</span>
                  {o && <span className="font-normal text-fg-muted">{o.id === nowId ? `${t('lineModel.thread.now')} · ` : ''}{t('lineModel.thread.tier', { n: o.tier ?? 1 })}</span>}
                  {o?.needsModel && <span className="font-normal text-warning">! {t('lineModel.pick')}</span>}
                </button>
              );
            })}
          </div>
          <p data-testid={lineId !== null ? 'model-connection-first' : 'model-connection-any-note'} className="mt-1 text-meta text-fg-muted">
            {lineId !== null ? t('lineModel.thread.first') : [t('lineModel.thread.anyNote'), kept && t('lineModel.thread.keeps', { name: lineName(kept) })].filter(Boolean).join(' ')}
          </p>
          {lines!.some((o) => !o.pickable) && <p data-testid="model-connection-owner-only" className="mt-1 text-meta text-fg-muted">{t('lineModel.thread.ownerOnly')}</p>}
        </fieldset>
      )}
      {lineId === null && others.length > 0 && options && (
        <fieldset className="mb-2" data-testid="model-harness-group">
          <legend className="mb-1 text-meta text-fg-muted">{t('threadModel.picker.harness')}</legend>
          <div role="radiogroup" className="flex flex-wrap gap-1">
            {[null, ...others.map((h) => h.harness)].map((h) => {
              const on = h === harness;
              return (
                <button key={h ?? ''} type="button" role="radio" aria-checked={on}
                  data-testid={`model-harness-${h ?? options.harness}`}
                  onClick={() => pickHarness(h)}
                  className={`rounded-row border px-1.5 py-0.5 font-mono text-meta ${
                    on ? 'border-accent bg-accent-surface text-fg' : 'border-border text-fg-muted hover:bg-surface-sunken'
                  }`}>
                  {h ?? t('threadModel.picker.harnessPrimary', { harness: options.harness ?? '' })}
                </button>
              );
            })}
          </div>
        </fieldset>
      )}
      {lineId === null && <p className="-mt-1 mb-2 text-meta text-fg-subtle" data-testid="model-agent-default">
        {t('threadModel.picker.agentDefault', { value: agentDefault })}
      </p>}
      <label className="mb-1 block text-meta text-fg-muted">{t('threadModel.picker.model')}</label>
      <div className="mb-2 flex flex-col gap-1">
        <ModelPicker key={lineId ?? ''} value={model} models={models} onChange={(v) => { touched.current = true; setModel(v); }} className={FIELD}
          emptyLabel={lineId !== null ? t('lineModel.pick') : undefined} hideUnknown={lineId !== null} />
      </div>
      <label className="mb-1 block text-meta text-fg-muted" htmlFor={`effort-${agentId}`}>{t('threadModel.picker.effort')}</label>
      {efforts ? (
        <select id={`effort-${agentId}`} data-testid="effort-select" className={`${FIELD} app-select mb-2 dark:[color-scheme:dark]`} value={effort} onChange={(e) => { touched.current = true; setEffort(e.target.value); }}>
          <option value="">{t(lineId !== null ? 'lineModel.effortDefault' : 'threadModel.picker.effortDefault')}</option>
          {efforts.map((v) => <option key={v} value={v}>{v}</option>)}
        </select>
      ) : (
        <input
          id={`effort-${agentId}`}
          data-testid="effort-input"
          className={`${FIELD} mb-2`}
          placeholder={t(lineId !== null ? 'lineModel.effortDefault' : 'threadModel.picker.effortDefault')}
          value={effort}
          onChange={(e) => { touched.current = true; setEffort(e.target.value); }}
        />
      )}
      <ul className="mb-2 list-disc pl-4 text-meta text-fg-subtle">
        {lineId !== null && line?.kind === 'key' && <li>{t('lineModel.thread.cost')}</li>}
        <li>{t('threadModel.picker.costWeekly')}</li>
        <li>{t('threadModel.picker.costCache')}</li>
        <li>{t('threadModel.picker.costContext')}</li>
      </ul>
      {mode === 'thread' && !inPanel && <p className="mb-2 text-meta text-fg-muted">{t('threadModel.picker.nextTurn')}</p>}
      {/* 연결 칸으로 길어져도 단추와 거절된 까닭이 스크롤 아래로 숨지 않는다. */}
      <div data-testid="model-actions" className="sticky -bottom-3 -mx-3 -mb-3 border-t border-border bg-surface-raised px-3 py-2">
        {error && <p role="alert" className="mb-1 text-meta text-danger">✕ {error}</p>}
        {kept && <p data-testid="model-reset-keeps" className="mb-1 text-meta text-fg-muted">{t('lineModel.thread.resetKeeps', { name: lineName(kept) })}</p>}
        <div className="flex items-center justify-end gap-2">
        <button type="button" data-testid="model-reset" disabled={busy}
          className="rounded-row px-2 py-1 text-meta text-fg-muted hover:bg-surface-sunken"
          onClick={() => void run(onReset)}>
          {t(clearsThread ? 'threadModel.picker.clearThread' : kept ? 'lineModel.thread.resetOnly' : 'threadModel.picker.reset')}
        </button>
        <button type="button" data-testid="model-apply" disabled={busy || blocked}
          className="rounded-row bg-accent px-2 py-1 text-meta font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50"
          onClick={() => void apply()}>
          {t('threadModel.picker.apply')}
        </button>
        </div>
      </div>
    </div>
  );
}

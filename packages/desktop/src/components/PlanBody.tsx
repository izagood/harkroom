import { Fragment, useEffect, useRef, useState, type MouseEvent as ReactMouseEvent, type ReactNode } from 'react';
import { readPlanHold } from '@harkroom/shared';
import type { PlanGroup, PlanStep, ThreadPlanProgress, ThreadPlanUndisposed, ThreadPlanView } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { getExternalOpener } from '../lib/openExternal';
import type { PlanStartDone } from '../lib/api';
import {
  crossGroupTitle, groupFacts, isPlanStale, nextCycleIndex, PLAN_CHIP_KINDS, planFlow, planFlowVisible, planLists,
  loadPlanFolds, planGroupFoldedByDefault, planReadyStepIds, planPills, savePlanFold, planUndisposedIds, planStartClean, planTitleOf, quietSpanLabel, stallClockLabel, takePlanAskHelp, planTone, prUrl, stepAssignee,
  stepGoTargets, stepKind, stepStartState, stepWaiters, stepWhy, stepsOf,
  type PlanChipKind, type PlanPill, type PlanRowKind,
} from '../lib/threadPlan';
import { agoLabel } from '../lib/time';
import { useMinuteTick } from '../lib/useMinuteTick';
import { PlanStartBox } from './PlanStartBox';
import { CardMessageLink } from './CardMessageLink';
import { useHostDocument, viewOf } from '../lib/hostDocument';
import { useLocale, useT } from '../i18n/useT';
import { useWindowView } from '../state/windowView';
import { openThreadFromWindow } from '../lib/windowLinks';

/**
 * 판을 받는 곳(architect R1·R3). 루트 행의 rev 가 들고 있는 판과 다르면 받는다 — 버튼과 계획판 창이 같이 쓴다.
 * 스토어가 하나라 한쪽에서 받으면 다른 쪽도 같은 판을 그린다.
 */
export function usePlanSync(rootId: string, progress: ThreadPlanProgress | null | undefined): void {
  const plan = useActiveStore((s) => s.threadPlans[rootId]);
  const rev = planTone(progress) !== 'empty' ? progress?.rev ?? null : null;
  // 목록 행의 updatedAt(P6) — 앱이 꺼진 사이 지웠다 다시 세워 rev 가 우연히 같아도 시각은 다르다(#1739 낮음).
  // 실시간 이벤트에는 없으므로(목록 행에만) 없을 때는 rev 만 견준다.
  const rowUpdatedAt = progress?.updatedAt ?? null;
  useEffect(() => {
    if (rev === null) return;
    // 다르면 받는다(architect R3) — rev 는 계획을 지웠다 다시 세우면 1로 돌아가므로 「크다」로 견주면 옛 판이 남는다.
    const same = plan !== undefined && (plan?.rev ?? null) === rev
      && (rowUpdatedAt === null || !plan || Date.parse(plan.updatedAt) >= Date.parse(rowUpdatedAt));
    if (same) return;
    void getController().loadThreadPlan(rootId).catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps -- rev·시각이 바뀔 때만 다시 받는다(D-b)
  }, [rootId, rev, rowUpdatedAt]);
}

/**
 * 계획판 본문 — 머리(고정)·칩·흐름·목록·시작 확인 상자. 떠 있는 패널이든 창이든 틀은 부르는 쪽 몫이고, 이것은 틀 안을 채운다.
 *
 * - 목표·제목·사유는 남이 쓴 글이라 **글자로만** 그린다. 앱 밖으로 나가는 주소는 꼴을 지난 PR 번호로만 짓는다(`stepGoTargets`).
 */
export function PlanBody({ plan, headActions, onLeave, onOpenMessage, onAsked, windowKey }: {
  plan: ThreadPlanView;
  /** 머리 오른쪽 끝에 틀이 놓는 단추. */
  headActions?: ReactNode;
  /** 글로 가기 전에 부른다. 패널은 글을 가리지 않게 닫는다. */
  onLeave?: () => void;
  /** 글로 가는 길을 틀이 정한다(계획판 창). 없으면 메인 창에서 연다. */
  onOpenMessage?: (id: string) => void;
  /** 💬 를 누른 뒤. 작성칸이 다른 창이면 틀이 그 창을 앞으로 가져온다. */
  onAsked?: () => void;
  /** 단계 초점(`planFocus.window`)을 받을 창의 키 — 공급자 없는 계획 창이 자기 키를 준다. 없으면 이 창의 것. */
  windowKey?: string | null;
}) {
  // 뒤에 깔린 메인 창의 프레임은 멈출 수 있다 — 이 본문이 그려지는 창의 것을 쓴다.
  const hostView = viewOf(useHostDocument());
  const t = useT();
  const locale = useLocale();
  const me = useActiveStore((s) => s.me?.id ?? null);
  const editor = useActiveStore((s) => (plan.updatedBy ? s.accounts[plan.updatedBy] : undefined));
  const list = useRef<HTMLDivElement>(null);
  // 사람이 직접 접거나 편 그룹만 담는다(스레드 id + 그룹 id 로 기억). 없으면 「다 끝난 그룹은 접힘」 기본값을 따른다.
  const [folds, setFolds] = useState<Record<string, boolean>>(() => loadPlanFolds(plan.rootId));
  const [foldsOf, setFoldsOf] = useState(plan.rootId);
  if (foldsOf !== plan.rootId) { setFoldsOf(plan.rootId); setFolds(loadPlanFolds(plan.rootId)); }
  const isFolded = (g: PlanGroup) => folds[g.id] ?? planGroupFoldedByDefault(plan, g);
  const [whyOpen, setWhyOpen] = useState<Record<string, boolean>>({});
  const [flash, setFlash] = useState<string | null>(null);
  const [cycle, setCycle] = useState<{ kind: PlanChipKind | 'attn'; index: number } | null>(null);
  const [flowAll, setFlowAll] = useState(false);
  const flashTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(flashTimer.current), []);
  const human = useActiveStore((s) => s.me?.kind === 'human');
  const accounts = useActiveStore((s) => s.accounts);
  const myHandle = useActiveStore((s) => s.me?.handle ?? '');
  const [startFor, setStartFor] = useState<string | 'all' | null>(null);
  const [started, setStarted] = useState<Record<string, { who: string; messageId: string | null }>>({});
  const [editingManager, setEditingManager] = useState(false);
  const [managerError, setManagerError] = useState(false);
  const readyIds = planReadyStepIds(plan, me);
  const manager = plan.doc.managerId ? accounts[plan.doc.managerId] : undefined;
  const agents = Object.values(accounts).filter((a) => a.kind === 'agent');
  const changeManager = (id: string) => {
    setEditingManager(false);
    setManagerError(false);
    void getController().setPlanManager(plan.rootId, id || null).catch(() => setManagerError(true));
  };
  const onStarted = (res: PlanStartDone) => {
    // 못 한 것·못 알린 것이 있으면 상자를 닫지 않는다 — 상자가 그 사유를 보인다.
    const clean = planStartClean(res);
    if (clean) setStartFor(null);
    setStarted((m) => ({ ...m, ...Object.fromEntries(res.started.map((x) => [x.id, { who: myHandle, messageId: x.messageId }])) }));
    if (clean && res.started[0]) goTo(res.started[0].id);
  };

  const lists = planLists(plan, me);
  const attnIds = planUndisposedIds(plan, me);
  // 「손볼 곳」 표시는 판 번호(rev)를 올리지 않고 바뀐다 — 판이 그대로여도 본문이 설 때 한 번, 서 있는 동안 가끔 다시 받는다.
  useEffect(() => {
    const load = () => { void getController().loadThreadPlan(plan.rootId).catch(() => {}); };
    load();
    const timer = setInterval(load, ATTN_REFRESH_MS);
    return () => clearInterval(timer);
  }, [plan.rootId]);
  const pills = planPills(plan, me);
  const pillOf = new Map(pills.map((p) => [p.id, p]));
  const layers = planFlow(plan.doc) ?? [];
  const flow = planFlowVisible(layers, flowAll ? Number.MAX_SAFE_INTEGER : 5);
  const updated = Date.parse(plan.updatedAt);

  /** 그 노드로 스크롤하고 깜빡인다(접힌 그룹이면 편다). [why] 면 「막힌 까닭」까지 편다. */
  const goTo = (id: string, why = false) => {
    const g = plan.doc.steps.find((s) => s.id === id)?.groupId;
    // 칩·링크로 찾아가 펴는 것은 이번 화면에서만 — 사람이 머리를 눌러 정한 기억은 바꾸지 않는다.
    if (g) setFolds((c) => ({ ...c, [g]: false }));
    if (why) setWhyOpen((w) => ({ ...w, [id]: true }));
    setFlash(id);
    clearTimeout(flashTimer.current);
    flashTimer.current = setTimeout(() => setFlash(null), 2000);
    hostView.requestAnimationFrame(() => list.current?.querySelector(`[data-node="${id}"]`)?.scrollIntoView?.({ block: 'center' }));
  };
  const pressChip = (kind: PlanChipKind) => {
    const ids = lists[kind];
    const index = nextCycleIndex(ids.length, cycle?.kind === kind ? cycle.index : null);
    if (index < 0) return;
    setCycle({ kind, index });
    goTo(ids[index]!, kind === 'blocked');
  };
  const pressAttn = () => {
    const index = nextCycleIndex(attnIds.length, cycle?.kind === 'attn' ? cycle.index : null);
    if (index < 0) return;
    setCycle({ kind: 'attn', index });
    goTo(attnIds[index]!);
  };
  const pressPill = (p: PlanPill) => {
    if (p.state === 'blocked') {
      const first = stepsOf(plan.doc, plan.doc.groups.find((g) => g.id === p.id) ?? null).find((s) => stepKind(plan, s, me) === 'blocked');
      if (first) { goTo(first.id, true); return; }
    }
    goTo(p.id);
  };
  // 글 안 칩이 이 판의 단계를 가리켰다. 막힌 단계면 까닭도 편다.
  // 이 창으로 온 초점만 받는다(`planFocus.window`). 계획 창은 공급자가 없어 자기 키를 `windowKey` 로 준다.
  const windowView = useWindowView();
  const focusKey = windowKey !== undefined ? windowKey : windowView.windowKey;
  const planFocus = useActiveStore((s) => (s.planFocus?.rootId === plan.rootId && (s.planFocus.window ?? null) === focusKey ? s.planFocus : null));
  useEffect(() => {
    if (!planFocus) return;
    const step = plan.doc.steps.find((s) => s.id === planFocus.stepId);
    if (step) goTo(step.id, stepKind(plan, step, me) === 'blocked');
    useActiveStore.getState().set({ planFocus: null });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 새 요청이 올 때만 움직인다
  }, [planFocus?.at]);
  const [askHelp] = useState(takePlanAskHelp);
  const ask = (stepId: string) => {
    getController().startPlanAsk(plan.rootId, stepId);
    onAsked?.();
  };
  const goToMessage = (id: string) => {
    onLeave?.();
    if (onOpenMessage) onOpenMessage(id);
    else void windowView.openMessage(id).catch(() => {});
  };
  // 메인(focusKey null)이면 지금까지대로 메인 패널. 새 창·계획 창이면 메인은 그대로 두고 그 창의 길로(2026-12-09 소유자 신고).
  const openLinked = (rootId: string, channelId: string) => {
    if (focusKey === null) { window.focus(); void getController().openThread(rootId, { channelId }).catch(() => {}); return; }
    openThreadFromWindow(windowView, rootId, channelId);
  };
  const shared: RowActions = { plan, me, flash, whyOpen, attn: new Set(attnIds), goTo, goToMessage, openLinked, ask, human, started, startFor, setStartFor, onStarted,
    toggleWhy: (id) => setWhyOpen((w) => ({ ...w, [id]: !w[id] })) };
  const loose = stepsOf(plan.doc, null);

  return (
    <>
      {/* 머리는 고정이다(W4) — 칩이 스크롤에 밀려 사라지면 차례로 가는 길도 사라진다. */}
      <div data-testid="plan-head" className="shrink-0 border-b border-border px-3.5 pb-1.5 pt-2.5">
        <div className="flex items-center gap-2">
          <span className="font-semibold">{t('plan.panel.title')}</span>
          <span className="truncate text-meta text-fg-muted">
            {plan.progress.done}/{plan.progress.total}
            {plan.progress.blocked > 0 && <span className="text-state-stuck"> {t('plan.chip.blocked', { n: plan.progress.blocked })}</span>}
            {attnIds.length > 0 && <span data-testid="plan-head-attn" className="text-warning"> {t('plan.chip.attn', { n: attnIds.length })}</span>}
          </span>
          <span className="ml-auto" />
          {headActions}
        </div>
        <div data-testid="plan-goal" className="mt-0.5">{plan.doc.goal}</div>
        {askHelp && <div data-testid="plan-ask-help" className="text-meta text-fg-muted">{t('plan.ask.help')}</div>}
        <div className="text-meta text-fg-subtle">
          {[editor?.handle,
            ...(Number.isFinite(updated) ? [t('plan.meta.edited', { ago: agoLabel(updated, Date.now(), locale, t) })] : []),
            t('plan.meta.counts', { groups: plan.doc.groups.length, steps: plan.doc.steps.length })].filter(Boolean).join(' · ')}
          {isPlanStale(plan.updatedAt, Date.now()) && <span data-testid="plan-stale" className="text-warning"> · {t('plan.stale')}</span>}
        </div>
        {(manager || human) && (
          <div data-testid="plan-manager" className="flex items-center gap-1 text-meta text-fg-muted">
            <span>{t('plan.manager.label')}</span>
            {editingManager ? (
              <select data-testid="plan-manager-select" autoFocus value={plan.doc.managerId ?? ''} onChange={(e) => changeManager(e.target.value)} onBlur={() => setEditingManager(false)}
                className="min-w-0 rounded-row border border-border bg-surface-raised px-1">
                <option value="">{t('plan.manager.none')}</option>
                {agents.map((a) => <option key={a.id} value={a.id}>@{a.handle}</option>)}
              </select>
            ) : <span className="truncate text-fg-agent">{manager ? `@${manager.handle}` : t('plan.manager.none')}</span>}
            {human && !editingManager && (
              <button type="button" data-testid="plan-manager-edit" aria-label={t('plan.manager.edit')} onClick={() => setEditingManager(true)} className="rounded-row px-1 hover:bg-surface-sunken">✎</button>
            )}
            {managerError && <span className="text-state-stuck">{t('plan.manager.failed')}</span>}
          </div>
        )}
        {plan.auto && (() => {
          // 자동 진행(auto.until) — 켜져 있는 동안 어디까지 허락됐는지 한 줄로(N14c). 끝점을 누르면 그 줄로 간다.
          // 제목·이름은 남이 쓴 글이라 React 텍스트로만, 근거 글은 꼴 검사를 거치는 `CardMessageLink` 로만 그린다.
          const auto = plan.auto;
          const node = plan.doc.steps.find((s) => s.id === auto.until) ?? plan.doc.groups.find((g) => g.id === auto.until);
          const by = auto.by && Object.hasOwn(accounts, auto.by) ? accounts[auto.by] : undefined;
          return (
            <div data-testid="plan-auto" className="flex min-w-0 items-center gap-1 text-meta text-fg-muted">
              <span aria-hidden="true" className="shrink-0">⏩</span>
              <span className="shrink-0">{t('plan.auto.label')}</span>
              <button type="button" data-testid="plan-auto-until" onClick={() => goTo(auto.until)} title={node?.title}
                className="min-w-0 truncate rounded-row px-0.5 text-left text-fg hover:bg-surface-sunken">
                <span className="font-mono">{auto.until}</span>{node ? ` ${node.title}` : ''}
              </button>
              {by && <span className="shrink-0 whitespace-nowrap">· {t('plan.auto.by', { name: by.handle })}</span>}
              {auto.sourceMessageId && (
                <CardMessageLink messageId={auto.sourceMessageId} testId="plan-auto-source" className="shrink-0 underline decoration-dotted underline-offset-2">
                  {t('plan.auto.source')}
                </CardMessageLink>
              )}
            </div>
          );
        })()}
        <div data-testid="plan-chips" className="flex flex-wrap gap-1.5 py-1.5">
          {PLAN_CHIP_KINDS.flatMap((kind) => [
            <SummaryChip key={kind} kind={kind} n={lists[kind].length} visiting={cycle?.kind === kind ? cycle.index + 1 : null}
              onPress={() => pressChip(kind)} />,
          ])}
          {/* 여러 상태에 걸친 판정이라 상태 칩들 뒤에 둔다. 평소엔 없어야 할 상태라 0 이면 흐린 칩이 아니라 아예 없다. */}
          {attnIds.length > 0 && (
            <AttnChip n={attnIds.length} visiting={cycle?.kind === 'attn' ? cycle.index + 1 : null} onPress={pressAttn} />
          )}
          {human && readyIds.length >= 2 && (
            <button type="button" data-testid="plan-start-all" aria-expanded={startFor === 'all'} onClick={() => setStartFor(startFor === 'all' ? null : 'all')}
              className="inline-flex h-6 items-center rounded-full border border-state-active px-2.5 text-meta font-semibold text-state-active hover:bg-state-active-surface">
              {t('plan.start.all')}
            </button>
          )}
        </div>
        {layers.length > 0 && (
          <div data-testid="plan-flow" className="flex flex-wrap items-center gap-1 text-meta text-fg-muted">
            {flow.ids.map((id, i) => {
              const p = pillOf.get(id);
              const newLayer = i > 0 && !layers.some((l) => l.includes(id) && l.includes(flow.ids[i - 1]!));
              return (
                <span key={id} className="inline-flex items-center gap-1">
                  {i > 0 && <span aria-hidden="true" className="text-fg-subtle">{newLayer ? '⟶' : '·'}</span>}
                  {p && <PillChip pill={p} onPress={() => pressPill(p)} />}
                </span>
              );
            })}
            {flow.more > 0 && (
              <button type="button" data-testid="plan-flow-more" className="underline decoration-dotted hover:text-fg" onClick={() => setFlowAll(true)}>
                {t('plan.moreFlow', { n: flow.more })}
              </button>
            )}
          </div>
        )}
      </div>
      {/* 목록만 스크롤한다. 문서 순서대로 두되, 다 끝난 그룹은 기본으로 접는다(사람이 정한 것은 기억). */}
      <div ref={list} data-testid="plan-list" className="min-h-0 flex-1 overflow-y-auto px-2.5 pb-2 pt-1">
        {startFor === 'all' && <PlanStartBox plan={plan} stepIds={readyIds} bulk onClose={() => setStartFor(null)} onStarted={onStarted} />}
        {plan.flagged && <div className="py-1 text-meta text-state-stuck">{t('plan.flagged')}</div>}
        {plan.doc.groups.map((g) => (
          <GroupRow key={g.id} group={g} collapsed={isFolded(g)} actions={shared}
            onToggle={() => {
              const next = !isFolded(g);
              savePlanFold(plan.rootId, g.id, next);
              setFolds((c) => ({ ...c, [g.id]: next }));
            }} />
        ))}
        {loose.map((s) => <StepRow key={s.id} step={s} actions={shared} />)}
        {plan.doc.next && <div className="pt-1 text-meta"><span className="text-fg-subtle">{t('plan.next')} </span>{plan.doc.next}</div>}
        {plan.doc.blocked && (
          <button type="button" data-testid="plan-foot-blocked" disabled={lists.blocked.length === 0} onClick={() => pressChip('blocked')}
            className="block text-left text-meta text-state-stuck enabled:underline enabled:decoration-dotted">
            {t('plan.blocked')} {plan.doc.blocked}
          </button>
        )}
      </div>
    </>
  );
}

interface RowActions {
  plan: ThreadPlanView;
  me: string | null;
  flash: string | null;
  ask: (stepId: string) => void;
  whyOpen: Record<string, boolean>;
  /** 「손볼 곳」 꼬리표를 세울 단계. */
  attn: ReadonlySet<string>;
  goTo: (id: string, why?: boolean) => void;
  goToMessage: (id: string) => void;
  /** 이어진 스레드를 연다 — 메인에서 누르면 메인 패널, 새 창(계획 창 포함)에서 누르면 메인은 그대로 두고 그 창의 길로. */
  openLinked: (rootId: string, channelId: string) => void;
  toggleWhy: (id: string) => void;
  human: boolean;
  started: Record<string, { who: string; messageId: string | null }>;
  startFor: string | 'all' | null;
  setStartFor: (id: string | 'all' | null) => void;
  onStarted: (res: PlanStartDone) => void;
}

function GroupRow({ group, collapsed, onToggle, actions }: { group: PlanGroup; collapsed: boolean; onToggle: () => void; actions: RowActions }) {
  const t = useT();
  const { plan, me, flash, goTo } = actions;
  const d = plan.derived[group.id];
  const linked = plan.linked.find((l) => l.groupId === group.id);
  const steps = stepsOf(plan.doc, group);
  const f = groupFacts(plan, group, me);
  return (
    <div data-node={group.id} data-kind={f.kind} className={`rounded-row py-0.5 ${flash === group.id ? 'bg-accent-surface' : ''}`}>
      <div className="flex min-w-0 items-center gap-1.5 px-1.5 py-1">
        <button type="button" onClick={onToggle} aria-expanded={!collapsed} className="flex min-w-0 flex-1 items-center gap-2 text-left font-semibold">
          <PlanMark kind={f.kind} />
          <span className="truncate">{group.title}</span>
          {!group.linkedRootId && f.total > 0 && (
            <span data-testid="plan-group-count" className="shrink-0 text-meta font-normal text-fg-muted">
              {f.done}/{f.total}{f.active > 0 && ` ${t('plan.group.active', { n: f.active })}`}
            </span>
          )}
          {f.kind === 'blocked' && <BlockedTag />}
          {linked && !linked.hidden && linked.progress && (
            <span data-testid="plan-linked-count" className="shrink-0 text-meta font-normal text-fg-muted">
              {t('plan.chip', { done: linked.progress.done, total: linked.progress.total })}
            </span>
          )}
          {steps.length > 0 && <span aria-hidden="true" className="ml-auto shrink-0 font-normal text-fg-subtle">{collapsed ? '⌃' : '⌄'}</span>}
        </button>
      </div>
      {linked && (linked.hidden || !linked.channelId
        ? <div data-testid="plan-linked-hidden" className="ml-8 mr-1 rounded-row border border-dashed border-border px-2.5 py-1.5 text-meta text-fg-subtle">{t('plan.linkedHidden')}</div>
        : (
          <button type="button" data-testid="plan-open-linked" className="ml-8 mr-1 block rounded-row border border-border px-2.5 py-1.5 text-meta font-semibold text-link hover:bg-surface-sunken"
            onClick={() => actions.openLinked(linked.rootId, linked.channelId!)}>
            {t('plan.openLinked')}
          </button>
        ))}
      <Waiting ids={d?.waitingOn ?? []} fromGroupId={group.id} actions={actions} goTo={goTo} indent />
      {!collapsed && steps.map((s) => <StepRow key={s.id} step={s} actions={actions} indent />)}
    </div>
  );
}

function StepRow({ step, actions, indent = false }: { step: PlanStep; actions: RowActions; indent?: boolean }) {
  const t = useT();
  const { plan, me, flash, whyOpen, goTo, goToMessage, ask, toggleWhy, human, started, startFor, setStartFor, onStarted } = actions;
  const d = plan.derived[step.id];
  const kind = stepKind(plan, step, me);
  const parent = step.groupId ? plan.doc.groups.find((g) => g.id === step.groupId) : undefined;
  const hasDeps = (step.dependsOn?.length ?? 0) > 0 || (parent?.dependsOn?.length ?? 0) > 0;
  const waiters = kind === 'mine' ? stepWaiters(plan, step.id) : [];
  const assignee = stepAssignee(plan.doc, step);
  const accounts = useActiveStore((st) => st.accounts);
  const account = assignee ? accounts[assignee] : undefined;
  const open = !!whyOpen[step.id];
  const attnKey = `attn:${step.id}`;
  const attnOpen = !!whyOpen[attnKey];
  const locale = useLocale();
  // V7 — 서버가 준 「멈춤?」·「한도 대기」. 끝·막힘이 이긴다(둘 다 안 그린다). 한도 대기 시각 전에는 멈춤?을 숨기고 줄 제목에만 적는다
  // (대기 중의 진전 없음은 당연하다). 서버 멈춤이 있으면 같은 뜻인 「손볼 곳: 멈춤」 태그는 뺀다.
  const hold = kind === 'done' || kind === 'blocked' ? null : readPlanHold(plan.holds?.[step.id]);
  // 표시가 있는 줄만 1분마다 다시 그린다 — 안 그러면 풀리는 시각이 지나도 「…에 다시」가 그대로 남는다.
  useMinuteTick(hold !== null);
  const now = Date.now();
  const quota = hold?.quotaWait ?? null;
  const quotaAhead = quota !== null && Date.parse(quota.wakeAt) > now;
  const stalled = hold?.stall ?? null;
  const showStall = stalled !== null && !quotaAhead;
  const disposed = actions.attn.has(step.id) ? plan.undisposed?.[step.id] : undefined;
  const attn = stalled && disposed?.shape === 'idle' ? undefined : disposed;
  const targets = stepGoTargets(step);
  const startState = human ? stepStartState(plan, step, me, (id) => accounts[id]?.kind === 'human') : 'none';
  const note = started[step.id];

  const go = (target: (typeof targets)[number]) => {
    if (target.kind === 'pr') void getExternalOpener().open(prUrl(target));
    else goToMessage(target.id);
  };
  // 막힌 줄은 까닭을 펴고, 연결이 있는 줄은 그리로 간다(R14). 연결이 없으면 누르는 모양을 주지 않는다(X10).
  const press = kind === 'blocked' ? () => toggleWhy(step.id) : targets[0] ? () => go(targets[0]!) : null;
  const onRowClick = (e: ReactMouseEvent) => {
    if ((e.target as Element).closest('button,select,input,label,a')) return;
    press?.();
  };
  const label = (x: (typeof targets)[number]) => (x.kind === 'pr' ? t('plan.row.pr', { number: x.number }) : x.kind === 'card' ? t('plan.why.card') : t('plan.why.messageLink'));

  return (
    <div data-node={step.id} data-kind={kind}
      className={`rounded-row ${indent ? 'ml-5' : ''} ${flash === step.id ? 'ring-2 ring-accent' : ''} ${kind === 'blocked' ? 'bg-danger-surface' : ''}`}>
      <div data-testid="plan-row" role={press ? 'button' : undefined} tabIndex={press ? 0 : undefined} onClick={onRowClick}
        onKeyDown={(e) => { if (press && e.key === 'Enter' && e.target === e.currentTarget) press(); }}
        data-stall={showStall ? '' : undefined}
        title={stalled && quotaAhead ? t('plan.stall.hiddenByQuota', { n: stalled.idle }) : undefined}
        style={showStall ? STALL_BAND : undefined}
        className={`group flex items-start gap-2 rounded-row px-1.5 py-1 ${press ? 'cursor-pointer hover:bg-surface-sunken' : ''}`}>
        <PlanMark kind={kind} />
        <div className="min-w-0 flex-1">
          <div>{step.title}</div>
          {kind === 'blocked' && (
            <div data-testid="plan-row-reason" className="flex min-w-0 gap-x-1 text-meta text-state-stuck">
              <span className="shrink-0 font-semibold">{t('plan.row.blocked')}</span>
              {step.blockedReason && <span aria-hidden="true">·</span>}
              {/* 한 줄로 줄인다 — 전문은 「막힌 까닭」 상자에 있다. */}
              {step.blockedReason && <span className="min-w-0 flex-1 truncate">{step.blockedReason}</span>}
            </div>
          )}
          <RowParts parts={[
            kind === 'done' && <span className="font-semibold text-success">{t('plan.row.done')}</span>,
            kind === 'active' && <span className="font-semibold text-state-active">{t('plan.state.active')}</span>,
            // 한도 대기(시각 전) — 사람이 손댈 일이 아니라 시계를 기다린다: 진행과 같은 파랑, 실선.
            quota && quotaAhead && (
              <span data-testid="plan-quota" data-wait={quota.wait} className="inline-flex items-center gap-x-0.5 whitespace-nowrap rounded-row border border-state-active bg-state-active-surface px-1 font-semibold text-state-active">
                <ClockIcon />{t(QUOTA_LABEL[quota.wait])}
              </span>
            ),
            quota && quotaAhead && <span data-testid="plan-quota-at" className="text-state-active">{t('plan.quota.at', { at: stallClockLabel(Date.parse(quota.wakeAt), now, locale) })}</span>,
            // 멈춤? — 서버가 잰 추정이라 점선·물음표다(판정인 손볼 곳·막힘은 실선).
            showStall && stalled && (
              <span data-testid="plan-stall" className="inline-flex items-center gap-x-0.5 whitespace-nowrap rounded-row border border-dashed border-warning px-1 font-semibold text-warning">
                <PauseIcon />{t('plan.stall.tag')}
              </span>
            ),
            showStall && stalled && (
              <span data-testid="plan-stall-detail" className="inline-flex flex-wrap gap-x-1 text-warning">
                <span>{t('plan.stall.idle', { n: stalled.idle })}</span>
                <span aria-hidden="true">·</span>
                <span>{t('plan.stall.since', { at: stallClockLabel(Date.parse(stalled.since), now, locale) })}</span>
              </span>
            ),
            showStall && stalled?.cardId && (
              <CardMessageLink messageId={stalled.cardId} testId="plan-stall-card" className="underline decoration-dotted underline-offset-2">{t('plan.stall.card')}</CardMessageLink>
            ),
            // 시각이 지난 한도 대기 — 흐린 점선으로 내려앉는다(서버가 예약을 거두면 사라진다).
            quota && !quotaAhead && (
              <span data-testid="plan-quota-past" className="inline-flex items-center gap-x-0.5 whitespace-nowrap rounded-row border border-dotted border-state-waiting px-1 text-fg-muted">
                <ClockIcon />{t(quota.wait === 'rate_limit' ? 'plan.quota.pastRetry' : 'plan.quota.past', { at: stallClockLabel(Date.parse(quota.wakeAt), now, locale) })}
              </span>
            ),
            // 판정이라 실선이다. 경고색 하나만 쓴다 — 단계 상태색(진행 파랑·막힘 빨강)은 그대로 둔다.
            attn && (
              <button type="button" data-testid="plan-attn-toggle" data-shape={attn.shape} aria-expanded={attnOpen} onClick={() => toggleWhy(attnKey)}
                className={`whitespace-nowrap rounded-row border border-warning-border px-1 font-semibold text-warning hover:brightness-95 ${attnOpen ? 'bg-warning-surface' : ''}`}>
                {t(`plan.dispose.tag.${attn.shape}`)} {attnOpen ? '⌃' : '›'}
              </button>
            ),
            attn && <span data-testid="plan-attn-since" className="text-warning">{t('plan.dispose.since', { ago: quietSpanLabel(Date.parse(attn.since), Date.now(), locale) })}</span>,
            kind === 'mine' && <span className="font-semibold text-accent-text">{t('plan.row.mine')}</span>,
            kind === 'ready' && <span data-testid="plan-ready">{hasDeps ? t('plan.readyAfter') : t('plan.ready')}</span>,
            kind !== 'mine' && account && <Assignee account={account} me={me} />,
            waiters.length > 0 && (
              <button type="button" data-testid="plan-waiters" className="text-state-stuck underline decoration-dotted" onClick={() => goTo(waiters[0]!, true)}>
                {t('plan.row.waiters', { count: waiters.length })}
              </button>
            ),
            note && (
              <span data-testid="plan-started-note" className="inline-flex gap-x-1">
                {t('plan.start.justStarted', { who: note.who })}
                {note.messageId && (
                  <button type="button" data-testid="plan-started-link" className="text-link underline decoration-dotted" onClick={() => goToMessage(note.messageId!)}>
                    {t('plan.start.postLink')}
                  </button>
                )}
              </span>
            ),
            kind !== 'blocked' && targets.map((x, i) => (i < 2 && (
              <button key={i} type="button" data-testid={`plan-row-go-${x.kind}`} className="text-link underline decoration-dotted" onClick={() => go(x)}>
                {label(x)}{i === 1 && targets.length > 2 ? ` ${t('plan.row.more', { n: targets.length - 2 })}` : ''}
              </button>
            ))),
            kind === 'mine' && !targets.length && <span data-testid="plan-row-nolink" className="text-fg-subtle">{t('plan.row.noLink')}</span>,
            kind === 'blocked' && (
              <button type="button" data-testid="plan-why-toggle" aria-expanded={open} className="text-state-stuck underline decoration-dotted" onClick={() => toggleWhy(step.id)}>
                {open ? t('plan.why.collapse') : t('plan.why.toggle')}
              </button>
            ),
          ].flat()} />
          <Waiting ids={d?.waitingOn ?? []} fromGroupId={step.groupId ?? null} actions={actions} goTo={goTo} />
        </div>
        {startState !== 'none' && (
          <button type="button" data-testid="plan-start" disabled={startState === 'other_human'} title={startState === 'other_human' ? t('plan.start.otherHuman') : undefined}
            aria-expanded={startFor === step.id} onClick={() => setStartFor(startFor === step.id ? null : step.id)}
            className="shrink-0 self-center rounded-full border border-state-active px-2 text-meta font-semibold text-state-active enabled:hover:bg-state-active-surface disabled:border-border disabled:text-fg-subtle">
            {t('plan.start.button')}
          </button>
        )}
        {press && kind !== 'blocked' && <span aria-hidden="true" className="invisible shrink-0 self-center text-fg-subtle group-hover:visible">›</span>}
        {/* 40줄 판에 늘 서 있으면 시끄럽다 — 마우스를 올렸을 때와 키보드 포커스일 때만 보인다. 자리는 늘 차지해 줄이 밀리지 않는다. */}
        <button type="button" data-testid={`plan-ask-${step.id}`} title={t('plan.ask.button')} aria-label={t('plan.ask.button')}
          onClick={() => ask(step.id)}
          className="flex h-6 w-7 shrink-0 items-center justify-center self-center rounded-row border border-border bg-surface-raised text-meta opacity-0 hover:bg-surface-hover focus-visible:opacity-100 group-hover:opacity-100">
          💬
        </button>
      </div>
      {startFor === step.id && <PlanStartBox plan={plan} stepIds={[step.id]} onClose={() => setStartFor(null)} onStarted={onStarted} />}
      {kind === 'blocked' && open && <WhyBox step={step} actions={actions} />}
      {attn && attnOpen && <AttnBox mark={attn} managerId={plan.doc.managerId ?? null} />}
    </div>
  );
}

/** 「막힌 까닭」 상자(V3) — 사유 전문, 앞 단계, 연결. 하나도 없으면 「연결된 것 없음」. */
function WhyBox({ step, actions }: { step: PlanStep; actions: RowActions }) {
  const t = useT();
  const { plan, me, goTo, goToMessage } = actions;
  const why = stepWhy(plan, step, me);
  const row = (key: string, label: string, body: ReactNode) => (
    <div key={key} className="flex min-h-7 items-center gap-1.5 py-0.5">
      <span className="w-14 shrink-0 text-fg-muted">{label}</span>
      {body}
    </div>
  );
  return (
    <div data-testid="plan-why" className="mb-1 ml-8 mr-1.5 rounded-r-row border-l-2 border-state-stuck bg-surface-raised px-2.5 py-1.5 text-meta">
      <div className="font-semibold text-state-stuck">{t('plan.why.title')}</div>
      {why.reason && <div data-testid="plan-why-reason" className="whitespace-pre-wrap break-words">{why.reason}</div>}
      {why.deps.map((dep) => row(dep.id, t('plan.why.dep'), (
        <button type="button" data-testid="plan-why-dep" className="min-w-0 truncate text-left underline decoration-dotted" onClick={() => goTo(dep.id)}>
          {dep.group ? `${dep.group} · ` : ''}{dep.title} ›
        </button>
      )))}
      {why.links.map((l) => {
        if (l.kind === 'pr') {
          return row(`pr:${l.repo}#${l.number}`, t('plan.why.pr'), (
            <button type="button" data-testid="plan-why-pr" className="text-link underline decoration-dotted"
              onClick={() => { void getExternalOpener().open(prUrl(l)); }}>{t('plan.row.pr', { number: l.number })}</button>
          ));
        }
        if (l.kind === 'workitem') return row(`w:${l.id}`, t('plan.why.workitem'), <span className="text-fg-subtle">{l.id}</span>);
        return row(`${l.kind}:${l.id}`, l.kind === 'card' ? t('plan.why.card') : t('plan.why.messageLink'), (
          <button type="button" data-testid="plan-why-goto" className="text-link underline decoration-dotted" onClick={() => goToMessage(l.id)}>{t('plan.why.goto')}</button>
        ));
      })}
      {why.deps.length === 0 && why.links.length === 0 && <div data-testid="plan-why-none" className="text-fg-subtle">{t('plan.why.none')}</div>}
    </div>
  );
}

/** 한도 대기 갈래마다의 이름표. */
const QUOTA_LABEL = {
  key_cap: 'plan.quota.key_cap', quota: 'plan.quota.quota', rate_limit: 'plan.quota.rate_limit',
} as const;

/** 판이 그대로여도 「손볼 곳」 표시를 다시 받는 간격. */
const ATTN_REFRESH_MS = 5 * 60_000;

const ATTN_SIGNALS = ['delegation', 'turn', 'card', 'watch', 'dep'] as const;

/**
 * 「손볼 곳」 상자 — 서버 판정 그대로: 무슨 꼴인가, 그 단계에 무엇이 걸려 있었나(✓/–), 관리자를 언제 불렀나, 어떻게 고치나.
 * 근거는 있음/없음만 그린다(있는 것은 한 줄씩, 없는 것은 한 줄로 묶는다) — 링크·이름을 붙이지 않는다(서버도 무엇인지는 싣지 않는다). 깨움 줄은 서버가 부른 때를 줬고
 * 관리자가 이 커뮤니티의 에이전트일 때만 선다.
 */
function AttnBox({ mark, managerId }: { mark: ThreadPlanUndisposed; managerId: string | null }) {
  const t = useT();
  const locale = useLocale();
  const manager = useActiveStore((s) => (managerId && Object.hasOwn(s.accounts, managerId) ? s.accounts[managerId] : undefined));
  const now = Date.now();
  const woken = mark.wokenAt ? Date.parse(mark.wokenAt) : NaN;
  const review = mark.reviewAt ? Date.parse(mark.reviewAt) : NaN;
  const signals = mark.signals;
  const known = signals ? ATTN_SIGNALS.filter((k) => typeof signals[k] === 'boolean') : [];
  const on = known.filter((k) => signals?.[k] === true);
  const off = known.filter((k) => signals?.[k] === false);
  return (
    <div data-testid="plan-attn" className="mb-1 ml-8 mr-1.5 rounded-row border border-warning-border bg-surface-raised px-2.5 py-1.5 break-keep text-meta">
      <div data-testid="plan-attn-title" className="font-semibold text-warning">
        {mark.shape === 'review_due' && Number.isFinite(review)
          ? t('plan.dispose.title.review_due.at', { at: stallClockLabel(review, now, locale) })
          : t(`plan.dispose.title.${mark.shape}`)}
      </div>
      <ul className="pl-1 text-fg-muted">
        {on.map((k) => (
          <li key={k} data-testid="plan-attn-signal" data-signal={k}>
            <span aria-hidden="true">✓</span>{' '}{t('plan.dispose.sig.on', { what: t(`plan.dispose.sig.${k}`) })}
          </li>
        ))}
        {off.length > 0 && (
          <li data-testid="plan-attn-none" data-signals={off.join(' ')}>
            <span aria-hidden="true" className="text-fg-subtle">–</span>{' '}{t('plan.dispose.sig.none')}
            {off.map((k, i) => (
              <Fragment key={k}>{' '}<span className="whitespace-nowrap">{i > 0 ? '· ' : ''}{t(`plan.dispose.sig.short.${k}`)}</span></Fragment>
            ))}
          </li>
        )}
        {Number.isFinite(woken) && manager?.kind === 'agent' && (
          <li data-testid="plan-attn-woke">{t('plan.dispose.woke', { at: stallClockLabel(woken, now, locale), who: `@${manager.handle}` })}</li>
        )}
      </ul>
      <div data-testid="plan-attn-fix" className="text-fg">{t(`plan.dispose.fix.${mark.shape}`)}</div>
      <div className="text-fg-subtle">{t('plan.dispose.judged', { since: stallClockLabel(Date.parse(mark.since), now, locale) })}</div>
    </div>
  );
}

/** 맨 위 「손볼 곳 n」 칩 — 실선 테두리에 경고 면(판정). 누르면 그 단계들을 문서 순서로 돌아가며 간다. */
function AttnChip({ n, visiting, onPress }: { n: number; visiting: number | null; onPress: () => void }) {
  const t = useT();
  return (
    <button type="button" data-testid="plan-chip-attn" title={t('plan.dispose.chipTitle')} onClick={onPress}
      className="inline-flex h-6 items-center gap-1 whitespace-nowrap rounded-full border border-warning-border bg-warning-surface pl-1 pr-2.5 text-meta font-semibold text-warning hover:brightness-95">
      <svg aria-hidden="true" viewBox="0 0 18 18" width={14} height={14} className="shrink-0">
        <circle cx="9" cy="9" r="7.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
        <path d="M9 4.6v5.4" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
        <circle cx="9" cy="13" r="1.1" fill="currentColor" />
      </svg>
      {t('plan.sum.attn', { n })}
      {visiting !== null && <span data-testid="plan-chip-attn-cycle" className="font-normal"> · {t('plan.sum.cycle', { i: visiting, n })}</span>}
    </button>
  );
}

/** 「⏳ 앞: X ›」(D6) — 누르면 그 노드로 옮긴다. 그룹을 넘으면 「그룹 · 단계」로 쓴다. 앞이 다른 스레드에 이어진 그룹이면 그 스레드를 연다. */
function Waiting({ ids, fromGroupId, actions, goTo, indent = false }: {
  ids: string[]; fromGroupId: string | null; actions: RowActions; goTo: (id: string) => void; indent?: boolean;
}) {
  const t = useT();
  const { plan } = actions;
  if (!ids.length) return null;
  const press = (id: string) => {
    const linked = plan.linked.find((l) => l.groupId === id);
    if (linked && linked.channelId && !linked.hidden) {
      actions.openLinked(linked.rootId, linked.channelId);
      return;
    }
    goTo(id);
  };
  return (
    <div data-testid="plan-waiting" className={`text-meta text-fg-muted ${indent ? 'pl-8 pb-0.5' : ''}`}>
      ⏳ {t('plan.waitingOn')}{' '}
      {ids.map((id, i) => {
        const g = crossGroupTitle(plan.doc, id, fromGroupId);
        const hidden = plan.linked.some((l) => l.groupId === id && l.hidden);
        return (
          <span key={id}>
            {i > 0 && ', '}
            <button type="button" disabled={hidden} className="enabled:underline enabled:decoration-dotted enabled:hover:text-fg" onClick={() => press(id)}>
              {g ? `${g} · ` : ''}{planTitleOf(plan.doc, id)}{hidden ? '' : ' ›'}
            </button>
          </span>
        );
      })}
    </div>
  );
}

/**
 * 둘째 줄의 조각들. 구분점은 **조각 사이에만** 두고 **앞 조각 끝에** 붙인다 — 좁은 폭에서 줄이 바뀌어도 새 줄이
 * 「· @builder」처럼 구분점으로 시작하지 않게(까닭 상자 신호 줄과 같은 규칙). 링크 밑줄에도 섞이지 않는다.
 */
/** 「멈춤?」 줄의 왼쪽 점선 띠(3px) — 색을 못 가려도 보이는 무늬다. 장식이라 글은 태그가 읽는다. */
const STALL_BAND = {
  backgroundImage: 'repeating-linear-gradient(180deg, var(--color-warning) 0 4px, transparent 4px 7px)',
  backgroundSize: '3px 100%', backgroundRepeat: 'no-repeat', backgroundPosition: 'left top',
} as const;

function PauseIcon() {
  return (
    <svg aria-hidden="true" viewBox="0 0 12 12" className="h-3 w-3 shrink-0">
      <rect x="2.5" y="2" width="2.4" height="8" rx="1" fill="currentColor" />
      <rect x="7.1" y="2" width="2.4" height="8" rx="1" fill="currentColor" />
    </svg>
  );
}

function ClockIcon() {
  return (
    <svg aria-hidden="true" viewBox="0 0 12 12" className="h-3 w-3 shrink-0">
      <circle cx="6" cy="6" r="4.8" fill="none" stroke="currentColor" strokeWidth="1.4" />
      <path d="M6 3.4V6l1.9 1.2" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
    </svg>
  );
}

function RowParts({ parts }: { parts: ReactNode[] }) {
  const shown = parts.filter(Boolean);
  if (!shown.length) return null;
  return (
    <div data-testid="plan-row-sub" className="flex flex-wrap items-center gap-x-1 text-meta text-fg-muted">
      {shown.map((part, i) => (
        <span key={i} data-testid="plan-row-part" className="inline-flex min-w-0 items-center gap-x-1">
          {part}
          {i < shown.length - 1 && <span aria-hidden="true" className="shrink-0">·</span>}
        </span>
      ))}
    </div>
  );
}

/**
 * 담당(P6, security 낮음) — 계정 id 로만 오므로 화면이 이름을 푼다. **이 커뮤니티에 있는 계정일 때만** 그린다:
 * 없는 계정·지워진 계정이면 부르는 쪽이 조각을 만들지 않는다(지어낸 이름을 보이지 않는다). 사람이고 내가 아니면 「사람」 꼬리표를 단다.
 */
function Assignee({ account, me }: { account: { id: string; handle: string; kind: string }; me: string | null }) {
  const t = useT();
  return (
    <span data-testid="plan-assignee" className="truncate text-fg-agent">
      {account.kind === 'human' && account.id !== me && <span data-testid="plan-person" className="mr-1 rounded-row border border-border px-1 text-fg-muted">{t('plan.row.person')}</span>}
      @{account.handle}
    </span>
  );
}

/** 빨강만으로 말하지 않는다 — 표지가 이미 읽히므로 화면 낭독기에는 겹쳐 읽히지 않게 한다. */
function BlockedTag() {
  const t = useT();
  return <span aria-hidden="true" className="shrink-0 rounded-row border border-state-stuck px-1 text-meta font-normal text-state-stuck">{t('plan.row.blocked')}</span>;
}

const CHIP_KEY = {
  done: 'plan.sum.done', active: 'plan.sum.active', blocked: 'plan.sum.blocked', mine: 'plan.sum.mine', ready: 'plan.sum.ready', waiting: 'plan.sum.waiting',
} as const satisfies Record<PlanChipKind, string>;
const CHIP_TONE: Record<PlanChipKind, string> = {
  done: 'bg-success-surface text-success',
  active: 'bg-state-active-surface text-state-active',
  blocked: 'bg-danger-surface text-state-stuck',
  mine: 'bg-accent-surface text-accent-text',
  ready: 'border border-border text-fg-muted font-medium',
  waiting: 'border border-dashed border-border text-fg-subtle font-medium',
};

/** 맨 위 상태 칩(V1·V3) — 누르면 그 상태 단계들을 문서 순서로 돌아가며 간다. 0 이면 흐리고 누를 수 없다. */
function SummaryChip({ kind, n, visiting, onPress }: { kind: PlanChipKind; n: number; visiting: number | null; onPress: () => void }) {
  const t = useT();
  return (
    <button type="button" data-testid={`plan-chip-${kind}`} disabled={n === 0} onClick={onPress}
      className={`inline-flex h-6 items-center gap-1 rounded-full pl-1 pr-2.5 text-meta font-semibold enabled:hover:brightness-95 disabled:opacity-45 ${CHIP_TONE[kind]}`}>
      <PlanMark kind={kind} size={14} />
      {t(CHIP_KEY[kind], { n })}
      {visiting !== null && n > 0 && <span data-testid={`plan-chip-${kind}-cycle`} className="font-normal"> · {t('plan.sum.cycle', { i: visiting, n })}</span>}
    </button>
  );
}

const PILL_TONE: Record<PlanPill['key'], string> = {
  blocked: 'bg-danger-surface text-state-stuck',
  mine: 'bg-accent-surface text-accent-text font-semibold',
  active: 'bg-state-active-surface text-state-active font-medium',
  count: 'border border-dashed border-border text-fg-muted',
  waiting: 'border border-dashed border-border text-fg-muted',
  waitingCount: 'border border-dashed border-border text-fg-muted',
  done: 'border border-border text-fg-muted',
  plain: 'text-fg-muted',
};

/** 흐름의 그룹 알약 — 누르면 그 그룹으로 간다. 막힌 그룹이면 첫 막힌 단계의 「막힌 까닭」까지 편다. */
function PillChip({ pill, onPress }: { pill: PlanPill; onPress: () => void }) {
  const t = useT();
  const { title, done, total, n } = pill;
  const label = pill.key === 'done' ? t('plan.pill.done', { title })
    : pill.key === 'blocked' ? t('plan.pill.blocked', { title, done, total })
      : pill.key === 'mine' ? t('plan.pill.mine', { title, n })
        : pill.key === 'active' ? t('plan.pill.active', { title, n, done, total })
          : pill.key === 'waitingCount' ? t('plan.pill.waitingCount', { title, done, total })
            : pill.key === 'waiting' ? t('plan.pill.waiting', { title })
              : pill.key === 'count' ? t('plan.pill.count', { title, done, total })
                : title;
  return (
    <button type="button" data-testid="plan-pill" data-key={pill.key} onClick={onPress}
      className={`max-w-[12rem] truncate rounded-full px-2 text-meta hover:brightness-95 ${PILL_TONE[pill.key]}`}>
      {label}{pill.key === 'blocked' ? ' ›' : ''}
    </button>
  );
}

/** 키는 글자 그대로 적는다 — 「사전에 안 쓰는 키」 시험이 글자로 찾는다. */
export const MARK_LABEL = {
  blocked: 'plan.state.blocked', active: 'plan.state.active', done: 'plan.state.done', waiting: 'plan.state.waiting',
  ready: 'plan.state.ready', hidden: 'plan.state.hidden', mine: 'plan.row.mine',
} as const satisfies Record<PlanRowKind, string>;

const MARK_FILL: Partial<Record<PlanRowKind, string>> = {
  done: 'fill-success', active: 'fill-state-active', blocked: 'fill-state-stuck', mine: 'fill-accent',
};

/**
 * 상태 표지(V1·V2) — 채운 원 18px + 흰 기호: 끝 ✓ · 진행 ▶ · 막힘 ! · 내 차례 사람. 빈 원: 시작 가능 ▷ · 대기 점선 · 볼 수 없음 성긴 점선.
 * 채운 것과 빈 것이 크기·면만으로 두 무리로 갈리고, 기호로 다시 갈린다. 낭독기는 글자로 읽는다.
 */
export function PlanMark({ kind, size = 18 }: { kind: PlanRowKind; size?: number }) {
  const t = useT();
  const fill = MARK_FILL[kind];
  return (
    <svg data-testid="plan-mark" data-kind={kind} role="img" aria-label={t(MARK_LABEL[kind])} viewBox="0 0 18 18" width={size} height={size} className="shrink-0">
      {fill && <circle cx="9" cy="9" r="9" className={fill} />}
      {kind === 'done' && <path d="M5 9.3 8 12.2 13 6.5" fill="none" stroke="white" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />}
      {kind === 'active' && <path d="M7 5.2v7.6L13 9z" fill="white" />}
      {kind === 'blocked' && <><path d="M9 4.5v5.6" stroke="white" strokeWidth="2.2" strokeLinecap="round" /><circle cx="9" cy="13.2" r="1.3" fill="white" /></>}
      {kind === 'mine' && <><circle cx="9" cy="6.6" r="2.6" fill="white" /><path d="M4.4 14.2a4.6 4.6 0 0 1 9.2 0z" fill="white" /></>}
      {kind === 'ready' && <><circle cx="9" cy="9" r="8" fill="none" className="stroke-state-waiting" strokeWidth="1.6" /><path d="M7.4 5.8v6.4L12.4 9z" className="fill-fg-muted" /></>}
      {kind === 'waiting' && <circle cx="9" cy="9" r="8" fill="none" className="stroke-state-waiting" strokeWidth="1.6" strokeDasharray="2.6 2.4" />}
      {kind === 'hidden' && <circle cx="9" cy="9" r="8" fill="none" className="stroke-fg-subtle" strokeWidth="1.4" strokeDasharray="1.2 4" />}
    </svg>
  );
}

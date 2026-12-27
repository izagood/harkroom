import { useState, type ReactNode } from 'react';
import { useActiveStore } from '../state/communities';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';
import { durationLabel } from '../lib/time';
import {
  COST_ROOTS_SHOWN, WORK_TREE_MAX, isClosedState, sharePct, tokenLabel,
  type CostModel, type CostNode, type CostRoot, type WorkCost,
} from '../lib/workCost';

/**
 * 「작업별 비용」 칸(V9b) — 작업 서랍 맨 아래에 선다.
 *
 * 접으면 스레드 합계 한 줄, 펼치면 뿌리 작업 → 나눠 준 작업의 나무와 몫 막대, 작업을 누르면 토큰 내역이다.
 * 대표 숫자는 환산 토큰이고 금액이 아니다. 값이 없는 작업은 0 이 아니라 점선 칸으로 「기록 없음」이라 적는다.
 * 무엇을 그릴지는 `lib/workCost` 가 고른다 — 여기는 그리기만 한다.
 *
 * 뜻을 색만으로 가르지 않는다: 상태는 기호와 글자로, 값 없음은 점선으로 말한다. 막대는 한 색이다.
 */
const STATE_LABEL: Record<string, MessageKey> = {
  open: 'thread.cost.state.open',
  running: 'thread.cost.state.running',
  waiting: 'thread.cost.state.waiting',
  done: 'thread.cost.state.done',
  failed: 'thread.cost.state.failed',
  canceled: 'thread.cost.state.canceled',
};

const HOUR_MS = 3_600_000;

export function WorkCostSection({ model, unreadable, onOpenMessage }: {
  /** 읽은 비용 나무. 아직 못 읽었으면 `null`. */
  model: CostModel | null;
  /** 읽지 못했다 — 한 줄로 말한다. */
  unreadable: boolean;
  onOpenMessage: (messageId: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const [open, setOpen] = useState(false);
  const [allRoots, setAllRoots] = useState(false);
  /** 사람이 여닫은 뿌리. 손대지 않은 뿌리는 맨 위 하나만 펼쳐 둔다. */
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [selected, setSelected] = useState<string | null>(null);

  if (model === null) {
    return unreadable ? (
      <p data-testid="work-cost-unreadable" className="mx-3 mt-2 rounded-row border border-dashed border-border px-2 py-1 text-fg-muted">
        {t('thread.cost.unreadable')}
      </p>
    ) : null;
  }
  if (model.roots.length === 0) return null;

  const name = (id: string | null): string => (id === null ? t('common.someone') : accounts[id]?.handle ?? '…');
  // 한 시간 안쪽은 분까지만, 넘으면 「3시간 29분」처럼 한 단 더 적는다.
  const time = (ms: number): string => durationLabel(ms, locale, ms < HOUR_MS ? 'coarse' : 'fine');
  const threadTotal = model.total?.weighted ?? 0;
  const roots = allRoots ? model.roots : model.roots.slice(0, COST_ROOTS_SHOWN);
  const hidden = model.roots.length - roots.length;

  /** 값 칸 — 있으면 수(도는 중이면 「지금까지」), 없으면 점선 칸. */
  const value = (cost: WorkCost | null, state: string) => (cost
    ? (
      <span data-testid="work-cost-value" className="shrink-0 whitespace-nowrap font-semibold tabular-nums text-fg">
        {state === 'running' ? t('thread.cost.soFar', { value: tokenLabel(cost.weighted, locale) }) : tokenLabel(cost.weighted, locale)}
      </span>
    ) : (
      <span data-testid="work-cost-none" className="shrink-0 whitespace-nowrap rounded-row border border-dashed border-fg-subtle px-1.5 text-fg-muted">
        {t(isClosedState(state) ? 'thread.cost.none' : 'thread.cost.noneYet')}
      </span>
    ));

  const bar = (cost: WorkCost | null) => (cost ? (
    <span aria-hidden="true" className="mt-1 block h-1.5 overflow-hidden rounded-full bg-border">
      <span data-testid="work-cost-bar" className="block h-full rounded-full bg-state-active" style={{ width: `${sharePct(cost.weighted, threadTotal)}%` }} />
    </span>
  ) : (
    <span aria-hidden="true" data-testid="work-cost-bar-none" className="mt-1 block h-1.5 rounded-full border border-dashed border-fg-subtle" />
  ));

  const detail = (key: string, node: CostNode, cost: WorkCost, depth: number) => (
    <div
      key={`${key}:detail`}
      data-testid="work-cost-detail"
      className="mb-1.5 mr-3 mt-0.5 rounded-row border border-border bg-surface-sunken px-2 py-1.5"
      style={{ marginLeft: 12 + depth * 14 }}
    >
      <table className="w-full tabular-nums">
        <tbody>
          <tr><td>{t('thread.cost.output')}</td><td className="text-right">{tokenLabel(cost.output, locale)}</td></tr>
          <tr><td>{t('thread.cost.input')}</td><td className="text-right">{tokenLabel(cost.input, locale)}</td></tr>
          <tr><td>{t('thread.cost.cacheWrite')}</td><td className="text-right">{tokenLabel(cost.cacheWrite, locale)}</td></tr>
          <tr><td>{t('thread.cost.cacheRead')}</td><td className="text-right">{tokenLabel(cost.cacheRead, locale)}</td></tr>
          <tr className="font-semibold">
            <td className="border-t border-border pt-0.5">{t('thread.cost.weighted')}</td>
            <td className="border-t border-border pt-0.5 text-right">{tokenLabel(cost.weighted, locale)}</td>
          </tr>
        </tbody>
      </table>
      <p className="mt-1 text-fg-muted">{t('thread.cost.formula')}</p>
      {node.sourceMessageId !== null && (
        <button
          type="button"
          data-testid="work-cost-source"
          onClick={() => onOpenMessage(node.sourceMessageId!)}
          className="mt-1 text-link hover:underline"
        >
          {t('thread.cost.goSource')}
        </button>
      )}
    </div>
  );

  /** 줄 하나. 누르면 내역이 열린다(값이 있을 때만 — 없으면 열 것이 없다). */
  const row = (key: string, node: CostNode, depth: number, opts: { selfOnly?: boolean } = {}) => {
    const { cost } = node;
    const isOpen = selected === key && cost !== null;
    const stateKey = STATE_LABEL[node.state];
    const left = opts.selfOnly
      ? name(node.assigneeId)
      : [stateKey ? t(stateKey) : null, name(node.assigneeId)].filter(Boolean).join(' · ');
    const right = cost
      ? t('thread.cost.turnsTime', { turns: cost.turns, time: time(cost.durationMs) })
      : t(isClosedState(node.state) ? 'thread.cost.noneHint' : 'thread.cost.noneYetHint');
    const body = (
      <>
        {depth > 0 && (
          <span aria-hidden="true" className="absolute top-0 h-3.5 w-1.5 border-b border-l border-border-strong" style={{ left: 2 + depth * 14 }} />
        )}
        <span className="flex items-baseline gap-2">
          <span className="min-w-0 flex-1 truncate text-fg" title={opts.selfOnly ? undefined : node.title || undefined}>
            {opts.selfOnly ? t('thread.cost.selfOnly') : node.title || name(node.assigneeId)}
          </span>
          {value(cost, node.state)}
        </span>
        <span className="flex gap-2 text-fg-muted">
          <span className="min-w-0 truncate">{left}</span>
          <span className="ml-auto shrink-0 whitespace-nowrap tabular-nums">{right}</span>
        </span>
        {bar(cost)}
      </>
    );
    const cls = `relative block w-full py-1 pr-3 text-left ${isOpen ? 'bg-surface-sunken' : ''}`;
    const style = { paddingLeft: 12 + depth * 14 };
    return [
      cost ? (
        <button
          key={key}
          type="button"
          data-testid="work-cost-row"
          data-depth={depth}
          aria-expanded={isOpen}
          onClick={() => setSelected(isOpen ? null : key)}
          className={`${cls} hover:bg-surface-sunken`}
          style={style}
        >
          {body}
        </button>
      ) : (
        <div key={key} data-testid="work-cost-row" data-depth={depth} className={cls} style={style}>{body}</div>
      ),
      isOpen && cost ? detail(key, node, cost, depth) : null,
    ];
  };

  const subtree = (node: CostNode, depth: number): ReactNode =>
    node.children.map((c) => [row(c.id, c, depth), subtree(c, depth + 1)]);

  const rootRow = (root: CostRoot, index: number) => {
    const branch = root.children.length > 0;
    // 나눠 준 일이 없는 뿌리는 보통 줄이다 — 나무 합이 곧 그 작업의 값이다.
    if (!branch) return row(root.id, root, 0);
    const isOpen = expanded[root.id] ?? index === 0;
    const stateKey = STATE_LABEL[root.state];
    // 상태와 「N개 중 M개 합」은 줄이지 않는다 — 좁으면 이름만 줄인다(합이 일부라는 표시가 잘리면 안 된다).
    const partOf = root.recorded < root.total ? t('thread.cost.partOf', { total: root.total, recorded: root.recorded }) : null;
    return [
      <button
        key={root.id}
        type="button"
        data-testid="work-cost-root"
        aria-expanded={isOpen}
        onClick={() => setExpanded((e) => ({ ...e, [root.id]: !isOpen }))}
        className="relative block w-full py-1 pl-3 pr-3 text-left hover:bg-surface-sunken"
      >
        <span className="flex items-baseline gap-2">
          <span aria-hidden="true" className="shrink-0 text-fg-subtle">{isOpen ? '▾' : '▸'}</span>
          <span className="min-w-0 flex-1 truncate font-semibold text-fg" title={root.title || undefined}>{root.title || name(root.assigneeId)}</span>
          {value(root.treeCost, root.state)}
        </span>
        <span className="flex gap-2 text-fg-muted">
          <span data-testid="work-cost-root-meta" className="flex min-w-0 gap-1">
            {stateKey && <span className="shrink-0 whitespace-nowrap">{t(stateKey)} ·</span>}
            <span className="min-w-0 truncate">{name(root.assigneeId)}</span>
            {partOf && <span data-testid="work-cost-part-of" className="shrink-0 whitespace-nowrap">· {partOf}</span>}
          </span>
          {root.treeCost && (
            <span className="ml-auto shrink-0 whitespace-nowrap tabular-nums">
              {t('thread.cost.turnsTime', { turns: root.treeCost.turns, time: time(root.treeCost.durationMs) })}
            </span>
          )}
        </span>
        {bar(root.treeCost)}
      </button>,
      isOpen && [row(`${root.id}:self`, root, 1, { selfOnly: true }), subtree(root, 1)],
    ];
  };

  return (
    <section data-testid="work-cost" className="mt-2 border-t border-border">
      <button
        type="button"
        data-testid="work-cost-toggle"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        className="block w-full px-3 pb-1.5 pt-2 text-left hover:bg-surface-sunken"
      >
        <span className="flex items-baseline gap-1.5">
          <span className="font-semibold text-fg">{t('thread.cost.title')}</span>
          <span aria-hidden="true" className="text-fg-subtle">{open ? '▾' : '▸'}</span>
          {model.partial && (
            <span
              data-testid="work-cost-partial"
              title={t('thread.cost.partialHint', { max: WORK_TREE_MAX })}
              className="ml-auto rounded-row border border-dashed border-fg-subtle px-1.5 text-fg-muted"
            >
              {t('thread.cost.partial')}
            </span>
          )}
          {model.total ? (
            <span data-testid="work-cost-total" className={`${model.partial ? '' : 'ml-auto '}text-body font-semibold tabular-nums text-fg`}>
              {tokenLabel(model.total.weighted, locale)}
            </span>
          ) : (
            <span data-testid="work-cost-total-none" className={`${model.partial ? '' : 'ml-auto '}rounded-row border border-dashed border-fg-subtle px-1.5 text-fg-muted`}>
              {t(model.roots.every((r) => isClosedState(r.state)) ? 'thread.cost.none' : 'thread.cost.noneYet')}
            </span>
          )}
        </span>
        {model.total && (
          <span className="block text-fg-muted">
            {t('thread.cost.summary', { turns: model.total.turns, time: time(model.total.durationMs) })}
          </span>
        )}
        {open && <span className="block text-fg-muted">{t('thread.cost.order')}</span>}
      </button>
      {open && roots.map((r, i) => rootRow(r, i))}
      {open && hidden > 0 && (
        <button
          type="button"
          data-testid="work-cost-more"
          onClick={() => setAllRoots(true)}
          className="block w-full px-3 py-1 text-left text-link hover:underline"
        >
          {t('thread.cost.more', { n: hidden })}
        </button>
      )}
    </section>
  );
}

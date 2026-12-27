/**
 * 설정 › 에이전트의 목록(에이전트 설정 시안 v7). 지금 손볼 것부터 위에 오도록 네 묶음으로 나눈다:
 * 고칠 것 · 일하는 중 · 부를 수 있음 · 쉬는 중. 고칠 것 안에서는 일을 못 하는 것(✗)이 손볼 것(!)보다 위다. 상태의 뜻은 `lib/agentStates.ts` 에 있다.
 *
 * 부를 수 있는 에이전트에는 상태를 적지 않는다 — 대부분이 그렇고, 모두 적으면 다른 상태가 묻힌다.
 */
import { useMemo, useState } from 'react';
import type { AgentView } from '@harkroom/shared';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n';
import { AGENT_BUCKETS, bucketOf, isBlocked, orderedFixes, type AgentBucket, type AgentStateView } from '../../lib/agentStates';
import { lastTurnAgo } from '../../lib/lastTurn';
import { dateTimeText } from '../../lib/localeText';
import { Identity } from '../Identity';
import { stateLabel, STATE_LOOK, useDisableStopsWork } from './AgentStateView';
import { Button } from './primitives';

/** 접어 둔 묶음이 처음에 보이는 줄 수. 고칠 것은 접지 않는다. */
export const LIST_PREVIEW = 8;

export const BUCKET_LABEL: Record<AgentBucket, MessageKey> = {
  fix: 'agents.fix.heading',
  working: 'agents.state.working',
  ready: 'agents.state.ready',
  resting: 'agents.state.resting',
};
export const FIX_SHORT: Record<string, MessageKey> = {
  no_device: 'agents.list.fix.noDevice',
  device_offline: 'agents.list.fix.deviceOffline',
  refused: 'agents.list.fix.refused',
  no_connection: 'agents.list.fix.noConnection',
  old_tokens: 'agents.list.fix.oldTokens',
  old_version: 'agents.list.fix.oldVersion',
};

/** 상태를 모르는 에이전트는 「부를 수 있음」에 섞지 않고 따로 세운다. */
type Group = AgentBucket | 'unknown';
const GROUPS: readonly Group[] = AGENT_BUCKETS.flatMap((b): Group[] => (b === 'ready' ? ['unknown', b] : [b]));

/** 부를 수 있고 고칠 것도 없으면 적을 상태가 없다. */
const isPlain = (s: AgentStateView | undefined): boolean => !s || (s.state === 'ready' && s.attention.length === 0);

function RowState({ value, disabled }: { value: AgentStateView; disabled: boolean }) {
  const t = useT();
  const disableStops = useDisableStopsWork();
  const fix = orderedFixes(value)[0];
  const resting = value.state === 'resting';
  const label = value.state === 'working' && value.liveTurns > 1
    ? t('agents.list.workingOn', { count: value.liveTurns })
    : t(stateLabel(value, disableStops));
  const fixText = fix && !resting ? [t(FIX_SHORT[fix.code] ?? 'agents.fix.other')] : [];
  const parts = [
    // 연결은 되는데 고칠 것이 있으면 고칠 것만 적는다. 일하는 중인데 새 일이 막혔으면 `✗` 가 막힌 까닭에 붙게 그것을 앞에 둔다.
    ...(value.state === 'ready' && fix ? fixText
      : isBlocked(value) && value.state !== 'offline' ? [...fixText, label] : [label, ...fixText]),
    ...((resting || value.state === 'unknown') && disabled ? [t('agents.list.disabled')] : []),
  ];
  const look = isBlocked(value) ? { mark: '✗', tone: 'text-warning' }
    : value.state === 'ready' ? { mark: '!', tone: 'text-warning' } : STATE_LOOK[value.state];
  return (
    <span className={`flex min-w-0 items-start gap-1.5 text-meta font-medium ${look.tone}`}>
      <span aria-hidden className="w-3 shrink-0 text-center">{look.mark}</span>
      {/* 자르지 않고 접는다 — 잘리면 막힌 까닭의 끝이 사라진다. */}
      <span className="min-w-0 break-keep [overflow-wrap:anywhere]">{parts.join(' · ')}</span>
    </span>
  );
}

export function AgentList({ agents, states, checking = false, load, selectedId, canCreate, createBlocked, onPick, onCreate, onRetry }: {
  agents: AgentView[];
  /** 아직 모르는 에이전트는 없다. */
  states: ReadonlyMap<string, AgentStateView>;
  /** 상태를 처음 묻는 중인가. */
  checking?: boolean;
  /** 처음 읽는 중과 못 읽은 것을 「없다」로 그리지 않는다. */
  load: 'loading' | 'error' | 'ok';
  /** 방금 만든 에이전트. 접힌 줄에 있어도 보이게 한다. */
  selectedId: string | null;
  canCreate: boolean;
  createBlocked?: { title: string; hint: string };
  onPick: (agent: AgentView) => void;
  onCreate: () => void;
  onRetry: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const now = Date.now();
  const [query, setQuery] = useState('');
  const [only, setOnly] = useState<AgentBucket | null>(null);
  const [opened, setOpened] = useState<Group[]>([]);

  const groups = useMemo(() => {
    const by: Record<Group, AgentView[]> = { fix: [], working: [], unknown: [], ready: [], resting: [] };
    const sorted = [...agents].sort((a, b) => (a.displayName || a.handle).localeCompare(b.displayName || b.handle, locale, { numeric: true }));
    for (const a of sorted) {
      const s = states.get(a.id);
      by[!s || s.state === 'unknown' ? (s && isBlocked(s) ? 'fix' : 'unknown') : bucketOf(s)].push(a);
    }
    const blocked = (a: AgentView) => { const s = states.get(a.id); return !!s && isBlocked(s); };
    by.fix = [...by.fix.filter(blocked), ...by.fix.filter((a) => !blocked(a))];
    return by;
  }, [agents, states, locale]);

  const q = query.trim().replace(/^@/, '').toLowerCase();
  const hit = (a: AgentView) => q === '' || a.handle.toLowerCase().includes(q) || a.displayName.toLowerCase().includes(q);
  const shown = GROUPS.filter((b) => only === null || only === b)
    .map((bucket) => ({ bucket, rows: groups[bucket].filter(hit) }))
    .filter((g) => g.rows.length > 0);

  const create = canCreate
    ? <Button variant="solid" onClick={onCreate}><span data-testid="agent-create">+ {t('agents.list.create')}</span></Button>
    : null;

  if (load === 'error' && agents.length === 0) {
    return (
      <div role="alert" data-testid="agent-list-error" className="flex items-center gap-3 rounded-row border border-warning-border bg-warning-surface px-3 py-2">
        <span aria-hidden className="font-semibold text-warning">✗</span>
        <div className="min-w-0 flex-1">
          <div className="text-body font-semibold text-fg">{t('agents.grid.listFailed')}</div>
          <div className="text-meta text-fg-muted">{t('agents.list.failedNote')}</div>
        </div>
        <Button onClick={onRetry}>{t('agents.list.retry')}</Button>
      </div>
    );
  }
  if (load === 'loading' && agents.length === 0) {
    return (
      <div role="status" aria-label={t('agents.list.loading')} data-testid="agent-list-loading" className="space-y-2">
        {[0, 1, 2, 3].map((n) => <div key={n} className="h-11 animate-pulse rounded-row bg-surface-sunken motion-reduce:animate-none" />)}
      </div>
    );
  }

  const title = (g: Group) => (g !== 'unknown' ? t(BUCKET_LABEL[g]) : t(checking ? 'agents.list.checking' : 'agents.state.unknown'));
  const chip = (value: AgentBucket | null, text: string) => (
    <button key={value ?? 'all'} type="button" aria-pressed={only === value} data-testid={`agent-filter-${value ?? 'all'}`}
      className={`rounded-full border px-3 py-1 text-meta ${only === value ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border text-fg-muted hover:bg-surface-hover'}`}
      onClick={() => setOnly(value)}>
      {text}
    </button>
  );

  return (
    <div data-testid="agent-list" className="@container space-y-4">
      <div className="flex flex-wrap items-center gap-2">
        {agents.length > 0 && (<>
          {chip(null, `${t('agents.list.all')} ${agents.length}`)}
          {/* 「부를 수 있음」은 나머지 전부라 거르는 단추를 두지 않는다. 0개인 묶음은 누를 것이 없다. */}
          {(['fix', 'working', 'resting'] as const).filter((b) => groups[b].length > 0 || only === b)
            .map((b) => chip(b, `${t(BUCKET_LABEL[b])} ${groups[b].length}`))}
        </>)}
        <span className="ml-auto">{create}</span>
      </div>
      {!canCreate && createBlocked && (
        <p data-testid="agent-create-blocked" className="text-meta text-fg-muted">
          <span className="font-medium">{createBlocked.title}</span> <span>{createBlocked.hint}</span>
        </p>
      )}
      {agents.length === 0 ? (
        <div data-testid="agent-list-empty" className="rounded-row border border-border px-4 py-8 text-center">
          <div className="text-body font-semibold text-fg">{t('agents.list.empty')}</div>
          <div className="mt-1 text-meta text-fg-muted">{t('agents.list.emptyNote')}</div>
        </div>
      ) : (
        <input type="search" value={query} onChange={(e) => setQuery(e.target.value)}
          aria-label={t('agents.list.find')} placeholder={t('agents.list.find')}
          className="w-full rounded-row border border-border bg-surface px-3 py-2 text-body text-fg placeholder:text-fg-subtle" />
      )}
      {agents.length > 0 && shown.length === 0 && (
        <p role="status" className="text-body text-fg-muted">{q ? t('agents.list.noMatch', { query: query.trim() }) : t('agents.list.noneInFilter')}</p>
      )}
      {shown.map(({ bucket, rows }) => {
        const all = bucket === 'fix' || q !== '' || only === bucket || opened.includes(bucket)
          || rows.findIndex((a) => a.id === selectedId) >= LIST_PREVIEW || rows.length <= LIST_PREVIEW + 1;
        const visible = all ? rows : rows.slice(0, LIST_PREVIEW);
        return (
          <section key={bucket} data-testid={`agent-group-${bucket}`} aria-label={title(bucket)}>
            <h3 className="mb-1.5 text-meta text-fg-muted">{title(bucket)} {rows.length}</h3>
            <div className="divide-y divide-border overflow-hidden rounded-row border border-border">
              {visible.map((a) => {
                const state = states.get(a.id);
                const plain = isPlain(state);
                return (
                  <button key={a.id} type="button" data-testid={`agent-card-${a.handle}`} data-state={state?.state}
                    data-selected={a.id === selectedId || undefined}
                    className={`grid w-full grid-cols-[2.25rem_minmax(0,1fr)_minmax(0,1fr)_6.5rem] items-center gap-x-3 gap-y-0.5 px-3 py-2 text-left hover:bg-surface-hover @max-[860px]:grid-cols-[2.25rem_minmax(0,1fr)_6.5rem] ${a.id === selectedId ? 'bg-state-active-surface' : ''}`}
                    onClick={() => onPick(a)}>
                    {/* 좁으면 상태를 이름 아래로 내린다(시안 8판). 적을 상태가 없는 줄은 한 줄로 가운데 선다. */}
                    <span className={plain ? '' : '@max-[860px]:row-span-2'}><Identity account={a} className="h-8 w-8" variant="avatar" /></span>
                    <span className={`truncate text-body font-semibold text-fg ${plain ? 'col-span-2 @max-[860px]:col-span-1' : ''}`}>{a.displayName || a.handle}</span>
                    {state && !plain && (
                      <span data-testid={`agent-row-state-${a.handle}`} className="min-w-0 @max-[860px]:col-start-2 @max-[860px]:row-start-2"><RowState value={state} disabled={a.disabled} /></span>
                    )}
                    <span className={`flex items-center justify-end gap-2 whitespace-nowrap text-meta text-fg-subtle ${plain ? '' : '@max-[860px]:col-start-3 @max-[860px]:row-span-2 @max-[860px]:row-start-1'}`} title={a.lastTurnAt ? dateTimeText(a.lastTurnAt, locale) : undefined}>
                      {lastTurnAgo(a.lastTurnAt, now, locale, t)}
                      <span aria-hidden>›</span>
                    </span>
                  </button>
                );
              })}
              {!all && (
                <button type="button" className="block w-full px-3 py-2 text-center text-meta font-medium text-link hover:bg-surface-hover"
                  onClick={() => setOpened((prev) => [...prev, bucket])}>
                  {t('agents.list.more', { count: rows.length - LIST_PREVIEW })}
                </button>
              )}
            </div>
          </section>
        );
      })}
    </div>
  );
}

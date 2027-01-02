/**
 * 스레드 머리의 모델 줄(결정 1·A, 10). 이 스레드에 나온 에이전트마다 칩 하나다.
 *
 * 머리의 「상세」 안에 선다(시안 6판). 머리에는 두지 않는다 — 대부분의 스레드는 기본값으로 돌고, 스레드마다 칩 줄이 서면
 * 사람은 그 줄을 읽지 않게 된다. 듣지 않게 된 지정(stale)만 「확인할 것」 줄이 따로 알린다.
 *
 * 누가 나왔나: 스레드 글의 작성자 중 에이전트 + 본문이 부른 에이전트(`<@id>` 토큰) + 지정이
 * 있는 에이전트. 지정이 있는데 스레드에 안 보이는 에이전트도 빼지 않는다 — 값이 걸려 있다.
 */
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { MENTION_TOKEN_PATTERN, type MessageRow, type ThreadAgentModelView } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { AgentModelChip } from './AgentModelChip';
import { CredentialChip, ThreadCredentialChips } from './ThreadCredentialChips';
import { ThreadDeviceChip } from './ThreadDeviceChip';
import { Identity } from './Identity';
import type { ThreadAgentCredentialRow } from '../lib/api';
import { setByAgentHandle, threadRowFor, type ModelValue } from '../lib/threadModels';
import type { SectionId } from './settings/sections';
import { useT } from '../i18n/useT';
import { useHostDocument } from '../lib/hostDocument';

export function threadAgentIds(thread: readonly MessageRow[], isAgent: (id: string) => boolean, setIds: readonly string[]): string[] {
  const seen = new Set<string>();
  for (const m of thread) {
    if (isAgent(m.authorId)) seen.add(m.authorId);
    for (const hit of m.body.matchAll(new RegExp(MENTION_TOKEN_PATTERN, 'g'))) if (isAgent(hit[1]!)) seen.add(hit[1]!);
  }
  for (const id of setIds) seen.add(id);
  return [...seen];
}

/**
 * 이만큼 넘으면 칩을 펴지 않고 요약 칩 한 줄 + 에이전트 표 패널로 접는다(스레드 머리 시안 v1 안 B, 2026-12-04).
 * 에이전트마다 칩이 둘씩 서면 38명 스레드는 머리만 10줄이 됐다. 3명 이하는 칩을 펴는 편이 한 번 덜 누른다.
 */
export const SUMMARY_FROM = 4;
/** 요약에서 지정 값 종류가 이보다 많으면 「지정 N종」으로 묶는다(시안 규칙 4). */
const SUMMARY_MAX_KINDS = 3;

type T = ReturnType<typeof useT>;

/** 많은 값부터(같으면 등장 순) — 모바일 요약과 같은 순서다(designer 검토 F 작은 것 1). */
function byCount(counts: Map<string, number>): [string, number][] {
  return [...counts].sort((a, b) => b[1] - a[1]);
}

/** 모델 요약 — 값별로 묶어 센다. 지정이 없으면 「모두 기본」. */
export function modelSummary(t: T, agentIds: readonly string[], rows: readonly ThreadAgentModelView[]): string {
  const counts = new Map<string, number>();
  let set = 0;
  for (const id of agentIds) {
    const row = threadRowFor(rows, id);
    const v = row ? [row.model, row.effort].filter(Boolean).join('·') : '';
    if (!v) continue;
    set += 1;
    counts.set(v, (counts.get(v) ?? 0) + 1);
  }
  if (set === 0) return t('threadHead.summary.allDefault');
  const parts = counts.size > SUMMARY_MAX_KINDS
    ? [t('threadHead.summary.kinds', { kinds: counts.size, n: set })]
    : byCount(counts).map(([v, n]) => `${v} ${n}`);
  if (agentIds.length > set) parts.push(t('threadHead.summary.default', { n: agentIds.length - set }));
  return parts.join(' · ');
}

/** 자격 요약 — 고정된 자격 이름별로 센다. 고정이 없으면 「모두 기본」. */
export function credentialSummary(t: T, agentIds: readonly string[], rows: readonly ThreadAgentCredentialRow[]): string {
  const counts = new Map<string, number>();
  let pinned = 0;
  for (const id of agentIds) {
    const row = rows.find((r) => r.agentId === id);
    if (!row) continue;
    pinned += 1;
    const name = row.name ?? t('threadCred.unusable');
    counts.set(name, (counts.get(name) ?? 0) + 1);
  }
  if (pinned === 0) return t('threadHead.summary.allDefault');
  const parts = counts.size > SUMMARY_MAX_KINDS
    ? [t('threadHead.summary.kinds', { kinds: counts.size, n: pinned })]
    : byCount(counts).map(([name, n]) => t('threadHead.summary.pinned', { name, n }));
  if (agentIds.length > pinned) parts.push(t('threadHead.summary.default', { n: agentIds.length - pinned }));
  return parts.join(' · ');
}

/** 고른 모델을 적는다. 연결까지 골랐으면 서버가 그 연결을 먼저 쓰기로 함께 정하므로 연결 칩도 다시 읽는다. */
async function applyThreadModel(channelId: string, rootId: string, agentId: string, v: ModelValue, onCredentialChanged: () => void): Promise<void> {
  if (!v.credentialId) { await getController().setThreadAgentModel(channelId, rootId, agentId, v.model, v.effort, v.harness); return; }
  await getController().setThreadAgentModel(channelId, rootId, agentId, v.model, v.effort, null, v.credentialId);
  onCredentialChanged();
}

export function ThreadModelRow({ channelId, rootId, thread, expanded, credentials = null, onCredentialChanged = () => {},
  panelOpen = false, onPanelOpenChange = () => {}, onOpenSettings }: {
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
  channelId: string; rootId: string; thread: readonly MessageRow[]; expanded: boolean;
  credentials?: readonly ThreadAgentCredentialRow[] | null; onCredentialChanged?: () => void;
  /** 에이전트 표 패널(4명 이상). 머리의 아바타 `+N` 도 이것을 연다 — 그래서 상태는 ThreadPanel 이 쥔다. */
  panelOpen?: boolean; onPanelOpenChange?: (open: boolean) => void;
}) {
  const t = useT();
  const rows = useActiveStore((s) => s.threadAgentModels[rootId]);
  const accounts = useActiveStore((s) => s.accounts);
  const summaryRef = useRef<HTMLButtonElement>(null);
  const agentIds = useMemo(
    () => threadAgentIds(thread, (id) => accounts[id]?.kind === 'agent',
      [...(rows ?? []).map((r) => r.agentId), ...(credentials ?? []).map((r) => r.agentId)]),
    [thread, accounts, rows, credentials],
  );
  if (!rows) return null;
  // 패널이 열려 있으면 마지막 지정을 풀어도 줄을 접지 않는다 — 패널이 눈앞에서 사라진다.
  if (rows.length === 0 && (credentials ?? []).length === 0 && !expanded && !panelOpen) return null;
  if (agentIds.length === 0) return null;

  const summary = agentIds.length >= SUMMARY_FROM;
  const credText = credentials === null ? null : credentialSummary(t, agentIds, credentials);
  const summaryText = [t('threadHead.summary.model', { value: modelSummary(t, agentIds, rows) }),
    credText === null ? null : t('threadHead.summary.cred', { value: credText })].filter(Boolean).join(' · ');

  const deviceChip = (id: string, inPanel: boolean) => <ThreadDeviceChip inPanel={inPanel} key={`device:${id}`} rootId={rootId} agentId={id} handle={accounts[id]?.handle ?? id.slice(0, 8)}
    onOpenSettings={onOpenSettings && (() => onOpenSettings('agents', id))} />;

  return (
    <div data-testid="thread-models" className="relative border-b border-border px-4 py-1.5">
      {summary ? (
        /* 몇 명이든 한 줄이다 — 넘치면 뒤부터 「…」로 줄이고 ▾ 는 남긴다(시안 3절). */
        <button
          ref={summaryRef}
          type="button"
          data-agents-panel-toggle=""
          data-testid="thread-models-summary"
          aria-expanded={panelOpen}
          aria-label={t('threadHead.summary.aria', { summary: summaryText })}
          onClick={() => onPanelOpenChange(!panelOpen)}
          className="flex min-w-0 max-w-full items-center gap-1 rounded-row border border-border bg-surface-raised px-1.5 py-0.5 text-left text-meta hover:bg-surface-hover"
        >
          <span className="min-w-0 truncate text-fg">{summaryText}</span>
          <span aria-hidden="true" className="shrink-0 text-fg-subtle">{panelOpen ? '▴' : '▾'}</span>
        </button>
      ) : (
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="text-meta text-fg-muted">{t('threadModel.rowLabel')}</span>
        {agentIds.map((id) => {
          const row = threadRowFor(rows, id);
          const handle = accounts[id]?.handle ?? id.slice(0, 8);
          return (
            <AgentModelChip
              key={id}
              agentId={id}
              handle={handle}
              value={row}
              stale={row?.stale ?? false}
              setByAgent={setByAgentHandle(row, accounts)}
              mode="thread"
              thread={{ channelId, rootId }}
              connectionId={(credentials ?? []).find((r) => r.agentId === id)?.credentialId ?? null}
              onApply={(v) => applyThreadModel(channelId, rootId, id, v, onCredentialChanged)}
              onReset={() => getController().setThreadAgentModel(channelId, rootId, id, null, null)}
            />
          );
        })}
        {/* 자격 칩은 모델 칩 옆에 따로 선다(CR7 결정 5). 값은 패널이 읽어 준다 — 글이 늘면(시스템 줄 포함) 다시 읽는다. */}
        <ThreadCredentialChips
          channelId={channelId}
          rootId={rootId}
          agents={agentIds.map((id) => ({ id, handle: accounts[id]?.handle ?? id.slice(0, 8) }))}
          rows={credentials}
          onChanged={onCredentialChanged}
        />
        {agentIds.map((id) => deviceChip(id, false))}
      </div>
      )}
      {summary && panelOpen && (
        <AgentTablePanel channelId={channelId} rootId={rootId} agentIds={agentIds} rows={rows}
          deviceChip={(id) => deviceChip(id, true)} credentials={credentials} onCredentialChanged={onCredentialChanged} onClose={(refocus) => { onPanelOpenChange(false); if (refocus) summaryRef.current?.focus(); }} />
      )}
      {/* 무효는 실패가 아니다 — 경고 색으로, 왜(하네스가 무엇으로 바뀌었나)와 할 일([다시 고르기])을
          함께 둔다(designer 검토 3). 다시 고르기는 그 에이전트의 칩을 연다 — 고르개는 지금 하네스의
          목록을 보이므로 거기서 고르면 행이 새 하네스로 다시 적힌다. */}
      {rows.filter((r) => r.stale).map((r) => (
        <p key={r.agentId} role="note" data-testid="thread-models-stale"
          className="mt-1 flex flex-wrap items-center gap-2 rounded-row border border-warning-border bg-warning-surface px-2 py-1 text-meta text-warning">
          <span>@{accounts[r.agentId]?.handle ?? ''} — {t('threadModel.staleDetail', { harness: r.currentHarness })}</span>
          <AgentModelChip
            agentId={r.agentId}
            handle={accounts[r.agentId]?.handle ?? ''}
            value={null}
            mode="thread"
            trigger={t('threadModel.repick')}
            thread={{ channelId, rootId }}
            onApply={(v) => applyThreadModel(channelId, rootId, r.agentId, v, onCredentialChanged)}
            onReset={() => getController().setThreadAgentModel(channelId, rootId, r.agentId, null, null)}
          />
        </p>
      ))}
    </div>
  );
}

/**
 * 에이전트 표 패널(시안 v1 B·5절) — 검색 · [지정만 N]/[전체 N] · 행마다 기존 모델·자격 고르개.
 * 지정(모델) 또는 고정(자격)된 행이 먼저, 그 안은 등장 순이다. 고르개는 칩 줄과 같은 컴포넌트라 바꾸는 길이 하나다.
 */
function AgentTablePanel({ channelId, rootId, agentIds, rows, credentials, onCredentialChanged, onClose, deviceChip }: {
  deviceChip: (agentId: string) => ReactNode;
  channelId: string; rootId: string; agentIds: readonly string[]; rows: readonly ThreadAgentModelView[];
  credentials: readonly ThreadAgentCredentialRow[] | null; onCredentialChanged: () => void;
  /** `refocus` 면 포커스를 요약 칩으로 돌려준다(Esc). 바깥을 눌러 닫을 때는 누른 곳에 둔다. */
  onClose: (refocus: boolean) => void;
}) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const hostDoc = useHostDocument();
  const ref = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const isSet = (id: string) => threadRowFor(rows, id) !== null || (credentials ?? []).some((r) => r.agentId === id);
  const setIds = agentIds.filter(isSet);
  // [지정만]에서 기본으로 되돌린 행은 패널을 닫을 때까지 남긴다 — 고른 행이 눈앞에서 사라지면 놀란다(designer 검토 F 작은 것 2).
  const seenSet = useRef(new Set<string>());
  for (const id of setIds) seenSet.current.add(id);
  const listed = (id: string) => isSet(id) || seenSet.current.has(id);
  const [onlySet, setOnlySet] = useState(setIds.length > 0);
  const [query, setQuery] = useState('');
  const ordered = [...agentIds.filter(listed), ...agentIds.filter((id) => !listed(id))];
  const q = query.trim().toLowerCase();
  // 열 때 검색칸으로 — Esc 가 곧바로 먹고, 38명에서 이름부터 친다(designer 검토 F 3).
  useEffect(() => { search.current?.focus(); }, []);
  // 바깥을 누르면 닫는다. 행 안 고르개는 패널 흐름 안에 펴므로 안쪽이다. 요약 칩·아바타 `+N` 은 스스로 여닫는다.
  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const target = e.target as Element | null;
      if (!ref.current || ref.current.contains(target)) return;
      if (target?.closest?.('[data-agents-panel-toggle]')) return;
      onClose(false);
    };
    hostDoc.addEventListener('mousedown', onDown);
    return () => hostDoc.removeEventListener('mousedown', onDown);
  }, [hostDoc, onClose]);
  const shown = ordered
    .filter((id) => !onlySet || listed(id))
    .filter((id) => !q || (accounts[id]?.handle ?? '').toLowerCase().includes(q));
  const tab = (active: boolean) => `rounded-row px-2 py-0.5 text-meta ${active ? 'bg-accent-surface font-medium text-fg' : 'text-fg-muted hover:bg-surface-hover'}`;
  const title = t('threadHead.panel.title', { total: agentIds.length, set: setIds.length });
  return (
    <div ref={ref} role="dialog" aria-label={title}
      data-testid="thread-agents-panel"
      onKeyDown={(e) => { if (e.key === 'Escape') { e.stopPropagation(); onClose(true); } }}
      className="absolute left-4 right-4 top-full z-30 mt-1 max-w-[560px] rounded-card border border-border bg-surface-raised p-3 shadow-float">
      <div className="flex flex-wrap items-baseline gap-x-2">
        <span className="text-body font-semibold">{title}</span>
        <span className="text-meta text-fg-subtle">{t('threadModel.picker.nextTurn')}</span>
      </div>
      <div className="mt-2 flex flex-wrap items-center gap-2">
        <input
          ref={search}
          type="search"
          data-testid="thread-agents-search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t('threadHead.panel.search')}
          aria-label={t('threadHead.panel.search')}
          className="min-w-0 flex-1 rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg placeholder:text-fg-subtle"
        />
        <div role="tablist" className="flex gap-1">
          <button type="button" role="tab" aria-selected={onlySet} data-testid="thread-agents-filter-set"
            className={tab(onlySet)} onClick={() => setOnlySet(true)}>{t('threadHead.panel.setOnly', { n: setIds.length })}</button>
          <button type="button" role="tab" aria-selected={!onlySet} data-testid="thread-agents-filter-all"
            className={tab(!onlySet)} onClick={() => setOnlySet(false)}>{t('threadHead.panel.all', { n: agentIds.length })}</button>
        </div>
      </div>
      <ul className="mt-2 max-h-[50vh] overflow-y-auto pb-1">
        {shown.length === 0 && <li className="px-1 py-2 text-meta text-fg-subtle">{t('threadHead.panel.empty')}</li>}
        {shown.map((id) => {
          const a = accounts[id];
          const handle = a?.handle ?? id.slice(0, 8);
          const row = threadRowFor(rows, id);
          return (
            <li key={id} data-testid={`thread-agents-row-${handle}`} className="flex items-start gap-1.5 border-t border-border px-1 py-1.5 first:border-t-0">
              {a && <Identity account={a} className="mt-px h-5 w-5 shrink-0 text-[10px]" variant="avatar" />}
              {/* 아바타 오른쪽을 따로 감싸 접는다 — 좁아서 자격 칩이 둘째 줄로 내려가면 이름 시작점에 맞춰 선다(designer F 작은 것). */}
              <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
              <span className="min-w-[6rem] flex-1 truncate text-meta text-fg">@{handle}</span>
              <AgentModelChip
                agentId={id}
                handle={handle}
                value={row}
                stale={row?.stale ?? false}
                setByAgent={setByAgentHandle(row, accounts)}
                mode="thread"
                inPanel
                thread={{ channelId, rootId }}
              connectionId={(credentials ?? []).find((r) => r.agentId === id)?.credentialId ?? null}
              onApply={(v) => applyThreadModel(channelId, rootId, id, v, onCredentialChanged)}
                onReset={() => getController().setThreadAgentModel(channelId, rootId, id, null, null)}
              />
              {credentials !== null && (
                <CredentialChip channelId={channelId} rootId={rootId} agentId={id} handle={handle} inPanel
                  row={credentials.find((r) => r.agentId === id) ?? null} onChanged={onCredentialChanged} />
              )}
              {deviceChip(id)}
              </div>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

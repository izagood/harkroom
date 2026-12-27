/**
 * 에이전트의 상태 글과 「고칠 것」·기다림 띠(에이전트 설정 시안 v7).
 *
 * 색만으로 상태를 가르지 않는다 — 점·기호·글자를 함께 둔다. 값의 뜻은 `lib/agentStates.ts` 에 있다.
 */
import { useEffect, useMemo, useState } from 'react';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey, Translate } from '../../i18n';
import { agoLabel } from '../../lib/time';
import { isRouteMissing } from '../../lib/threadTurns';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import {
  bucketOf, disableStopsWork, isBlocking, minutesSince, orderedFixes, type AgentActivityView, type AgentFix, type AgentState, type AgentStateView, type AgentThreadRef,
} from '../../lib/agentStates';

export const AGENT_STATE_POLL_MS = 15_000;

const STATE_LABEL: Record<AgentState, MessageKey> = {
  working: 'agents.state.working',
  ready: 'agents.state.ready',
  stopping: 'agents.state.stopping',
  stop_pending: 'agents.state.stopPending',
  restarting: 'agents.state.restarting',
  resting: 'agents.state.resting',
  offline: 'agents.state.offline',
  unknown: 'agents.state.unknown',
};
export const STATE_LOOK: Record<AgentState, { mark: string; tone: string }> = {
  working: { mark: '●', tone: 'text-link' },
  ready: { mark: '○', tone: 'text-success' },
  stopping: { mark: '●', tone: 'text-link' },
  restarting: { mark: '●', tone: 'text-link' },
  stop_pending: { mark: '?', tone: 'text-fg-muted' },
  resting: { mark: '–', tone: 'text-fg-muted' },
  offline: { mark: '✗', tone: 'text-warning' },
  unknown: { mark: '?', tone: 'text-fg-muted' },
};

/** 연결된 서버가 사용 중지할 때 하던 일을 멈추는가. */
export function useDisableStopsWork(): boolean {
  return useActiveStore((s) => disableStopsWork(s.serverVersion?.version));
}

/** 상세 머리와 목록 줄이 함께 쓰는 상태 글. 사용 중지는 마치기를 기다리지 않으므로 쉬게 하기와 다르게 말한다. */
export function stateLabel(value: AgentStateView, disableStops: boolean): MessageKey {
  // 이 앱이 서버와 끊긴 것이면 「그래서 모른다」까지 말한다.
  if (value.reason === 'disconnected') return 'agents.detail.disconnected';
  if (disableStops && value.state === 'stopping' && value.reason === 'disabled') return 'agents.state.disabling';
  return STATE_LABEL[value.state];
}

export function AgentStateText({ value }: { value: AgentStateView }) {
  const t = useT();
  const disableStops = useDisableStopsWork();
  const look = STATE_LOOK[value.state];
  return (
    <span data-testid="agent-state" data-state={value.state} className={`inline-flex items-center gap-1.5 font-medium ${look.tone}`}>
      <span aria-hidden className="w-3 text-center">{look.mark}</span>
      {t(stateLabel(value, disableStops))}
    </span>
  );
}

const FIX_TITLE: Record<string, MessageKey> = {
  no_device: 'agents.fix.noDevice',
  device_offline: 'agents.fix.deviceOffline',
  refused: 'agents.fix.refused',
  no_connection: 'agents.fix.noConnection',
  old_version: 'agents.fix.oldVersion',
};

function fixText(f: AgentFix, t: Translate): string {
  if (f.code === 'old_tokens') return t('agents.fix.oldTokens', { count: String(f.count ?? 0) });
  return t(FIX_TITLE[f.code] ?? 'agents.fix.other');
}

/** 고칠 것이 없으면 그리지 않는다. 옛 토큰은 권한에서, 나머지는 「모델과 연결」에서 고친다. */
export function AgentFixBand({ value, onOpen }: { value: AgentStateView; onOpen: (tab: 'run' | 'permissions') => void }) {
  const t = useT();
  if (value.attention.length === 0 || bucketOf(value) === 'resting') return null;
  return (
    <section data-testid="agent-fix-band" aria-label={t('agents.fix.heading')} className="rounded-row border border-warning-border bg-warning-surface">
      {orderedFixes(value).map((f) => {
        const tab = f.code === 'old_tokens' ? 'permissions' : 'run';
        return (
          <div key={f.code} className="flex items-center gap-3 border-t border-warning-border px-3 py-2 first:border-t-0">
            <span aria-hidden className="font-semibold text-warning">{isBlocking(f) ? '✗' : '!'}</span>
            <span className="min-w-0 flex-1 text-body text-fg">{fixText(f, t)}</span>
            {/* 옛 버전은 머리의 ⋯ › 다시 시작으로 고친다 — 갈 탭이 없다. */}
            {f.code !== 'old_version' && (
              <button type="button" className="shrink-0 rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg hover:bg-surface-hover" onClick={() => onOpen(tab)}>
                {t(tab === 'run' ? 'agents.fix.openRun' : 'agents.fix.openPermissions')}
              </button>
            )}
          </div>
        );
      })}
    </section>
  );
}

/** 지금 마치는 일 한 줄. 읽을 수 없는 곳의 일이면 제목 대신 그 사실을 말한다. */
function workLine(a: AgentActivityView, now: number, t: Translate): string | null {
  const w = a.working[0];
  if (!w) return null;
  const parts = [
    w.thread ? (w.thread.title ?? w.thread.excerpt ?? t('agents.halt.untitled')) : t('agents.halt.hiddenThread'),
  ];
  if (w.thread?.channelKind === 'standard' && w.thread.channelName) parts.push(`#${w.thread.channelName}`);
  const min = minutesSince(w.startedAt, now);
  if (min !== null) parts.push(t('agents.halt.minutes', { count: String(min) }));
  return parts.join(' · ');
}

/** 쉬게 하기·다시 시작을 누른 뒤 무엇을 기다리는지. 기다리는 것이 없으면 그리지 않는다. */
export function AgentHaltBand({ value, activity, now, onOpenThread, onOpenDevices }: {
  value: AgentStateView;
  activity: AgentActivityView | null;
  now: number;
  onOpenThread: (thread: AgentThreadRef) => void;
  onOpenDevices: () => void;
}) {
  const t = useT();
  const disableStops = useDisableStopsWork();
  const { state } = value;
  if (state !== 'stopping' && state !== 'restarting' && state !== 'stop_pending') return null;
  const late = minutesSince(value.since, now);
  // 사용 중지만 하고 쉬게 하기는 누르지 않은 때다 — 10분 기다림은 쉬게 하기의 것이라 여기서 말하지 않는다.
  const disabledOnly = state === 'stopping' && value.reason === 'disabled';
  const title = disabledOnly ? t(disableStops ? 'agents.halt.disabled' : 'agents.halt.disabledOld') : state === 'stopping' ? t('agents.halt.stopping')
    : state === 'restarting' ? t('agents.halt.restarting')
      : late === null ? t('agents.halt.pending') : t('agents.halt.pendingFor', { count: String(late) });
  const note = disabledOnly ? t(disableStops ? 'agents.halt.disabledNote' : 'agents.halt.disabledNoteOld') : state === 'stopping' ? t('agents.halt.stoppingNote')
    : state === 'restarting' ? t('agents.halt.restartingNote')
      : value.reason === 'device_offline' ? t('agents.halt.pendingOffline') : t('agents.halt.pendingNote');
  const work = activity && state !== 'stop_pending' ? workLine(activity, now, t) : null;
  const thread = activity?.working[0]?.thread ?? null;
  const button = 'shrink-0 rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg hover:bg-surface-hover';
  return (
    <div role="status" data-testid="agent-halt-band" data-state={state} className="flex items-start gap-3 rounded-row border border-border bg-surface-sunken px-3 py-2">
      <span aria-hidden className={STATE_LOOK[state].tone}>{STATE_LOOK[state].mark}</span>
      <div className="min-w-0 flex-1">
        <div className="text-body font-semibold text-fg">{title}</div>
        {work && <div data-testid="agent-halt-work" className="truncate text-meta text-fg">{work}</div>}
        <div className="text-meta text-fg-muted">{note}</div>
      </div>
      {state === 'stop_pending'
        ? <button type="button" className={button} onClick={onOpenDevices}>{t('agents.halt.openDevices')}</button>
        : thread && <button type="button" className={button} onClick={() => onOpenThread(thread)}>{t('agents.halt.openThread')}</button>}
    </div>
  );
}

/** 프로필 오른쪽의 「최근 일한 스레드」. 서버가 보는 사람이 읽을 수 있는 것만 준다. */
export function AgentRecentThreads({ threads, now, onOpen }: {
  threads: AgentActivityView['recentThreads'];
  now: number;
  onOpen: (thread: AgentThreadRef) => void;
}) {
  const t = useT();
  const locale = useLocale();
  return (
    <section data-testid="agent-recent-threads">
      <h3 className="text-body font-semibold text-fg">{t('agents.recent.heading')}</h3>
      {threads.length === 0
        ? <p className="mt-2 text-meta text-fg-muted">{t('agents.recent.empty')}</p>
        : (
          <ul className="mt-2 divide-y divide-border rounded-row border border-border">
            {threads.map(({ lastAt, thread }) => (
              <li key={`${thread.channelId}:${thread.rootId ?? ''}`}>
                <button type="button" className="block w-full px-3 py-2 text-left hover:bg-surface-hover" onClick={() => onOpen(thread)}>
                  <span className="block truncate text-body text-fg">{thread.title ?? thread.excerpt ?? t('agents.halt.untitled')}</span>
                  <span className="block truncate text-meta text-fg-muted">
                    {[thread.channelKind === 'standard' && thread.channelName ? `#${thread.channelName}` : null, agoLabel(Date.parse(lastAt), now, locale, t)].filter(Boolean).join(' · ')}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        )}
    </section>
  );
}

/**
 * 되풀이해 읽는 상태 값. 읽는 길이 없는 서버(404)면 `off` 로 물러나 다시 묻지 않는다. `failed` 는 마지막에 물은 것을 못 읽었다는 뜻이다.
 * `ask` 는 고정된 함수여야 한다 — 바뀌면 처음부터 다시 읽고 앞 답은 버린다. `null` 이면 묻지 않는다.
 */
export function usePolled<T>(ask: (() => Promise<T>) | null, everyMs = AGENT_STATE_POLL_MS): { value: T | null; off: boolean; failed: boolean; reload: () => void } {
  const [value, setValue] = useState<T | null>(null);
  const [off, setOff] = useState(false);
  const [failed, setFailed] = useState(false);
  const [round, setRound] = useState(0);
  useEffect(() => { setValue(null); setOff(false); setFailed(false); }, [ask]);
  useEffect(() => {
    if (!ask) return;
    let alive = true;
    let timer: ReturnType<typeof setInterval> | undefined;
    const read = () => {
      (async () => ask())().then(
        (v) => { if (alive) { setValue(v); setFailed(false); } },
        (err: unknown) => {
          if (!alive) return;
          setFailed(true);
          if (!isRouteMissing(err)) return; // 한 번 못 읽은 것은 앞 답을 지우지 않는다.
          setOff(true);
          clearInterval(timer);
        },
      );
    };
    timer = setInterval(read, everyMs);
    read();
    return () => { alive = false; clearInterval(timer); };
  }, [ask, everyMs, round]);
  return { value, off, failed, reload: () => setRound((n) => n + 1) };
}

/**
 * 목록이 쓰는 상태 요약(에이전트 id → 상태). 내가 설정을 볼 수 있는 에이전트 것만 온다.
 * AI 연결까지 보는 조회는 에이전트마다 한 번씩 읽는다. 목록을 열 때만 청하고, 그 답은 다시 열 때까지 이어 쓴다.
 */
export function useAgentStates(enabled: boolean): { value: Map<string, AgentStateView> | null; off: boolean; failed: boolean } {
  const ask = useMemo(() => {
    if (!enabled) return null;
    let noConnection: Map<string, AgentFix> | null = null;
    return async () => {
      const first = noConnection === null;
      const { agents: rows } = await getController().listAgentStates(first);
      const isConn = (f: AgentFix) => f.code === 'no_connection';
      if (first) noConnection = new Map(rows.flatMap((r) => r.attention.filter(isConn).map((f) => [r.agentId, f] as const)));
      return new Map(rows.map((r) => {
        const kept = noConnection?.get(r.agentId);
        return [r.agentId, kept && !r.attention.some(isConn) ? { ...r, attention: [...r.attention, kept] } : r] as const;
      }));
    };
  }, [enabled]);
  return usePolled(ask);
}

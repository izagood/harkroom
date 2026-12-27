/**
 * 레일 「에이전트」 칸의 목록(대화 쪽 시안 11판). 손볼 것이 위에 온다:
 * 고칠 것 · 일하는 중 · 부를 수 있음 · 쉬는 중 · 다른 사람의 에이전트 · 지운 에이전트.
 * 앱이 서버와 끊긴 동안에는 「확인 안 됨」 한 묶음이 그 자리에 선다.
 *
 * 상태의 뜻과 묶는 법은 설정 › 에이전트와 같다(`lib/agentStates.ts`). 남의 에이전트는 서버가 상태를 주지 않으므로
 * 접속만 말한다 — 쉬는 중인지 기기가 꺼졌는지 짐작하지 않는다.
 */
import { useMemo, useRef, useState, type ReactNode } from 'react';
import type { AccountView } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { stoppedWarningFor, useAuthWarningsStore } from '../state/authWarningsStore';
import { focusOperatorLinkCard, linkPhaseFor, useOperatorLinkStore } from '../state/operatorLinkStore';
import { AGENT_BUCKETS, bucketOf, fallbackState, isBlocked, orderedFixes, withDisabled, type AgentBucket, type AgentStateView } from '../lib/agentStates';
import { canSeeAgentConfig } from '../lib/agentConfigGate';
import { requestClaudeReauth } from '../lib/claudeAccounts';
import { useLocale, useT } from '../i18n/useT';
import type { Translate } from '../i18n';
import { accountName } from './AgentTurns';
import { Identity } from './Identity';
import { runnerReason } from './RunnerStatus';
import { BUCKET_LABEL, FIX_SHORT } from './settings/AgentList';
import { STATE_LOOK, useAgentStates, useDisableStopsWork } from './settings/AgentStateView';
import { ActionButton } from './ui/ActionButton';
import { EmptyState, LoadingState } from './ui/PaneState';

/** 이 기기가 아는 까닭. 서버가 준 상태보다 자세하다. */
interface LocalStop { status: string; note?: string; action?: ReactNode }

interface Row {
  account: AccountView;
  /** `unknown` 은 이 앱이 서버와 끊겨 모르는 것이다 — 에이전트를 고칠 일이 아니라서 「고칠 것」과 가른다. */
  bucket: AgentBucket | 'unknown';
  mark: string;
  tone: string;
  /** 이름 오른쪽의 상태 글. 부를 수 있거나 쉬는 에이전트에는 적지 않는다 — 묶음 제목이 이미 말한다. */
  status?: string | null;
  /** 이름 아래 줄 — 까닭이나 다음에 일어날 일. */
  note?: string | null;
  action?: ReactNode;
  /** 막힌 것(✗)이 손볼 것(!)보다 위다. */
  blocked: boolean;
}

/** 상태를 짧은 말(오른쪽)과 다음에 일어날 일(아래 줄)로 가른다. */
function stateWords(s: AgentStateView, disableStops: boolean, t: Translate): Pick<Row, 'status' | 'note'> {
  switch (s.state) {
    case 'working': return { status: s.liveTurns > 0 ? t('agentPanel.places', { n: s.liveTurns }) : null };
    case 'stopping': return disableStops && s.reason === 'disabled'
      ? { status: t('agentTurns.stopping') } : { status: t('agentPanel.finishing'), note: t('agentPanel.finishingNote') };
    case 'restarting': return { status: t('agentPanel.restarting'), note: t('agentPanel.restartingNote') };
    case 'stop_pending': return { status: t('agents.state.stopPending') };
    case 'offline': return { status: t('agents.list.fix.deviceOffline'), note: t('agentPanel.deviceOfflineNote') };
    case 'unknown': return { status: t('agents.state.unknown'), note: s.reason === 'disconnected' ? null : t('agentPanel.unknownNote') };
    default: return {};
  }
}

export function AgentPanelList({ onOpenAgentConfig, onOpenProfile, onOpenClaudeReauth }: {
  onOpenAgentConfig: (agentId: string) => void;
  /** 설정을 볼 수 없는 에이전트를 눌렀을 때. */
  onOpenProfile: (accountId: string) => void;
  onOpenClaudeReauth?: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const me = useActiveStore((s) => s.me);
  const online = useActiveStore((s) => s.online);
  const connected = useActiveStore((s) => s.connected);
  // 소켓은 1~2초씩도 끊긴다. 그때는 마지막 상태를 그대로 두고, 3초가 지나 `offline` 이 되면 모른다고 말한다.
  const down = useActiveStore((s) => s.link === 'offline');
  // 한 번도 붙지 못했으면 접속 목록이 비어 있다 — 그것을 「모두 꺼짐」으로 읽지 않는다.
  const presenceKnown = !down && (connected || online.length > 0);
  const runnerStates = useActiveStore((s) => s.runnerStates);
  const warnings = useAuthWarningsStore((s) => s.warnings);
  const link = useOperatorLinkStore();
  const disableStops = useDisableStopsWork();
  const polled = useAgentStates(!down);
  // 다시 붙은 뒤 첫 답이 올 때까지는 끊긴 동안의 목록(「확인 안 됨」)을 그대로 둔다 — 비웠다가 다시 세우지 않는다.
  const wasDown = useRef(false);
  if (down) wasDown.current = true;
  else if (polled.value || polled.failed) wasDown.current = false;
  const blind = down || wasDown.current;
  const [query, setQuery] = useState('');
  const [showDeleted, setShowDeleted] = useState(false);

  const q = query.trim().replace(/^@/, '').toLowerCase();
  const { mine, others, deleted, total } = useMemo(() => {
    const agents = Object.values(accounts).filter((a) => a.kind === 'agent')
      .sort((a, b) => (accountName(a) ?? '').localeCompare(accountName(b) ?? '', locale, { numeric: true }));
    const hit = agents.filter((a) => !q || a.handle.toLowerCase().includes(q) || a.displayName.toLowerCase().includes(q));
    const alive = hit.filter((a) => !a.deleted);
    return {
      mine: alive.filter((a) => canSeeAgentConfig(a, me)),
      others: alive.filter((a) => !canSeeAgentConfig(a, me)),
      deleted: hit.filter((a) => a.deleted),
      total: agents.length,
    };
  }, [accounts, me, q, locale]);

  const localStop = (a: AccountView): LocalStop | null => {
    const login = stoppedWarningFor(warnings, a.id);
    if (login) {
      return {
        status: t('agentPanel.loginExpired'), note: t('agentPanel.loginExpiredNote'),
        action: onOpenClaudeReauth && (
          <ActionButton size="sm" data-testid={`agent-reauth-${a.handle}`} aria-label={t('authWarn.sidebar.reauthFor', { handle: a.handle })}
            onClick={() => {
              if (login.account && login.pool !== null) requestClaudeReauth(login.pool, login.account);
              onOpenClaudeReauth();
            }}>
            {t('authWarn.reauth')}
          </ActionButton>
        ),
      };
    }
    // 앱이 끊겼으면 같은 까닭으로 이 기기도 끊긴다 — 에이전트마다 되풀이하지 않는다.
    if (!blind && linkPhaseFor(link, a.id) === 'long') {
      return {
        status: t('agentPanel.linkLost'), note: t('agentPanel.linkLostNote'),
        action: <ActionButton size="sm" data-testid={`agent-link-${a.handle}`} onClick={focusOperatorLinkCard}>{t('opLink.details')}</ActionButton>,
      };
    }
    const reason = runnerReason(runnerStates[a.id]);
    return reason ? { status: t('agentPanel.startFailed'), note: reason } : null;
  };

  const rowOf = (a: AccountView): Row => {
    const served = polled.value?.get(a.id);
    const guess = fallbackState({ id: a.id, disabled: a.disabled, stopRequestedAt: null, stopAckedAt: null }, presenceKnown && !blind ? online.includes(a.id) : null);
    // 못 읽었는데 사용 중지만 보고 「쉬는 중」이라고 하지 않는다 — 도는 일이 남았을 수 있다. 읽는 길이 없는 옛 서버에서만 그렇게 본다.
    const unread = a.disabled && polled.failed && !polled.off;
    const state: AgentStateView = withDisabled(served ?? (unread ? { ...guess, state: 'unknown', reason: presenceKnown ? null : 'disconnected' } : guess), a.disabled, disableStops);
    const bucket = bucketOf(state);
    const stop = bucket === 'resting' ? null : localStop(a);
    if (stop) return { account: a, bucket: 'fix', mark: '✗', tone: 'text-danger', ...stop, blocked: true };
    const blocked = isBlocked(state);
    const fix = bucket === 'resting' ? undefined : orderedFixes(state)[0];
    // 확인 안 된 것을 「부를 수 있음」에 섞지 않는다. 쉬라는 말을 못 받은 것은 아직 일하는 쪽이다.
    const placed = bucket !== 'ready' ? bucket : state.state === 'unknown' ? (state.reason === 'disconnected' ? 'unknown' : 'fix') : state.state === 'stop_pending' ? 'working' : 'ready';
    if (fix) {
      const label = t(FIX_SHORT[fix.code] ?? 'agents.fix.other');
      // 일하는 중이면 오른쪽은 몇 곳인지에 두고, 손볼 것은 아래 줄에 적는다.
      if (state.state === 'working' && state.liveTurns > 0) {
        return { account: a, bucket: placed, ...STATE_LOOK.working, ...stateWords(state, disableStops, t), note: `${blocked ? '✗' : '!'} ${label}`, blocked };
      }
      const note = fix.code === 'device_offline' ? t('agentPanel.deviceOfflineNote') : null;
      return { account: a, bucket: placed, mark: blocked ? '✗' : '!', tone: blocked ? 'text-danger' : 'text-warning', status: label, note, blocked };
    }
    return { account: a, bucket: placed, ...STATE_LOOK[state.state], ...(state.state === 'offline' && { tone: 'text-danger' }), ...stateWords(state, disableStops, t), blocked };
  };

  // 상태를 받기 전에 접속만으로 묶으면 쉬는 에이전트가 잠깐 「고칠 것」에 선다.
  const waiting = !blind && !polled.value && !polled.failed && mine.length > 0;
  const rows = waiting ? [] : mine.map(rowOf);
  const cutOff = blind || rows.some((r) => r.bucket === 'unknown');
  const pick = (a: AccountView) => (canSeeAgentConfig(a, me) && !a.deleted ? onOpenAgentConfig(a.id) : onOpenProfile(a.id));

  if (total === 0) return <EmptyState testId="agent-panel-empty" title={t('agents.list.empty')} detail={t('agents.list.emptyNote')} />;
  return (
    <div data-testid="agent-panel-list" className="flex flex-col gap-3 pb-3">
      <input type="search" data-testid="agent-search" value={query} onChange={(e) => setQuery(e.target.value)}
        aria-label={t('agents.list.find')} placeholder={t('agents.list.find')}
        className="mx-2 rounded-row border border-border-strong bg-field px-2.5 py-1 text-body text-fg placeholder:text-fg-subtle" />
      {cutOff && <p role="status" data-testid="agent-panel-offline" className="px-2 text-sub text-fg-muted break-keep">{t('agentPanel.disconnectedNote')}</p>}
      {waiting && <LoadingState testId="agent-panel-loading" label={t('agents.list.loading')} count={4} />}
      {!waiting && mine.length + others.length + deleted.length === 0 && (
        <p role="status" className="px-2 text-sub text-fg-muted [overflow-wrap:anywhere]">{t('agents.list.noMatch', { query: query.trim() })}</p>
      )}
      {([...AGENT_BUCKETS, 'unknown'] as const).map((bucket) => {
        const inBucket = rows.filter((r) => r.bucket === bucket).sort((a, b) => Number(b.blocked) - Number(a.blocked));
        return inBucket.length > 0 && (
          <Group key={bucket} testId={`agent-group-${bucket}`} title={`${t(bucket === 'unknown' ? 'agents.state.unknown' : BUCKET_LABEL[bucket])} ${inBucket.length}`}>
            {inBucket.map((r) => <AgentRow key={r.account.id} row={r} onPick={pick} />)}
          </Group>
        );
      })}
      {others.length > 0 && (
        <Group testId="agent-group-others" title={`${t('agentPanel.others')} ${others.length}`} note={t('agentPanel.othersNote')}>
          {others.map((account) => {
            const on = online.includes(account.id);
            const look = !presenceKnown ? STATE_LOOK.unknown : on ? STATE_LOOK.ready : STATE_LOOK.resting;
            return (
              <AgentRow key={account.id} onPick={pick}
                row={{ account, bucket: 'ready', ...look, status: t(!presenceKnown ? 'agents.state.unknown' : on ? 'agentPanel.on' : 'agentPanel.off'), blocked: false }} />
            );
          })}
        </Group>
      )}
      {deleted.length > 0 && (
        <section data-testid="agent-group-deleted">
          <button type="button" aria-expanded={showDeleted} data-testid="agent-deleted-toggle" onClick={() => setShowDeleted((v) => !v)}
            className="flex w-full items-center gap-1.5 rounded-row px-2 py-1 text-left text-sub text-fg-muted hover:bg-surface-hover">
            <span aria-hidden="true">{showDeleted ? '⌄' : '›'}</span>{t('agentPanel.deleted', { n: deleted.length })}
          </button>
          {showDeleted && (
            <ul>
              {deleted.map((account) => (
                <AgentRow key={account.id} onPick={pick} row={{ account, bucket: 'resting', ...STATE_LOOK.resting, blocked: false }} />
              ))}
            </ul>
          )}
        </section>
      )}
    </div>
  );
}

function Group({ testId, title, note, children }: { testId: string; title: string; note?: string; children: ReactNode }) {
  return (
    <section data-testid={testId} aria-label={title}>
      <h3 className="px-2 pb-1 text-sub font-semibold text-fg-muted">{title}</h3>
      <ul className="flex flex-col gap-0.5">{children}</ul>
      {note && <p className="px-2 pt-1.5 text-meta text-fg-muted break-keep">{note}</p>}
    </section>
  );
}

function AgentRow({ row, onPick }: { row: Row; onPick: (account: AccountView) => void }) {
  const { account: a, mark, tone, status, note, action } = row;
  return (
    <li data-testid={`agent-row-${a.handle}`} className="rounded-row hover:bg-surface-hover">
      <button type="button" data-testid={`agent-card-${a.handle}`} onClick={() => onPick(a)}
        className="flex w-full min-w-0 items-start gap-2.5 rounded-row px-2 py-1.5 text-left">
        <Identity account={a} variant="avatar" className={`h-7 w-7 shrink-0 ${a.deleted ? 'opacity-60' : ''}`} />
        <span className="min-w-0 flex-1">
          <span className="flex min-h-7 flex-wrap items-center gap-x-2">
            <span className="min-w-0 flex-1 basis-20 truncate text-body font-medium text-fg" title={accountName(a) ?? undefined}>{accountName(a)}</span>
            <span className={`flex max-w-full items-start gap-1 text-meta font-medium ${tone}`}>
              <span aria-hidden="true" className="w-3 shrink-0 text-center">{mark}</span>
              {status && <span className="line-clamp-2 min-w-0 break-keep [overflow-wrap:anywhere]" title={status}>{status}</span>}
            </span>
          </span>
          {note && <span title={note} className="line-clamp-3 text-meta text-fg-muted break-keep [overflow-wrap:anywhere]">{note}</span>}
        </span>
      </button>
      {action && <div className="pb-2 pl-11">{action}</div>}
    </li>
  );
}

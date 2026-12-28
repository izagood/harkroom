import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { notifyLevelOf, type AccountView, type MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import type { AppState } from '../state/appStore';
import { getController } from '../state/controller';
import { stoppedWarningFor, useAuthWarningsStore } from '../state/authWarningsStore';
import { focusOperatorLinkCard, linkPhaseFor, useOperatorLinkStore } from '../state/operatorLinkStore';
import { requestClaudeReauth } from '../lib/claudeAccounts';
import { openChannelFrom } from '../lib/windowActions';
import { useAppWindows } from '../lib/appWindows';
import { dayLabel, localDayKey, monthDayLabel, stampLabel } from '../lib/day';
import { dmLast, dmPreview, isSystemLine, isWorkLine, lastAuthorId, type DmLast } from '../lib/dmList';
import { errorText } from '../lib/errorText';
import { faceState, isFaceGreyed, type FaceState } from '../lib/faceState';
import { anyPresenceView, PRESENCE_LABEL } from '../lib/presenceView';
import { useLocale, useT } from '../i18n/useT';
import type { Locale, Translate } from '../i18n';
import { DmAvatar } from './DmAvatar';
import { Identity, StatusMark } from './Identity';
import { runnerReason, runnerStatusLabel } from './RunnerStatus';
import { ActionButton } from './ui/ActionButton';
import { EmptyState } from './ui/PaneState';

const NO_TEAMS: never[] = [];

/** DM 마다 목록을 물은 뒤 실시간으로 온 마지막 글(지운 글은 빼고). 행의 참조가 그대로면 다시 그리지 않는다. */
function selectDmLive(s: AppState): Record<string, MessageRow | null> {
  const out: Record<string, MessageRow | null> = {};
  for (const dm of s.dms) out[dm.id] = s.messages[dm.id]?.findLast((m) => !m.deletedAt && s.liveBodyAt(m.id) > s.dmsAsOf) ?? null;
  return out;
}

/** 오늘은 시각, 어제는 「어제」, 그 앞은 월·일. */
function whenLabel(iso: string, locale: Locale): string {
  const now = new Date();
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  return localDayKey(iso) === localDayKey(yesterday.toISOString()) ? dayLabel(iso, locale, now) : monthDayLabel(iso, locale, now);
}

/** 지운 계정의 이름은 서버가 붙인 난수(`deleted-…`)라 사람에게 보이지 않는다. */
const peerName = (a: AccountView | undefined, t: Translate): string =>
  (a?.deleted ? t(a.kind === 'agent' ? 'sidebar.dm.deletedAgent' : 'sidebar.dm.deletedPerson') : a?.handle ?? '…');

interface DmEntry {
  id: string;
  /** 나를 뺀 사람들. 비어 있으면 나 혼자 쓰는 메모다. */
  peers: string[];
  label: string;
  at: number | null;
  last: DmLast | null;
}

/**
 * 레일 「DM」 칸의 목록(대화 쪽 시안 11판). 사람과 에이전트를 한 목록에 최근순으로 섞고, 줄마다 마지막 글과
 * 쓴 사람을 보인다. 에이전트가 사람을 기다리거나 멈췄으면 줄 아래에 그 말과 다음에 누를 버튼이 선다.
 *
 * 글이 없는 DM 은 맨 아래다. 시각이 같으면 `id` 로 가른다 — 안 그러면 렌더마다 줄이 자리를 바꾼다.
 */
export function DmList({ onOpenClaudeReauth }: { onOpenClaudeReauth?: () => void }) {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const accounts = useActiveStore((s) => s.accounts);
  const dms = useActiveStore((s) => s.dms);
  const live = useActiveStore(useShallow(selectDmLive));
  const [picking, setPicking] = useState(false);
  const add = useRef<HTMLButtonElement>(null);
  // 고르는 칸이 사라지면 그 안의 포커스도 사라진다 — 연 버튼으로 돌려준다.
  const closePicker = () => { setPicking(false); add.current?.focus(); };

  const entries = useMemo<DmEntry[]>(() => dms.map((dm) => {
    const peers = dm.memberIds.filter((id) => id !== me?.id);
    return {
      id: dm.id, peers,
      label: peers.map((id) => peerName(accounts[id], t)).join(', ') || t('sidebar.dm.justMe'),
      ...dmLast(dm, live[dm.id] ?? null),
    };
  }).sort((a, b) => (b.at ?? -Infinity) - (a.at ?? -Infinity) || a.id.localeCompare(b.id)), [dms, accounts, me, live, t]);

  return (
    <section aria-label={t('sidebar.dm.title')} data-testid="dm-list">
      <div className="flex items-center gap-2 px-2 pb-2">
        <h2 className="min-w-0 flex-1 truncate text-body font-bold text-fg">{t('sidebar.dm.title')}</h2>
        <ActionButton
          ref={add} size="sm" data-testid="add-dm" aria-expanded={picking}
          icon={picking ? undefined : <span aria-hidden="true">+</span>}
          onClick={() => setPicking((v) => !v)}
        >
          {picking ? t('sidebar.dm.close') : t('sidebar.dm.new')}
        </ActionButton>
      </div>
      {picking ? <DmPicker onPicked={() => setPicking(false)} onCancel={closePicker} />
        : entries.length === 0 ? <EmptyState testId="dm-empty" title={t('sidebar.dm.empty')} detail={t('sidebar.dm.emptyHint')} />
          : (
            <ul className="flex flex-col gap-0.5">
              {entries.map((entry) => <DmRow key={entry.id} entry={entry} onOpenClaudeReauth={onOpenClaudeReauth} />)}
            </ul>
          )}
    </section>
  );
}

const Tag = ({ children }: { children: ReactNode }) => (
  <span className="shrink-0 whitespace-nowrap rounded-full border border-border-strong px-1 text-meta font-normal text-fg-muted">{children}</span>
);

/** 새 대화 상대 고르기. 한 명을 고르면 그 대화가 열린다 — 이미 있으면 있던 대화다. */
function DmPicker({ onPicked, onCancel }: { onPicked: () => void; onCancel: () => void }) {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const accounts = useActiveStore((s) => s.accounts);
  const [query, setQuery] = useState('');
  const [opening, setOpening] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const titleId = useId();
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => { input.current?.focus(); }, []);

  const q = query.trim().replace(/^@/, '').toLowerCase();
  const shown = Object.values(accounts)
    .filter((a) => a.id !== me?.id && !a.deleted && !a.disabled)
    .filter((a) => !q || a.handle.toLowerCase().includes(q) || a.displayName?.toLowerCase().includes(q))
    .sort((a, b) => Number(a.kind === 'agent') - Number(b.kind === 'agent') || a.handle.localeCompare(b.handle));

  const start = async (a: AccountView) => {
    if (opening) return;
    setOpening(a.id);
    setFailed(null);
    try {
      await getController().startDm(a.id);
      onPicked();
    } catch (err) {
      setFailed(errorText(err, t, t('sidebar.dm.openFailed')));
      setOpening(null);
    }
  };

  return (
    <div
      role="group" aria-labelledby={titleId} data-testid="dm-picker"
      className="mx-0.5 rounded-card border border-border bg-surface-raised p-1.5"
      onKeyDown={(e) => { if (e.key === 'Escape' && !e.nativeEvent.isComposing) { e.stopPropagation(); onCancel(); } }}
    >
      <p id={titleId} className="px-1.5 pb-1.5 pt-0.5 text-sub font-semibold text-fg">{t('sidebar.dm.pickTitle')}</p>
      <input
        ref={input} value={query} onChange={(e) => setQuery(e.target.value)} data-testid="dm-picker-find"
        onKeyDown={(e) => { if (e.key === 'Enter' && !e.nativeEvent.isComposing && q && shown[0]) { e.preventDefault(); void start(shown[0]); } }}
        placeholder={t('sidebar.dm.pickFind')} aria-label={t('sidebar.dm.pickFind')}
        className="mb-1.5 w-full rounded-row border border-border-strong bg-field px-2.5 py-1 text-fg placeholder:text-fg-subtle"
      />
      {failed && <p role="alert" className="px-1.5 pb-1.5 text-sub text-danger [overflow-wrap:anywhere]"><span aria-hidden="true">✗ </span>{failed}</p>}
      {shown.map((a) => (
        <button
          key={a.id} type="button" aria-busy={opening === a.id || undefined}
          className="flex w-full min-w-0 items-center gap-2 rounded-row px-1.5 py-1.5 text-left hover:bg-surface-hover"
          onClick={() => void start(a)}
        >
          <span aria-hidden="true" className="shrink-0"><Identity account={a} className="h-6 w-6" variant="avatar" /></span>
          <span className="flex min-w-0 flex-1 flex-col items-start">
            <span title={a.handle} className="max-w-full truncate font-semibold text-fg">{a.handle}</span>
            {/* 여는 동안에는 꼬리표 자리가 「여는 중」이다 — 옆에 더하면 좁은 목록에서 이름이 사라진다. */}
            {opening === a.id
              ? <span role="status" className="text-meta text-fg-muted">{t('sidebar.dm.opening')}</span>
              : <Tag>{a.kind === 'agent' ? t('sidebar.dm.tagAgent') : t('sidebar.dm.tagPerson')}</Tag>}
          </span>
        </button>
      ))}
      {shown.length === 0 && <p role="status" className="px-1.5 py-2 text-sub text-fg-muted">{t('sidebar.dm.pickNone')}</p>}
      <p className="px-1.5 pb-0.5 pt-1.5 text-meta text-fg-muted">{t('sidebar.dm.pickHint')}</p>
    </div>
  );
}

/**
 * 줄 아래의 상태 한 줄. 색만으로 말하지 않는다 — 앞의 표(`↩` 내 답을 기다림 · `!` 멈춤 · `↻` 다시 연결)와
 * 글자가 같은 말을 한다. 버튼은 줄 버튼의 **형제**다(버튼 안의 버튼은 키보드로 따로 집지 못한다).
 */
function SubLine({ tone, testId, title, action, children }: {
  tone: 'turn' | 'stop' | 'wait'; testId: string; title?: string; action?: ReactNode; children: ReactNode;
}) {
  const [mark, color] = tone === 'turn' ? ['↩', 'font-semibold text-accent-text']
    : tone === 'stop' ? ['!', 'font-semibold text-warning'] : ['↻', 'text-fg-muted'];
  return (
    <div className="flex flex-wrap items-center gap-x-2 gap-y-1 pb-2 pl-10 pr-2">
      <span className={`flex min-w-0 gap-1 text-sub ${color}`}>
        <span aria-hidden="true" className="shrink-0 font-bold">{mark}</span>
        <span data-testid={testId} title={title} className="min-w-0 break-keep [overflow-wrap:anywhere]">{children}</span>
      </span>
      {action}
    </div>
  );
}

/** 이 DM 에서 온 안 읽은 글 수. 알림을 끈 DM 에는 뜨지 않는다(#229). */
function useDmUnread(channelId: string): number {
  return useActiveStore((s) => (notifyLevelOf(s.channelPrefs[channelId]) === 'none' ? 0
    : s.unread.filter((e) => e.channelId === channelId && !e.readAt).length));
}

/**
 * DM 줄 하나. 상대의 상태는 아바타 한 칸이 말한다 — 에이전트는 격자와 같은 판정(`faceState`), 사람은 접속
 * 여부다. 색은 스크린리더에 아무 말도 하지 않으므로 같은 말을 `title` 과 `sr-only` 로도 낸다(#443).
 */
function DmRow({ entry, onOpenClaudeReauth }: { entry: DmEntry; onOpenClaudeReauth?: () => void }) {
  const t = useT();
  const locale = useLocale();
  const { id, peers, label, at, last } = entry;
  const me = useActiveStore((s) => s.me);
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS;
  const online = useActiveStore((s) => s.online);
  const connected = useActiveStore((s) => s.connected);
  const runnerStates = useActiveStore((s) => s.runnerStates);
  const active = useActiveStore((s) => s.activeChannelId === id);
  const popped = useAppWindows((st) => st.entries.some((e) => e.target.kind === 'channel' && e.target.channelId === id));
  const unread = useDmUnread(id);

  const self = peers.length === 0;
  const peer = peers.length === 1 ? accounts[peers[0]!] : undefined;
  const agentId = peer?.kind === 'agent' ? peer.id : undefined;
  const gate = useActiveStore((s) => (agentId ? s.gates.findLast((g) => g.agentAccountId === agentId) : undefined));
  const gateRoot = gate?.threadRootId;
  const warning = useAuthWarningsStore((s) => (agentId ? stoppedWarningFor(s.warnings, agentId) : undefined));
  const link = useOperatorLinkStore((s) => linkPhaseFor(s, agentId));

  const presence = anyPresenceView(peers, online, connected);
  const runner = agentId ? runnerStates[agentId] : undefined;
  const face: FaceState = self ? 'ok'
    : agentId ? faceState(agentId, runnerStates, online, connected)
      : presence === 'online' ? 'ok' : presence === 'offline' ? 'stopped' : 'unknown';
  const stateLabel = self ? undefined : runner ? runnerStatusLabel(runner, t) : t(PRESENCE_LABEL[presence]);

  // 멈춘 까닭은 하나만 말한다: 로그인 풀림(누를 것이 있다) → 시작 실패 → 서버와 끊김. 뒤의 둘은 이 기기에서 도는
  // 에이전트만 알 수 있다 — 다른 기기의 에이전트에는 아무 말도 적지 않는다.
  const rawReason = runnerReason(runner);
  const loginStop = !rawReason || runner?.status === 'needs_login' ? warning : undefined;
  const reason = loginStop ? null : rawReason;
  const linkStop = !reason && !loginStop && presence !== 'online' ? link : 'ok';

  const text = last && dmPreview(last, accounts, groups, teams);
  const mine = last && lastAuthorId(last) === me?.id;
  const body = last && (text || t('sidebar.dm.previewFile'));
  const preview = last && body && (
    isSystemLine(last) || self ? body
      : isWorkLine(last) ? t('sidebar.dm.previewWork', { text: body })
        : mine ? t('sidebar.dm.previewMine', { text: body })
          : peers.length > 1 ? t('sidebar.dm.previewFrom', { who: peerName(accounts[lastAuthorId(last)], t), text: body })
            : body);
  const tag = self ? t('sidebar.dm.tagSelf')
    : peers.length > 1 ? t('sidebar.dm.tagGroup', { count: peers.length }) : agentId && t('sidebar.dm.tagAgent');
  // 시각은 있는데 글이 없는 것은 옛 서버이거나 방금 지운 글이다 — 그때는 비었다고 말하지 않는다.
  const empty = !last && at === null;
  const iso = at === null ? null : new Date(at).toISOString();

  return (
    <li className={`rounded-row ${active ? 'bg-surface-raised ring-1 ring-border' : 'hover:bg-surface-hover'}`}>
      <button
        type="button" data-channel-row={id} aria-current={active ? 'true' : undefined}
        className="flex w-full min-w-0 items-start gap-2 p-2 text-left"
        onClick={(e) => openChannelFrom(e, id, () => void getController().openChannel(id))}
      >
        <span
          data-testid={`dm-face-${id}`} data-face={face} title={stateLabel}
          className={`mt-0.5 shrink-0 ${face === 'failed' ? 'rounded-avatar ring-2 ring-state-stuck' : loginStop ? 'rounded-avatar ring-2 ring-warning' : ''}`}
        >
          {/* 이름은 바로 옆에 글자로 서 있다 — 아바타의 접근 이름까지 읽으면 두 번이다(#365). */}
          <span aria-hidden="true" className={isFaceGreyed(face) ? 'block grayscale brightness-[1.7] contrast-[0.55] opacity-90' : 'block'}>
            <DmAvatar peers={peers} accounts={accounts} me={me} />
          </span>
          {stateLabel && <span className="sr-only">{stateLabel}</span>}
        </span>
        <span className="@container flex min-w-0 flex-1 flex-col">
          <span className="flex min-w-0 items-center gap-1">
            {/* 사람이 고른 상태(자리 비움 등)는 접속 여부와 다른 사실이라 따로 남는다(#186). */}
            <StatusMark account={peer} />
            <span title={label} className={`min-w-0 truncate text-fg ${unread ? 'font-bold' : 'font-semibold'}`}>{label}</span>
            {iso && <span className="ml-auto shrink-0 whitespace-nowrap text-meta text-fg-muted" title={stampLabel(iso, locale)}>{whenLabel(iso, locale)}</span>}
          </span>
          {(tag || preview || popped || unread > 0 || empty) && (
            <span className="flex min-w-0 items-center gap-1.5">
              {/* 꼬리표가 이름 줄에 있으면 좁은 목록에서 이름이 먼저 잘린다. */}
              {tag && <Tag>{tag}</Tag>}
              <span data-testid={`dm-preview-${id}`} className={`min-w-0 flex-1 truncate text-sub ${unread ? 'text-fg' : 'text-fg-muted'}`}>{empty ? t('sidebar.dm.noMessage') : preview}</span>
              {popped && (
                <span data-testid={`channel-popped-${id}`} className="shrink-0 whitespace-nowrap text-meta text-fg-muted" title={t('window.inWindow')}>
                  <span aria-hidden="true">⧉</span>
                  {/* 좁으면 표만 남긴다 — 글자까지 두면 안 읽은 수가 칸 밖으로 밀린다. 뜻은 `title` 과 낭독기 글이 말한다. */}
                  <span className="@max-[240px]:sr-only"> {t('sidebar.dm.popped')}</span>
                </span>
              )}
              {unread > 0 && (
                <span data-testid={`unread-${id}`} className="shrink-0 rounded-full bg-accent px-1.5 text-meta font-semibold text-fg-on-strong">{unread}</span>
              )}
            </span>
          )}
        </span>
      </button>
      {gate && gateRoot && (
        <SubLine
          tone="turn" testId={`gate-line-${agentId}`}
          action={(
            <ActionButton
              size="sm" data-testid={`gate-waiting-${agentId}`} title={t('agentTurns.waitingTitle')}
              aria-label={t('gate.openFor', { handle: gate.agentHandle })}
              onClick={() => useActiveStore.getState().set({
                terminalTarget: { agentAccountId: gate.agentAccountId, channelId: gate.channelId, threadRootId: gateRoot },
              })}
            >
              {t('sidebar.dm.gateGo')}
            </ActionButton>
          )}
        >
          {t('sidebar.dm.gate')}
        </SubLine>
      )}
      {loginStop && (
        <SubLine
          tone="stop" testId={`runner-login-${agentId}`} title={t('authWarn.sidebar.title')}
          action={onOpenClaudeReauth && (
            <ActionButton
              size="sm" data-testid={`login-reauth-${agentId}`} aria-label={t('authWarn.sidebar.reauthFor', { handle: label })}
              onClick={() => {
                if (loginStop.kind === 's2' && loginStop.account && loginStop.pool !== null) requestClaudeReauth(loginStop.pool, loginStop.account);
                onOpenClaudeReauth();
              }}
            >
              {t('authWarn.reauth')}
            </ActionButton>
          )}
        >
          {t('authWarn.sidebar.reason')}
        </SubLine>
      )}
      {reason && (
        <SubLine tone="stop" testId={`runner-reason-${agentId}`}>
          {runner?.status === 'failed' ? t('sidebar.runner.launchFailed', { reason }) : reason}
        </SubLine>
      )}
      {linkStop !== 'ok' && (
        <SubLine
          tone={linkStop === 'long' ? 'stop' : 'wait'} testId={`runner-link-${agentId}`}
          action={linkStop === 'long' && (
            <ActionButton size="sm" data-testid={`runner-link-why-${agentId}`} title={t('sidebar.dm.linkWhyTitle')} onClick={focusOperatorLinkCard}>
              {t('sidebar.dm.linkWhy')}
            </ActionButton>
          )}
        >
          {linkStop === 'long' ? t('opLink.sidebar.long') : t('opLink.sidebar.retry')}
        </SubLine>
      )}
    </li>
  );
}

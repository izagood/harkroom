/**
 * 「에이전트」 화면의 **지금 일하는 중**(대화 쪽 시안 11판).
 *
 * - 묶음은 에이전트가 아니라 **스레드**다. 한 스레드에서 여럿이 서로를 부르는 일이 한 카드에 모이고,
 *   멈추는 단위도 스레드다.
 * - 볼 수 있는 채널의 일은 남의 에이전트 것도 보인다. 단추는 할 수 있는 사람에게만 서고, 아무것도 할 수 없는
 *   줄에는 「볼 수만 있다」를 적는다.
 * - 사람이 조종 중인 일은 「모두 멈추기」에서 빼고, 그 줄에는 [조종 끝내기]만 둔다 — 그 터미널은 사람이 지금
 *   쓰고 있을 수 있다.
 * - 못 받은 것을 「없다」로 그리지 않는다.
 */
import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import type { AccountView, AgentActivityView } from '@harkroom/shared';
import { groupTurnsByThread, workingAgents, type AgentTurnGroup, type VisibleTurnsSnapshot } from '../lib/agentTurns';
import { useLocalLanes } from '../lib/localLanes';
import { runningLabel } from '../lib/time';
import { useLocale, useT } from '../i18n/useT';
import { ConfirmDialog } from './ConfirmDialog';
import { Identity } from './Identity';
import { RequesterChip } from './RequesterChip';
import { canOpenTerminal } from './TerminalChip';
import { ActionButton } from './ui/ActionButton';
import { EmptyState, ErrorState, LoadingState } from './ui/PaneState';

/** 멈추라고 한 뒤 이만큼 지나도 줄이 남아 있으면 단추를 돌려준다 — 전달만 되고 끝나지 않은 것일 수 있다. */
const STOPPING_MS = 20_000;

/** 남의 일에는 세션 id 가 오지 않는다. */
const keyOf = (turn: AgentActivityView): string =>
  turn.sessionId ?? `${turn.agentAccountId}/${turn.threadRootId ?? turn.channelId}/${turn.startedAt}`;

const isDriven = (turn: AgentActivityView): boolean => turn.mode === 'interactive';
const canStop = (turn: AgentActivityView): boolean => !!turn.sessionId && (turn.owned || turn.canStop === true);
/** 여럿을 한 번에 멈출 때 들어가는 일. 사람이 조종 중인 것은 뺀다. */
const stoppable = (turns: readonly AgentActivityView[]): AgentActivityView[] => turns.filter((x) => canStop(x) && !isDriven(x));

export const accountName = (account: AccountView | undefined): string | null => account?.displayName || account?.handle || null;

export function AgentTurns({ snapshot, accounts, me, placeOf, titleOf, onOpenThread, onStop, onOpenTerminal, onRetry, now = Date.now() }: {
  snapshot: VisibleTurnsSnapshot;
  accounts: Record<string, AccountView>;
  me: AccountView | null;
  /** 채널·DM 의 이름. 모르면 `null` — id 를 대신 적지 않는다. */
  placeOf: (channelId: string) => string | null;
  /** 스레드 제목. 아직 못 받았거나 없으면 `null`. */
  titleOf: (threadRootId: string) => string | null;
  onOpenThread: (threadRootId: string) => void;
  /** 다 전했으면 참. 거짓이면 까닭은 부른 쪽이 알린다. */
  onStop: (turns: AgentActivityView[]) => Promise<boolean>;
  onOpenTerminal: (turn: AgentActivityView) => void;
  onRetry: () => void;
  now?: number;
}) {
  const t = useT();
  const locale = useLocale();
  const lanes = useLocalLanes();
  const [confirmAll, setConfirmAll] = useState(false);
  const [choosing, setChoosing] = useState<string | null>(null);
  const [endControl, setEndControl] = useState<AgentActivityView | null>(null);
  /** 멈추라고 한 일 → 말한 시각. 줄은 다음 목록에서 사라진다. */
  const [asked, setAsked] = useState<ReadonlyMap<string, number>>(new Map());

  const turns = snapshot.kind === 'known' ? snapshot.turns : [];
  const isStopping = (turn: AgentActivityView): boolean => {
    const at = asked.get(keyOf(turn));
    return at !== undefined && Date.now() - at < STOPPING_MS;
  };
  const stop = async (list: AgentActivityView[]) => {
    const keys = list.map(keyOf);
    setChoosing(null);
    setConfirmAll(false);
    setEndControl(null);
    setAsked((prev) => new Map([...prev, ...keys.map((k) => [k, Date.now()] as const)]));
    if (await onStop(list)) return;
    setAsked((prev) => new Map([...prev].filter(([k]) => !keys.includes(k))));
  };

  const groups = groupTurnsByThread(turns);
  const all = stoppable(turns).filter((x) => x.owned && !isStopping(x));
  const drivenMine = turns.filter((x) => isDriven(x) && x.owned).length;
  const oldest = Math.min(...turns.map((x) => Date.parse(x.startedAt)).filter(Number.isFinite));
  const scope = me?.isAdmin ? 'all' : 'mine';

  return (
    <section data-testid="agent-turns" aria-labelledby="agent-turns-title">
      {/* 선은 화면 끝까지, 내용은 960px 까지(내 차례 화면과 같은 상한). */}
      <header className="border-b border-border">
      <div className="flex max-w-[960px] flex-wrap items-center gap-x-3 gap-y-2 px-5 py-3">
        <h2 id="agent-turns-title" className="text-name font-semibold text-fg">{t('agentTurns.title')}</h2>
        {turns.length > 0 && (
          <p data-testid="agent-turns-subline" className="text-sub text-fg-muted">
            {t('agentTurns.subline', { agents: workingAgents(turns).length, n: turns.length, threads: groups.length })}
            {Number.isFinite(oldest) && ` · ${t('agentTurns.oldest', { oldest: runningLabel(Math.max(0, now - oldest), locale, t) })}`}
          </p>
        )}
        {all.length > 1 && (
          <span className="ml-auto">
            <ActionButton variant="danger" size="sm" data-testid="agent-turns-cancel-all" aria-expanded={confirmAll} onClick={() => setConfirmAll((v) => !v)}>
              {t(scope === 'all' ? 'agentTurns.cancelAll' : 'agentTurns.cancelAllMine')}
            </ActionButton>
          </span>
        )}
      </div>
      </header>

      <div className="max-w-[960px]">
      {confirmAll && all.length > 0 && (
        <StopAllBox
          title={t(scope === 'all' ? 'agentTurns.cancelAllTitle' : 'agentTurns.cancelAllMineTitle', { n: all.length })}
          detail={[t('agentTurns.cancelDetail'), ...(drivenMine ? [t('agentTurns.cancelSkips', { n: drivenMine })] : [])].join(' ')}
          confirm={t('agentTurns.cancelAllConfirm', { n: all.length })}
          onConfirm={() => { void stop(all); }}
          onCancel={() => setConfirmAll(false)}
        />
      )}
      {endControl && (
        <ConfirmDialog
          title={t('agentTurns.endControlTitle', { handle: accounts[endControl.agentAccountId]?.handle ?? '…' })}
          detail={t('agentTurns.endControlDetail')}
          confirmLabel={t('agentTurns.endControlConfirm')}
          cancelLabel={t('agentTurns.cancelKeep')}
          danger
          onConfirm={() => { void stop([endControl]); }}
          onCancel={() => setEndControl(null)}
        />
      )}

      <div className="flex flex-col gap-3 px-5 py-4">
        {snapshot.kind === 'checking' && <LoadingState testId="agent-turns-checking" label={t('agentTurns.checking')} shape="cards" count={2} />}
        {snapshot.kind === 'unknown' && (
          <ErrorState
            testId="agent-turns-unknown"
            title={t('agentTurns.unknown')}
            detail={t('agentTurns.unknownHint')}
            raw={{ label: t('agentTurns.unknownRaw'), text: snapshot.reason }}
            action={<ActionButton size="sm" data-testid="agent-turns-retry" onClick={onRetry}>{t('agents.list.retry')}</ActionButton>}
          />
        )}
        {snapshot.kind === 'known' && groups.length === 0 && (
          <EmptyState testId="agent-turns-none" title={t('agentTurns.none')} detail={t('agentTurns.noneHint')} />
        )}
        {groups.map((group) => (
          <ThreadCard key={`${group.channelId}/${group.threadRootId ?? '_root'}`} group={group}
            title={group.threadRootId ? titleOf(group.threadRootId) : null} place={placeOf(group.channelId)} onOpenThread={onOpenThread}>
            {group.turns.map((turn) => {
              const key = keyOf(turn);
              const account = accounts[turn.agentAccountId];
              const startedAt = Date.parse(turn.startedAt);
              const stopping = isStopping(turn);
              const canWatch = !!turn.threadRootId && !isDriven(turn) && canOpenTerminal(account, me);
              const owner = account?.ownerAccountId ?? null;
              // 내가 시켰지만 다른 사람의 일과 함께 돌아 따로 멈출 수 없는 일 — 「볼 수만 있다」 대신 까닭을 적는다. 서버가 그렇다고 답한 때만이고, 칸이 없으면 까닭을 모른다.
              const mixed = !turn.owned && turn.requested === true && turn.canStop === false && !!me && !!turn.requestedBy?.accountIds.includes(me.id);
              const siblings = stoppable(group.turns).filter((x) => !isStopping(x));
              const drivenHere = group.turns.filter(isDriven).length;
              return (
                <li key={key} data-testid={`agent-turn-${key}`} className="border-t border-border px-3 py-2">
                  <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1.5">
                    <span className={`flex min-w-0 flex-1 basis-44 flex-wrap items-center gap-x-2.5 gap-y-1 ${stopping ? 'opacity-60' : ''}`}>
                      <Identity account={account} variant="avatar" className="h-6 w-6 shrink-0" />
                      <span className="max-w-[calc(100%-2.5rem)] truncate text-body font-semibold text-fg" title={accountName(account) ?? undefined}>{accountName(account) ?? t('agentTurns.someone')}</span>
                      <span className="shrink-0 whitespace-nowrap text-sub text-fg-muted">
                        {Number.isFinite(startedAt) ? runningLabel(Math.max(0, now - startedAt), locale, t) : t('agentTurns.startUnknown')}
                      </span>
                      {isDriven(turn) && (
                        <span data-testid={`agent-turn-human-${key}`} className="max-w-full truncate rounded-full border border-border-strong px-2 text-meta font-medium text-fg">
                          {owner && owner === me?.id ? t('agentTurns.humanMe')
                            : owner && accountName(accounts[owner]) ? t('agentTurns.humanName', { name: accountName(accounts[owner])! })
                              : t('agentTurns.human')}
                        </span>
                      )}
                      <RequesterChip by={turn.requestedBy} accounts={accounts} meId={me?.id ?? null} testId={`agent-turn-by-${key}`} />
                      {mixed && <span className="text-sub text-fg-muted break-keep"><span aria-hidden="true">ⓘ </span>{t('requestedTurns.mixed')}</span>}
                    </span>
                    <span className="ml-auto flex shrink-0 items-center gap-2">
                      {stopping ? <span role="status" className="text-sub text-fg-muted">{t('agentTurns.stopping')}</span> : (
                        <>
                          {canWatch && (
                            <ActionButton size="sm" data-testid={`agent-turn-terminal-${key}`} onClick={() => onOpenTerminal(turn)}
                              // API 키로 도는 에이전트(이 기기)는 아직 터미널을 못 연다 — 꺼 두고 까닭을 단다.
                              disabled={lanes.has(turn.agentAccountId)}
                              title={t(lanes.has(turn.agentAccountId) ? 'agents.lane.terminalBlocked' : 'agentTurns.terminalTitle')}>
                              {t('agentTurns.terminal')}
                            </ActionButton>
                          )}
                          {canStop(turn) && (isDriven(turn) ? (
                            <ActionButton size="sm" data-testid={`agent-turn-end-control-${key}`} onClick={() => setEndControl(turn)}>
                              {t('agentTurns.endControl')}
                            </ActionButton>
                          ) : (
                            <ActionButton variant="danger" size="sm" data-testid={`agent-turn-cancel-${key}`} aria-expanded={choosing === key}
                              onClick={() => setChoosing((v) => (v === key ? null : key))}>
                              {t('agentTurns.cancelMore')}
                            </ActionButton>
                          ))}
                          {!canWatch && !canStop(turn) && !mixed && <span className="text-sub text-fg-muted">{t('agentTurns.viewOnly')}</span>}
                        </>
                      )}
                    </span>
                  </div>
                  {choosing === key && !stopping && (
                    <StopChoices
                      testId={`agent-turn-choices-${key}`}
                      label={t('agentTurns.cancel')}
                      note={drivenHere && siblings.length > 1 ? t('agentTurns.cancelThreadSkips', { n: drivenHere }) : null}
                      onClose={() => setChoosing(null)}
                    >
                      <ActionButton variant="danger" size="sm" data-testid={`agent-turn-cancel-one-${key}`} onClick={() => { void stop([turn]); }}>
                        {t('agentTurns.cancelOne')}
                      </ActionButton>
                      {siblings.length > 1 && (
                        <ActionButton variant="danger" size="sm" data-testid={`agent-turn-cancel-thread-${key}`} onClick={() => { void stop(siblings); }}>
                          {t('agentTurns.cancelThread', { n: siblings.length })}
                        </ActionButton>
                      )}
                    </StopChoices>
                  )}
                </li>
              );
            })}
          </ThreadCard>
        ))}
      </div>
      </div>
    </section>
  );
}

function ThreadCard({ group, title, place, onOpenThread, children }: {
  group: AgentTurnGroup;
  title: string | null;
  place: string | null;
  onOpenThread: (threadRootId: string) => void;
  children: ReactNode;
}) {
  const t = useT();
  const root = group.threadRootId;
  // 제목도 채널 이름도 없으면 내가 볼 수 없는 곳이다(관리자에게는 그런 채널의 일도 온다) — 눌러도 열리지 않는다.
  const hidden = !!root && !title && !place;
  const name = title ?? t(hidden ? 'agentWaits.hidden' : root ? 'agentTurns.untitled' : 'agentTurns.noThread');
  return (
    <div data-testid={`agent-turns-group-${group.channelId}-${root ?? 'root'}`} className="rounded-card border border-border bg-surface-raised">
      <div className="flex flex-wrap items-baseline gap-x-2.5 px-3 py-2">
        {root && !hidden ? (
          <button type="button" data-testid={`agent-turns-open-${root}`} onClick={() => onOpenThread(root)}
            className="flex min-w-0 items-baseline gap-1 rounded-sm text-left text-body font-semibold text-fg hover:underline">
            <span className="truncate" title={name}>{name}</span>
            <span aria-hidden="true" className="shrink-0 text-fg-muted">→</span>
          </button>
        ) : <span className="min-w-0 truncate text-body font-semibold text-fg-muted" title={name}>{name}</span>}
        <span className="min-w-0 truncate text-sub text-fg-muted">
          {[place, t('agentTurns.count', { n: group.turns.length })].filter(Boolean).join(' · ')}
        </span>
      </div>
      <ul>{children}</ul>
    </div>
  );
}

/** 열리면 안전한 쪽에 초점이 가고, 닫히면 연 단추로 돌아간다. */
function useStopFocus(onClose: () => void) {
  const safe = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const opener = document.activeElement;
    safe.current?.focus();
    return () => { if (opener instanceof HTMLElement && opener.isConnected) opener.focus(); };
  }, []);
  return {
    safe,
    onKeyDown: (e: React.KeyboardEvent) => {
      if (e.key !== 'Escape' || e.nativeEvent.isComposing) return;
      e.stopPropagation();
      onClose();
    },
  };
}

function StopChoices({ testId, label, note, onClose, children }: { testId: string; label: string; note: string | null; onClose: () => void; children: ReactNode }) {
  const t = useT();
  const { safe, onKeyDown } = useStopFocus(onClose);
  return (
    <div role="group" aria-label={label} data-testid={testId} onKeyDown={onKeyDown} className="mt-2 flex flex-wrap items-center justify-end gap-2">
      {note && <span className="mr-auto text-sub text-fg-muted">{note}</span>}
      {children}
      <ActionButton ref={safe} variant="quiet" size="sm" onClick={onClose}>{t('agentTurns.cancelClose')}</ActionButton>
    </div>
  );
}

function StopAllBox({ title, detail, confirm, onConfirm, onCancel }: { title: string; detail: string; confirm: string; onConfirm: () => void; onCancel: () => void }) {
  const t = useT();
  const { safe, onKeyDown } = useStopFocus(onCancel);
  const titleId = useId();
  const detailId = useId();
  return (
    <div role="alertdialog" aria-labelledby={titleId} aria-describedby={detailId} data-testid="agent-turns-confirm-all" onKeyDown={onKeyDown}
      className="mx-5 mt-4 rounded-card border border-danger-border bg-surface-raised px-4 py-3">
      <p id={titleId} className="text-body font-semibold text-fg">{title}</p>
      <p id={detailId} className="mt-1 text-sub text-fg-muted break-keep [overflow-wrap:anywhere]">{detail}</p>
      <div className="mt-3 flex flex-wrap justify-end gap-2">
        <ActionButton ref={safe} size="sm" data-testid="agent-turns-confirm-cancel" onClick={onCancel}>{t('agentTurns.cancelKeep')}</ActionButton>
        <ActionButton variant="danger-solid" size="sm" data-testid="agent-turns-confirm-ok" onClick={onConfirm}>{confirm}</ActionButton>
      </div>
    </div>
  );
}

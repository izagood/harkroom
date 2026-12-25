import { useCallback, useEffect, useRef, useState } from 'react';
import type { AgentActivityView } from '@harkroom/shared';
import type { ThreadRead } from '../lib/threadTurns';
import { requestedTurns, stillRunning, stopOutcome, type RequestedTurn, type StopPhase } from '../lib/requestedTurns';
import { useT } from '../i18n/useT';
import { ConfirmDialog } from './ConfirmDialog';

/** 서버가 받았다는 답(202) 뒤 이만큼 지나도 턴이 남아 있으면 「아직 멈추지 않았다」로 바꾼다. */
export const STOP_LATE_MS = 30_000;
/** 「멈췄다」·「이미 끝났다」가 서 있는 시간. */
export const STOP_DONE_MS = 5_000;
/** 네 줄부터는 이만큼만 보이고 나머지는 접는다. */
const SHOWN = 3;

type Action = { turn: RequestedTurn; phase: StopPhase };

/**
 * 스레드 작성창 위의 「내가 시킨 일」 줄 — 남의 에이전트에게 시킨 일을 그 자리에서 멈춘다(시안: 계획 s79).
 * 서버의 접수 답은 「멈추는 중」이고, 턴이 목록에서 사라져야 「멈췄다」다. 터미널 단추는 두지 않는다.
 */
export function RequestedTurns({ read, rootId, handleOf, stop }: {
  read: ThreadRead<AgentActivityView[]>;
  rootId: string;
  handleOf: (id: string) => string;
  stop: (sessionId: string) => Promise<unknown>;
}) {
  const t = useT();
  const [actions, setActions] = useState<Record<string, Action>>({});
  const [confirm, setConfirm] = useState<RequestedTurn | null>(null);
  const [all, setAll] = useState(false);
  const timers = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const rows = read.kind === 'known' ? read.value : null;

  const after = useCallback((agentId: string, ms: number, run: () => void) => {
    const prev = timers.current.get(agentId);
    if (prev !== undefined) clearTimeout(prev);
    timers.current.set(agentId, setTimeout(run, ms));
  }, []);
  const drop = useCallback((agentId: string) => {
    setActions(({ [agentId]: _gone, ...rest }) => rest);
  }, []);
  const settle = useCallback((turn: RequestedTurn, phase: StopPhase) => {
    setActions((a) => ({ ...a, [turn.agentId]: { turn, phase } }));
    if (phase === 'stopped' || phase === 'ended') after(turn.agentId, STOP_DONE_MS, () => drop(turn.agentId));
  }, [after, drop]);

  useEffect(() => {
    const held = timers.current;
    return () => { for (const id of held.values()) clearTimeout(id); held.clear(); };
  }, []);

  // 새로 읽은 목록에서 멈추라고 한 턴이 사라졌는지 본다. 못 읽은 동안에는 아무 말도 바꾸지 않는다.
  useEffect(() => {
    if (!rows) return;
    for (const { turn, phase } of Object.values(actions)) {
      if (phase === 'stopped' || phase === 'ended' || stillRunning(rows, rootId, turn)) continue;
      if (phase === 'stopping' || phase === 'late') settle(turn, 'stopped');
      else drop(turn.agentId);
    }
  }, [rows, rootId, actions, settle, drop]);

  const send = useCallback(async (turn: RequestedTurn) => {
    settle(turn, 'stopping');
    after(turn.agentId, STOP_LATE_MS, () => {
      setActions((a) => (a[turn.agentId]?.phase === 'stopping' ? { ...a, [turn.agentId]: { turn, phase: 'late' } } : a));
    });
    const phase = stopOutcome(await Promise.allSettled(turn.sessionIds.map((id) => stop(id))));
    if (phase !== 'stopping' && timers.current.has(turn.agentId)) settle(turn, phase);
  }, [after, settle, stop]);

  const live = rows ? requestedTurns(rows, rootId) : [];
  const lines: { turn: RequestedTurn; phase: StopPhase | null }[] = [
    ...Object.values(actions),
    ...live.filter((l) => !actions[l.agentId]).map((turn) => ({ turn, phase: null })),
  ].sort((a, b) => a.turn.startedAt.localeCompare(b.turn.startedAt));
  if (lines.length === 0) return null;
  const shown = all || lines.length <= SHOWN ? lines : lines.slice(0, SHOWN);

  return (
    <div data-testid="requested-turns" aria-live="polite" className="shrink-0">
      {shown.map(({ turn, phase }) => (
        <Line
          key={turn.agentId}
          turn={turn}
          phase={phase}
          handle={handleOf(turn.agentId)}
          onStop={() => setConfirm(turn)}
          onAgain={() => { void send(turn); }}
        />
      ))}
      {shown.length < lines.length && (
        <button
          type="button"
          data-testid="requested-turns-more"
          className="w-full border-t border-border bg-surface-sunken px-4 py-1 text-left text-meta text-fg-muted hover:bg-surface-hover"
          onClick={() => setAll(true)}
        >
          {t('requestedTurns.more', { n: lines.length - shown.length })}
        </button>
      )}
      {confirm && (
        <ConfirmDialog
          title={t('requestedTurns.confirmTitle', { name: handleOf(confirm.agentId) })}
          detailKind="note"
          detail={(
            <>
              <span className="block">{t('requestedTurns.confirmMine')}</span>
              <span className="mt-1 block">{t('requestedTurns.confirmOthers')}</span>
            </>
          )}
          confirmLabel={t('agentTurns.cancel')}
          cancelLabel={t('requestedTurns.keep')}
          danger
          onConfirm={() => { const turn = confirm; setConfirm(null); void send(turn); }}
          onCancel={() => setConfirm(null)}
        />
      )}
    </div>
  );
}

const BAD: ReadonlySet<StopPhase> = new Set<StopPhase>(['late', 'offline', 'outdated', 'denied', 'unsent']);

function Line({ turn, phase, handle, onStop, onAgain }: {
  turn: RequestedTurn;
  phase: StopPhase | null;
  handle: string;
  onStop: () => void;
  onAgain: () => void;
}) {
  const t = useT();
  const minutes = Math.floor((Date.now() - Date.parse(turn.startedAt)) / 60_000);
  const mixed = phase === null && turn.sessionIds.length === 0;
  const bad = phase !== null && BAD.has(phase);
  const text = phase !== null
    ? t(`requestedTurns.${phase}`)
    : mixed
      ? `${t('requestedTurns.mine')} · ${t('requestedTurns.mixed')}`
      : [t('requestedTurns.mine'), t('requestedTurns.working'), ...(minutes >= 1 ? [t('requestedTurns.minutes', { n: minutes })] : [])].join(' · ');
  const again = phase === 'late' ? t('requestedTurns.stopAgain')
    : phase === 'offline' || phase === 'unsent' ? t('requestedTurns.retry') : null;
  return (
    <div
      data-testid={`requested-turn-${turn.agentId}`}
      data-phase={phase ?? (mixed ? 'mixed' : 'working')}
      className={`flex min-h-10 items-center gap-2 border-t border-border py-1.5 pl-4 pr-2 text-meta ${bad ? 'bg-warning-surface' : 'bg-surface-sunken'}`}
    >
      <Mark phase={phase} mixed={mixed} />
      <span className="min-w-0 flex-1 break-keep [overflow-wrap:anywhere]">
        <span className="font-semibold text-fg-agent">@{handle}</span>{' '}
        <span className={bad ? 'text-fg' : 'text-fg-muted'}>{text}</span>
      </span>
      {phase === null && !mixed && (
        <button
          type="button"
          data-testid={`requested-turn-stop-${turn.agentId}`}
          aria-label={t('requestedTurns.stopAria', { name: handle })}
          className="shrink-0 whitespace-nowrap rounded-row border border-danger-border bg-surface-raised px-2.5 py-1 font-semibold text-danger hover:bg-danger-surface"
          onClick={onStop}
        >
          <span aria-hidden="true">■ </span>{t('agentTurns.cancel')}
        </button>
      )}
      {again && (
        <button
          type="button"
          data-testid={`requested-turn-again-${turn.agentId}`}
          className={`shrink-0 whitespace-nowrap rounded-row border bg-surface-raised px-2.5 py-1 ${phase === 'late'
            ? 'border-danger-border font-semibold text-danger hover:bg-danger-surface'
            : 'border-border-strong text-fg hover:bg-surface-hover'}`}
          onClick={onAgain}
        >
          {again}
        </button>
      )}
    </div>
  );
}

/** 상태마다 모양이 다르다 — 색을 몰라도 가려진다. */
function Mark({ phase, mixed }: { phase: StopPhase | null; mixed: boolean }) {
  if (!mixed && (phase === null || phase === 'stopping')) {
    return <span aria-hidden="true" className="size-4 shrink-0 rounded-full border-2 border-border-strong border-t-fg motion-safe:animate-spin" />;
  }
  const bad = phase !== null && BAD.has(phase);
  const glyph = bad ? '!' : phase === 'stopped' ? '✓' : phase === 'ended' ? '–' : 'i';
  return (
    <span
      aria-hidden="true"
      className={`grid size-4 shrink-0 place-items-center border font-bold leading-none ${bad ? 'rounded-sm border-warning text-warning' : 'rounded-full border-fg-muted text-fg'}`}
    >
      {glyph}
    </span>
  );
}

/**
 * 왼쪽 메뉴 「에이전트」 칸의 돌고 있는 일의 수 — 이름 밑 칩과, 마우스를 올리거나 키보드로 고르면 뜨는 창.
 *
 * - 칩은 **일의 수**다: 한 에이전트가 셋을 돌리면 셋이다. 「에이전트」 화면 머리의 건수와 같다.
 *   누가 몇 건을 돌리는지는 창이 적는다.
 * - 칩은 **늘 같은 높이**로 선다. 수가 바뀌거나 아직 몰라도 아래 칸이 움직이지 않는다.
 * - 0 과 「모름」을 가른다: 0 은 빈 점과 「0」, 못 읽었거나 끊기면 점선 「?」다.
 * - 안 읽음 배지(꽉 찬 주황, 아이콘 오른쪽 위)와 자리·모양·색이 모두 다르다. 표식은 스레드의 「일하는 중」과 같다.
 * - 창은 `body` 에 그린다 — 칸 목록이 스크롤 상자라 안에 두면 메뉴 폭에서 잘린다.
 */
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from 'react';
import { createPortal } from 'react-dom';
import { useActiveStore } from '../state/communities';
import { useWorkingAgents, type WorkingAgentsSnapshot } from '../lib/agentTurns';
import { runningLabel } from '../lib/time';
import { useLocale, useT } from '../i18n/useT';
import { HOVER_CLOSE_MS, HOVER_OPEN_MS } from './CommunitySwitcher';
import { Identity } from './Identity';
import { WorkingDots } from './ui/StateChip';

/** 창에 이름을 적는 에이전트 수의 상한. 낮은 창에서는 더 줄고, 나머지는 「외 에이전트 N개」다. */
export const RAIL_AGENTS_SHOWN = 8;

/** 창이 화면 위아래로 넘치지 않게 비우는 틈. */
const EDGE_PX = 8;

export function RailAgents({ name, children }: {
  /** 칸의 접근 이름(「에이전트」). */
  name: string;
  children: (agents: {
    close: () => void;
    button: { fullName: string; chip: ReactNode; describedBy: string | undefined; buttonRef: Ref<HTMLButtonElement> };
  }) => ReactNode;
}) {
  const t = useT();
  const working = useWorkingAgents();
  const [at, setAt] = useState<{ left: number; top: number } | null>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const tipId = useId();

  const later = useCallback((ms: number, run: () => void): void => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => { timer.current = null; run(); }, ms);
  }, []);
  const cancel = useCallback((): void => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
  }, []);
  const open = useCallback((): void => {
    cancel();
    const box = buttonRef.current?.getBoundingClientRect();
    // 칸 오른쪽 끝에서 메뉴 경계(8px)를 지나 6px 띄운다 — 커뮤니티 전환 창과 같은 틈이다.
    if (box) setAt({ left: box.right + 14, top: box.top });
  }, [cancel]);
  const close = useCallback((): void => { cancel(); setAt(null); }, [cancel]);
  useEffect(() => cancel, [cancel]);

  const shown = at !== null;
  useEffect(() => {
    if (!shown) return;
    const onKey = (e: KeyboardEvent): void => { if (e.key === 'Escape') close(); };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [shown, close]);

  const said = working.kind === 'known'
    ? t('rail.agents.working', { count: working.tasks })
    : working.kind === 'unknown' ? t('rail.agents.unknown') : null;

  return (
    <div
      onMouseEnter={() => { if (shown) cancel(); else later(HOVER_OPEN_MS, open); }}
      onMouseLeave={() => { if (shown) later(HOVER_CLOSE_MS, close); else cancel(); }}
      // 마우스로 눌러서 온 초점에는 열지 않는다 — 누르면 화면이 바뀌고 창이 그 위에 남는다.
      onFocus={(e) => { if (e.target.matches(':focus-visible')) open(); }}
      onBlur={close}
    >
      {children({
        close,
        button: {
          fullName: said ? t('rail.cell.withCount', { name, count: said }) : name,
          chip: <WorkingChip working={working} />,
          describedBy: shown ? tipId : undefined,
          buttonRef,
        },
      })}
      {at && createPortal(<WorkingTip id={tipId} at={at} working={working} />, document.body)}
    </div>
  );
}

function WorkingChip({ working }: { working: WorkingAgentsSnapshot }) {
  const count = working.kind === 'known' ? working.tasks : null;
  const state = count === null ? working.kind : count === 0 ? 'zero' : 'working';
  const look = {
    checking: '',
    unknown: 'border border-dashed border-fg-muted px-2 font-semibold text-fg-muted',
    zero: 'px-1 text-fg-muted',
    working: 'bg-state-active-surface px-1 font-semibold text-state-active',
    known: '',
  }[state];
  return (
    <span
      aria-hidden="true"
      data-testid="rail-agents-working"
      data-state={state}
      className={`mt-[3px] flex h-4 items-center justify-center gap-[3px] whitespace-nowrap rounded-full text-meta leading-none tabular-nums ${look}`}
    >
      {state === 'unknown' && '?'}
      {state === 'zero' && <><IdleDots />0</>}
      {state === 'working' && count !== null && <><WorkingDots />{count > 99 ? '99+' : count}</>}
    </span>
  );
}

/** 일하는 에이전트가 없을 때의 점 셋 — 속이 비고 움직이지 않는다. */
function IdleDots() {
  return (
    <span className="inline-flex shrink-0 gap-0.5">
      {[0, 1, 2].map((i) => <span key={i} className="size-1 rounded-full border border-current" />)}
    </span>
  );
}

function WorkingTip({ id, at, working }: { id: string; at: { left: number; top: number }; working: WorkingAgentsSnapshot }) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const box = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(at.top);
  const agents = working.kind === 'known' ? working.agents : [];
  const tasks = working.kind === 'known' ? working.tasks : 0;
  const [windowHeight, setWindowHeight] = useState(window.innerHeight);
  useEffect(() => {
    const onResize = (): void => setWindowHeight(window.innerHeight);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);
  // 이름을 몇 줄 뺐는지는 그 에이전트 수·그 창 높이에서만 맞다 — 둘 중 하나가 바뀌면 상한부터 다시 잰다.
  const fitKey = `${agents.length}:${windowHeight}`;
  const [fit, setFit] = useState({ key: fitKey, rows: RAIL_AGENTS_SHOWN });
  const rows = Math.min(agents.length, fit.key === fitKey ? fit.rows : RAIL_AGENTS_SHOWN);
  // 창에 다 안 들어가면 넘친 만큼 이름을 빼고(「외 에이전트 N개」에 더해진다), 아래 끝에 맞춰 올린다. 그리기 전에 끝난다.
  // 이름을 빼면서 「외 에이전트 N개」 줄이 새로 생기면 한 번 더 넘칠 수 있어, 들어갈 때까지 다시 잰다.
  useLayoutEffect(() => {
    const height = box.current?.offsetHeight ?? 0;
    const over = height - (windowHeight - EDGE_PX * 2);
    const rowHeight = box.current?.querySelector('li')?.offsetHeight ?? 0;
    if (over > 0 && rowHeight > 0) {
      setFit({ key: fitKey, rows: Math.max(0, rows - Math.ceil(over / rowHeight)) });
      return;
    }
    setTop(Math.max(EDGE_PX, Math.min(at.top, windowHeight - height - EDGE_PX)));
  }, [at.top, fitKey, rows, windowHeight, working.kind]);
  const now = Date.now();
  const head = working.kind === 'unknown' ? t('agentTurns.unknown')
    : working.kind === 'checking' ? t('agentTurns.checking')
      : agents.length ? t('rail.agents.title', { agents: agents.length, n: tasks }) : t('agentTurns.none');

  return (
    <div
      ref={box}
      id={id}
      role="tooltip"
      data-testid="rail-agents-tip"
      style={{ left: at.left, top }}
      className="fixed z-50 w-[300px] rounded-card bg-surface-raised px-3 py-2.5 text-sub text-fg shadow-float"
    >
      <p className="flex items-center gap-2 font-semibold">
        {agents.length > 0 && <span className="flex shrink-0 text-state-active"><WorkingDots /></span>}
        {head}
      </p>
      {working.kind === 'unknown' && <p className="mt-1 break-keep text-fg-muted">{t('agentTurns.unknownHint')}</p>}
      {rows > 0 && (
        <ul className="mt-1">
          {agents.slice(0, rows).map((agent) => {
            const account = accounts[agent.agentAccountId];
            return (
              <li key={agent.agentAccountId} data-testid="rail-agents-row" className="flex min-w-0 items-center gap-2 py-1">
                <Identity account={account} variant="avatar" className="h-6 w-6 shrink-0" />
                <span className="min-w-0 flex-1 truncate font-semibold">
                  {account?.displayName || account?.handle || t('agentTurns.someone')}
                </span>
                <span className="shrink-0 whitespace-nowrap text-meta text-fg-muted">
                  {t('rail.agents.row', {
                    count: agent.tasks,
                    time: agent.since === null ? t('agentTurns.startUnknown')
                      : now - agent.since < 60_000 ? t('time.justNow') : runningLabel(now - agent.since, locale, t),
                  })}
                </span>
              </li>
            );
          })}
        </ul>
      )}
      {agents.length > rows && (
        <p data-testid="rail-agents-more" className="py-1 text-fg-muted">
          {t('rail.agents.more', { count: agents.length - rows, n: agents.slice(rows).reduce((sum, a) => sum + a.tasks, 0) })}
        </p>
      )}
      <p className="mt-1.5 border-t border-border pt-1.5 text-meta text-fg-muted">{t('rail.agents.hint')}</p>
    </div>
  );
}

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import type { AttachmentRow, ThreadPlanProgress } from '@harkroom/shared';
import { useWindowPreview, useWindowTerminal, useWindowView } from '../state/windowView';
import { openWindow } from '../lib/windowActions';
import { useThreadPlanPanel, type ThreadPlanPanel } from '../lib/useThreadPlanPanel';
import { MAX_SIDE_WIDTH, MIN_SIDE_WIDTH, MIN_THREAD_WIDTH, paneMaxWidth, paneStorage } from '../lib/prefs';
import { useT } from '../i18n/useT';
import { ArtifactPanel } from './ArtifactPreview';
import { PaneResizer } from './PaneResizer';
import { PlanBody } from './PlanBody';
import { TerminalPanel } from './TerminalPanel';
import { IconButton } from './ui/ActionButton';
import { CrossGlyph } from './ui/glyphs';

/** 스레드 칸이 이보다 넓으면 대화 곁에 서고, 좁으면 대화를 덮는다(시안 6판: 대화 580 + 옆 칸 380). */
export const SIDE_DOCK_MIN = 960;

export type SideTab = 'plan' | 'terminal' | 'preview';
export interface SideTerminal { id: string; handle: string; blocked: boolean; current: boolean; open: () => void }

export interface ThreadSideState {
  docked: boolean;
  /** 곁에 설 때 실제로 서는 폭 — 사람이 끈 값을 대화에 남길 폭까지만 쓴다. */
  width: number;
  setWidth: (next: number) => void;
  /** 보이는 탭. 아무것도 안 열렸으면 `null` — 칸이 서지 않는다. */
  active: SideTab | null;
  plan: ThreadPlanPanel;
  togglePlan: () => void;
  select: (tab: SideTab) => void;
  close: () => void;
  terminals: readonly SideTerminal[];
  latestPreview: AttachmentRow | null;
  canOpen: Record<SideTab, boolean>;
}

/**
 * 스레드의 옆 칸 하나 — 계획 · 터미널 · 미리보기를 탭으로 바꿔 본다(시안 6판). 셋을 나란히 두면 대화가 눌린다.
 * 여는 길은 그대로다: 계획은 머리 버튼, 터미널·미리보기는 이 창의 자리(`useWindowTerminal`·`useWindowPreview`)에
 * **이 스레드 것이** 들어오면 앞에 선다.
 */
export function useThreadSide({ rootId, progress, paneWidth, terminals, latestPreview }: {
  rootId: string;
  progress: ThreadPlanProgress | null | undefined;
  /** 스레드 칸의 폭. 재기 전(`null`)은 넓은 것으로 본다. */
  paneWidth: number | null;
  terminals: readonly SideTerminal[];
  latestPreview: AttachmentRow | null;
}): ThreadSideState {
  const docked = paneWidth === null || paneWidth >= SIDE_DOCK_MIN;
  const [chosen, setChosen] = useState(() => paneStorage.loadSideWidth());
  // 참조가 바뀌면 `PaneResizer` 가 끌기를 끝낸 것으로 본다 — 고정해 둔다.
  const setWidth = useCallback((next: number) => { setChosen(next); paneStorage.saveSideWidth(next); }, []);
  // 저장한 폭이 지금 자리보다 넓으면 서는 폭은 줄어든다. 끌기의 원점도 이 값이어야 선이 손을 바로 따라온다.
  const width = paneWidth === null ? chosen : Math.min(chosen, Math.max(MIN_SIDE_WIDTH, paneWidth - MIN_THREAD_WIDTH));
  const plan = useThreadPlanPanel(rootId, progress, docked);
  const terminal = useWindowTerminal();
  const preview = useWindowPreview();
  const target = terminal.target?.threadRootId === rootId ? terminal.target : null;
  const attachment = preview.from === 'thread' ? preview.attachment : null;
  const [tab, setTab] = useState<SideTab>('plan');
  // 에이전트가 여럿이면 탭을 눌렀을 때 누구 것을 열지 먼저 고른다 — 터미널 열기는 새 턴을 띄울 수 있어 대신 고르지 않는다.
  const [picking, setPicking] = useState(false);
  useLayoutEffect(() => { setPicking(false); }, [rootId]);

  // 사람이 방금 연 것이 앞에 선다. 저절로 열린 계획은 보던 터미널·미리보기를 밀어내지 않는다.
  useLayoutEffect(() => { if (plan.asked > 0) setTab('plan'); }, [plan.asked]);
  useLayoutEffect(() => { if (target) { setPicking(false); setTab('terminal'); } }, [target]);
  useLayoutEffect(() => { if (attachment) setTab('preview'); }, [attachment]);

  const isOpen: Record<SideTab, boolean> = { plan: plan.isOpen, terminal: !!target || picking, preview: !!attachment };
  const active = isOpen[tab] ? tab : (['plan', 'terminal', 'preview'] as const).find((x) => isOpen[x]) ?? null;
  const usable = terminals.filter((x) => !x.blocked);
  return {
    docked,
    width,
    setWidth,
    active,
    plan,
    togglePlan: () => { if (active === 'plan') plan.close(); else plan.open(); },
    select: (next) => {
      setTab(next);
      if (isOpen[next]) return;
      if (next === 'plan') plan.open();
      else if (next === 'preview') { if (latestPreview) preview.open(latestPreview, 'thread'); }
      else if (usable.length === 1) usable[0]!.open();
      else setPicking(true);
    },
    close: () => {
      setPicking(false);
      if (plan.isOpen) plan.close();
      if (target) terminal.close();
      if (attachment) preview.close();
    },
    terminals: usable,
    latestPreview,
    canOpen: {
      plan: plan.isOpen || (plan.shown && !!plan.plan && !plan.popped),
      terminal: isOpen.terminal || usable.length > 0,
      preview: !!attachment || !!latestPreview,
    },
  };
}

const TABS = [
  { tab: 'plan', label: 'thread.side.plan', none: 'thread.side.plan.none' },
  { tab: 'terminal', label: 'thread.side.terminal', none: 'thread.side.terminal.none' },
  { tab: 'preview', label: 'thread.side.preview', none: 'thread.side.preview.none' },
] as const;

/**
 * 옆 칸이 대화를 덮는 동안의 포커스. 뒤의 대화는 `inert` 라 그대로 두면 포커스가 사라지고 Esc 도 닿지 않는다.
 * 덮으면 옆 칸으로 옮기고, 닫으면 연 자리로 돌려준다. 곁에 설 때는 대화를 계속 쓰므로 건드리지 않는다.
 */
function useCoverFocus(ref: { readonly current: HTMLElement | null }, covering: boolean, active: SideTab | null) {
  const opener = useRef<HTMLElement | null>(null);
  const last = useRef<SideTab | null>(null);
  if (active !== null) last.current = active;
  // 그리자마자 적어 둔다 — 브라우저는 `inert` 가 된 자리의 포커스를 곧 거둔다.
  useLayoutEffect(() => {
    if (!covering) return;
    const now = ref.current?.ownerDocument.activeElement;
    opener.current = now && 'focus' in now && now !== now.ownerDocument.body && !ref.current!.contains(now) ? now as HTMLElement : null;
  }, [covering, ref]);
  const was = useRef(false);
  useEffect(() => {
    const el = ref.current;
    if (!el || was.current === covering) return;
    was.current = covering;
    const doc = el.ownerDocument;
    if (covering) {
      if (!el.contains(doc.activeElement)) el.focus({ preventScroll: true });
      return;
    }
    if (active !== null) return;
    const from = opener.current;
    opener.current = null;
    // 대화의 다른 곳이 이미 포커스를 받았으면 뺏지 않는다.
    const now = doc.activeElement;
    if (now && now !== doc.body && !el.contains(now)) return;
    // 미리보기 카드로 열었으면 돌려주는 일은 `ArtifactPanel` 이 한다(마우스로 연 카드에는 테두리를 남기지 않는다).
    if (from?.closest('[data-testid="artifact-card"]')) return;
    if (from?.isConnected) { from.focus({ preventScroll: true }); return; }
    // WebKit 은 마우스로 누른 버튼에 포커스를 주지 않고, 메뉴에서 열었으면 그 항목은 사라졌다 — 머리의 버튼으로 간다.
    const id = last.current === 'plan' ? 'plan-button' : 'thread-menu';
    el.parentElement?.querySelector<HTMLElement>(`[data-testid="${id}"]`)?.focus({ preventScroll: true });
  }, [covering, active, ref]);
}

export function ThreadSide({ side }: { side: ThreadSideState }) {
  const t = useT();
  const view = useWindowView();
  const terminal = useWindowTerminal();
  const preview = useWindowPreview();
  const { active, docked, plan } = side;
  const popPreview = () => {
    const attachment = preview.attachment;
    if (!attachment || !view.channelId) return;
    const r = openWindow({ kind: 'artifact', channelId: view.channelId, attachmentId: attachment.id }, { attachment });
    // 닫기는 다음 프레임이다 — 까닭은 `ArtifactPreview` 의 ⧉ 주석(WKWebView 스크롤 어긋남).
    if (r.kind === 'opened' || r.kind === 'focused') requestAnimationFrame(() => preview.close());
  };
  const popOut = active === 'plan' ? { run: plan.popOut, label: t('plan.window.open'), testId: 'plan-pop-out' }
    : active === 'preview' && preview.attachment ? { run: popPreview, label: t('window.openArtifact'), testId: 'artifact-pop-out' }
      : null;
  const ref = useRef<HTMLElement>(null);
  useCoverFocus(ref, active !== null && !docked, active);
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== 'Escape' || e.defaultPrevented) return;
    // 미리보기의 Esc 는 그 패널이 받는다(창 전체로 펼친 것부터 접는다). 터미널 안의 Esc 는 터미널 입력이다.
    if (active === 'preview' || (e.target as Element).closest('[data-testid="terminal-host"]')) return;
    if (docked && active !== 'plan') return;
    e.stopPropagation();
    if (docked) plan.close(); else side.close();
  };
  return (
    <aside
      ref={ref}
      tabIndex={-1}
      onKeyDown={onKeyDown}
      data-testid="thread-side"
      data-mode={docked ? 'docked' : 'cover'}
      aria-label={t('thread.side.label')}
      hidden={active === null}
      // 덮을 때도 z 를 주지 않는다 — 쌓임 칸이 생기면 미리보기의 ⤢(창 전체)가 이 칸 안에 갇힌다. 뒤의 대화는 부모가 감춘다.
      className={active === null ? 'hidden' : `flex min-h-0 flex-col bg-surface-raised ${docked ? 'relative shrink-0 border-l border-border' : 'absolute inset-0'}`}
      // 칸 자체가 받는 포커스에는 테두리를 그리지 않는다 — 마우스로 열어도 화면 전체에 선이 선다. 안의 버튼은 그대로 그린다.
      style={{ outline: 'none', ...(docked ? { width: side.width, maxWidth: paneMaxWidth(MIN_SIDE_WIDTH, MIN_THREAD_WIDTH) } : {}) }}
    >
      {docked && active !== null && (
        <PaneResizer
          label={t('thread.side.resize')}
          width={side.width}
          min={MIN_SIDE_WIDTH}
          max={MAX_SIDE_WIDTH}
          minRoomLeft={MIN_THREAD_WIDTH}
          onWidth={side.setWidth}
        />
      )}
      <div className="flex h-[52px] shrink-0 items-center gap-2 border-b border-border pl-3 pr-3.5">
        <div role="tablist" aria-label={t('thread.side.label')} className="flex shrink-0 rounded-row bg-surface-sunken p-0.5 text-sub">
          {TABS.map(({ tab, label, none }) => (
            <button
              key={tab}
              type="button"
              role="tab"
              data-testid={`thread-side-tab-${tab}`}
              aria-selected={active === tab}
              disabled={!side.canOpen[tab]}
              title={side.canOpen[tab] ? undefined : t(none)}
              onClick={() => side.select(tab)}
              className="h-[24px] rounded-row px-2.5 text-fg-muted enabled:hover:text-fg disabled:opacity-50 aria-selected:bg-surface-raised aria-selected:font-semibold aria-selected:text-fg aria-selected:shadow-float"
            >
              {t(label)}
            </button>
          ))}
        </div>
        {!docked && <span data-testid="thread-side-cover-note" className="min-w-0 truncate text-meta text-fg-muted">{t('thread.side.cover')}</span>}
        <div className="ml-auto flex shrink-0 items-center gap-1">
          {popOut && <IconButton label={popOut.label} data-testid={popOut.testId} onClick={popOut.run}><span aria-hidden="true">⧉</span></IconButton>}
          <IconButton label={t(docked ? 'thread.side.close' : 'thread.side.back')} data-testid="thread-side-close" onClick={side.close}>
            <CrossGlyph size={16} width={1.75} />
          </IconButton>
        </div>
      </div>
      {active === 'plan' && plan.plan && (
        <div
          data-testid="plan-panel"
          tabIndex={-1}
          className="flex min-h-0 flex-1 flex-col text-body"
        >
          {/* 글로 갈 때 대화를 덮고 있었으면 비킨다. 곁에 서 있으면 가리지 않으니 그대로 둔다. */}
          <PlanBody plan={plan.plan} onLeave={docked ? undefined : plan.close} />
        </div>
      )}
      {active === 'terminal' && (
        <>
          {side.terminals.length > 1 && (
            <div data-testid="thread-side-agents" className="flex shrink-0 flex-wrap items-center gap-1 border-b border-border px-3 py-1.5 text-sub">
              {side.terminals.map((x) => (
                <button key={x.id} type="button" aria-pressed={x.current} onClick={x.open}
                  className="h-[24px] rounded-row px-2 text-fg-muted hover:bg-surface-hover aria-pressed:bg-surface-sunken aria-pressed:font-semibold aria-pressed:text-fg">
                  @{x.handle}
                </button>
              ))}
            </div>
          )}
          {terminal.target
            ? <div className="flex min-h-0 flex-1"><TerminalPanel fill embedded /></div>
            : <p className="p-6 text-center text-body text-fg-muted">{t('thread.side.terminal.pick')}</p>}
        </>
      )}
      {/* 미리보기는 늘 마운트한다 — 닫히는 순간의 포커스 정리와 스레드가 바뀔 때의 닫기가 그 안에 있다. */}
      <div className={active === 'preview' ? 'flex min-h-0 flex-1' : 'hidden'}>
        <ArtifactPanel fill place="thread" shown={active === 'preview'} />
      </div>
    </aside>
  );
}

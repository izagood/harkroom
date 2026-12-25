import { useLayoutEffect, useState } from 'react';
import type { AttachmentRow, ThreadPlanProgress } from '@harkroom/shared';
import { useWindowPreview, useWindowTerminal, useWindowView } from '../state/windowView';
import { openWindow } from '../lib/windowActions';
import { useThreadPlanPanel, type ThreadPlanPanel } from '../lib/useThreadPlanPanel';
import { useT } from '../i18n/useT';
import { ArtifactPanel } from './ArtifactPreview';
import { PlanBody } from './PlanBody';
import { TerminalPanel } from './TerminalPanel';
import { IconButton } from './ui/ActionButton';
import { CrossGlyph } from './ui/glyphs';

/** 스레드 칸이 이보다 넓으면 대화 곁에 서고, 좁으면 대화를 덮는다(시안 6판: 대화 580 + 옆 칸 380). */
export const SIDE_DOCK_MIN = 960;
export const SIDE_WIDTH = 380;

export type SideTab = 'plan' | 'terminal' | 'preview';
export interface SideTerminal { id: string; handle: string; blocked: boolean; current: boolean; open: () => void }

export interface ThreadSideState {
  docked: boolean;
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
  return (
    <aside
      data-testid="thread-side"
      data-mode={docked ? 'docked' : 'cover'}
      aria-label={t('thread.side.label')}
      hidden={active === null}
      // 덮을 때도 z 를 주지 않는다 — 쌓임 칸이 생기면 미리보기의 ⤢(창 전체)가 이 칸 안에 갇힌다. 뒤의 대화는 부모가 감춘다.
      className={active === null ? 'hidden' : `flex min-h-0 flex-col bg-surface-raised ${docked ? 'shrink-0 border-l border-border' : 'absolute inset-0'}`}
      style={docked ? { width: SIDE_WIDTH } : undefined}
    >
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
          onKeyDown={(e) => { if (e.key === 'Escape') { e.stopPropagation(); plan.close(); } }}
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

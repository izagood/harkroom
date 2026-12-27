import { useEffect, useState } from 'react';
import type { ThreadPlanProgress, ThreadPlanView } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useWindowKey } from '../state/windowView';
import { usePlanSync } from '../components/PlanBody';
import { appWindowKey, useAppWindows } from './appWindows';
import { useHostDocument } from './hostDocument';
import { loadPlanOpen, planTone, savePlanOpen } from './threadPlan';
import { openWindow } from './windowActions';

/** 스레드 계획판의 열림 — 머리의 버튼과 옆 칸이 같이 본다. */
export interface ThreadPlanPanel {
  /** 계획이 있는 스레드인가. 없으면 버튼도 탭도 없다. */
  shown: boolean;
  plan: ThreadPlanView | null;
  progress: ThreadPlanProgress | null;
  isOpen: boolean;
  /** 계획 새 창이 떠 있다 — 그동안 옆 칸에는 열지 않는다. */
  popped: boolean;
  /** 사람이 연 횟수(버튼·탭·글 안 칩). 오르면 옆 칸이 계획 탭을 앞에 세운다 — 저절로 열린 것은 세지 않는다. */
  asked: number;
  open: () => void;
  close: () => void;
  popOut: () => void;
  focusWindow: () => void;
}

/**
 * - **부를 길은 루트 행의 `planProgress` 뿐이다**(serverSurfaceGated) — 옛 서버나 계획 없는 스레드에서는 GET 도 없다.
 * - 옆 칸으로 설 폭이면(`docked`) 열린 채 시작하고 스레드별로 기억한다(D4). 좁으면 계획이 대화를 **덮으므로** 닫힌 채
 *   시작하고, 연 것도 기억하지 않는다 — 스레드를 열었는데 대화가 안 보이는 일이 없게.
 */
export function useThreadPlanPanel(rootId: string, progress: ThreadPlanProgress | null | undefined, docked: boolean): ThreadPlanPanel {
  const plan = useActiveStore((s) => s.threadPlans[rootId]) ?? null;
  const [wideOpen, setWideOpen] = useState(() => loadPlanOpen(rootId));
  const [coverOpen, setCoverOpen] = useState(false);
  const [asked, setAsked] = useState(0);
  useEffect(() => { setWideOpen(loadPlanOpen(rootId)); }, [rootId]);
  useEffect(() => { setCoverOpen(false); }, [rootId, docked]);

  usePlanSync(rootId, progress);
  const isMainWindow = useHostDocument() === document;
  const planKey = appWindowKey({ kind: 'plan', channelId: '', rootId });
  const popped = useAppWindows((s) => s.entries.some((e) => e.key === planKey));
  // 계획 창이 있는 동안 옆 칸에는 닫혀 있다. 창이 닫히면 메인 창은 저장값을 다시 읽는다 — 「되돌리기」는 편 채로 저장하고 닫는다.
  useEffect(() => {
    if (popped) { setWideOpen(false); setCoverOpen(false); }
    else if (isMainWindow) setWideOpen(loadPlanOpen(rootId));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 창이 열리고 닫힐 때만 맞춘다
  }, [popped]);

  const set = (next: boolean) => {
    if (docked) { setWideOpen(next); savePlanOpen(rootId, next); } else setCoverOpen(next);
    if (next) setAsked((n) => n + 1);
  };
  // 글 안 칩이 이 판을 가리켰다 — 연다. 단계로 가는 일은 본문이 한다.
  // 이 창으로 온 초점만 받는다(`planFocus.window`) — 같은 스레드를 띄운 다른 창에서는 열지 않는다.
  const focusKey = useWindowKey();
  const focusAt = useActiveStore((s) => (s.planFocus?.rootId === rootId && (s.planFocus.window ?? null) === focusKey ? s.planFocus.at : null));
  useEffect(() => {
    if (focusAt !== null && !popped) set(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 새 요청이 올 때만 연다
  }, [focusAt]);

  const shown = planTone(progress) !== 'empty';
  return {
    shown,
    plan,
    progress: progress ?? null,
    isOpen: shown && (docked ? wideOpen : coverOpen) && !!plan && !popped,
    popped,
    asked,
    open: () => set(true),
    close: () => set(false),
    popOut: () => {
      if (!plan) return;
      const r = openWindow({ kind: 'plan', channelId: plan.channelId, rootId: plan.rootId });
      if (r.kind === 'opened' || r.kind === 'focused') set(false);
    },
    focusWindow: () => { useAppWindows.getState().entries.find((e) => e.key === planKey)?.win.focus(); },
  };
}

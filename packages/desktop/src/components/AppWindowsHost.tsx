import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { getCommunityController, useActiveStore, useCommunityRegistry, type AppStore } from '../state/communities';
import { getController, type Controller } from '../state/controller';
import { WindowViewProvider, useLocalPreview, useLocalTerminal, type WindowView } from '../state/windowView';
import { previewLayout, terminalInThread } from '../lib/previewLayout';
import {
  closeAllAppWindows, closeAppWindow, closeAppWindowOnly, findAppWindow, markAppWindowGone, restoreAppWindows, setAppWindowPinned, setAppWindowScope, setAppWindowPaneWidth,
  noteAppWindowInside, channelWindowPaneClamp, channelWindowPaneDefault, CHANNEL_WINDOW_MIN_CHANNEL, CHANNEL_WINDOW_MIN_THREAD, syncRootAttributes,
  useAppWindows, type AppWindowEntry,
} from '../lib/appWindows';
import { useThreadTitle } from '../lib/useThreadTitle';
import { planTone, savePlanOpen } from '../lib/threadPlan';
import { PlanBody, usePlanSync } from './PlanBody';
import { ThreadPanel } from './ThreadPanel';
import { ChannelPane } from './ChannelPane';
import { ChannelSettingsSheet } from './ChannelSettingsSheet';
import { ArtifactPanel } from './ArtifactPreview';
import { TerminalPanel } from './TerminalPanel';
import { useT } from '../i18n/useT';
import { HostDocumentContext } from '../lib/hostDocument';
import { paneStorage } from '../lib/prefs';
import { isFileDrag } from '../lib/fileDrag';
import { openInThreadWindow, openMessageInWindow, openThreadFromWindow } from '../lib/windowLinks';
import { openWindow } from '../lib/windowActions';
import { shownHandle } from '../lib/accountNames';
import { watchIdleInput } from '../lib/idleUpdate';
import { startWindowLoad, type WindowLoad, type WindowLoadState } from '../lib/windowLoad';
import { ActionButton } from './ui/ActionButton';
import { EmptyState, ErrorState } from './ui/PaneState';

/**
 * 열린 새 창마다 **포털을 단다**(채널·스레드 새 창). 메인 창의 React 트리 안에 있으므로 스토어·
 * 컨트롤러·연결이 메인과 하나다 — 새 창은 그리기만 한다(`lib/appWindows.ts` 머리 주석).
 *
 * 마운트 자리는 `Workspace` 다: 로그인·접속이 끝난 뒤에만 그릴 것이 있다.
 */
export function AppWindowsHost() {
  const entries = useAppWindows((s) => s.entries);
  const communityId = useCommunityRegistry((s) => s.activeId);

  /**
   * 커뮤니티가 정해지면 그 커뮤니티의 지난 창을 복원한다(W2). 다른 커뮤니티로 옮기면 그 전 창들은
   * **닫는다** — 창은 활성 커뮤니티의 스토어를 그리므로, 남겨 두면 남의 서버 대화가 엉뚱하게 비친다.
   * 닫힌 창은 복원 목록에 남아 그 커뮤니티로 돌아올 때 다시 열린다.
   */
  useEffect(() => {
    // 범위를 **먼저** 옮긴다 — 아래에서 닫는 옛 창들의 늦은 저장이 옛 커뮤니티 목록을 지우지 않게.
    setAppWindowScope(communityId);
    for (const e of useAppWindows.getState().entries) {
      if (e.communityId !== communityId) closeAppWindowOnly(e);
    }
    restoreAppWindows(communityId);
  }, [communityId]);

  // 화면이 내려가면(로그아웃·세션 만료) 새 창을 모두 닫는다(security L1). 메인 트리가 없으면 창은 그릴 것도 없다.
  useEffect(() => () => closeAllAppWindows(), []);

  // 창 위치·크기는 여기서 적지 않는다 — Rust `window-state` 플러그인이 창 이동·크기·종료 때 라벨로 적는다.

  return <>{entries.map((e) => <AppWindowPortal key={e.key} entry={e} />)}</>;
}

function AppWindowPortal({ entry }: { entry: AppWindowEntry }) {
  const doc = entry.win.document;
  // 창 문서의 뿌리. 한 번 만들고 창이 사는 동안 둔다.
  const root = useMemo(() => {
    const el = doc.createElement('div');
    el.id = 'hk-window-root';
    el.className = 'flex h-screen w-screen overflow-hidden bg-surface text-fg';
    return el;
  }, [doc]);
  useLayoutEffect(() => {
    doc.body.style.margin = '0';
    doc.body.appendChild(root);
    return () => { root.remove(); };
  }, [doc, root]);

  // 테마(라이트·다크)·글자 척도는 `<html>` 의 클래스·data·style 에 걸려 있다. 메인이 바뀌면 따라간다.
  useEffect(() => {
    const sync = () => syncRootAttributes(doc);
    const obs = new MutationObserver(sync);
    obs.observe(document.documentElement, { attributes: true });
    return () => obs.disconnect();
  }, [doc]);

  useWindowGuards(entry.win);
  // 이 창에서 일하는 것도 하크룸을 쓰는 것이다 — 자동 업데이트가 메인의 손길만 보고 재시작하지 않게.
  useEffect(() => watchIdleInput(entry.win), [entry.win]);

  return createPortal(
    <HostDocumentContext.Provider value={doc}>
    <div className="flex min-w-0 flex-1 flex-col">
      {/* 미리보기 창은 패널 머리줄이 곧 창 머리줄이다 — 단추를 그 줄 오른쪽에 싣는다(designer C안). */}
      {entry.target.kind !== 'artifact' && <WindowBar entry={entry} />}
      {entry.target.kind === 'thread'
        ? <ThreadWindow entry={entry} channelId={entry.target.channelId} rootId={entry.target.rootId} />
        : entry.target.kind === 'plan'
          ? <PlanWindow entry={entry} channelId={entry.target.channelId} rootId={entry.target.rootId} />
          : entry.target.kind === 'artifact'
            ? <ArtifactWindow entry={entry} />
            : <ChannelWindow entry={entry} channelId={entry.target.channelId} />}
    </div>
    </HostDocumentContext.Provider>,
    root,
  );
}

/** 재시작하면 사라지는 창 안의 것을 장부에 적는다(`AppWindowEntry.inside`). */
function useNoteInside(key: string, terminal: boolean, preview: boolean, thread: boolean): void {
  useEffect(() => {
    noteAppWindowInside(key, [
      ...(terminal ? ['terminal' as const] : []), ...(preview ? ['side-panel' as const] : []), ...(thread ? ['open-thread' as const] : []),
    ]);
  }, [key, terminal, preview, thread]);
}

/** 창이 속한 커뮤니티의 컨트롤러와 스토어 — 활성 커뮤니티가 바뀌어도 그대로다. */
interface WindowHome { controller: Controller; store: AppStore }

/**
 * 창의 글을 받는다(`lib/windowLoad.ts`). 창의 정체(채널·뿌리)가 그대로면 다시 받지 않는다 — `read` 는 처음 것을 쓴다.
 * 복원 목록에서 빼는 것은 서버가 **없다고 답했을 때만**이다. 일시적인 실패나 권한 없음으로 빼면 다음에 켤 때 창이 사라진다.
 *
 * 읽기는 **창이 속한 커뮤니티로만** 간다. 재시도와 차례는 나중에 돌고, 커뮤니티를 옮기면 옛 창은 조금 늦게 닫힌다 — 그 사이
 * 활성 커뮤니티의 컨트롤러로 읽으면 이 창의 채널·스레드 id 가 다른 서버로 간다. 커뮤니티를 모르는 창은 뜰 때의 활성 것으로 정한다.
 */
function useWindowLoad(entry: AppWindowEntry, channelId: string, rootId: string, read: (home: WindowHome) => Promise<boolean>): { load: WindowLoadState; retry: () => void } {
  const [load, setLoad] = useState<WindowLoadState>({ kind: 'loading' });
  const [homeId] = useState(() => entry.communityId ?? useCommunityRegistry.getState().activeId);
  const away = useCommunityRegistry((s) => s.activeId !== homeId);
  const current = useRef<WindowLoad | null>(null);
  useEffect(() => {
    const store = useCommunityRegistry.getState().entries.find((e) => e.id === homeId)?.store;
    // 옮겨 갔거나 지운 커뮤니티의 창은 곧 닫힌다 — 더 받지 않는다.
    if (away || !store) return;
    setLoad({ kind: 'loading' });
    const job = startWindowLoad({
      load: async () => read({ controller: getCommunityController(homeId), store }),
      inLine: entry.restored === true,
      onState: (s) => { setLoad(s); if (s.kind === 'gone') markAppWindowGone(entry.key); },
    });
    current.current = job;
    const unsubscribe = store.subscribe((s, prev) => { if (s.connected && !prev.connected) job.reconnected(); });
    return () => { unsubscribe(); job.stop(); current.current = null; };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 위 주석
  }, [channelId, rootId, homeId, away]);

  return { load, retry: () => current.current?.retry() };
}

/** 글을 아직 못 보이는 창의 한 화면 — 받는 중 · 없음 · 볼 수 없음 · 못 받음. */
function WindowLoadNotice({ load, onRetry, goneAction }: { load: Exclude<WindowLoadState, { kind: 'ok' }>; onRetry: () => void; goneAction?: ReactNode }) {
  const t = useT();
  const retryButton = (trying: boolean) => <ActionButton size="sm" busy={trying} data-testid="window-retry" onClick={onRetry}>{t('common.retry')}</ActionButton>;
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-2 break-keep p-6 text-center text-fg-subtle" data-testid="window-empty">
      {load.kind === 'loading' ? <div>{t('window.loading')}</div>
        : load.kind === 'gone' ? <><div>{t('window.threadGone')}</div>{goneAction}</>
          : load.kind === 'forbidden'
            ? <EmptyState testId="window-forbidden" title={t('window.forbidden')} detail={t('window.forbiddenDetail')} action={retryButton(load.trying)} />
            : <ErrorState testId="window-load-failed" title={t('window.loadFailed')} detail={t(load.auto ? 'window.loadFailedAuto' : 'window.loadFailedStopped')} action={retryButton(load.trying)} />}
    </div>
  );
}

/**
 * 미리보기 창(900×720): 패널과 같은 화면이 창을 채운다. **연 판에 머문다** — 새 판이 올라와도 바꾸지 않는다
 * (`AppWindowTarget` artifact 주석). 창 제목은 「제목 · v판」.
 */
function ArtifactWindow({ entry }: { entry: AppWindowEntry }) {
  const attachment = entry.attachment;
  const t = useT();
  useEffect(() => {
    if (!attachment) return;
    const ref = attachment.artifact;
    const title = ref?.title ?? attachment.filename;
    entry.win.document.title = ref ? `${title} · ${t('artifact.card.version', { version: ref.version })}` : title;
  }, [entry, attachment, t]);
  if (!attachment) return null;
  return <ArtifactPanel windowed={{ attachment, actions: <WindowActions entry={entry} /> }} />;
}

/** 스레드 창(420×680): 패널과 같은 화면·입력창이 창을 채운다(판 3). */
function ThreadWindow({ entry, channelId, rootId }: { entry: AppWindowEntry; channelId: string; rootId: string }) {
  const t = useT();
  const { load, retry } = useWindowLoad(entry, channelId, rootId, ({ controller }) => controller.loadThreadForWindow(channelId, rootId));

  useWindowTitle(entry, channelId, rootId);
  useReadWhenFocused(entry, channelId, rootId);
  // 이 창의 미리보기 — 창 안 카드를 누르면 **이 창에** 연다(메인 스토어가 아니라).
  const preview = useLocalPreview();
  // 이 창의 터미널 — 창 안 「터미널」 칩·참여자 메뉴로 열면 **이 창에** 선다(미리보기와 같은 까닭, `WindowView.terminal`).
  const terminal = useLocalTerminal();
  useNoteInside(entry.key, terminal.target !== null, preview.attachment !== null, false);

  const view = useMemo<WindowView>(() => {
    const v: WindowView = {
      kind: 'thread',
      windowKey: entry.key,
      channelId,
      threadRootId: rootId,
      preview,
      terminal,
      // 스레드 창 안에서 다른 스레드로 가는 손짓은 그 스레드의 새 창이 받는다 — 이 창은 이 스레드 하나이고, 메인은 그대로다
      // (2026-12-09 소유자 신고: 새 창에서 누른 것이 메인을 옮겼다).
      openThread: (other, opts) => openThreadFromWindow(v, other, opts?.channelId ?? channelId),
      closeThread: () => closeAppWindow(entry.target),
      // 링크는 이 창이 받는다 — 이 스레드의 글이면 여기서, 아니면 그 글의 스레드 창(`lib/windowLinks`). 메인은 그대로다.
      openMessage: (id) => openMessageInWindow(v, id),
    };
    return v;
  }, [channelId, rootId, entry.key, entry.target, preview, terminal]);

  if (load.kind !== 'ok') return <WindowLoadNotice load={load} onRetry={retry} />;
  // 터미널·미리보기는 스레드 패널의 옆 칸이 그린다(`ThreadSide`) — 이 창은 좁아서 대개 대화를 덮고, ✕ 로 돌아온다.
  return (
    <WindowViewProvider value={view}>
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col" data-testid="thread-window-body">
        <ThreadPanel />
      </div>
    </WindowViewProvider>
  );
}

/**
 * 계획판 창(480×760, 시안 v5): 계획 본문이 창을 채운다. 손잡이·넓게·✕는 없다 — OS 창이 그 일을 한다.
 * 판은 루트 행의 rev 를 따라 스토어에 받으므로 스레드 버튼과 같은 판을 본다. 위임 글은 서버가 원래 스레드에 올린다.
 */
function PlanWindow({ entry, channelId, rootId }: { entry: AppWindowEntry; channelId: string; rootId: string }) {
  const t = useT();
  const { load, retry } = useWindowLoad(entry, channelId, rootId, async ({ controller, store }) => {
    if (!(await controller.loadThreadForWindow(channelId, rootId))) return false;
    // 처음 받는 판도 여기서 받는다 — `usePlanSync` 는 실패를 삼켜서, 판만 실패하면 창이 「불러오는 중」에 멈춘다.
    const s = store.getState();
    const row = (s.messages[channelId] ?? []).find((m) => m.id === rootId);
    if (planTone(row?.planProgress) !== 'empty' && !s.threadPlans[rootId]) await controller.loadThreadPlan(rootId);
    return true;
  });
  const ok = load.kind === 'ok';

  const progress = useActiveStore((s) => (s.messages[channelId] ?? []).find((m) => m.id === rootId)?.planProgress);
  const plan = useActiveStore((s) => s.threadPlans[rootId]);
  usePlanSync(rootId, ok ? progress : null);
  const planGone = ok && (planTone(progress) === 'empty' || plan === null);

  const where = useWindowWhere(channelId);
  // 볼 수 없게 된 스레드·지워진 계획의 목표는 창 제목에 남기지 않는다 — 스토어에 옛 판이 남아 있어도.
  const goal = !ok || planGone ? '' : (plan?.doc.goal.split('\n')[0]?.trim() ?? '');
  useEffect(() => {
    const short = goal.length > 60 ? `${goal.slice(0, 60)}…` : goal;
    entry.win.document.title = [t('plan.panel.title'), where, ...(short ? [short] : [])].join(' · ');
  }, [entry, t, where, goal]);

  /**
   * 글로 간다 — 그 스레드가 새 창에 열려 있으면 그 창, 아니면 그 글의 **스레드 창**을 연다. 이 창은 닫지 않는다(Y5).
   * 메인은 옮기지 않는다(2026-12-09 소유자 신고: 새 창에서 누른 것이 메인을 옮겼다 — 예전에는 메인을 앞으로 가져와 거기서 열었다).
   */
  const openMessage = async (id: string) => {
    const threadWindow = findAppWindow({ kind: 'thread', channelId, rootId });
    if (threadWindow) {
      threadWindow.win.focus();
      if (await getController().highlightInThreadWindow(threadWindow.key, channelId, rootId, id)) return;
    }
    const target = await getController().resolveMessage(id);
    if (target) await openInThreadWindow(target);
  };

  /** 묻는 작성칸은 그 스레드에 있다 — 그 스레드 창을 연다(있으면 앞으로). 메인은 그대로다. */
  const toComposer = () => { openWindow({ kind: 'thread', channelId, rootId }); };

  const closeButton = (
    <button type="button" data-testid="plan-window-close" onClick={() => closeAppWindow(entry.target)}
      className="rounded-row border border-border px-2 py-0.5 text-fg-muted hover:bg-surface-sunken">
      {t('plan.window.close')}
    </button>
  );
  if (load.kind !== 'ok') return <WindowLoadNotice load={load} onRetry={retry} goneAction={closeButton} />;
  if (planGone || !plan) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-fg-subtle" data-testid="window-empty">
        {planGone ? (
          <>
            <div className="font-semibold text-fg-muted">{t('plan.window.gone')}</div>
            <div>{t('plan.window.goneHint')}</div>
          </>
        ) : <div>{t('window.loading')}</div>}
        {planGone && closeButton}
      </div>
    );
  }
  return (
    <div data-testid="plan-window" className="flex min-h-0 flex-1 flex-col bg-surface-raised text-body">
      <PlanBody plan={plan} windowKey={entry.key} onOpenMessage={(id) => { void openMessage(id).catch(() => {}); }} onAsked={toComposer} />
    </div>
  );
}

/** 창 제목의 「어디」 — 「#채널」, DM 이면 상대 이름. */
function useWindowWhere(channelId: string): string {
  const t = useT();
  return useActiveStore((s) => {
    const channel = s.channels.find((c) => c.id === channelId);
    if (channel) return `#${channel.name}`;
    const dm = s.dms.find((d) => d.id === channelId);
    if (dm) return dm.memberIds.filter((id) => id !== s.me?.id).map((id) => shownHandle(s.accounts[id], t)).join(', ');
    return 'Harkroom';
  });
}

/**
 * 창 제목줄: 「스레드 제목 — #채널」. **제목이 앞이다** — OS 창 메뉴·Mission Control 은 앞에서 자르므로
 * 채널이 앞이면 같은 채널의 스레드 창들이 전부 「#task …」로 같아 보인다. 제목은 `useThreadTitle`
 * (사람이 고친 제목 > 계획판 목표 > 에이전트가 단 제목 > 첫 글 규칙 제목). DM 이면 상대 이름. 루트를 아직 모르면 「어디」만.
 */
function useWindowTitle(entry: AppWindowEntry, channelId: string, rootId?: string): void {
  const where = useWindowWhere(channelId);
  // 사람 > 계획판 목표 > 에이전트 > 첫 글 규칙 — 스레드 머리와 같은 고르기(useThreadTitle).
  const title = useThreadTitle(channelId, rootId, 60)?.text ?? '';
  useEffect(() => {
    entry.win.document.title = title ? `${title} — ${where}` : where;
  }, [entry, where, title]);
}

/**
 * 창이 **포커스이고 보일 때** 읽음을 올린다(판 3 4a·C5). 열 때 이미 포커스면 한 번, 그 뒤로는 포커스를
 * 얻을 때마다. 뒤에 깔린 창은 배지를 남긴다 — 사람이 보지 않은 것을 읽었다고 하지 않는다.
 */
function useReadWhenFocused(entry: AppWindowEntry, channelId: string, rootId?: string): void {
  // 보고 있는 동안 새로 온 것도 읽는다 — 이 창 몫의 미읽음 수가 바뀔 때마다 다시 잰다.
  const pending = useActiveStore((s) => s.unread.filter((e) => e.channelId === channelId && !e.readAt
    && (!rootId || e.threadRootId === rootId || e.messageId === rootId)).length);
  useEffect(() => {
    const w = entry.win;
    const mark = () => {
      if (w.document.visibilityState === 'visible' && w.document.hasFocus()) getController().markWindowRead(channelId, rootId);
    };
    mark();
    w.addEventListener('focus', mark);
    return () => w.removeEventListener('focus', mark);
  }, [entry, channelId, rootId, pending]);
}

/**
 * 창 머리의 얇은 줄 — 「메인 창으로 되돌리기」(판 3 C4). 누르면 이 창을 닫고 메인이 같은 자리를 연다
 * (채널 창이면 그 채널, 스레드 창이면 그 채널의 그 스레드). 미리보기 창은 이 줄 없이 패널 머리줄에 단추만 싣는다.
 */
function WindowBar({ entry }: { entry: AppWindowEntry }) {
  return (
    <div className="flex shrink-0 items-center justify-end gap-1 border-b border-border bg-surface px-2 py-1 text-meta">
      <WindowActions entry={entry} />
    </div>
  );
}

/** 창 단추 둘 — 📌 항상 위 · ↩ 메인 창으로 되돌리기. */
function WindowActions({ entry }: { entry: AppWindowEntry }) {
  const t = useT();
  const back = () => {
    const target = entry.target;
    // 계획판 창은 메인 창 그 스레드의 패널을 편 채로 되돌린다(Y4). 창이 닫히면 메인 버튼이 이 값을 다시 읽으니 먼저 적는다.
    if (target.kind === 'plan') savePlanOpen(target.rootId, true);
    closeAppWindow(target);
    const c = getController();
    if (target.kind === 'plan') {
      window.focus();
      void c.openThread(target.rootId, { channelId: target.channelId });
    } else if (target.kind === 'thread') void c.openThread(target.rootId, { channelId: target.channelId });
    else if (target.kind === 'artifact') {
      // 메인의 미리보기 패널로 돌린다. 패널은 지금 보는 칸 곁에 선다 — 그 칸이 다른 채널이어도 판은 그대로다.
      if (entry.attachment) c.openArtifactPreview(entry.attachment);
    } else void c.openChannel(target.channelId);
  };
  return (
    <>
      {/* 📌 항상 위(W3): 기본 끔, 창마다 켠다. 켜진 것이 눈에 보여야 한다 — 눌린 모양과 aria-pressed. */}
      <button
        data-testid="window-pin"
        aria-pressed={entry.pinned}
        title={t(entry.pinned ? 'window.unpin' : 'window.pin')}
        aria-label={t(entry.pinned ? 'window.unpin' : 'window.pin')}
        className={`rounded-row px-2 py-0.5 hover:bg-surface-sunken ${entry.pinned ? 'bg-surface-sunken text-fg' : 'text-fg-subtle grayscale opacity-60'}`}
        onClick={() => { void setAppWindowPinned(entry.key, !entry.pinned); }}
      >
        📌
      </button>
      <button
        data-testid="window-back-to-main"
        className="rounded-row px-2 py-0.5 text-fg-muted hover:bg-surface-sunken"
        onClick={back}
      >
        {entry.target.kind === 'plan' ? '⇲' : '↩'} {t('window.backToMain')}
      </button>
    </>
  );
}

/**
 * 채널 창(820×720): 메인의 채널 화면 그대로, 사이드바·레일 없이 **자기 스레드 패널**을 갖는다(W4).
 * 「새 메시지」 구분선은 창을 연 시점의 읽음 위치로 얼린다(C5) — 메인의 구분선을 움직이지 않는다.
 */
function ChannelWindow({ entry, channelId }: { entry: AppWindowEntry; channelId: string }) {
  const [threadRootId, setThreadRootId] = useState<string | null>(null);
  const divider = useRef(useActiveStore.getState().reads[channelId]?.lastReadSeq ?? 0).current;
  useEffect(() => { void getController().loadChannelForWindow(channelId).catch(() => undefined); }, [channelId]);

  useWindowTitle(entry, channelId);
  useReadWhenFocused(entry, channelId);

  // 패널 폭은 이 창의 것이다(designer #1174). 처음엔 `min(메인 저장 폭, 창 폭 − 440)`, 그 뒤로는 창 장부에.
  const winWidth = useWindowWidth(entry.win);
  const [paneWidth, setPaneWidth] = useState(
    () => entry.paneWidth ?? channelWindowPaneDefault(paneStorage.loadThreadWidth(), entry.win.innerWidth),
  );
  const pane = useMemo(() => ({
    width: channelWindowPaneClamp(paneWidth, winWidth),
    min: CHANNEL_WINDOW_MIN_THREAD,
    reserveLeft: CHANNEL_WINDOW_MIN_CHANNEL,
    onWidth: (next: number) => { setPaneWidth(next); setAppWindowPaneWidth(entry.key, next); },
  }), [paneWidth, winWidth, entry.key]);

  // 이 창의 미리보기 — 메인과 같은 규칙(`previewLayout`)으로 누른 칸 하나만 곁에 남긴다.
  const preview = useLocalPreview();
  const { hideThread, hideTerminal } = previewLayout(preview.from);
  // 이 창의 터미널 — 메인처럼 스레드 곁 오른쪽 줄에 선다(`WindowView.terminal`).
  const terminal = useLocalTerminal();
  useNoteInside(entry.key, terminal.target !== null, preview.attachment !== null, threadRootId !== null);

  const view = useMemo<WindowView>(() => {
    const v: WindowView = {
      kind: 'channel',
      windowKey: entry.key,
      channelId,
      threadRootId,
      dividerSeq: divider,
      pane,
      preview,
      terminal,
      openThread: (rootId, opts) => {
        // 다른 채널의 스레드(대기 줄 등)는 이 창의 패널이 그릴 수 없다 — 그 스레드의 새 창이 받는다(메인은 그대로).
        if (opts?.channelId && opts.channelId !== channelId) { openThreadFromWindow(v, rootId, opts.channelId); return; }
        setThreadRootId(rootId);
        void getController().loadThreadForWindow(channelId, rootId).then((ok) => { if (!ok) setThreadRootId(null); }).catch(() => undefined);
      },
      closeThread: () => setThreadRootId(null),
      // 링크는 이 창이 받는다 — 이 채널의 글이면 여기서(답글이면 이 창의 스레드 패널), 아니면 그 글의 스레드 창.
      openMessage: (id) => openMessageInWindow(v, id),
    };
    return v;
  }, [entry.key, channelId, threadRootId, divider, pane, preview, terminal]);

  return (
    <WindowViewProvider value={view}>
      <div className="flex min-h-0 min-w-0 flex-1">
        <ChannelPane />
        {threadRootId && !hideThread && <ThreadPanel />}
        {terminal.target && !hideTerminal && !terminalInThread(terminal.target, threadRootId) && <TerminalPanel />}
        <ArtifactPanel place="channel" />
      </div>
      {/* 이 창에서 연 채널 설정 시트는 이 창에 뜬다(판 3 C2). 메인은 이 채널의 시트를 그리지 않는다. */}
      <ChannelSettingsSheet onlyFor={channelId} />
    </WindowViewProvider>
  );
}

/**
 * 메인 창에 걸린 창 단위 장치를 새 창에도 건다.
 *
 * - **파일 끌어 놓기 가드**(`useFileDropGuard` 와 같은 규칙): 작성창 밖에 떨어진 파일이 창을 그 파일로
 *   갈아치우지 못하게 기본 동작만 걷는다. 작성창의 첨부 경로는 그대로 산다.
 * - **앱 단축키는 메인이 받는다**: ⌘K(찾기)·⌘F·⌘[·⌘]·⌘\\·⌘,·⌘=/-/0 은 `Workspace`·`useZoom` 이 메인 문서에서
 *   듣는다. 새 창에서 누르면 메인을 앞으로 가져와 같은 키를 메인 문서로 넘긴다 — 결과(찾기 팔레트 등)가
 *   메인에 뜬다. 복사·붙여넣기·실행 취소처럼 글을 다루는 키는 넘기지 않는다.
 */
const FORWARDED_KEYS = new Set(['k', 'f', '[', ']', '\\', ',', '=', '-', '0']);
function useWindowGuards(win: Window): void {
  useEffect(() => {
    const over = (e: DragEvent) => { if (isFileDrag(e.dataTransfer)) e.preventDefault(); };
    const drop = (e: DragEvent) => { if (isFileDrag(e.dataTransfer)) e.preventDefault(); };
    const key = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || !FORWARDED_KEYS.has(e.key.toLowerCase())) return;
      e.preventDefault();
      window.focus();
      document.dispatchEvent(new KeyboardEvent('keydown', {
        key: e.key, code: e.code, metaKey: e.metaKey, ctrlKey: e.ctrlKey, shiftKey: e.shiftKey, altKey: e.altKey, bubbles: true, cancelable: true,
      }));
    };
    win.addEventListener('dragover', over);
    win.addEventListener('drop', drop);
    win.addEventListener('keydown', key);
    return () => {
      win.removeEventListener('dragover', over);
      win.removeEventListener('drop', drop);
      win.removeEventListener('keydown', key);
    };
  }, [win]);
}

/** 창 폭(창을 줄이면 패널을 다시 잰다). */
function useWindowWidth(win: Window): number {
  const [w, setW] = useState(() => win.innerWidth);
  useEffect(() => {
    const on = () => setW(win.innerWidth);
    win.addEventListener('resize', on);
    return () => win.removeEventListener('resize', on);
  }, [win]);
  return w;
}

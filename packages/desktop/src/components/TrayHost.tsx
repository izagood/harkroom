import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { AgentSessionView } from '@harkroom/shared';
import { useT } from '../i18n/useT';
import { useCommunityRegistry } from '../state/communities';
import { getController } from '../state/controller';
import type { RunnerState } from '../lib/runnerLauncher';
import { desktopOs } from '../lib/platform';
import { loginItemStorage, refreshLoginItem } from '../lib/loginItem';
import {
  TRAY_AUTOSTART_EVENT, TRAY_OPEN_RUNNERS_EVENT, TRAY_QUIT_EVENT, appQuit, listenTray, liveRunnerAgentIds, readCloseAction,
  runnerStatusLine, trayAttach, trayDetach, trayQuitAck, trayUpdate,
} from '../lib/tray';
import { ConfirmDialog } from './ConfirmDialog';

const NO_RUNNERS: Record<string, RunnerState> = {};

/** 활성 커뮤니티 스토어 하나를 고른다 — 없으면(부팅·접속 화면) `undefined`. `useActiveStore` 는 그때 던진다. */
function useActiveStoreApi() {
  return useCommunityRegistry((r) => r.entries.find((e) => e.id === r.activeId)?.store);
}

/**
 * 맥이 아닌 OS 의 트레이 상주(L1a-2, D2 시안) — 메뉴 문구·상태 줄을 Rust 트레이에 밀어 넣고, 종료 요청
 * (트레이 [Harkroom 종료]·Ctrl+Q·닫기 설정 「종료」)을 받아 **진행 중인 턴이 있을 때만** 확인창을 띄운다.
 * macOS 에서는 아무것도 그리지 않는다(⌘Q·Dock 은 지금 길 그대로).
 *
 * **`App` 맨 위에 둔다**(부팅·접속·설정·작업 화면 모두). 전에는 `Workspace` 안에 있어 설정 화면·로그아웃 뒤에는
 * 종료 요청을 들을 곳이 없었다(#3049 security). Rust 쪽도 답이 없으면 그냥 끝내는 안전판을 둔다(`tray.rs`).
 */
export function TrayHost({ onOpenRunners }: { onOpenRunners: () => void }) {
  const t = useT();
  const off = desktopOs() === 'mac';
  const store = useActiveStoreApi();
  const runnerStates = useSyncExternalStore(
    useCallback((cb: () => void) => (store ? store.subscribe(cb) : () => {}), [store]),
    () => store?.getState().runnerStates ?? NO_RUNNERS,
  );
  const openRunnersRef = useRef(onOpenRunners);
  openRunnersRef.current = onOpenRunners;
  const [turns, setTurns] = useState<AgentSessionView[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const statesRef = useRef(runnerStates);
  statesRef.current = runnerStates;

  useEffect(() => {
    if (off) return;
    void trayAttach();
    return () => { void trayDetach(); };
  }, [off]);
  // 설정에서 「창을 닫으면」을 바꾸면 다시 민다.
  const [closeTick, setCloseTick] = useState(0);
  useEffect(() => {
    const on = () => setCloseTick((n) => n + 1);
    window.addEventListener('harkroom:close-action', on);
    return () => window.removeEventListener('harkroom:close-action', on);
  }, []);

  useEffect(() => {
    if (off) return;
    const { text: status, attention } = runnerStatusLine(runnerStates, t);
    void trayUpdate({
      open: t('tray.open'),
      status,
      autostart: t('tray.autostart'),
      quit: t('tray.quit'),
      tooltip: `Harkroom — ${status}`,
      attention,
      noticeTitle: t('tray.notice.title'),
      noticeBody: desktopOs() === 'windows' ? t('tray.notice.body.windows') : t('tray.notice.body.linux'),
      stayOnClose: readCloseAction() === 'tray',
    });
  }, [off, runnerStates, t, closeTick]);

  const requestQuit = useCallback(async () => {
    const live = liveRunnerAgentIds(statesRef.current);
    let running: AgentSessionView[] = [];
    if (live.size > 0) {
      try {
        running = (await getController().api.agentSessions()).filter((s) => live.has(s.agentAccountId));
      } catch {
        // 물어서 답을 못 받으면 「없음」으로 치지 않는다 — 러너가 돌고 있으니 확인창을 띄운다.
        setTurns([]);
        return;
      }
    }
    if (running.length === 0) { await appQuit(); return; }
    setTurns(running);
  }, []);

  useEffect(() => {
    if (off) return;
    let gone = false;
    const stops: Array<() => void> = [];
    const keep = (u: () => void) => { if (gone) u(); else stops.push(u); };
    // 받자마자 답한다 — 답이 없으면 Rust 안전판이 확인창 없이 끝낸다.
    void listenTray(TRAY_QUIT_EVENT, () => { void trayQuitAck(); void requestQuit(); }).then(keep);
    void listenTray(TRAY_OPEN_RUNNERS_EVENT, () => openRunnersRef.current()).then(keep);
    // 트레이에서 자동 실행을 바꾸면 사람이 바란 값도 같이 옮기고 설정 화면이 다시 읽게 한다.
    void listenTray(TRAY_AUTOSTART_EVENT, (on) => {
      if (typeof on === 'boolean') loginItemStorage.setWanted(on);
      void refreshLoginItem();
    }).then(keep);
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && !e.altKey && !e.metaKey && (e.key === 'q' || e.key === 'Q')) { e.preventDefault(); void requestQuit(); }
    };
    window.addEventListener('keydown', onKey);
    return () => { gone = true; stops.forEach((u) => u()); window.removeEventListener('keydown', onKey); };
  }, [off, requestQuit]);

  // 줄 이름은 「에이전트 handle · #채널」(시안 5절). 하네스는 회색 보조다 — 같은 하네스가 되풀이돼도 줄이 갈린다.
  const turnLabel = (s: AgentSessionView): string => {
    const st = store?.getState();
    const handle = st?.accounts[s.agentAccountId]?.handle;
    const channel = st?.channels.find((c) => c.id === s.channelId)?.name;
    return [handle ?? t('tray.quitConfirm.unknownAgent'), channel ? `#${channel}` : null].filter(Boolean).join(' · ');
  };

  if (off || turns === null) return null;
  const now = Date.now();
  const shown = turns.slice(0, 3);
  return (
    <ConfirmDialog
      title={t('tray.quitConfirm.title')}
      detailKind="note"
      detail={(
        <div>
          <p>{turns.length > 0 ? t('tray.quitConfirm.body', { n: turns.length }) : t('tray.quitConfirm.bodyUnknown')}</p>
          {shown.length > 0 && (
            <ul data-testid="tray-quit-turns" className="mt-2 rounded-row border border-border text-meta">
              {shown.map((s) => (
                <li key={s.sessionId} className="flex justify-between gap-2 border-t border-border px-2 py-1 first:border-t-0">
                  <span className="min-w-0 truncate">
                    {turnLabel(s)}
                    <span className="ml-1 text-fg-muted">{s.harness}</span>
                  </span>
                  <span className="shrink-0 text-fg-muted">{t('tray.quitConfirm.minutes', { n: Math.max(0, Math.floor((now - Date.parse(s.startedAt)) / 60_000)) })}</span>
                </li>
              ))}
              {turns.length > shown.length && <li className="border-t border-border px-2 py-1 text-fg-muted">{t('tray.quitConfirm.more', { n: turns.length - shown.length })}</li>}
            </ul>
          )}
        </div>
      )}
      confirmLabel={t('tray.quitConfirm.confirm')}
      cancelLabel={t('tray.quitConfirm.cancel')}
      danger
      busy={busy}
      error={error}
      onConfirm={() => { setBusy(true); appQuit().catch((e) => { setBusy(false); setError(String(e)); }); }}
      onCancel={() => { setTurns(null); setError(null); }}
    />
  );
}

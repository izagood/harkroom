import { useCallback, useEffect, useRef, useState } from 'react';
import type { AgentSessionView } from '@harkroom/shared';
import { useT } from '../i18n/useT';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { desktopOs } from '../lib/platform';
import {
  TRAY_QUIT_EVENT, appQuit, listenTray, liveRunnerAgentIds, readCloseAction, summarizeRunners, trayAttach, trayUpdate,
} from '../lib/tray';
import { ConfirmDialog } from './ConfirmDialog';

/**
 * 맥이 아닌 OS 의 트레이 상주(L1a-2, D2 시안) — 메뉴 문구·상태 줄을 Rust 트레이에 밀어 넣고, 종료 요청
 * (트레이 [Harkroom 종료]·Ctrl+Q·닫기 설정 「종료」)을 받아 **진행 중인 턴이 있을 때만** 확인창을 띄운다.
 * macOS 에서는 아무것도 그리지 않는다(⌘Q·Dock 은 지금 길 그대로).
 */
export function TrayHost() {
  const t = useT();
  const off = desktopOs() === 'mac';
  const runnerStates = useActiveStore((s) => s.runnerStates);
  const [turns, setTurns] = useState<AgentSessionView[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const statesRef = useRef(runnerStates);
  statesRef.current = runnerStates;

  useEffect(() => { if (!off) void trayAttach(); }, [off]);
  // 설정에서 「창을 닫으면」을 바꾸면 다시 민다.
  const [closeTick, setCloseTick] = useState(0);
  useEffect(() => {
    const on = () => setCloseTick((n) => n + 1);
    window.addEventListener('harkroom:close-action', on);
    return () => window.removeEventListener('harkroom:close-action', on);
  }, []);

  useEffect(() => {
    if (off) return;
    const sum = summarizeRunners(runnerStates);
    const status = sum.stopped > 0
      ? t('tray.status.stopped', { n: sum.stopped, reason: sum.firstStoppedStatus ? t(`tray.reason.${sum.firstStoppedStatus}` as 'tray.reason.failed') : '' })
      : t('tray.status.running', { n: sum.running });
    void trayUpdate({
      open: t('tray.open'),
      status,
      autostart: t('tray.autostart'),
      quit: t('tray.quit'),
      tooltip: `Harkroom — ${status}`,
      attention: sum.stopped > 0,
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
    let stop: (() => void) | null = null;
    let gone = false;
    void listenTray(TRAY_QUIT_EVENT, () => { void requestQuit(); }).then((u) => { if (gone) u(); else stop = u; });
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && !e.altKey && !e.metaKey && (e.key === 'q' || e.key === 'Q')) { e.preventDefault(); void requestQuit(); }
    };
    window.addEventListener('keydown', onKey);
    return () => { gone = true; stop?.(); window.removeEventListener('keydown', onKey); };
  }, [off, requestQuit]);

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
                  <span className="min-w-0 truncate">{s.harness}</span>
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

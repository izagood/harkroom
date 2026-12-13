import { useCallback, useEffect, useState } from 'react';
import { ApiError, type ThreadContinuationView } from '../lib/api';
import { getController } from '../state/controller';
import { useWindowView } from '../state/windowView';
import { useT } from '../i18n/useT';
import { ConfirmDialog } from './ConfirmDialog';

/**
 * 스레드 이어 가기(C8) — 머리의 「이어 가기」 버튼과 머리 아래 띠 두 가지.
 *
 * - 버튼: 같은 채널에 새 최상위 글(「<옛 스레드 링크> 에서 이어 간다」)을 올리고, 그 글을 머리로 `POST /threads/{새}/continuation`
 *   으로 잇고, 새 스레드를 연다. 이음은 서버가 에이전트 길(MCP `thread.continue`)과 **같은 함수**로 적는다(같은 채널만·한 번만).
 * - 띠: 이 스레드가 앞 스레드에서 왔으면 「앞 스레드에서 이어 옴」(+ 사람이 이음을 푸는 단추), 여기서 이어 간 스레드가 있으면
 *   「이 스레드는 여기로 이어짐」. 어떤 스레드에나 같은 규칙이다 — 글 수 문턱·특정 스레드 예외가 없다.
 * - 옛 서버(라우트 없음, 404)면 버튼도 띠도 그리지 않는다.
 */
export function useThreadContinuation(rootId: string | null) {
  const [view, setView] = useState<ThreadContinuationView | null>(null);
  const [supported, setSupported] = useState(false);
  const reload = useCallback(async () => {
    if (!rootId) { setView(null); setSupported(false); return; }
    try {
      const v = await getController().api.threadContinuation(rootId);
      setView(v);
      setSupported(true);
    } catch {
      setView(null);
      setSupported(false);
    }
  }, [rootId]);
  useEffect(() => {
    setView(null);
    void reload();
  }, [reload]);
  return { view, supported, reload };
}

function errCode(e: unknown): string {
  return e instanceof ApiError ? e.code : 'network';
}

export function ThreadContinueButton({ channelId, rootId, onDone }: {
  channelId: string; rootId: string; onDone: () => void;
}) {
  const t = useT();
  const view = useWindowView();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async () => {
    setBusy(true);
    setError(null);
    try {
      const api = getController().api;
      const body = t('thread.continue.body', { link: `harkroom://message/${rootId}` });
      const { message } = await api.postMessage(channelId, body);
      await api.continueThread(message.id, rootId);
      setConfirm(false);
      onDone();
      view.openThread(message.id);
    } catch (e) {
      setError(t('thread.continue.failed', { code: errCode(e) }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <button
        data-testid="thread-continue"
        className="ml-2 rounded-row px-2 text-meta text-fg-subtle hover:bg-surface-sunken"
        title={t('thread.continue.hint')}
        onClick={() => { setError(null); setConfirm(true); }}
      >
        ↪ {t('thread.continue.button')}
      </button>
      {confirm && (
        <ConfirmDialog
          title={t('thread.continue.confirmTitle')}
          detail={t('thread.continue.confirmDetail')}
          detailKind="note"
          confirmLabel={t('thread.continue.confirm')}
          cancelLabel={t('thread.continue.cancel')}
          busy={busy}
          error={error}
          onConfirm={() => { void run(); }}
          onCancel={() => setConfirm(false)}
        />
      )}
    </>
  );
}

export function ThreadContinuationBands({ rootId, view, onChanged }: {
  rootId: string; view: ThreadContinuationView | null; onChanged: () => void;
}) {
  const t = useT();
  const win = useWindowView();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!view || (view.from === null && view.to.length === 0)) return null;
  const open = (id: string) => win.openThread(id);
  const unlink = async () => {
    setBusy(true);
    setError(null);
    try {
      await getController().api.unlinkThread(rootId);
      setConfirm(false);
      onChanged();
    } catch (e) {
      const code = errCode(e);
      setError(code === 'unavailable' ? t('thread.continue.unlinkUnavailable') : t('thread.continue.unlinkFailed', { code }));
    } finally {
      setBusy(false);
    }
  };
  const band = 'flex items-center gap-2 border-b border-border bg-surface-sunken px-4 py-1 text-meta text-fg-subtle';
  const link = 'rounded-row px-1 text-accent hover:underline';
  return (
    <>
      {view.from && (
        <div data-testid="continuation-from" className={band}>
          <span aria-hidden>↖</span>
          <span>{t('thread.continue.fromBand')}</span>
          <button className={link} onClick={() => open(view.from!)}>{t('thread.continue.open')}</button>
          <button data-testid="continuation-unlink" className="ml-auto rounded-row px-1 hover:bg-surface-raised"
            onClick={() => { setError(null); setConfirm(true); }}>
            {t('thread.continue.unlink')}
          </button>
        </div>
      )}
      {view.to.map((id) => (
        <div key={id} data-testid="continuation-to" className={band}>
          <span aria-hidden>↘</span>
          <span>{t('thread.continue.toBand')}</span>
          <button className={link} onClick={() => open(id)}>{t('thread.continue.open')}</button>
        </div>
      ))}
      {confirm && (
        <ConfirmDialog
          title={t('thread.continue.unlinkTitle')}
          detail={t('thread.continue.unlinkDetail')}
          detailKind="note"
          confirmLabel={t('thread.continue.unlinkConfirm')}
          cancelLabel={t('thread.continue.cancel')}
          danger
          busy={busy}
          error={error}
          onConfirm={() => { void unlink(); }}
          onCancel={() => setConfirm(false)}
        />
      )}
    </>
  );
}

import { useCallback, useEffect, useState } from 'react';
import { ApiError, type ThreadContinuationView } from '../lib/api';
import { getController } from '../state/controller';
import { useWindowView } from '../state/windowView';
import { useLocale, useT } from '../i18n/useT';
import { stampLabel } from '../lib/day';
import { ConfirmDialog } from './ConfirmDialog';

/**
 * 스레드 이어 가기(C8) — 머리의 「이어 가기」 버튼과 머리 아래 띠 두 가지.
 *
 * - 버튼: 같은 채널에 새 최상위 글(「<옛 스레드 링크> 에서 이어 간다」)을 올리고, 그 글을 머리로 `POST /threads/{새}/continuation`
 *   으로 잇고, 새 스레드를 연다. 이음은 서버가 에이전트 길(MCP `thread.continue`)과 **같은 함수**로 적는다(같은 채널만·한 번만).
 * - 띠: 이 스레드가 앞 스레드에서 왔으면 「앞 스레드에서 이어 옴」(+ 사람이 이음을 푸는 단추), 여기서 이어 간 스레드가 있으면
 *   「다음 스레드로 이어짐」(가장 최근 것 + 외 n개). 어떤 스레드에나 같은 규칙이다 — 글 수 문턱·특정 스레드 예외가 없다.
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

/** 잇기 실패 코드 → 사람이 읽을 문장. 모르는 코드는 코드째 일반 문장에 싣는다. */
const CONTINUE_ERRORS = ['already_continued', 'other_channel', 'cycle'] as const;
type ContinueError = typeof CONTINUE_ERRORS[number];
function isContinueError(code: string): code is ContinueError {
  return (CONTINUE_ERRORS as readonly string[]).includes(code);
}

export function ThreadContinueButton({ channelId, rootId, onDone }: {
  channelId: string; rootId: string; onDone: () => void;
}) {
  const t = useT();
  const view = useWindowView();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // 이미 올린 새 스레드 머리. 글은 올라갔는데 잇기가 실패하면 여기 남는다 — 다시 누르면 **잇기만** 다시 부르고
  // 새 글을 또 올리지 않는다(고아 글이 쌓이지 않게). 다른 스레드로 옮겨 가면(rootId 가 바뀌면) 버린다.
  const [posted, setPosted] = useState<string | null>(null);
  useEffect(() => { setPosted(null); setError(null); setConfirm(false); }, [rootId, channelId]);
  const run = async () => {
    setBusy(true);
    setError(null);
    let newRoot = posted;
    try {
      const api = getController().api;
      if (!newRoot) {
        const body = t('thread.continue.body', { link: `harkroom://message/${rootId}` });
        const { message } = await api.postMessage(channelId, body);
        newRoot = message.id;
        setPosted(newRoot);
      }
      await api.continueThread(newRoot, rootId);
      setPosted(null);
      setConfirm(false);
      onDone();
      view.openThread(newRoot);
    } catch (e) {
      const code = errCode(e);
      setError(isContinueError(code) ? t(`thread.continue.err.${code}`) : t('thread.continue.failed', { code }));
    } finally {
      setBusy(false);
    }
  };
  const openPosted = () => {
    if (!posted) return;
    const id = posted;
    setPosted(null);
    setConfirm(false);
    view.openThread(id);
  };
  const label = t('thread.continue.button');
  return (
    <>
      <button
        data-testid="thread-continue"
        className="ml-2 shrink-0 whitespace-nowrap rounded-row px-2 text-meta text-fg-muted hover:bg-surface-sunken"
        title={t('thread.continue.hint')}
        aria-label={label}
        onClick={() => { setError(null); setConfirm(true); }}
      >
        {/* U+FE0E(글자 표시) — 없으면 macOS 가 ↪ 를 파란 이모지 상자로 그린다. 좁은 머리(448px 미만)에서는 화살표만 남긴다. */}
        <span aria-hidden>{'\u21AA\uFE0E'}</span>
        <span className="hidden @md:inline"> {label}</span>
      </button>
      {confirm && (
        <ConfirmDialog
          // 글은 올라갔는데 잇지 못한 상태면 제목도 그 상황을 말한다 — 「이어 갈까?」를 다시 묻지 않는다.
          title={posted ? t('thread.continue.failedTitle') : t('thread.continue.confirmTitle')}
          detail={posted ? t('thread.continue.retryDetail') : t('thread.continue.confirmDetail')}
          detailKind="note"
          confirmLabel={posted ? t('thread.continue.retry') : t('thread.continue.confirm')}
          cancelLabel={t('thread.continue.cancel')}
          busy={busy}
          error={error}
          onConfirm={() => { void run(); }}
          onCancel={() => setConfirm(false)}
          // 글은 올라갔는데 잇지 못했으면 그 새 스레드로 가는 길을 남긴다 — 잇기 없이도 대화는 이어 갈 수 있다.
          extraLabel={posted ? t('thread.continue.openPosted') : undefined}
          onExtra={posted ? openPosted : undefined}
        />
      )}
    </>
  );
}

export function ThreadContinuationBands({ rootId, view, titleOf, openedAtOf, onChanged }: {
  rootId: string; view: ThreadContinuationView | null;
  /** 앞 스레드 띠: 스레드 머리 id → 제목. 모르면 `null` — 그때는 제목 칸을 뺀다. */
  titleOf?: (rootId: string) => string | null;
  /**
   * 다음 스레드 띠: 스레드 머리 id → 머리 글 `createdAt`(ISO). 모르면 `null` — 그때는 시각 칸을 뺀다.
   * 다음 스레드에 제목을 쓰지 않는 까닭: 이어 가기로 연 스레드의 머리 글은 늘 「{링크} 에서 이어 간다」라서
   * 링크를 걷은 제목은 어느 스레드나 같은 뜻 없는 말이 된다. 연 시각은 스레드마다 다르다.
   */
  openedAtOf?: (rootId: string) => string | null;
  onChanged: () => void;
}) {
  const t = useT();
  const locale = useLocale();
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
  const band = 'flex min-w-0 items-center gap-2 border-b border-border bg-surface-sunken px-4 py-1 text-meta text-fg-muted';
  const link = 'shrink-0 rounded-row px-1 text-link hover:underline';
  const title = (id: string) => {
    const s = titleOf?.(id) ?? null;
    return s ? <span data-testid="continuation-title" className="min-w-0 truncate text-fg">{s}</span> : null;
  };
  const openedAt = (id: string) => {
    const iso = openedAtOf?.(id) ?? null;
    if (!iso || Number.isNaN(new Date(iso).getTime())) return null;
    return (
      <span data-testid="continuation-opened" className="min-w-0 truncate text-fg">
        {t('thread.continue.openedAt', { time: stampLabel(iso, locale) })}
      </span>
    );
  };
  // 서버는 `to` 를 이은 시각 순으로 준다 — 가장 최근 것 하나만 보이고 나머지는 「외 n개」로 센다(띠는 한 줄).
  const latestTo = view.to.length > 0 ? view.to[view.to.length - 1]! : null;
  const moreTo = view.to.length - 1;
  return (
    <>
      {view.from && (
        <div data-testid="continuation-from" className={band}>
          <span aria-hidden className="shrink-0">↖</span>
          <span className="shrink-0">{t('thread.continue.fromBand')}</span>
          {title(view.from)}
          <button className={link} onClick={() => open(view.from!)}>{t('thread.continue.open')}</button>
          <button data-testid="continuation-unlink" className="ml-auto shrink-0 rounded-row px-1 hover:bg-surface-raised"
            onClick={() => { setError(null); setConfirm(true); }}>
            {t('thread.continue.unlink')}
          </button>
        </div>
      )}
      {latestTo && (
        <div data-testid="continuation-to" className={band}>
          <span aria-hidden className="shrink-0">↘</span>
          <span className="shrink-0">{t('thread.continue.toBand')}</span>
          {openedAt(latestTo)}
          {moreTo > 0 && <span data-testid="continuation-more" className="shrink-0">{t('thread.continue.more', { n: moreTo })}</span>}
          <button className={link} onClick={() => open(latestTo)}>{t('thread.continue.open')}</button>
        </div>
      )}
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

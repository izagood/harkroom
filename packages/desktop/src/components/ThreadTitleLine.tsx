import { useEffect, useRef, useState } from 'react';
import { useT } from '../i18n/useT';
import { ApiError } from '../lib/api';
import { getCommunityController, useActiveStore, useCommunityRegistry } from '../state/communities';
import { useThreadTitle } from '../lib/useThreadTitle';

/** 사람이 고칠 수 있는 제목 상한 — 서버 `thread_title.manual_title` 의 80자와 같다. */
const MAX_MANUAL = 80;

/**
 * 스레드 머리의 큰 제목 한 줄(시안 B안) — 머리말 줄 아래. 제목은 `useThreadTitle` 이 고른다
 * (사람 > 계획판 목표 > 에이전트 > 첫 글 규칙). 사람이 고치지 않은 제목에는 「자동」 칩을 단다.
 *
 * 고치기: 제목 클릭 · ✎(hover) · F2 → 입력칸. Enter 저장, Esc 취소. 비우고 저장하거나 「자동으로」를 누르면
 * 사람 제목을 지워 자동 제목으로 돌아간다. 고친 제목은 참여자 모두에게 같은 값이다(개인 별칭 아님).
 * 시안의 「만드는 중」·「⟳ 다시」 상태는 없다 — 에이전트 제목은 이미 도는 턴이 한 번 적을 뿐 따로 만드는 일이 없다.
 */
export function ThreadTitleLine({ channelId, rootId }: { channelId: string | null; rootId: string }) {
  const t = useT();
  const communityId = useCommunityRegistry((s) => s.activeId);
  const title = useThreadTitle(channelId, rootId, 120);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<null | 'failed' | 'oldServer'>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const boxRef = useRef<HTMLDivElement>(null);
  const editRef = useRef<HTMLDivElement>(null);
  // 고치기를 닫은 뒤 제목 줄로 포커스를 돌려준다 — 키보드 사용자가 자리를 잃지 않게(designer n2).
  const refocus = useRef(false);

  const start = () => {
    setDraft(title?.manual ?? title?.text ?? '');
    setError(null);
    setEditing(true);
  };
  useEffect(() => {
    if (editing) inputRef.current?.select();
    else if (refocus.current) { refocus.current = false; boxRef.current?.focus(); }
  }, [editing]);
  const close = () => { refocus.current = true; setEditing(false); };
  // 스레드가 바뀌면 고치던 것을 버린다 — 다른 스레드에 저장되면 안 된다.
  useEffect(() => { setEditing(false); }, [rootId]);

  const save = async (value: string | null) => {
    if (!channelId) return;
    setBusy(true);
    setError(null);
    try {
      const next = await getCommunityController(communityId).api.setThreadTitle(rootId, value);
      useActiveStore.getState().applyThreadTitle(channelId, rootId, next);
      close();
    } catch (err) {
      // 옛 서버(마이그 250 전)는 이 라우트를 모른다 — 하한을 올리지 않고 한 줄로 말한다(serverSurface.test.ts).
      setError(err instanceof ApiError && (err.status === 404 || err.status === 405) ? 'oldServer' : 'failed');
    } finally {
      setBusy(false);
    }
  };

  if (editing) {
    return (
      <div ref={editRef} className="flex items-center gap-2 border-b border-border px-4 py-1.5" data-testid="thread-title-edit">
        <input
          ref={inputRef}
          className="min-w-0 flex-1 rounded-row border border-border bg-surface px-2 py-0.5 text-body font-semibold"
          value={draft}
          maxLength={MAX_MANUAL}
          disabled={busy}
          aria-label={t('threadTitle.editLabel')}
          placeholder={t('threadTitle.placeholder')}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === 'Enter') {
              e.preventDefault();
              const value = draft.trim();
              // 자동 제목을 고치지 않고 Enter 만 쳤다 — 그 글자를 사람 제목으로 저장하면 「자동」이 풀리고
              // 뒤의 계획판 목표·에이전트 제목에 잠긴다. 그냥 닫는다(designer #3066 2).
              if (title?.source !== 'manual' && value === (title?.text ?? '')) { close(); return; }
              void save(value || null);
            }
            if (e.key === 'Escape') { e.preventDefault(); close(); }
          }}
          onBlur={(e) => {
            // 바깥을 누르면 취소로 닫는다. 「자동으로」 단추로 옮겨 가는 것(키보드 Tab)은 닫지 않는다.
            // 창이 포커스를 잃은 것(⌘Tab)이면 칸을 그대로 둔다 — 돌아오면 치던 제목이 남아 있다.
            if (busy || !document.hasFocus() || editRef.current?.contains(e.relatedTarget as Node | null)) return;
            setEditing(false);
          }}
        />
        {title?.manual && (
          <button className="shrink-0 rounded-row px-2 text-meta text-fg-muted hover:bg-surface-sunken" disabled={busy}
            // WebKit(macOS Tauri)은 단추를 눌러도 단추에 포커스를 주지 않아 relatedTarget 이 null 이 된다.
            // mousedown 을 막아 입력칸 blur 가 일지 않게 한다(MentionSuggest·Composer 와 같은 방법).
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => void save(null)}>
            {t('threadTitle.useAuto')}
          </button>
        )}
        {error && <span className="shrink-0 text-meta text-danger" role="alert">{t(error === 'oldServer' ? 'threadTitle.oldServer' : 'threadTitle.saveFailed')}</span>}
      </div>
    );
  }

  return (
    <div
      ref={boxRef}
      tabIndex={0}
      data-testid="thread-title"
      className="group flex min-w-0 items-center gap-2 border-b border-border px-4 py-1.5 outline-none focus-visible:bg-surface-sunken"
      onKeyDown={(e) => { if (e.key === 'F2' && channelId) { e.preventDefault(); start(); } }}
    >
      <button
        className="min-w-0 truncate text-left text-body font-semibold text-fg disabled:cursor-default"
        title={title?.text}
        disabled={!channelId}
        onClick={start}
      >
        {/* 제목을 아직 못 골랐으면(루트 못 받음) 빈 줄로 높이만 — 머리말의 「스레드」와 겹치지 않게(designer n4). */}
        {title?.text ?? '\u00a0'}
      </button>
      {title && title.source !== 'manual' && (
        <span className="shrink-0 rounded-full border border-border px-1.5 text-meta leading-4 text-fg-subtle"
          title={t('threadTitle.autoHint')} data-testid="thread-title-auto">
          {t('threadTitle.auto')}
        </span>
      )}
      {channelId && (
        <button className="shrink-0 rounded-row px-1 text-fg-subtle opacity-0 hover:bg-surface-sunken focus:opacity-100 group-hover:opacity-100"
          title={t('threadTitle.edit')} aria-label={t('threadTitle.edit')} onClick={start}>
          ✎
        </button>
      )}
    </div>
  );
}

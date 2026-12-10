import { createContext, useContext, useEffect, useRef, useState, type FocusEvent, type KeyboardEvent, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import type { MessagePreviewOk } from '@harkroom/shared';
import { useLocale, useT } from '../i18n/useT';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { useWindowView } from '../state/windowView';
import { useRefPreview, type MessageRefEntry } from '../lib/refPreviewCache';
import { useHostDocument, useHostView } from '../lib/hostDocument';
import { copyText } from '../lib/clipboard';
import { stampLabel } from '../lib/day';
import { Identity } from './Identity';

/**
 * 칩이 들어 있는 글(호스트)의 사정 — `MessageBody` 가 준다. 「↑ 위 글」은 링크한 글이 이 글보다 앞일 때만 붙는다(n3).
 */
export const RefHostContext = createContext<{ createdAt: string | null }>({ createdAt: null });

/**
 * 앱 안 링크 칩 — 소유자 결정 2026-12-10(P2). 바탕·테두리는 계획 칩(`PlanRefChip`)과 같은 것을 쓴다.
 * 칩은 지금의 링크와 **같은 곳으로 간다**(`fallback` 이 그리던 링크의 클릭을 그대로 받는다) — 여기서는 모양만 바꾼다.
 * 볼 수 없는 글(`locked`)은 작성자·채널·시각을 하나도 그리지 않는다.
 */
// 줄맞춤은 계획 칩과 같다(`align-[1px]`, 높이는 leading-5 + 테두리 = 22) — 한 줄에 같이 서도 어긋나지 않는다.
const BASE = 'mx-0.5 inline-flex max-w-[320px] items-center gap-1 rounded-row border px-1.5 align-[1px] text-meta leading-5';
const SOLID = `${BASE} border-border bg-surface-sunken`;
const DASHED = `${BASE} border-dashed border-border bg-transparent text-fg-subtle`;

/**
 * 칩 맨 앞의 보이지 않는 글자 — inline-flex 의 기준선은 첫 자식에서 잡는다. 첫 자식이 아바타(img)·PlanMark(svg)면
 * 기준선이 그림 바닥이 돼 칩마다 높이가 어긋난다(실측 약 3pt, s9 n1). 글자로 잡아 두 칩을 글자 기준선에 맞춘다.
 * `-mr-1` 은 gap-1 을 지워 폭을 더하지 않는다.
 */
export const BaselineProbe = () => <span aria-hidden="true" className="invisible -mr-1 w-0">{'\u200b'}</span>;

/** 첫 줄만, 마크다운·멘션 토큰·링크를 걷어 ~24자. */
export function excerptLine(raw: string, max = 24): string {
  const first = raw.split('\n').map((l) => l.trim()).find((l) => l.length > 0) ?? '';
  const plain = first
    .replace(/<@[^>]+>/g, '')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/(?:https?|harkroom):\/\/\S+/g, '')
    .replace(/^[#>\-*+\s]+|^\d+\.\s+/g, '')
    .replace(/[*_~`]/g, '')
    .replace(/\s+/g, ' ')
    .trim();
  const chars = [...plain];
  return chars.length > max ? `${chars.slice(0, max).join('')}…` : plain;
}

interface ChipProps {
  messageId: string;
  href: string;
  /** 지금의 맨 링크(옛 서버 404 일 때 그대로 쓴다). */
  fallback: ReactNode;
  /** 지금 링크의 클릭 동작(같은 곳으로 간다). */
  onActivate: () => void;
  busy: boolean;
}

export function MessageRefChip({ messageId, href, fallback, onActivate, busy }: ChipProps) {
  const t = useT();
  const entry = useRefPreview('message', messageId);
  const authorId = entry && entry.state === 'ok' ? entry.authorId : null;
  const author = useActiveStore((s) => (authorId ? s.accounts[authorId] : undefined));
  const view = useWindowView();
  const host = useContext(RefHostContext);
  const pop = usePopover();
  if (entry?.state === 'unsupported') return <>{fallback}</>;
  const link = (className: string, children: ReactNode, aria?: string, state?: string) => (
    <a
      ref={pop.anchorRef}
      href={href}
      rel="noreferrer noopener"
      data-testid="ref-chip"
      data-ref-state={state}
      data-link-kind="message"
      data-copy={href}
      aria-label={aria}
      aria-busy={busy || undefined}
      aria-haspopup="dialog"
      aria-expanded={pop.open}
      className={`${className} no-underline hover:bg-surface-hover ${busy ? 'cursor-progress opacity-70' : ''}`}
      onClick={(e) => { e.preventDefault(); pop.close(); onActivate(); }}
      onMouseEnter={pop.openSoon}
      onMouseLeave={pop.closeSoon}
      onKeyDown={pop.onAnchorKey}
      onBlur={pop.onFocusOut}
    >
      {children}
      {pop.open && entry && (
        <RefPopover entry={entry} href={href} anchor={pop.anchorRef.current} boxRef={pop.boxRef} viaKeyboard={pop.viaKeyboard}
          onExit={pop.exitToAnchor} onEnter={pop.cancel} onLeave={pop.closeSoon} onClose={pop.closeNow} onActivate={() => { pop.close(); onActivate(); }} />
      )}
    </a>
  );
  if (entry === undefined) {
    return (
      <span data-testid="ref-chip" data-ref-state="loading" data-copy={href} aria-label={t('chat.refChip.loading')} className={`${SOLID} w-28`}>
        {/* 글자가 없으면 기준선이 바닥으로 내려가 줄이 출렁인다 — 보이지 않는 글자로 기준선을 잡는다. */}
        <BaselineProbe />
        <span className="h-2 w-full rounded-row bg-surface-hover" />
      </span>
    );
  }
  if (entry.state === 'locked') return link(DASHED, <span className="truncate">🔒 {t('chat.refChip.locked')}</span>, t('chat.refChip.locked'), 'locked');
  if (entry.state === 'deleted') return link(DASHED, <span className="truncate">🗑 <span className="line-through">{t('chat.refChip.deleted')}</span></span>, t('chat.refChip.deleted'), 'deleted');
  if (entry.state === 'missing') return link(DASHED, <span className="truncate">⛓ {t('chat.refChip.missing')}</span>, t('chat.refChip.missing'), 'missing');
  if (entry.state === 'failed') return link(SOLID, <span className="truncate text-fg-muted">💬 {t('chat.refChip.post')} · {t('chat.refChip.failed')}</span>, `${t('chat.refChip.post')} · ${t('chat.refChip.failed')}`, 'failed');
  if (entry.state !== 'ok') return <>{fallback}</>;
  // 작성자를 아직 모르면(스토어에 없는 계정) 「글」로 대신한다(n2) — 「…」는 받는 중처럼 보인다.
  const name = author?.displayName || author?.handle || t('chat.refChip.post');
  const excerpt = excerptLine(entry.excerpt);
  // 같은 스레드이고 링크한 글이 **앞**일 때만 「↑ 위 글」(n3). 호스트 시각을 모르면 붙이지 않는다.
  const sameThread = view.threadRootId !== null && (entry.threadRootId ?? entry.id) === view.threadRootId
    && host.createdAt !== null && Date.parse(entry.createdAt) < Date.parse(host.createdAt);
  return link(
    SOLID,
    <>
      <BaselineProbe />
      <Identity account={author} variant="avatar" className="!h-4 !w-4 shrink-0" />
      <span className="shrink-0 font-semibold text-fg">{name}</span>
      {excerpt && <span className="min-w-0 truncate text-fg-muted">· {excerpt}</span>}
      {sameThread && <span className="shrink-0 text-fg-subtle">· {t('chat.refChip.sameThread')}</span>}
    </>,
    // 발췌가 비면 콜론 없이(n4).
    excerpt ? t('chat.refChip.aria', { author: name, excerpt }) : t('chat.refChip.ariaNoExcerpt', { author: name }),
    'ok',
  );
}

/** 마우스를 올린 뒤 이만큼 머물러야 연다(시안 규칙 5). */
export const REF_POPOVER_OPEN_MS = 400;
/** 떠난 뒤 이만큼 지나면 닫는다 — 칩에서 팝오버로 옮겨 가는 틈. */
export const REF_POPOVER_CLOSE_MS = 200;
const POP_WIDTH = 340;
const POP_MAX_HEIGHT = 260;
const EDGE_GAP = 8;

function usePopover() {
  const [open, setOpen] = useState(false);
  const [viaKeyboard, setViaKeyboard] = useState(false);
  const anchorRef = useRef<HTMLAnchorElement | null>(null);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const view = useHostView();
  const cancel = () => { if (timer.current) { clearTimeout(timer.current); timer.current = null; } };
  useEffect(() => cancel, []);
  const close = () => { cancel(); setOpen(false); };
  // 팝오버는 열 때의 칩 자리에 고정(fixed)돼 있다 — 열린 채 목록이 구르거나 창 크기가 바뀌면 칩과 떨어져 남는다(s9 n2).
  // 그때는 닫는다. 초점이 팝오버 안에 있었으면(키보드로 엶) 사라지는 버튼 대신 칩으로 돌린다 — 다시 굴리지 않게 preventScroll.
  useEffect(() => {
    if (!open) return;
    const onMove = (e: Event) => {
      const box = boxRef.current;
      if (box && e.target instanceof Node && box.contains(e.target)) return;
      const hadFocus = !!box && box.contains(box.ownerDocument.activeElement);
      cancel(); setOpen(false);
      if (hadFocus) anchorRef.current?.focus({ preventScroll: true });
    };
    view.addEventListener('scroll', onMove, true);
    view.addEventListener('resize', onMove);
    return () => { view.removeEventListener('scroll', onMove, true); view.removeEventListener('resize', onMove); };
  }, [open, view]);
  return {
    open, viaKeyboard, anchorRef, boxRef, cancel, close,
    openSoon: () => { cancel(); timer.current = setTimeout(() => { setViaKeyboard(false); setOpen(true); }, REF_POPOVER_OPEN_MS); },
    closeSoon: () => { cancel(); timer.current = setTimeout(() => setOpen(false), REF_POPOVER_CLOSE_MS); },
    /** Esc — 닫고 칩으로 초점을 돌린다. */
    closeNow: () => { close(); anchorRef.current?.focus(); },
    /** 팝오버 첫 버튼에서 Shift+Tab·마지막 버튼에서 Tab — 닫고 칩으로 돌아간다(비모달이라도 나가는 길은 칩으로 잇는다). */
    exitToAnchor: () => { close(); anchorRef.current?.focus(); },
    /** 초점이 칩과 팝오버 둘 다에서 나가면 닫는다. 팝오버는 portal 이지만 React 트리로는 칩 아래라 여기로 올라온다. */
    onFocusOut: (e: FocusEvent) => {
      if (!open) return;
      const to = e.relatedTarget as Node | null;
      if (to && (anchorRef.current?.contains(to) || boxRef.current?.contains(to))) return;
      cancel(); timer.current = setTimeout(() => setOpen(false), REF_POPOVER_CLOSE_MS);
    },
    /** 초점이 칩에 있을 때 Space → 팝오버(Enter 는 지금처럼 원문으로 간다). */
    onAnchorKey: (e: KeyboardEvent) => {
      // 팝오버 안 버튼의 키도 React 트리로 올라온다 — 칩 자신의 키만 다룬다(버튼의 Space 를 막지 않게).
      if (e.target !== e.currentTarget) return;
      if (e.key === ' ' || e.key === 'Spacebar') { e.preventDefault(); cancel(); setViaKeyboard(true); setOpen(true); }
      else if (e.key === 'Escape' && open) { e.preventDefault(); close(); }
    },
  };
}

/** 「# 채널 › 스레드」 — 채널을 모르면(내 목록에 없는 공개 채널) 채널 칸을 뺀다. */
function useCrumb(p: MessagePreviewOk | null): string {
  const t = useT();
  const channelName = useActiveStore((s) => (p ? s.channels.find((c) => c.id === p.channelId)?.name ?? null : null));
  if (!p) return '';
  return [channelName ? `# ${channelName}` : null, p.threadRootId ? t('chat.refChip.inThread') : null].filter(Boolean).join(' › ');
}

/** 발췌 여러 줄 — 멘션 토큰은 지금 이름으로, 마크다운·링크 꾸밈은 벗긴다. 줄은 남긴다. */
function useExcerptLines(raw: string): string {
  const accounts = useActiveStore((s) => s.accounts);
  return raw
    .split('\n')
    .map((l) => l
      .replace(/<@([^>\s]+)>/g, (_, id: string) => `@${accounts[id]?.handle ?? id.slice(0, 8)}`)
      .replace(/\[([^\]\n]+)\]\([^)\s]+\)/g, '$1')
      .replace(/^\s*(#{1,6}|>|[-*+]|\d+\.)\s+/, '')
      .replace(/[*_~`]/g, '')
      .trim())
    .filter((l) => l.length > 0)
    .join('\n');
}

function RefPopover({ entry, href, anchor, boxRef, viaKeyboard, onExit, onEnter, onLeave, onClose, onActivate }: {
  entry: MessageRefEntry; href: string; anchor: HTMLElement | null; boxRef: { current: HTMLDivElement | null }; viaKeyboard: boolean;
  onExit: () => void; onEnter: () => void; onLeave: () => void; onClose: () => void; onActivate: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const hostDoc = useHostDocument();
  const view = useHostView();
  const ok = entry.state === 'ok' ? entry : null;
  const author = useActiveStore((s) => (ok ? s.accounts[ok.authorId] : undefined));
  const crumb = useCrumb(ok);
  const text = useExcerptLines(ok?.excerpt ?? '');
  const [copied, setCopied] = useState(false);
  useEffect(() => { if (viaKeyboard) boxRef.current?.querySelector<HTMLElement>('button')?.focus(); }, [viaKeyboard]);
  // 볼 수 없는 칸은 아무것도 펼치지 않는다 — 불러오는 중은 칩이 아니라 막대라 여기 오지 않는다.
  if (entry.state === 'unsupported' || !anchor) return null;
  const rect = anchor.getBoundingClientRect();
  const below = rect.bottom + 4 + POP_MAX_HEIGHT <= view.innerHeight - EDGE_GAP;
  const left = Math.max(EDGE_GAP, Math.min(rect.left, view.innerWidth - POP_WIDTH - EDGE_GAP));
  const style = below
    ? { position: 'fixed' as const, left, top: rect.bottom + 4, width: POP_WIDTH }
    : { position: 'fixed' as const, left, bottom: view.innerHeight - rect.top + 4, width: POP_WIDTH };
  const copy = () => { void copyText(href, null, view).then((r) => setCopied(r === 'copied')); };
  const btn = 'inline-flex items-center gap-1 rounded-row border border-border px-2 py-0.5 text-meta hover:bg-surface-hover focus-visible:outline focus-visible:outline-2 focus-visible:outline-link';
  const copyBtn = (
    <button type="button" data-testid="ref-pop-copy" className={`${btn} bg-surface text-fg`} onClick={(e) => { e.stopPropagation(); e.preventDefault(); copy(); }}>
      ⧉ {copied ? t('chat.refChip.copied') : t('chat.refChip.copy')}
    </button>
  );
  const hidden = (icon: string, title: string, note: string) => (
    <>
      <div className="flex items-center gap-2">
        <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full border border-dashed border-border-strong bg-surface-sunken text-meta">{icon}</span>
        <div className="min-w-0"><div className="font-semibold text-fg">{title}</div></div>
      </div>
      <div className="mt-2 rounded-row border border-dashed border-border-strong bg-surface-sunken px-2.5 py-2 text-meta text-fg-muted">{note}</div>
      <div className="mt-2.5 flex gap-1.5">{copyBtn}</div>
    </>
  );
  let body: ReactNode;
  if (entry.state === 'locked') body = hidden('🔒', t('chat.refChip.locked'), t('chat.refChip.lockedNote'));
  else if (entry.state === 'deleted') body = hidden('🗑', t('chat.refChip.deleted'), t('chat.refChip.deletedNote'));
  else if (entry.state === 'missing') body = hidden('⛓', t('chat.refChip.missing'), t('chat.refChip.missingNote'));
  else if (entry.state === 'failed') body = hidden('💬', `${t('chat.refChip.post')} · ${t('chat.refChip.failed')}`, t('chat.refChip.failedNote'));
  else if (ok) {
    const name = author?.displayName || author?.handle || t('chat.refChip.post');
    const meta = [crumb, stampLabel(ok.createdAt, locale)].filter(Boolean).join(' · ');
    body = (
      <>
        <div className="flex items-center gap-2">
          <Identity account={author} variant="avatar" className="!h-7 !w-7 shrink-0" />
          <div className="min-w-0">
            <div className="truncate font-semibold text-fg">{name}</div>
            <div className="truncate text-meta text-fg-muted">{meta}</div>
          </div>
        </div>
        {text && <div data-testid="ref-pop-excerpt" className="mt-2 line-clamp-4 whitespace-pre-line break-words text-fg">{text}</div>}
        {ok.attachmentCount > 0 && (
          <div className="mt-2"><span className="inline-flex items-center gap-1 rounded-row border border-border bg-surface-sunken px-1.5 text-meta text-fg">📎 {t('chat.refChip.attachments', { n: ok.attachmentCount })}</span></div>
        )}
        <div className="mt-2.5 flex flex-wrap gap-1.5">
          <button type="button" data-testid="ref-pop-open" className={`${btn} border-fg bg-fg text-surface`} onClick={(e) => { e.stopPropagation(); e.preventDefault(); onActivate(); }}>
            ↗ {t('chat.refChip.open')}
          </button>
          {/* 답글일 때만 — 최상위 글이면 원문 이동과 같은 곳이다(P5 모바일과 같은 판단). */}
          {ok.threadRootId && (
            <button type="button" data-testid="ref-pop-thread" className={`${btn} bg-surface text-fg`}
              onClick={(e) => { e.stopPropagation(); e.preventDefault(); onClose(); void getController().openThread(ok.threadRootId!, { channelId: ok.channelId }); }}>
              💬 {t('chat.refChip.thread')}
            </button>
          )}
          {copyBtn}
        </div>
      </>
    );
  }
  return createPortal(
    <div
      ref={boxRef}
      // 상자가 초점을 받을 수 있어야(Tab 순서에는 안 듦) 버튼 밖 글자를 눌렀을 때 focusout 의 relatedTarget 이
      // 상자가 된다 — 없으면 WebKit 은 null 을 줘 0.2초 뒤 닫힌다(s9 n4, WebKit·Chromium 확인).
      tabIndex={-1}
      role="dialog"
      aria-label={t('chat.refChip.preview')}
      data-testid="ref-popover"
      data-ref-state={entry.state}
      style={style}
      onMouseEnter={onEnter}
      onMouseLeave={onLeave}
      onClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onClose(); return; }
        if (e.key !== 'Tab') return;
        const btns = Array.from(boxRef.current?.querySelectorAll<HTMLElement>('button') ?? []);
        if (e.shiftKey && e.target === btns[0]) { e.preventDefault(); onExit(); }
        // 마지막 버튼에서 Tab — 칩에 초점을 준 뒤 기본 동작은 그대로 둬 브라우저가 칩 **다음**으로 옮기게 한다.
        else if (!e.shiftKey && e.target === btns[btns.length - 1]) onExit();
      }}
      className="z-50 overflow-hidden rounded-card bg-surface-raised p-3 text-body shadow-float outline-none"
    >
      {body}
    </div>,
    hostDoc.body,
  );
}

/** 글 링크가 **정확히 한 글**을 가리키면 그 id(시안 규칙 6). 계획·첨부는 이 꼴에 안 걸린다. 같은 글을 두 번 적은 것은 하나로 본다. */
const MESSAGE_LINK = /harkroom:\/\/message\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})/gi;
export function singleMessageLinkId(body: string): string | null {
  const ids = new Set([...body.matchAll(MESSAGE_LINK)].map((m) => m[1]!.toLowerCase()));
  return ids.size === 1 ? [...ids][0]! : null;
}

/** 글 아래 카드(B) — `ok` 일 때만 그린다(🔒·🗑·⛓·받는 중·옛 서버면 아무것도). 누르면 칩처럼 원문으로 간다. */
export function MessageRefCard({ messageId, onActivate }: { messageId: string; onActivate: () => void }) {
  const t = useT();
  const locale = useLocale();
  const entry = useRefPreview('message', messageId);
  const ok = entry && entry.state === 'ok' ? entry : null;
  const author = useActiveStore((s) => (ok ? s.accounts[ok.authorId] : undefined));
  const crumb = useCrumb(ok);
  const text = useExcerptLines(ok?.excerpt ?? '');
  if (!ok) return null;
  const name = author?.displayName || author?.handle || t('chat.refChip.post');
  const meta = [crumb, stampLabel(ok.createdAt, locale)].filter(Boolean).join(' · ');
  return (
    <button
      type="button"
      data-testid="ref-card"
      data-copy={`harkroom://message/${messageId}`}
      aria-label={excerptLine(ok.excerpt) ? t('chat.refChip.aria', { author: name, excerpt: excerptLine(ok.excerpt) }) : t('chat.refChip.ariaNoExcerpt', { author: name })}
      onClick={onActivate}
      className="mt-2 block w-full max-w-[520px] rounded-row border border-l-[3px] border-border border-l-border-strong bg-surface-raised px-2.5 py-2 text-left hover:bg-surface-hover"
    >
      {/* 이름 뒤 「·」 간격을 다른 「·」(글자 사이 공백)와 같게 gap-1 — 아바타와 이름 사이만 mr-0.5 로 지금 폭(6px)을 지킨다(s9 n3). */}
      <span className="flex min-w-0 items-center gap-1 text-meta text-fg-muted">
        <Identity account={author} variant="avatar" className="!h-4 !w-4 mr-0.5 shrink-0" />
        <span className="shrink-0 font-semibold text-fg">{name}</span>
        {meta && <span className="min-w-0 truncate">· {meta}</span>}
      </span>
      {text && <span className="mt-0.5 line-clamp-2 whitespace-pre-line break-words text-meta leading-5 text-fg">{text}</span>}
      {ok.attachmentCount > 0 && (
        <span className="mt-1.5 inline-flex items-center gap-1 rounded-row border border-border bg-surface-sunken px-1.5 text-meta text-fg">📎 {t('chat.refChip.attachments', { n: ok.attachmentCount })}</span>
      )}
    </button>
  );
}

function sizeText(bytes: number): string {
  if (bytes < 1024) return `${bytes}B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)}KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)}MB`;
}

export const BARE_UUID = /\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi;

/** 본문 속 맨 uuid — 서버가 첨부라고(`ok`) 답할 때만 📎 칩, 아니면 글자 그대로. */
export function AttachmentUuid({ id }: { id: string }) {
  const t = useT();
  const entry = useRefPreview('attachment', id.toLowerCase());
  if (!entry || entry.state !== 'ok') return <>{id}</>;
  return (
    <span data-testid="attachment-ref-chip" data-attachment-id={id} data-copy={id} title={id} aria-label={t('chat.refChip.attachmentAria', { name: entry.filename })} className={`${SOLID} text-fg`}>
      <span className="min-w-0 truncate">📎 {entry.filename}</span>
      <span className="shrink-0 text-fg-muted">· {sizeText(entry.sizeBytes)}</span>
    </span>
  );
}

/** 글자 조각 속 맨 uuid 를 `AttachmentUuid` 로 바꾼다. uuid 가 없으면 글자 그대로. */
export function withAttachmentUuids(text: string): ReactNode {
  const out: ReactNode[] = [];
  let cursor = 0;
  for (const m of text.matchAll(BARE_UUID)) {
    if (m.index > cursor) out.push(text.slice(cursor, m.index));
    out.push(<AttachmentUuid key={`${m.index}`} id={m[0]} />);
    cursor = m.index + m[0].length;
  }
  if (out.length === 0) return text;
  if (cursor < text.length) out.push(text.slice(cursor));
  return out;
}

import type { ReactNode } from 'react';
import { useT } from '../i18n/useT';
import { useActiveStore } from '../state/communities';
import { useWindowView } from '../state/windowView';
import { useRefPreview } from '../lib/refPreviewCache';
import { Identity } from './Identity';

/**
 * 앱 안 링크 칩 — 소유자 결정 2026-12-10(P2). 바탕·테두리는 계획 칩(`PlanRefChip`)과 같은 것을 쓴다.
 * 칩은 지금의 링크와 **같은 곳으로 간다**(`fallback` 이 그리던 링크의 클릭을 그대로 받는다) — 여기서는 모양만 바꾼다.
 * 볼 수 없는 글(`locked`)은 작성자·채널·시각을 하나도 그리지 않는다.
 */
// 줄맞춤은 계획 칩과 같다(`align-[1px]`, 높이는 leading-5 + 테두리 = 22) — 한 줄에 같이 서도 어긋나지 않는다.
const BASE = 'mx-0.5 inline-flex max-w-[320px] items-center gap-1 rounded-row border px-1.5 align-[1px] text-meta leading-5';
const SOLID = `${BASE} border-border bg-surface-sunken`;
const DASHED = `${BASE} border-dashed border-border bg-transparent text-fg-subtle`;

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
  if (entry?.state === 'unsupported') return <>{fallback}</>;
  const link = (className: string, children: ReactNode, aria?: string, state?: string) => (
    <a
      href={href}
      rel="noreferrer noopener"
      data-testid="ref-chip"
      data-ref-state={state}
      data-link-kind="message"
      data-copy={href}
      aria-label={aria}
      aria-busy={busy || undefined}
      className={`${className} no-underline hover:bg-surface-hover ${busy ? 'cursor-progress opacity-70' : ''}`}
      onClick={(e) => { e.preventDefault(); onActivate(); }}
    >
      {children}
    </a>
  );
  if (entry === undefined) {
    return (
      <span data-testid="ref-chip" data-ref-state="loading" aria-label={t('chat.refChip.loading')} className={`${SOLID} w-28`}>
        {/* 글자가 없으면 기준선이 바닥으로 내려가 줄이 출렁인다 — 보이지 않는 글자로 기준선을 잡는다. */}
        <span aria-hidden="true" className="invisible -mr-1 w-0">{'\u200b'}</span>
        <span className="h-2 w-full rounded-row bg-surface-hover" />
      </span>
    );
  }
  if (entry.state === 'locked') return link(DASHED, <span className="truncate">🔒 {t('chat.refChip.locked')}</span>, t('chat.refChip.locked'), 'locked');
  if (entry.state === 'deleted') return link(DASHED, <span className="truncate">🗑 <span className="line-through">{t('chat.refChip.deleted')}</span></span>, t('chat.refChip.deleted'), 'deleted');
  if (entry.state === 'missing') return link(DASHED, <span className="truncate">⛓ {t('chat.refChip.missing')}</span>, t('chat.refChip.missing'), 'missing');
  if (entry.state === 'failed') return link(SOLID, <span className="truncate text-fg-muted">💬 {t('chat.refChip.post')} · {t('chat.refChip.failed')}</span>, `${t('chat.refChip.post')} · ${t('chat.refChip.failed')}`, 'failed');
  if (entry.state !== 'ok') return <>{fallback}</>;
  const name = author?.displayName || author?.handle || '…';
  const excerpt = excerptLine(entry.excerpt);
  const sameThread = view.threadRootId !== null && (entry.threadRootId ?? entry.id) === view.threadRootId;
  return link(
    SOLID,
    <>
      <Identity account={author} variant="avatar" className="!h-4 !w-4 shrink-0" />
      <span className="shrink-0 font-semibold text-fg">{name}</span>
      {excerpt && <span className="min-w-0 truncate text-fg-muted">· {excerpt}</span>}
      {sameThread && <span className="shrink-0 text-fg-subtle">· {t('chat.refChip.sameThread')}</span>}
    </>,
    t('chat.refChip.aria', { author: name, excerpt }),
    'ok',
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

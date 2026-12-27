import { useEffect, useId, useRef, useState } from 'react';
import {
  INLINE_VIEWER_DEFAULT_HEIGHT,
  INLINE_VIEWER_MAX_HEIGHT,
  INLINE_VIEWER_MIN_HEIGHT,
  INLINE_VIEWER_MIN_WIDTH,
  type AttachmentRow,
} from '@harkroom/shared';
import { getController } from '../state/controller';
import { passPreview, type PreviewPass } from '../lib/previewAllowance';
import { requestInlineSlot } from '../lib/inlineViewerSlots';
import { viewOf } from '../lib/hostDocument';
import { useT } from '../i18n/useT';
import { useWindowPreview, type PreviewFrom } from '../state/windowView';
import { findAppWindow } from '../lib/appWindows';
import { noteArtifactOpener } from './ArtifactPreview';

/**
 * 글 안 뷰어(V2) — `artifact.publish` 에 `display: "inline"` 으로 올린 HTML 을 **글 안에 바로** 그린다.
 * 기준: 계획 ②절, 소유자 결정 2026-12-03 「뷰어 안 스크립트 없음, 간단한 것은 글 안에 바로 그리기」.
 *
 * ## 격리
 * - iframe `sandbox=""`(허용 값 없음): 스크립트·폼·팝업·같은 origin·상위 이동이 모두 막힌다.
 *   `allow-scripts`·`allow-same-origin` 은 주지 않는다. 서버도 inline 버전에는 스크립트 길 없는 CSP 를 단다(V1).
 * - 앱↔페이지 통로(postMessage 등)는 0 개다. 높이는 페이지가 아니라 에이전트가 준 힌트(120~720, 기본 360)로 정하고,
 *   넘치는 내용은 iframe 안에서 스크롤한다. 폭도 에이전트 힌트(160~1600)다 — 글 칸보다 넓으면 글 칸 폭으로 줄이고
 *   (`max-width: 100%`), 힌트가 없으면 지금처럼 `min(40rem, 칸 폭)` 이다(소유자 결정 2026-12-03 「높이·폭 둘 다」).
 * - 칸의 테두리와 머리줄(제목·판·⤢)은 **iframe 밖에서 앱이 그린다** — 페이지가 앱 화면을 흉내 내도 그 경계는
 *   가릴 수 없다. 「에이전트가 그린 HTML」 배지는 두지 않는다(소유자 결정 2026-12-03). 프레임은 스크립트·폼·상위 이동이
 *   없어 안의 버튼 흉내는 눌러도 아무것도 하지 않는다.
 * - 머리줄 ⤢ [크게 보기]는 같은 판을 미리보기 패널에 **창 전체(⤢)로** 연다 — 모바일 글 안 뷰어의 머리줄(전체 화면
 *   미리보기)과 같은 길이다. 처음(2026-12-03)에는 「길고 전체로 볼 것은 카드로 준다」며 두지 않았는데, 글 안에 그린 도식도
 *   크게 볼 길이 필요하다는 소유자 신고(2026-12-09)로 되살렸다. Esc 는 바로 닫는다(`ArtifactPreview` 의 openedLarge).
 *   새 창 안의 뷰어는 그 창의 패널에 연다(창 전체는 메인 창에만 있다).
 * - 첫 `load` 다음의 `load` 는 페이지 스스로의 이동으로 보고 프레임을 내린다(`ArtifactPreview` 와 같은 규칙).
 *
 * ## 자원
 * 화면 ±1장 안에 있을 때만 iframe 을 띄우고(IntersectionObserver), 동시에 12개까지만 둔다(`inlineViewerSlots` 의 `INLINE_VIEWER_LIVE_MAX`).
 * 화면 밖으로 나가면 내린다. 다시 들어오면 서명 경로를 새로 받는다(60초짜리라 쥐고 있지 않는다).
 * 자리를 기다리는 동안(idle)은 빈 판이 아니라 기다린다는 한 줄을 보인다(designer #1).
 *
 * ## 허용 칸
 * 데스크톱 내비게이션 훅의 미리보기 허용 칸은 앱 전역에 하나라, allow → src → 첫 `load` 를 `passPreview` 줄로
 * 하나씩 지난다 — 여러 뷰어가 한꺼번에 떠도 서로의(그리고 옆 패널의) 칸을 덮지 않는다.
 */
export function clampInlineHeight(h: number | null | undefined): number {
  if (typeof h !== 'number' || !Number.isFinite(h)) return INLINE_VIEWER_DEFAULT_HEIGHT;
  return Math.min(INLINE_VIEWER_MAX_HEIGHT, Math.max(INLINE_VIEWER_MIN_HEIGHT, Math.round(h)));
}

/** 폭 힌트(px). 없거나 숫자가 아니면 `null`(→ 기본 폭). 하한만 두고 상한은 글 칸 폭(CSS `max-width: 100%`)이 정한다. */
export function clampInlineWidth(w: number | null | undefined): number | null {
  if (typeof w !== 'number' || !Number.isFinite(w)) return null;
  return Math.max(INLINE_VIEWER_MIN_WIDTH, Math.round(w));
}

type Phase =
  | { kind: 'idle' }
  | { kind: 'loading' }
  | { kind: 'ready'; url: string }
  | { kind: 'navigated' }
  | { kind: 'error' };

export function InlineArtifact({ attachment, from = 'channel' }: {
  attachment: AttachmentRow;
  /** 이 뷰어가 놓인 칸 — 크게 볼 때 미리보기가 남길 칸(`ArtifactCard` 와 같다). */
  from?: PreviewFrom;
}) {
  const t = useT();
  const preview = useWindowPreview();
  const ref = attachment.artifact!;
  const height = clampInlineHeight(ref.height);
  const width = clampInlineWidth(ref.width);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const [near, setNear] = useState(false);
  const [slot, setSlot] = useState(false);
  const [phase, setPhase] = useState<Phase>({ kind: 'idle' });
  const loads = useRef(0);
  const key = useId();

  // 화면 ±1장 안인가. IntersectionObserver 가 없는 곳(옛 WebKit 등)에서는 늘 안으로 본다 — 상한(`INLINE_VIEWER_LIVE_MAX`)이 남는다.
  // 관찰자는 **칸이 놓인 창**의 것을 쓴다(`viewOf(el.ownerDocument)`, `Menu` 와 같은 길). 새 창은 메인의 React 가
  // 포털로 그리므로 전역 `IntersectionObserver` 는 메인 창 화면을 기준으로 잰다 — 새 창의 칸은 늘 「밖」이라
  // 자리를 청하지 못하고 빈 판으로 남았다(2026-12-03).
  useEffect(() => {
    const el = boxRef.current;
    if (!el) return;
    const Io = (viewOf(el.ownerDocument) as Window & { IntersectionObserver?: typeof IntersectionObserver }).IntersectionObserver;
    if (typeof Io === 'undefined') { setNear(true); return; }
    const io = new Io(
      (entries) => { for (const e of entries) setNear(e.isIntersecting); },
      { rootMargin: '100% 0px 100% 0px' },
    );
    io.observe(el);
    return () => io.disconnect();
  }, []);

  // 가까우면 자리를 청하고, 멀어지면 내놓는다.
  useEffect(() => {
    if (!near) { setSlot(false); return; }
    let alive = true;
    const release = requestInlineSlot(key, () => { if (alive) setSlot(true); });
    return () => { alive = false; release(); setSlot(false); };
  }, [near, key]);

  // 자리를 받으면 서명 경로를 받아 띄운다. 자리를 잃으면 내린다.
  const pass = useRef<PreviewPass | null>(null);
  useEffect(() => {
    if (!slot) { setPhase((p) => (p.kind === 'navigated' ? p : { kind: 'idle' })); return; }
    let alive = true;
    loads.current = 0;
    setPhase({ kind: 'loading' });
    getController().issuePreview(attachment.id).then(async (ticket) => {
      if (!alive) return;
      // src 를 넣기 전에 그 URL 하나만 내비게이션 훅에 허용해 둔다(`ArtifactPreview` 와 같다). 칸이 하나라 줄을 선다.
      const p = passPreview(ticket.url);
      pass.current = p;
      await p.allowed;
      if (alive) setPhase({ kind: 'ready', url: ticket.url });
      else p.release();
    }).catch(() => { if (alive) setPhase({ kind: 'error' }); });
    return () => { alive = false; pass.current?.release(); pass.current = null; };
  }, [slot, attachment.id]);

  return (
    <div
      className={`${width === null ? 'w-[min(40rem,100%)]' : ''} max-w-full overflow-hidden rounded-card border border-border bg-surface`}
      style={width === null ? undefined : { width }}
      data-testid="inline-artifact"
      data-width={width ?? undefined}
    >
      <div className="flex items-center gap-2 border-b border-border px-3 py-1.5 text-meta">
        <span className="min-w-0 flex-1 truncate text-fg" title={ref.title}>{ref.title}</span>
        <span className="shrink-0 text-meta text-fg-subtle" data-testid="inline-artifact-version">{ref.version > 1
          ? t('artifact.card.versionWithPrev', { version: ref.version, prev: ref.version - 1 })
          : t('artifact.card.version', { version: ref.version })}</span>
        <button
          type="button"
          onClick={(e) => {
            // 이 판을 이미 새 창으로 떼어 냈으면 그 창을 앞으로 — 카드(`ArtifactCard`)와 같은 규칙.
            const popped = findAppWindow({ kind: 'artifact', channelId: '', attachmentId: attachment.id });
            if (popped) { popped.win.focus(); return; }
            noteArtifactOpener(e.currentTarget, e.detail === 0);
            preview.open(attachment, from, { expanded: true });
          }}
          title={t('artifact.inline.expand', { title: ref.title })}
          aria-label={t('artifact.inline.expand', { title: ref.title })}
          data-testid="inline-artifact-expand"
          className="-my-1 -mr-1.5 inline-flex h-7 min-w-7 shrink-0 items-center justify-center rounded-row text-body text-fg-muted hover:bg-surface-sunken hover:text-fg"
        >⤢</button>
      </div>
      <div ref={boxRef} style={{ height }} className="relative bg-surface-sunken" data-testid="inline-artifact-box" data-height={height}>
        {phase.kind === 'ready' ? (
          <iframe
            key={phase.url}
            src={phase.url}
            title={ref.title}
            data-testid="inline-artifact-frame"
            // 허용 값 없음 — 스크립트·폼·팝업·같은 origin 모두 막힌다. 위 머리 주석 참고.
            sandbox=""
            referrerPolicy="no-referrer"
            loading="lazy"
            className="h-full w-full border-0 bg-white"
            onLoad={() => {
              loads.current += 1;
              // 첫 load 면 허용 칸을 다 쓴 것이다 — 줄의 다음 뷰어(또는 옆 패널)에게 넘긴다.
              if (loads.current === 1) { pass.current?.release(); pass.current = null; }
              if (loads.current > 1) setPhase({ kind: 'navigated' });
            }}
          />
        ) : (
          <div className="flex h-full items-center justify-center p-4 text-center text-body text-fg-muted" data-testid="inline-artifact-state" data-state={phase.kind}>
            {phase.kind === 'idle' && near && t('artifact.inline.waiting')}
            {phase.kind === 'loading' && t('artifact.panel.loading')}
            {phase.kind === 'navigated' && t('artifact.panel.navigated')}
            {phase.kind === 'error' && t('artifact.panel.failed')}
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * 짧은 한 줄 + 「자세히」(모델과 연결 시안 2판). 늘 보이는 것은 짧은 문구와 버튼 하나까지다.
 *
 * - **누르기·Enter**: 짧은 문구 전체가 버튼이다(`aria-expanded`). 누르면 그 자리에 펼쳐진 채로 남고 Esc 로 닫힌다.
 * - **마우스**: 올리면 0.3초 뒤에 뜬다. 뜬 설명 위로 옮겨 가도 남는다. 줄 상자(`overflow-hidden`)에 잘리지 않게 `body` 에
 *   띄운다. 눌러서 닫거나 Esc 로 닫으면 마우스가 나갔다 들어와야 다시 뜬다.
 * - `peek`: 옆의 꺼진 버튼에 마우스가 올라와 있나 — 그때도 같은 설명이 뜬다.
 * - 실패(`tone="fail"`)는 짧은 문구만 알린다(`role="alert"`) — 자세히까지 읽지 않는다.
 */
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useT } from '../../i18n/useT';
import { useHostDocument, useHostView } from '../../lib/hostDocument';

const OPEN_DELAY_MS = 300;
const CLOSE_DELAY_MS = 150;
const POP_WIDTH = 460;
const EDGE_GAP = 8;

export type ReasonMark = 'ok' | 'no' | 'warn' | 'unknown';
export interface ReasonAction { label: string; onClick: () => void; disabled?: boolean }

const MARK: Record<ReasonMark, { glyph: string; cls: string }> = {
  ok: { glyph: '✓', cls: 'text-link' },
  no: { glyph: '✗', cls: 'rounded-sm bg-accent text-fg-on-strong' },
  warn: { glyph: '!', cls: 'text-warning' },
  unknown: { glyph: '?', cls: 'rounded-full border border-dashed border-fg-muted text-fg-muted' },
};

const TONE = {
  plain: '',
  fail: 'rounded-row border border-l-4 border-accent bg-accent-surface px-2.5 py-1',
  info: 'rounded-row border border-border bg-surface-sunken px-3 py-1',
} as const;

const ACTION = 'min-h-7 shrink-0 rounded-row border border-border-strong bg-surface-raised px-2.5 text-meta font-semibold text-fg hover:bg-surface-sunken disabled:opacity-50 pointer-coarse:min-h-11';

function Glyph({ mark }: { mark: ReasonMark }) {
  return (
    <span aria-hidden className={`inline-flex h-4 w-4 shrink-0 items-center justify-center text-meta font-bold leading-none ${MARK[mark].cls}`}>
      {MARK[mark].glyph}
    </span>
  );
}

export function ReasonNote({ mark, short, detail = [], action, inner, tone = 'plain', peek = false, shortId, testId }: {
  mark: ReasonMark;
  short: string;
  /** 긴 설명(한 줄씩). 비면 「자세히」가 서지 않는다. */
  detail?: readonly string[];
  /** 늘 보이는 버튼 하나. */
  action?: ReasonAction;
  /** 자세히 안의 버튼. */
  inner?: ReasonAction;
  tone?: keyof typeof TONE;
  peek?: boolean;
  /** 짧은 문구의 id — 꺼진 버튼이 `aria-describedby` 로 가리킨다. */
  shortId?: string;
  testId?: string;
}) {
  const t = useT();
  const hostDoc = useHostDocument();
  const view = useHostView();
  const detailId = useId();
  const [open, setOpen] = useState(false);
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const wrap = useRef<HTMLDivElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const muted = useRef(false);
  const hasDetail = detail.length > 0;

  const clear = useCallback(() => { if (timer.current) { clearTimeout(timer.current); timer.current = null; } }, []);
  const popSoon = useCallback(() => {
    clear();
    if (muted.current) return;
    timer.current = setTimeout(() => { if (wrap.current) setAnchor(wrap.current.getBoundingClientRect()); }, OPEN_DELAY_MS);
  }, [clear]);
  const unpopSoon = useCallback(() => {
    clear();
    muted.current = false;
    timer.current = setTimeout(() => setAnchor(null), CLOSE_DELAY_MS);
  }, [clear]);
  const dismiss = useCallback(() => { clear(); muted.current = true; setAnchor(null); }, [clear]);
  useEffect(() => clear, [clear]);

  const peeked = useRef(false);
  useEffect(() => {
    if (peek) { peeked.current = true; popSoon(); } else if (peeked.current) { peeked.current = false; unpopSoon(); }
  }, [peek, popSoon, unpopSoon]);

  const shown = anchor !== null && !open && hasDetail;
  // 뜬 설명은 포커스가 어디에 있든 Esc 로 닫힌다. 그 Esc 가 설정 화면까지 닫지 않게 먼저 잡는다. 스크롤하면 자리가 어긋나므로 닫는다.
  useEffect(() => {
    if (!shown) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); dismiss(); } };
    const onScroll = (e: Event) => { if (!pop.current?.contains(e.target as Node)) { clear(); setAnchor(null); } };
    hostDoc.addEventListener('keydown', onKey, true);
    hostDoc.addEventListener('scroll', onScroll, true);
    return () => { hostDoc.removeEventListener('keydown', onKey, true); hostDoc.removeEventListener('scroll', onScroll, true); };
  }, [shown, hostDoc, dismiss, clear]);

  // 아래에 자리가 없으면 위로. 그린 뒤 실제 높이로 정한다(칠하기 전이라 깜빡이지 않는다).
  useLayoutEffect(() => {
    const el = pop.current;
    if (!shown || !el || !anchor) return;
    const h = el.offsetHeight;
    const below = anchor.bottom + 4 + h <= view.innerHeight - EDGE_GAP;
    el.style.top = `${Math.max(EDGE_GAP, below ? anchor.bottom + 4 : anchor.top - 4 - h)}px`;
  }, [shown, anchor, view]);

  const toggle = () => {
    clear();
    setAnchor(null);
    // 눌러서 닫으면 마우스가 아직 위에 있어도 바로 다시 뜨지 않는다.
    muted.current = open;
    setOpen(!open);
  };

  const body = (
    <>
      {detail.map((line, i) => <p key={i}>{line}</p>)}
      {inner && <button type="button" className={`${ACTION} mt-1.5`} disabled={inner.disabled} onClick={inner.onClick}>{inner.label}</button>}
    </>
  );
  const role = tone === 'fail' ? 'alert' : tone === 'info' ? 'status' : undefined;

  return (
    <div
      ref={wrap}
      data-testid={testId}
      data-mark={mark}
      className={`flex min-w-0 basis-full flex-wrap items-center gap-x-2.5 gap-y-1 break-keep text-meta ${TONE[tone]}`}
      onMouseEnter={hasDetail ? popSoon : undefined}
      onMouseLeave={hasDetail ? unpopSoon : undefined}
      onKeyDown={(e) => {
        if (e.key !== 'Escape' || !open) return;
        e.preventDefault();
        e.stopPropagation();
        muted.current = true;
        setOpen(false);
      }}
    >
      {/* 버튼 안의 글자는 알림으로 읽히지 않는다 — 짧은 문구만 따로 알린다. */}
      {hasDetail && role && <span role={role} className="sr-only">{short}</span>}
      {hasDetail ? (
        <button
          type="button"
          aria-expanded={open}
          aria-controls={open ? detailId : undefined}
          className="flex min-h-7 min-w-0 flex-[0_1_auto] items-center gap-2 rounded-row text-left pointer-coarse:min-h-11"
          onClick={toggle}
        >
          <Glyph mark={mark} />
          <span className="min-w-0 [overflow-wrap:anywhere]">
            <span id={shortId} className="font-semibold text-fg">{short}</span>{' '}
            <span className="whitespace-nowrap font-semibold text-link">{t(open ? 'execCred.less' : 'execCred.more')} <span aria-hidden>{open ? '▴' : '▾'}</span></span>
          </span>
        </button>
      ) : (
        <span className="inline-flex min-h-6 min-w-0 items-center gap-2 text-fg-muted">
          <Glyph mark={mark} />
          <span id={shortId} role={role} className={`min-w-0 [overflow-wrap:anywhere] ${tone === 'fail' ? 'font-semibold text-fg' : ''}`}>{short}</span>
        </span>
      )}
      {action && <button type="button" className={`${ACTION} ml-auto`} disabled={action.disabled} onClick={action.onClick}>{action.label}</button>}
      {open && hasDetail && (
        <div id={detailId} data-testid="reason-detail" className="basis-full space-y-0.5 pb-1 pl-6 text-fg [overflow-wrap:anywhere]">{body}</div>
      )}
      {shown && createPortal(
        <div
          ref={pop}
          role="tooltip"
          data-testid="reason-pop"
          style={{
            position: 'fixed',
            top: anchor.bottom + 4,
            left: Math.max(EDGE_GAP, Math.min(anchor.left, view.innerWidth - Math.min(anchor.width || POP_WIDTH, POP_WIDTH) - EDGE_GAP)),
            width: Math.min(anchor.width || POP_WIDTH, POP_WIDTH),
          }}
          className="z-50 space-y-0.5 break-keep rounded-card border border-border-strong bg-surface-raised px-3 py-2 text-meta text-fg shadow-float [overflow-wrap:anywhere]"
          onMouseEnter={clear}
          onMouseLeave={unpopSoon}
        >
          {body}
        </div>,
        hostDoc.body,
      )}
    </div>
  );
}

import { createContext, useContext, useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { A2UI_ICON_NAMES, A2UI_ICON_SVG_PATH_RE, type A2uiIconName } from '@harkroom/shared/a2ui';
import { useT } from '../i18n/useT';
import { acquireAttachmentUrl } from '../lib/attachmentUrlCache';
import { useHostDocument } from '../lib/hostDocument';
import { useActiveStore } from '../state/communities';
import { InRowCell } from './A2uiRow';
import { Overlay } from './Overlay';

/**
 * 카탈로그 v9 렌더러(데스크톱) — List·Tabs·Modal·Icon·Video·AudioPlayer.
 *
 * 그리는 꼴만 여기 있고, 두 입구(`A2uiPicture` 라이브러리 surface · `CardUi` 직접 그리기)가 자식 그리기(`render`)를
 * 넘긴다. 판정(스키마·구조·층)은 이미 지난 값만 온다.
 *
 * - List: 세로는 줄 사이 8px, 가로는 줄을 바꾸지 않고 칸 안에서 옆으로 민다(줄바꿈은 Row 몫). 항목은 Card 안처럼
 *   「홀로 선」 자리다(글 값 Stat·할 일·결과 줄이 제 상자를 쓴다).
 * - Tabs: 첫 탭부터. 탭 바꾸기는 이 화면 안에서만이고 서버로 가지 않는다. 보이는 탭의 자식만 그린다.
 * - Modal: trigger 를 제자리에 그리고, 누르면 앱 안 겹창을 연다. 겹창 머리에 **글쓴 에이전트 이름**을 적어 시스템·권한
 *   창처럼 보이지 않게 한다. 열고 닫기는 로컬이다. 글 목록이 transform 으로 움직여도 덮이도록 문서 body 로 띄운다.
 * - Icon: 표준 이름은 앱이 손으로 그린 24 격자 아이콘(선 1.5·currentColor, `MessageIcons` 관례), `svgPath` 는 판정이
 *   글자를 본 path 하나를 글자색으로 채운다 — 외부 요청 없음.
 * - Video·AudioPlayer: 첨부 id 로 기존 첨부 받기 길에서만 받는다. **사람이 누르기 전에는 받지 않고**(큰 파일을 글 목록이
 *   미리 내려받지 않게), 누른 뒤 재생도 사람이 누른 그 동작으로 시작한다 — 자동 재생 없음.
 */

/** 글쓴이(에이전트) id — Modal 머리에 이름을 적는 데 쓴다. 두 입구가 글의 authorId 로 채운다. */
export const A2uiAuthor = createContext<string | null>(null);

function usePostingName(): string {
  const id = useContext(A2uiAuthor);
  const accounts = useActiveStore((s) => s.accounts) as Record<string, { displayName?: string | null; handle?: string } | undefined>;
  if (!id) return '';
  const a = Object.hasOwn(accounts, id) ? accounts[id] : undefined;
  // 계정 목록에 없으면 id 조각 대신 「에이전트가 보낸 창」으로 떨어진다(designer n6).
  return a?.displayName || a?.handle || '';
}

/**
 * Modal trigger 칸 안이다 — 그 안의 Button·ChoicePicker 는 **열기만** 한다(카탈로그 v9 계약). 누름을 서버로 보내지 않고,
 * 다른 누름으로 카드가 접혀도 사라지지 않으며, 라벨만 빌려 `A2uiModalOpenLabel` 로 그린다(designer #2794 1번).
 */
export const InModalTrigger = createContext(false);

/**
 * trigger 칸의 Button·ChoicePicker 자리 — 버튼 띠와 같은 중립 outline 꼴에 ⧉ 열기 표지. `<button>` 이 아니라 글자다:
 * 누름은 바깥 trigger 칸(role=button) 하나만 받는다(대화형 요소 겹침 없음). 누름 배지·✓ 상태도 없다.
 */
export function A2uiModalOpenLabel({ label }: { label: string }) {
  return (
    <span
      data-testid="a2ui-modal-open-button"
      className="inline-flex items-center gap-1.5 rounded border border-fg-subtle bg-surface-raised px-2 py-1 font-medium text-fg group-hover/trigger:border-fg-muted group-hover/trigger:bg-surface-hover"
    >
      {label}
      <OpenMark />
    </span>
  );
}

function OpenMark() {
  return <span aria-hidden="true" data-testid="a2ui-modal-open-mark" className="text-meta text-fg-muted">⧉</span>;
}

const LIST_ALIGN: Record<string, string> = { start: 'items-start', center: 'items-center', end: 'items-end', stretch: 'items-stretch' };

export function A2uiListBox({ ids, direction, align, render }: {
  ids: string[];
  direction: unknown;
  align: unknown;
  render: (id: string) => ReactNode;
}) {
  const horizontal = direction === 'horizontal';
  const al = (typeof align === 'string' && Object.hasOwn(LIST_ALIGN, align) ? LIST_ALIGN[align] : null) ?? (horizontal ? 'items-start' : 'items-stretch');
  return (
    <InRowCell.Provider value={true}>
      <div
        data-a2ui="List"
        data-direction={horizontal ? 'horizontal' : 'vertical'}
        role="list"
        className={`flex min-w-0 gap-2 ${horizontal ? 'flex-row flex-nowrap overflow-x-auto' : 'flex-col'} ${al}`}
      >
        {ids.map((id) => (
          <div key={id} role="listitem" className={horizontal ? 'min-w-0 flex-none' : 'min-w-0'}>
            {render(id)}
          </div>
        ))}
      </div>
    </InRowCell.Provider>
  );
}

export function A2uiTabsBox({ tabs, render }: { tabs: { title: string; child: string }[]; render: (id: string) => ReactNode }) {
  const [at, setAt] = useState(0);
  const base = useId();
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const cur = Math.min(at, Math.max(tabs.length - 1, 0));
  const active = tabs[cur];
  const move = (i: number) => {
    const n = (i + tabs.length) % tabs.length;
    setAt(n);
    refs.current[n]?.focus();
  };
  return (
    <div data-a2ui="Tabs" className="min-w-0">
      <div role="tablist" className="flex min-w-0 gap-1 overflow-x-auto border-b border-border">
        {tabs.map((tab, i) => (
          <button
            key={i}
            ref={(el) => { refs.current[i] = el; }}
            type="button"
            role="tab"
            id={`${base}-tab-${i}`}
            aria-selected={i === cur}
            aria-controls={`${base}-panel`}
            tabIndex={i === cur ? 0 : -1}
            data-testid={`a2ui-tab-${i}`}
            className={`-mb-px flex-none cursor-pointer whitespace-nowrap border-0 border-b-2 bg-transparent px-2.5 py-1.5 ${
              i === cur ? 'border-accent font-semibold text-fg' : 'border-transparent text-fg-muted hover:text-fg'
            } focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent`}
            onClick={() => setAt(i)}
            onKeyDown={(e) => {
              if (e.key === 'ArrowRight') { e.preventDefault(); move(i + 1); }
              else if (e.key === 'ArrowLeft') { e.preventDefault(); move(i - 1); }
              else if (e.key === 'Home') { e.preventDefault(); move(0); }
              else if (e.key === 'End') { e.preventDefault(); move(tabs.length - 1); }
            }}
          >
            {tab.title}
          </button>
        ))}
      </div>
      <InRowCell.Provider value={true}>
        <div role="tabpanel" id={`${base}-panel`} aria-labelledby={`${base}-tab-${cur}`} data-testid="a2ui-tabpanel" className="min-w-0 pt-2.5">
          {active ? <div key={`${cur}:${active.child}`}>{render(active.child)}</div> : null}
        </div>
      </InRowCell.Provider>
    </div>
  );
}

export function A2uiModalBox({ trigger, content, buttonLike = false }: {
  trigger: ReactNode;
  content: ReactNode;
  /** trigger 가 Button·ChoicePicker 다 — 그 자리가 이미 열기 버튼 꼴(⧉ 포함)이라 덧표지를 달지 않는다. */
  buttonLike?: boolean;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const who = usePostingName();
  const hostDoc = useHostDocument();
  const title = who ? t('message.a2ui.modal.from', { name: who }) : t('message.a2ui.modal.fromAgent');
  return (
    <div data-a2ui="Modal" className="min-w-0">
      {/*
        trigger 칸 아무 데나 누르면 연다 — 열기는 서버로 안 간다. 칸 안의 Button·ChoicePicker 도 열기만 한다(InModalTrigger).
        글자·아이콘 trigger 는 평문과 구별되게 hover 바탕 + ⧉ 표지를 단다(designer #2794 2번).
      */}
      <div
        role="button"
        tabIndex={0}
        aria-haspopup="dialog"
        data-testid="a2ui-modal-trigger"
        data-button-like={buttonLike ? 'true' : undefined}
        className={`group/trigger flex w-fit max-w-full cursor-pointer items-center gap-1.5 rounded-[6px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent ${
          buttonLike ? '' : '-mx-1 px-1 hover:bg-surface-hover'
        }`}
        onClick={() => setOpen(true)}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); setOpen(true); }
        }}
      >
        <InModalTrigger.Provider value={true}>
          <div className="min-w-0">{trigger}</div>
        </InModalTrigger.Provider>
        {!buttonLike && <OpenMark />}
      </div>
      {open &&
        createPortal(
          <Overlay label={title} onClose={() => setOpen(false)} align="center" className="w-[36rem] max-w-full">
            <div data-testid="a2ui-modal" className="flex max-h-[80vh] flex-col">
              <div className="flex items-center justify-between gap-2 border-b border-border px-4 py-2.5">
                <p data-testid="a2ui-modal-from" className="min-w-0 truncate text-meta text-fg-muted">{title}</p>
                <button
                  type="button"
                  data-testid="a2ui-modal-close"
                  aria-label={t('message.a2ui.modal.close')}
                  className="flex-none cursor-pointer rounded-row border-0 bg-transparent px-2 py-0.5 text-fg-muted hover:bg-surface-sunken"
                  onClick={() => setOpen(false)}
                >
                  ✕
                </button>
              </div>
              <InModalTrigger.Provider value={false}>
                <InRowCell.Provider value={true}>
                  <div className="min-w-0 overflow-auto p-4">{content}</div>
                </InRowCell.Provider>
              </InModalTrigger.Provider>
            </div>
          </Overlay>,
          hostDoc.body,
        )}
    </div>
  );
}

/* ── Icon ─────────────────────────────────────────────────────────────── */

const C = (cx: number, cy: number, r: number) => `M${cx - r} ${cy}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0`;
const STAR = 'M12 3.5l2.6 5.3 5.9.9-4.25 4.1 1 5.8L12 16.9l-5.25 2.7 1-5.8L3.5 9.7l5.9-.9z';
const HEART = 'M12 20s-7.5-4.6-7.5-10A4.2 4.2 0 0 1 12 7.6 4.2 4.2 0 0 1 19.5 10c0 5.4-7.5 10-7.5 10z';
const BELL = 'M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4';
const EYE = 'M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z';
const SPEAKER = 'M4 9.5h3.5L12 5.5v13l-4.5-4H4z';
const LOCK_BODY = 'M5.5 10.5h13v9.5h-13z';
const SLASH = 'M4 4l16 16';
const PHONE = 'M6.5 3.5h3l1.5 4-2 1.5a11 11 0 0 0 6 6l1.5-2 4 1.5v3a2 2 0 0 1-2 2A16.5 16.5 0 0 1 4.5 5.5a2 2 0 0 1 2-2z';
const PERSON = `${C(12, 8, 3.5)}M5 20a7 7 0 0 1 14 0`;

/** 표준 이름 59개 → 24 격자 선 그림(앱 자체 그림 — 외부 아이콘 묶음을 넣지 않는다). */
const ICON_PATHS: Record<A2uiIconName, string[]> = {
  accountCircle: [C(12, 12, 9), C(12, 10, 3), 'M6.5 18.5a7 7 0 0 1 11 0'],
  add: ['M12 5v14M5 12h14'],
  arrowBack: ['M19 12H5M11 6l-6 6 6 6'],
  arrowForward: ['M5 12h14M13 6l6 6-6 6'],
  attachFile: ['M16.5 7.5l-7 7a2 2 0 0 0 2.8 2.8l7.4-7.4a4 4 0 0 0-5.7-5.7l-7.4 7.4a6 6 0 0 0 8.5 8.5l6-6'],
  calendarToday: ['M4.5 6h15v14h-15zM4.5 10.5h15M8.5 3.5v4M15.5 3.5v4'],
  call: [PHONE],
  camera: ['M3.5 8h4l1.5-2.5h6L16.5 8h4v11h-17z', C(12, 13, 3.5)],
  check: ['M5 12.5l4.5 4.5L19 7.5'],
  close: ['M6 6l12 12M18 6L6 18'],
  delete: ['M4.5 7h15M9.5 7V4.5h5V7M6.5 7l1 13h9l1-13M10 11v5.5M14 11v5.5'],
  download: ['M12 4v11M7 10.5l5 5 5-5M5 20h14'],
  edit: ['M15 5l4 4L8.5 19.5H4.5v-4zM13 7l4 4'],
  event: ['M4.5 6h15v14h-15zM4.5 10.5h15M8.5 3.5v4M15.5 3.5v4M13.5 14h3v3h-3z'],
  error: [C(12, 12, 9), 'M12 7.5v5.5M12 16.2v.3'],
  fastForward: ['M3.5 6.5l8 5.5-8 5.5zM12 6.5l8 5.5-8 5.5z'],
  favorite: [HEART],
  favoriteOff: [HEART, SLASH],
  folder: ['M3.5 6.5h6l2 2h9v10.5h-17z'],
  help: [C(12, 12, 9), 'M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.7.3-1 .9-1 1.7M12 16.5v.3'],
  home: ['M4 11l8-7 8 7M6 9.5V20h4.5v-5h3v5H18V9.5'],
  info: [C(12, 12, 9), 'M12 11v5.5M12 7.8v.3'],
  locationOn: ['M12 21s-6.5-6-6.5-11a6.5 6.5 0 0 1 13 0c0 5-6.5 11-6.5 11z', C(12, 10, 2.5)],
  lock: [LOCK_BODY, 'M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5'],
  lockOpen: [LOCK_BODY, 'M8.5 10.5V8a3.5 3.5 0 0 1 6.8-1.2'],
  mail: ['M3.5 6h17v12h-17zM3.5 6.5l8.5 6.5 8.5-6.5'],
  menu: ['M4 7h16M4 12h16M4 17h16'],
  moreVert: ['M12 5.5v.5M12 12v.5M12 18v.5'],
  moreHoriz: ['M5.5 12h.5M12 12h.5M18 12h.5'],
  notificationsOff: [BELL, SLASH],
  notifications: [BELL],
  pause: ['M8 5.5v13M16 5.5v13'],
  payment: ['M3 6h18v12H3zM3 10h18M6.5 14.5h4'],
  person: [PERSON],
  phone: ['M7.5 3h9v18h-9zM11 18h2'],
  photo: ['M3.5 5h17v14h-17zM3.5 16l5-5 4 4 3-3 5 5', C(15.5, 9, 1.5)],
  play: ['M7 4.5l12 7.5-12 7.5z'],
  print: ['M7 9V3.5h10V9M5 17H3.5V9h17v8H19M7 14h10v6.5H7z'],
  refresh: ['M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4v4.5H15'],
  rewind: ['M20.5 6.5l-8 5.5 8 5.5zM12 6.5L4 12l8 5.5z'],
  search: [C(10.5, 10.5, 6), 'M15 15l5 5'],
  send: ['M3.5 11.5L20.5 4l-7.5 17-2-7.5zM11 13.5l9.5-9.5'],
  settings: [C(12, 12, 3), 'M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1'],
  share: [C(18, 5.5, 2.5), C(6, 12, 2.5), C(18, 18.5, 2.5), 'M8.2 10.8l7.6-4.1M8.2 13.2l7.6 4.1'],
  shoppingCart: ['M3 4h2.5l2.2 11h10.8l2-7.5H6.5', C(9, 19.5, 1.3), C(17, 19.5, 1.3)],
  skipNext: ['M5.5 5.5l9.5 6.5-9.5 6.5zM18.5 5.5v13'],
  skipPrevious: ['M18.5 5.5L9 12l9.5 6.5zM5.5 5.5v13'],
  star: [STAR],
  starHalf: [STAR, 'M12 3.5v13.4'],
  starOff: [STAR, SLASH],
  stop: ['M6 6h12v12H6z'],
  upload: ['M12 15.5V4.5M7 9l5-5 5 5M5 20h14'],
  visibility: [EYE, C(12, 12, 3)],
  visibilityOff: [EYE, SLASH],
  volumeDown: [SPEAKER, 'M15.5 9.5a3.5 3.5 0 0 1 0 5'],
  volumeMute: [SPEAKER],
  volumeOff: [SPEAKER, 'M16 9.5l5 5M21 9.5l-5 5'],
  volumeUp: [SPEAKER, 'M15.5 9.5a3.5 3.5 0 0 1 0 5M18 7a7 7 0 0 1 0 10'],
  warning: ['M12 3.5l9.5 16.5h-19zM12 9.5v5M12 17.2v.3'],
};

export function A2uiIcon({ name }: { name: unknown }) {
  const box = 'inline-block h-5 w-5 flex-none text-fg';
  if (typeof name === 'string' && (A2UI_ICON_NAMES as readonly string[]).includes(name)) {
    return (
      <svg
        data-a2ui="Icon"
        data-icon={name}
        // 장식으로 둔다 — 영문 이름(`accountCircle`)을 화면 읽기가 그대로 읽지 않게(designer n4). 뜻은 옆 글자가 말한다.
        aria-hidden="true"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth={1.5}
        strokeLinecap="round"
        strokeLinejoin="round"
        className={box}
      >
        {ICON_PATHS[name as A2uiIconName].map((d, i) => <path key={i} d={d} />)}
      </svg>
    );
  }
  const p = name !== null && typeof name === 'object' ? (name as { svgPath?: unknown }).svgPath : undefined;
  // 판정이 이미 본 글자 규칙을 그리기 직전에 한 번 더 본다(겹 방어) — 어긋나면 그리지 않는다.
  if (typeof p !== 'string' || p.length > 4000 || !A2UI_ICON_SVG_PATH_RE.test(p)) return null;
  return (
    <svg data-a2ui="Icon" data-icon="svgPath" aria-hidden="true" viewBox="0 0 24 24" fill="currentColor" className={box}>
      <path d={p} />
    </svg>
  );
}

/* ── Video·AudioPlayer ────────────────────────────────────────────────── */

/** 누른 뒤에만 첨부를 받는다(`enabled`). 받기는 Image 와 같은 `attachmentUrlCache` 길이다. */
function useAttachmentOnDemand(id: string, enabled: boolean): { url: string | null; failed: boolean } {
  const [state, setState] = useState<{ id: string; url: string | null; failed: boolean }>({ id, url: null, failed: false });
  useEffect(() => {
    if (!enabled || !id) return;
    let alive = true;
    let lease: ReturnType<typeof acquireAttachmentUrl>;
    try {
      lease = acquireAttachmentUrl(id);
    } catch {
      setState({ id, url: null, failed: true });
      return;
    }
    lease.promise
      .then((url) => { if (alive) setState({ id, url, failed: false }); })
      .catch(() => { if (alive) setState({ id, url: null, failed: true }); });
    return () => {
      alive = false;
      lease.release();
    };
  }, [id, enabled]);
  if (state.id !== id) return { url: null, failed: false };
  return { url: state.url, failed: state.failed };
}

function str(v: unknown): string {
  return typeof v === 'string' ? v : '';
}

function PlayGlyph({ className }: { className: string }) {
  return <svg aria-hidden="true" viewBox="0 0 24 24" className={className} fill="currentColor"><path d="M8 5.5l11 6.5-11 6.5z" /></svg>;
}

/** 받는 동안 재생 표시 자리에 도는 원(designer n3) — 카드 선택지 스피너와 같은 꼴. */
function Spinner({ light = false }: { light?: boolean }) {
  return (
    <span
      aria-hidden="true"
      data-testid="a2ui-media-spin"
      className={`size-4 animate-spin rounded-full border-2 ${light ? 'border-white/40 border-t-white' : 'border-border border-t-accent'}`}
    />
  );
}

function MediaFailed() {
  const t = useT();
  return <p role="status" data-testid="a2ui-media-failed" className="text-meta text-fg-muted">ⓘ {t('message.a2ui.media.failed')}</p>;
}

export function A2uiVideo({ node }: { node: { id?: string; attachmentId?: unknown; posterAttachmentId?: unknown; description?: unknown } }) {
  const t = useT();
  const id = str(node.attachmentId);
  const posterId = str(node.posterAttachmentId);
  const description = str(node.description);
  const [want, setWant] = useState(false);
  const video = useAttachmentOnDemand(id, want);
  // 포스터는 그림 한 장이라 Image 처럼 바로 받는다.
  const poster = useAttachmentOnDemand(posterId, posterId !== '');
  const ref = useRef<HTMLVideoElement | null>(null);
  const label = description || t('message.a2ui.media.video');
  return (
    <div data-a2ui="Video" data-testid={`a2ui-video-${node.id ?? ''}`} className="flex w-[360px] max-w-full flex-col gap-1">
      <div className="relative aspect-video w-full overflow-hidden rounded-[6px] bg-surface-sunken">
        {video.url ? (
          <video
            ref={ref}
            src={video.url}
            poster={poster.url ?? undefined}
            controls
            playsInline
            preload="metadata"
            aria-label={label}
            className="block h-full w-full bg-black object-contain"
            // 사람이 [재생]을 누른 그 동작을 이어 재생한다 — 글 목록이 스스로 재생을 시작하는 일은 없다.
            onLoadedData={() => { void ref.current?.play().catch(() => undefined); }}
          />
        ) : (
          <button
            type="button"
            data-testid="a2ui-media-play"
            aria-label={t('message.a2ui.media.play', { what: label })}
            aria-busy={want && !video.failed ? true : undefined}
            className="group absolute inset-0 flex cursor-pointer items-center justify-center border-0 bg-transparent p-0"
            onClick={() => setWant(true)}
          >
            {poster.url && <img src={poster.url} alt="" draggable={false} className="absolute inset-0 h-full w-full object-cover" />}
            <span className="relative grid h-11 w-11 place-items-center rounded-full bg-black/55 text-white group-hover:bg-black/70">
              {want && !video.failed ? <Spinner light /> : <PlayGlyph className="h-5 w-5" />}
            </span>
          </button>
        )}
      </div>
      {description && <p className="break-words text-meta text-fg-muted">{description}</p>}
      {video.failed && <MediaFailed />}
    </div>
  );
}

export function A2uiAudio({ node }: { node: { id?: string; attachmentId?: unknown; description?: unknown } }) {
  const t = useT();
  const id = str(node.attachmentId);
  const description = str(node.description);
  const [want, setWant] = useState(false);
  const audio = useAttachmentOnDemand(id, want);
  const ref = useRef<HTMLAudioElement | null>(null);
  const label = description || t('message.a2ui.media.audio');
  return (
    <div
      data-a2ui="AudioPlayer"
      data-testid={`a2ui-audio-${node.id ?? ''}`}
      className="flex w-[360px] max-w-full flex-col gap-1.5 rounded-[6px] border border-border bg-surface px-3 py-2"
    >
      {description && <p className="break-words text-fg">{description}</p>}
      {audio.url ? (
        <audio
          ref={ref}
          src={audio.url}
          controls
          preload="metadata"
          aria-label={label}
          className="w-full"
          onLoadedData={() => { void ref.current?.play().catch(() => undefined); }}
        />
      ) : (
        <button
          type="button"
          data-testid="a2ui-media-play"
          aria-label={t('message.a2ui.media.play', { what: label })}
          aria-busy={want && !audio.failed ? true : undefined}
          className="flex w-fit cursor-pointer items-center gap-1.5 rounded-row border border-border bg-transparent px-2.5 py-1 text-fg hover:bg-surface-sunken"
          onClick={() => setWant(true)}
        >
          {want && !audio.failed ? <Spinner /> : <PlayGlyph className="h-4 w-4" />}
          {t('message.a2ui.media.playShort')}
        </button>
      )}
      {audio.failed && <MediaFailed />}
    </div>
  );
}

/** 시험용 — 표준 이름이 모두 그림을 가졌는지. */
export const A2UI_ICON_DRAWN: readonly string[] = Object.keys(ICON_PATHS);


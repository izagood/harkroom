import { useEffect, useId, useState, type ReactNode } from 'react';
import { ActionButton } from './ActionButton';
import { CrossGlyph, WarnGlyph } from './glyphs';

/**
 * 칸이 보여 줄 것이 없을 때의 세 모습 — 비었음 · 못 불러옴 · 읽는 중.
 *
 * `frame` 은 칸의 꼴이다. `pane` 은 스레드·목록처럼 칸 하나를 통째로 차지할 때, `box` 는 설정처럼
 * 다른 묶음 사이에 끼일 때 쓴다.
 */
type Frame = 'pane' | 'box';

/**
 * 비었음. 「없음」으로 끝내지 않는다 — `detail` 이 **언제 채워지는지** 또는 무엇을 하면 되는지 말하고,
 * 사람이 할 일이 있을 때만 `action` 을 준다.
 */
export function EmptyState({ title, detail, icon, action, frame = 'pane', testId = 'empty-state' }: {
  title: string;
  detail: ReactNode;
  /** 28px 선 그림. `pane` 에서만 선다. */
  icon?: ReactNode;
  action?: ReactNode;
  frame?: Frame;
  testId?: string;
}) {
  return (
    <div
      data-testid={testId}
      className={`flex flex-col items-center gap-1.5 break-keep px-5 py-9 text-center text-sub text-fg-muted [overflow-wrap:anywhere] ${
        frame === 'box' ? 'rounded-card border border-dashed border-border-strong' : ''
      }`}
    >
      {frame === 'pane' && icon && <span aria-hidden="true" className="text-fg-subtle [&>svg]:size-[28px]">{icon}</span>}
      <p className="text-body font-semibold text-fg">{title}</p>
      <div>{detail}</div>
      {action && <div className="mt-2 flex flex-wrap justify-center gap-2">{action}</div>}
    </div>
  );
}

/**
 * 못 불러옴. `title` 은 무엇이 안 됐는지, `detail` 은 **내 것이 무사한지**, `action` 은 다음에 누를 것이다.
 * 서버가 준 오류 원문은 앞에 내놓지 않는다 — `raw` 로 주면 접힌 채 선다.
 */
export function ErrorState({ title, detail, action, raw, frame = 'pane', compact = false, testId = 'error-state' }: {
  title: string;
  detail?: ReactNode;
  /** 버튼은 `size="sm"` 으로 준다 — 옆에 서는 「오류 원문」 버튼과 높이가 맞는다. */
  action?: ReactNode;
  raw?: { label: string; text: string };
  frame?: Frame;
  /** `box` 가 좁은 `@container` 안에 서면 표시·제목·`action` 만 한 줄로 남긴다 — 다른 것 위에 겹쳐 뜰 때 덜 가리게. */
  compact?: boolean;
  testId?: string;
}) {
  const [open, setOpen] = useState(false);
  const rawId = useId();
  const buttons = (action || raw) && (
    <div className={`flex flex-wrap items-center gap-2 ${frame === 'pane' ? 'mt-1.5 justify-center' : ''}`}>
      {action}
      {raw && (
        <span className={compact ? '@max-xl:hidden' : 'contents'}>
          <ActionButton variant="quiet" size="sm" aria-expanded={open} aria-controls={open ? rawId : undefined} onClick={() => setOpen((v) => !v)}>
            {raw.label}
          </ActionButton>
        </span>
      )}
    </div>
  );
  const rawText = raw && open && (
    <pre id={rawId} className={`max-h-40 w-full overflow-auto whitespace-pre-wrap rounded-row bg-surface-sunken p-2 text-left font-mono text-meta text-fg-muted [overflow-wrap:anywhere] ${compact ? '@max-xl:hidden' : ''}`}>
      {raw.text}
    </pre>
  );
  if (frame === 'box') {
    return (
      <div role="alert" data-testid={testId} className={`flex flex-wrap items-center gap-3 break-keep rounded-card border border-accent bg-accent-surface px-4 py-3 [overflow-wrap:anywhere] ${compact ? '@max-xl:flex-nowrap @max-xl:py-2' : ''}`}>
        <span aria-hidden="true" className="grid size-5 shrink-0 place-items-center rounded-sm bg-accent text-fg-on-strong"><CrossGlyph /></span>
        <div className={`min-w-0 flex-[1_1_15rem] ${compact ? '@max-xl:basis-0' : ''}`}>
          <p className="font-semibold text-fg">{title}</p>
          {detail && <div className={`text-sub text-fg-muted ${compact ? '@max-xl:hidden' : ''}`}>{detail}</div>}
        </div>
        {buttons}
        {rawText}
      </div>
    );
  }
  return (
    <div role="alert" data-testid={testId} className="flex flex-col items-center gap-1.5 break-keep px-5 py-9 text-center text-sub text-fg-muted [overflow-wrap:anywhere]">
      <span className="text-danger"><WarnGlyph size={28} /></span>
      <p className="text-body font-semibold text-fg">{title}</p>
      {detail && <div>{detail}</div>}
      {buttons}
      {rawText}
    </div>
  );
}

/** 이보다 빨리 오면 뼈대를 그리지 않는다 — 번쩍이고 사라지는 회색은 기다림을 더 길게 느끼게 한다. */
export const LOADING_DELAY_MS = 300;

/** 회색 뼈대 한 조각. 크기는 부르는 쪽이 `className` 으로 준다. */
export function Skeleton({ className }: { className: string }) {
  return <div aria-hidden="true" className={`animate-skeleton rounded-row bg-surface-hover motion-reduce:animate-none ${className}`} />;
}

/**
 * 읽는 중. 화면에는 뼈대만 서고 `label`(예: 「글을 불러오는 중」)은 스크린리더가 읽는다.
 * `children` 을 주면 그 화면의 꼴에 맞춘 뼈대가, 없으면 `shape` 의 뼈대가 선다.
 */
export function LoadingState({ label, shape = 'rows', count = 3, children, testId = 'loading-state' }: {
  label: string;
  /** `messages` 아바타 + 줄 · `rows` 목록 줄 · `cards` 카드. */
  shape?: 'messages' | 'rows' | 'cards';
  count?: number;
  children?: ReactNode;
  testId?: string;
}) {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setShown(true), LOADING_DELAY_MS);
    return () => clearTimeout(timer);
  }, []);
  // 상자는 처음부터 세운다 — 읽는 이름(role=status)은 내용이 **바뀔 때** 읽히므로 뒤에 채워야 들린다.
  return (
    <div role="status" data-testid={testId}>
      {shown && (
        <>
          <span className="sr-only">{label}</span>
          {children ?? (
            <div className={`flex flex-col ${shape === 'messages' ? 'gap-5' : 'gap-2.5'}`}>
              {Array.from({ length: count }, (_, i) => <Bone key={i} shape={shape} />)}
            </div>
          )}
        </>
      )}
    </div>
  );
}

function Bone({ shape }: { shape: 'messages' | 'rows' | 'cards' }) {
  if (shape === 'cards') return <Skeleton className="h-28 w-full" />;
  if (shape === 'rows') return <Skeleton className="h-14 w-full" />;
  return (
    <div className="flex gap-3">
      <Skeleton className="size-9 shrink-0" />
      <div className="flex min-w-0 flex-1 flex-col gap-2">
        <Skeleton className="h-3 w-28" />
        <Skeleton className="h-3 w-4/5" />
        <Skeleton className="h-3 w-1/2" />
      </div>
    </div>
  );
}

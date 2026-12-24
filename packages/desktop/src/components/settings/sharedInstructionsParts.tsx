import { useId, useState, type ReactNode } from 'react';
import { useT } from '../../i18n/useT';
import type { DiffLine, SharedPreview } from '../../lib/sharedInstructions';

/** 바뀐 줄. 추가·삭제를 색으로만 나누지 않는다 — 기호·글자·취소선이 같이 선다(파랑·주황은 적록색약에서도 갈린다). */
export function ChangedLines({ lines }: { lines: DiffLine[] }) {
  const t = useT();
  return (
    <ul data-testid="shared-diff" className="max-h-64 overflow-y-auto rounded-row border border-border text-meta">
      {lines.map((l, i) => (
        <li
          key={i}
          data-kind={l.kind}
          className={`grid grid-cols-[4.5rem_minmax(0,1fr)] gap-2 px-2 py-1 ${l.kind === 'add' ? 'bg-state-active-surface' : 'bg-warning-surface'}`}
        >
          <span className={`font-semibold ${l.kind === 'add' ? 'text-link' : 'text-warning'}`}>
            {l.kind === 'add' ? t('sharedIns.diff.add') : t('sharedIns.diff.del')}
          </span>
          <span className={`whitespace-pre-wrap text-fg [overflow-wrap:anywhere] ${l.kind === 'del' ? 'line-through' : ''}`}>
            {l.text || t('sharedIns.diff.emptyLine')}
          </span>
        </li>
      ))}
    </ul>
  );
}

/** 이 변경으로 멈추는·남는 비밀 허락. 둘 다 0 이면 그리지 않는다. */
export function GrantImpact({ preview }: { preview: Pick<SharedPreview, 'grantsKept' | 'grantsSuspended' | 'affected'> }) {
  const t = useT();
  const { grantsKept: kept, grantsSuspended: stopped } = preview;
  if (kept === 0 && stopped === 0) return null;
  const names = preview.affected.filter((a) => a.grantsSuspended > 0).map((a) => a.handle).join(', ');
  return (
    <>
      {stopped > 0 && (
        <Notice tone="warning" testId="shared-grants-suspended">
          <b className="font-semibold">! {t('sharedIns.grants.suspended', { count: stopped })}</b> {t('sharedIns.grants.suspendedWhy')}
          <span className="mt-1 block text-meta text-fg-muted">{t('sharedIns.grants.agents', { names })}</span>
        </Notice>
      )}
      {kept > 0 && (
        <p data-testid="shared-grants-kept" className="text-meta text-fg-muted">✓ {t('sharedIns.grants.kept', { count: kept })}</p>
      )}
    </>
  );
}

export function Notice({ tone, testId, action, children }: {
  tone: 'info' | 'warning'; testId?: string; action?: ReactNode; children: ReactNode;
}) {
  return (
    <div
      role="status"
      data-testid={testId}
      className={`flex flex-wrap items-center gap-3 rounded-card border px-3 py-2 text-fg ${
        tone === 'info' ? 'border-link bg-state-active-surface' : 'border-warning-border bg-warning-surface'}`}
    >
      <div className="min-w-0 flex-1">{children}</div>
      {action}
    </div>
  );
}

/** 공통 지시문 전문 — 읽기 전용. */
export function SharedText({ body, testId }: { body: string; testId?: string }) {
  return (
    <div
      data-testid={testId}
      tabIndex={0}
      className="max-h-72 overflow-y-auto whitespace-pre-wrap bg-surface-sunken px-3 py-2 text-meta text-fg-muted [overflow-wrap:anywhere]"
    >
      {body}
    </div>
  );
}

/** 접어 둔 전문. 처음 받는 에이전트에게는 바뀐 줄이 아니라 글 전체가 새 글이라, 확인 창에서 펼쳐 읽게 한다. */
export function FullText({ body }: { body: string }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <div className="overflow-hidden rounded-row border border-border">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={id}
        className="w-full px-3 py-1.5 text-left text-meta font-medium text-fg"
        onClick={() => setOpen(!open)}
      >
        <span aria-hidden className="mr-1.5 inline-block w-2 text-fg-subtle">{open ? '▾' : '▸'}</span>
        {t('sharedIns.apply.fullText')}
      </button>
      <div id={id}>{open && <SharedText testId="shared-full-body" body={body} />}</div>
    </div>
  );
}

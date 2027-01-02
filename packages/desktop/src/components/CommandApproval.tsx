import type { ReactNode } from 'react';
import { useActiveStore } from '../state/communities';
import { useT } from '../i18n/useT';
import type { CardSource } from './MandateLineBody';
import { PlaceRows, readPlace } from './GrantPlace';

/**
 * 명령 승인 카드의 새 칸(designer 시안 v2) — 「시킨 사람」 줄과, 줄 상자 맨 아래에 모은 7일 허락 이야기(경고 · 통하는 범위 · 단추가 없는 까닭).
 * 서버가 `permissionRequest.askerAccountId`·`approval` 을 실을 때만 선다. 원본을 볼 수 있는 거울에는 `permissionMirror` 로 같은 칸이 온다.
 */

/** 7일 단추의 선택지 id — 명령 카드의 `approve` 는 [이번 한 번]이라 따로 둔다. */
export const OPTION_WEEK = 'approve_exact_7d';

const NO_WEEK = ['unread', 'piped', 'not_listed', 'reads_files', 'asker_unknown', 'place_unknown', 'moves_folder'] as const;
type NoWeek = (typeof NO_WEEK)[number];

export interface CommandApproval {
  week: boolean;
  noWeek: NoWeek | null;
  runsFileCode: boolean;
  byPrincipal: boolean;
  /** 승인이 명령이 읽는 파일의 내용에 묶이지 않는다. */
  filesUnchecked: boolean;
  /** 그중 내용에 묶인 파일도 있다 — `reads_file` 경고는 묶은 파일이 있을 때만 온다. */
  someFilesUnchecked: boolean;
  /** 묶이지 않은 것 가운데 helm 차트가 있다. */
  chartUnchecked: boolean;
}

export function readApproval(src: CardSource): CommandApproval | null {
  const from = src.mirror ?? src.request;
  const a = from?.kind === 'command' ? (from.approval as Record<string, unknown> | undefined) : undefined;
  if (!a || typeof a !== 'object') return null;
  return {
    week: a.week === true,
    noWeek: NO_WEEK.find((c) => c === a.noWeek) ?? null,
    runsFileCode: a.runsFileCode === true,
    byPrincipal: a.byPrincipal === true,
    filesUnchecked: a.filesUnchecked === true,
    someFilesUnchecked: a.filesUnchecked === true && Array.isArray(from?.warnings) && from.warnings.includes('reads_file'),
    chartUnchecked: a.filesUnchecked === true && a.chartUnchecked === true,
  };
}

/** 도구 카드에 7일이 없는 까닭 — 명령 카드는 `approval` 이 말한다. */
export function readToolNoWeek(src: CardSource): NoWeek | null {
  const from = src.mirror ?? src.request;
  return from?.kind === 'tool' ? NO_WEEK.find((c) => c === from.noWeek) ?? null : null;
}

/** 시킨 사람 id. `undefined` 는 서버가 싣지 않은 카드, `null` 은 모름. */
export function readAsker(src: CardSource): string | null | undefined {
  const v = (src.mirror ?? src.request)?.askerAccountId;
  return v === null || typeof v === 'string' ? v : undefined;
}

function useAskerName(id: string | null | undefined): { name: string; handle: string | null } | null {
  const t = useT();
  const a = useActiveStore((s) => (id && Object.hasOwn(s.accounts, id) ? s.accounts[id] : undefined));
  if (!id) return null;
  return { name: a?.displayName || a?.handle || t('commandCard.asker.unseen'), handle: a?.handle ?? null };
}

function Tag({ strong, children }: { strong: boolean; children: ReactNode }) {
  return <span className={`rounded-sm border px-1.5 text-meta ${strong ? 'border-fg font-semibold text-fg' : 'border-border text-fg-muted'}`} data-testid="asker-tag">{children}</span>;
}

export function AskerRow({ src, ownerId }: { src: CardSource; ownerId: string | null }) {
  const t = useT();
  const me = useActiveStore((s) => s.me?.id ?? null);
  const id = readAsker(src);
  const who = useAskerName(id);
  if (id === undefined) return null;
  const tag = !id ? 'unknown' : id === me ? 'you' : id === ownerId ? 'owner' : 'other';
  return (
    <div className="mb-1 flex flex-wrap items-baseline gap-x-2 text-meta" data-testid="asker-row" data-asker={tag}>
      <span className="text-fg-muted">{t('ownerAsk.askedBy')}</span>
      <span className="text-fg">
        {who && <>{who.name}{who.handle && <span className="text-fg-muted"> @{who.handle}</span>}{' '}</>}
        <Tag strong={tag === 'other' || tag === 'unknown'}>{t(`commandCard.asker.${tag}`)}</Tag>
      </span>
    </div>
  );
}

/** 줄 상자 맨 아래의 줄들. `deciding` 이 거짓이면(정할 수 없는 사람 · 7일 아닌 답으로 끝난 카드) 7일 이야기는 빼고 못 읽은 명령의 경고만 남긴다. */
export function WeekNotes({ src, deciding, over = false, joined = false }: { src: CardSource; deciding: boolean; /** 준 7일의 기한이 지났다 — 「7일 허락하면」 일어날 일의 경고는 뺀다. */ over?: boolean; /** 위에 경고 목록이 있으면 한 목록으로 잇는다. */ joined?: boolean }) {
  const t = useT();
  const a = readApproval(src);
  const id = readAsker(src);
  const me = useActiveStore((s) => s.me?.id ?? null);
  const who = useAskerName(id);
  const place = readPlace(src);
  const noWeek = a ? a.noWeek : readToolNoWeek(src);
  if (!a && !place && !noWeek) return null;
  const rows: ReactNode[] = [];
  // 위치가 적힌 카드는 파일의 코드를 실행하는 명령뿐이다 — 도구 카드에는 `approval` 이 없어 위치로 안다.
  const placed = deciding && (!a || a.week) ? place : null;
  if (noWeek === 'unread') {
    rows.push(<Row key="unread" warn id="unread"><b className="font-semibold">{t('commandCard.unread.head')}</b> — {t('commandCard.unread.why')}</Row>);
  }
  if (a?.filesUnchecked) {
    const which = a.chartUnchecked
      ? a.someFilesUnchecked ? 'someChartUnchecked' : 'chartUnchecked'
      : a.someFilesUnchecked ? 'someFilesUnchecked' : 'filesUnchecked';
    rows.push(<Row key="files" warn id="files-unchecked"><b className="font-semibold">{t(`commandCard.${which}.head`)}</b> — {t(`commandCard.${which}.why`)}</Row>);
  }
  if (placed) {
    rows.push(
      <li key="place" className="my-1 rounded-row border-l-4 border-state-active bg-state-active-surface px-2 py-1 text-meta text-fg" data-note="place">
        <b className="font-semibold">{t('grantPlace.head')}</b>
        <PlaceRows place={placed} />
      </li>,
    );
  }
  if (!over && (placed || (deciding && a?.week && a.runsFileCode))) {
    rows.push(<Row key="code" warn id="runs-file-code"><b className="font-semibold">{t('commandCard.week.head')}</b> — {t('commandCard.week.runsFileCode')}</Row>);
  }
  if (placed && !over) {
    const which = placed.repo ? 'branches' : 'folder';
    rows.push(<Row key="others" warn id="others-code"><b className="font-semibold">{t(`grantPlace.${which}.head`)}</b> — {t(`grantPlace.${which}.why`)}</Row>);
  }
  // 내가 시킨 일에만 통하는 것은 당연하게 읽힌다 — 다른 사람이 시켰거나 아예 가르지 않을 때만 범위를 말한다.
  if (deciding && a?.week && a.byPrincipal && who && id !== me) {
    rows.push(<Row key="scope" id="scope">{t('commandCard.week.scopeAsker', { name: who.name })}</Row>);
  }
  if (deciding && a?.week && !a.byPrincipal) {
    rows.push(<Row key="scope" id="scope">{t('commandCard.week.scopeAnyone')}</Row>);
  }
  if (deciding && !a?.week && noWeek) {
    const why = noWeek === 'reads_files' && a?.filesUnchecked ? 'reads_files_unchecked' : noWeek;
    rows.push(<Row key="none" id="no-week"><b className="font-semibold text-fg">{t('commandCard.noWeek.head')}</b> — {t(`commandCard.noWeek.${why}`)}</Row>);
  }
  return rows.length > 0 ? <ul className={joined ? '' : 'mt-1.5 border-t border-dashed border-border pt-1.5'} data-testid="week-notes">{rows}</ul> : null;
}

function Row({ warn = false, id, children }: { warn?: boolean; id: string; children: ReactNode }) {
  return (
    <li className={`mt-0.5 flex gap-1.5 text-meta ${warn ? 'text-warning' : 'text-fg-muted'}`} data-note={id}>
      <span aria-hidden>{warn ? '⚠' : '·'}</span>
      <span>{children}</span>
    </li>
  );
}

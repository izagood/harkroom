import { orderToolRuleWarnings, readAskBundleMeta, type MessageRow, type PermissionCardLine, type PermissionCardLineLimits, type PermissionCardMandate, type PermissionMirrorMeta, type ToolRuleWarning } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useLocale, useT } from '../i18n/useT';
import { ApiError } from '../lib/api';
import { ActionButton } from './ui/ActionButton';
import { ConfirmDialog } from './ConfirmDialog';
import type { Translate } from '../i18n';
import { messageLinkFromMeta } from '../lib/link';
import { standingLabel, untilText } from '../lib/mandateLabels';
import { isMergeCard, mergeBodyLine, mergeBodyText } from '../lib/mergeCardText';
import { OnceCardRows, useOnceApproval } from './PermissionOncePanel';
import { CardMessageLink } from './CardMessageLink';
import { BundleReach, CardAlsoThreads } from './SameRequest';
import { DecideWaiting, NoWeekLine, RefusedLine, useCardDecision } from './useCardDecision';
import type { CardWorkState } from './useCardWork';
import type { DecideCheck } from '../lib/api';
import type { SectionId } from './settings/sections';
import { AskerRow, OPTION_WEEK, readApproval, readToolNoWeek, WeekNotes } from './CommandApproval';
import { readPlace } from './GrantPlace';

/**
 * W4 「위임장에 줄 더하기」 카드의 몸(designer 시안 v1, i1). `AskCard` 가 선택지 목록 대신 이것을 그린다.
 *
 * - 🔑 위임장 칩 — 이름이 비면(청중이 위임장 뿌리 채널을 다 못 봄) 「위임장 · 소유자 · MM-DD 시작」.
 * - 줄 상자 — cap 표시(색과 글자 함께) · scope(고정폭) · 선택지별 한도 칩.
 * - 버튼 — 주 버튼 [이 위임장 동안] 또는 [이 스레드로 위임장 만들고 더하기], 보조 [이번 한 번], [거절]은 밑줄 글자.
 *   원본 머지 거절 카드는 한 카드다(g5): PR·head·실패 체크·계정 줄은 `OnceCardRows` 가 카드 안에 그리고, [이번 한 번] 버튼은 여기 하나뿐이다.
 *   그 버튼은 고른 계정(없으면 비움 — 오퍼레이터가 고름)으로 `approvePermissionOnce` 를 보낸다. 거울에는 계정 고르기가 없다(W4-2).
 * - 거울 — 진짜 거울은 `permissionMirror` 의 once·line·mandate 로 같은 카드를, 중립 거울은 원본 링크 한 줄만.
 * - 끝난 카드 — 줄 상자는 남기고 상태 줄 하나.
 * - 다른 스레드에서 정하는 자리(묶음 줄 `decideHere`) — 같은 몸을 그대로 끼운다. 판정은 서버가 하고 여기는 버튼을 보일지만 정한다.
 *   「이 위임장」이 보고 있는 스레드로 읽히지 않게 버튼 문구는 「원 스레드…」로 쓴다.
 */
export type CardSource = {
  line: PermissionCardLine | null;
  mandate: PermissionCardMandate | null;
  mirror: PermissionMirrorMeta | null;
  /** 원본 권한 카드의 `permissionRequest`(거울이면 null). */
  request: Record<string, unknown> | null;
};

export function readCardSource(meta: Record<string, unknown> | undefined): CardSource | null {
  if (!meta) return null;
  const mirror = meta.permissionMirror as PermissionMirrorMeta | undefined;
  if (mirror && typeof mirror.rootId === 'string') {
    return { line: mirror.neutral ? null : validLine(mirror.line), mandate: mirror.neutral ? null : validMandate(mirror.mandate), mirror, request: null };
  }
  const pr = meta.permissionRequest as Record<string, unknown> | undefined;
  if (!pr) return null;
  const line = validLine(pr.line);
  if (!line) return null;
  return { line, mandate: validMandate(pr.mandate), mirror: null, request: pr };
}

/**
 * 서버 그림(`cardUi`)으로는 다 말할 수 없어 앱 카드로 그리는 카드 — 위치나 7일이 없는 까닭이 실린 도구 카드, 그리고 허락 줄이 든 묶음.
 * 묶음 그림은 줄의 물음만 실어 무엇을 허락하는지·단추·까닭이 없다(허락 줄의 `link` 표지는 서버가 원본을 보고 붙인다).
 */
export function needsAppCard(meta: Record<string, unknown> | undefined): boolean {
  if (readAskBundleMeta(meta)?.items.some((i) => i.link === true)) return true;
  const src = readCardSource(meta);
  return !!src && (!!readPlace(src) || !!readToolNoWeek(src));
}

/**
 * r5(designer F1): 줄 상자를 그리는 카드면 본문에서 서버가 쓴 대상 줄(meta `bodyTargetLine`) **하나만** 뺀다 — 줄 상자가 같은 것을
 * 말한다. 옛 앱·줄 상자를 못 그리는 카드는 본문을 그대로 둔다(그래야 무엇을 허락하는지 읽힌다). 조건은 `AskCard` 가
 * `MandateLineBody` 의 `LineBox` 를 그리는 조건과 같다: `meta.ask` 가 있고, 중립 거울이 아니고, 줄이 있다.
 */
export function bodyForLineCard(body: string, meta: Record<string, unknown> | undefined, t?: Translate): string {
  if (!meta || !meta.ask) return body;
  const shown = withoutBoxLines(body, meta);
  // 머지 카드의 서버 글은 앱 언어로 — 뺄 줄을 원문으로 찾은 **뒤에** 바꾼다.
  return t && isMergeCard(meta) ? mergeBodyText(shown, meta, t) : shown;
}

function withoutBoxLines(body: string, meta: Record<string, unknown>): string {
  const src = readCardSource(meta);
  // 같은 요청 줄은 카드 자리에 한 줄로 그린다 — 본문은 이 줄을 모르는 앱의 것이다.
  if (src?.mirror?.sameRequest) return '';
  // 중립 거울의 본문은 「원래 카드에서 확인」 안내와 링크뿐이다 — 카드 몸이 말하고, 볼 수 있는 사람에게는 원본 내용이 선다.
  if (src?.mirror?.neutral) return '';
  if (!src?.line) return body;
  const lines = body.split('\n');
  // H4: 서버가 쓴 경고 줄(meta `bodyWarningLine`)도 하나만 뺀다 — 줄 상자 안에 문장으로 그린다.
  const hidden = src.mirror ? [src.mirror.bodyTargetLine, src.mirror.bodyWarningLine] : [src.request?.bodyTargetLine, src.request?.bodyWarningLine];
  for (const raw of hidden) {
    if (typeof raw !== 'string' || !raw) continue;
    const i = lines.indexOf(raw);
    if (i >= 0) lines.splice(i, 1);
  }
  return lines.join('\n');
}

/** 원본 권한 카드 본문에서 카드 몸이 말하지 않는 줄(이유·실패 체크 등) — 다른 스레드에서 원본을 펼칠 때 쓴다. 평문이다. */
export function cardContextText(root: MessageRow, t: Translate): string {
  const lines = bodyForLineCard(root.body, root.meta).split('\n').map((l) => l.trim()).filter(Boolean);
  if (lines[0]?.startsWith('권한 요청 ·')) lines.shift();
  return (isMergeCard(root.meta) ? lines.map((l) => mergeBodyLine(l, root.meta, t)) : lines).join('\n');
}

/** 원본 권한 카드 → 다른 자리에서 그릴 재료. 줄이 없는 옛 카드는 null(옛 카드는 하루 안에 끝나고 원 스레드에서 정한다). */
export function readRootSource(root: MessageRow): CardSource | null {
  return readCardSource(root.meta);
}

/** 원본 권한 카드의 (에이전트, 채널) — 결정권은 **요청 채널**로 묻는다(거울·묶음 채널이 아니다). */
export function requestTargetOf(root: MessageRow): { agentId: string; channelId: string; requestId: string | null } | null {
  const pr = root.meta?.permissionRequest as { agentId?: unknown; channelId?: unknown; requestId?: unknown } | undefined;
  if (typeof pr?.agentId !== 'string') return null;
  return { agentId: pr.agentId, channelId: typeof pr.channelId === 'string' ? pr.channelId : root.channelId, requestId: typeof pr.requestId === 'string' ? pr.requestId : null };
}

/** 이 카드에 실린 허락 선택지(거절 말고). 머지 거절 카드의 [이번 한 번]은 선택지가 아니라 한도 칸에만 온다. */
export function approvalsOf(src: CardSource | null, optionIds: readonly string[]): string[] {
  const ids = optionIds.filter((id) => id !== 'deny');
  return src?.line?.limits.approve_once && !ids.includes('approve_once') ? [...ids, 'approve_once'] : ids;
}

/** 카드가 그릴 경고 — 원본 요청(거울이면 거울에 옮긴 값)의 코드를 그리는 순서대로. 모르는 코드는 버린다.
 *  일부 파일만 묶인 카드에서는 「파일을 읽는다」를 뺀다 — 「파일이 바뀌면 다시 묻는다」가 그 카드에서는 맞지 않다. */
export function cardWarnings(src: CardSource): ToolRuleWarning[] {
  const raw = src.mirror ? src.mirror.warnings : src.request?.warnings;
  const all = Array.isArray(raw) ? orderToolRuleWarnings(raw) : [];
  return readApproval(src)?.someFilesUnchecked ? all.filter((w) => w !== 'reads_file') : all;
}

function validLine(v: unknown): PermissionCardLine | null {
  const l = v as PermissionCardLine | undefined;
  if (!l || typeof l.cap !== 'string' || typeof l.scope !== 'string') return null;
  return { cap: l.cap, scope: l.scope, limits: l.limits && typeof l.limits === 'object' ? l.limits : {} };
}
function validMandate(v: unknown): PermissionCardMandate | null {
  const m = v as PermissionCardMandate | undefined;
  return m && typeof m.id === 'string' ? { id: m.id, name: typeof m.name === 'string' ? m.name : '', ownerId: m.ownerId, startedAt: m.startedAt } : null;
}

/** MM-DD — 칩의 시작일. 로캘 문장이 아니라 고정 꼴이다(시안 「10-21 시작」). */
export function mmdd(iso: string | undefined): string | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return null;
  return `${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

const CAP_CLASS: Record<string, string> = {
  merge: 'border-accent bg-accent-surface text-accent',
  tool: 'border-border bg-surface-sunken text-fg-muted',
  command: 'border-warning-border bg-warning-surface text-warning',
  bypass: 'border-danger-border bg-danger-surface text-danger',
};

/** 어디까지 — 줄이 닿는 PR·커밋. `omitPr`: 카드 안에 PR 줄(`OnceCardRows`)이 따로 서면 같은 말이라 뺀다(g-n1). head 는 어디서나 7자(g-n2). */
function scopeChips(l: PermissionCardLineLimits | undefined, t: Translate, omitPr: boolean): string[] {
  if (!l) return [];
  const out: string[] = [];
  if (l.pr != null && !omitPr) out.push(`PR #${l.pr}`);
  if (l.head && !omitPr) out.push(`head ${l.head.slice(0, 7)}`);
  if (l.ciOverride) out.push(t('mandateCard.limit.ci'));
  return out;
}

/** 언제까지 — 기간·횟수. 「이번 실행만」은 서버 상한(1시간)까지 글자로 말한다. */
function untilChips(id: string, l: PermissionCardLineLimits | undefined, cap: string, t: Translate, named = false, placed = false): string[] {
  if (id === 'approve_turn' || l?.turn) return [t('mandateCard.turnUntil')];
  if (!l) return [];
  const out: string[] = [];
  if (l.uses != null) out.push(t('mandateCard.limit.uses', { n: String(l.uses) }));
  if (l.untilMs != null) {
    const span = untilText(l.untilMs, t);
    // 위치에 묶인 허락은 위임장에 적지 않는다.
    if (placed && MANDATE_STANDING.includes(id)) return [...out, t('grantPlace.until', { span })];
    // 머지 허락은 위임장과 같이 끝나고, 명령·도구 허락은 위임장이 끝나도 남는다.
    const key = id === WORK ? 'mandateCard.work.until' : !MANDATE_STANDING.includes(id) ? null : cap === 'merge' ? 'mandateCard.untilWithMandate' : cap === 'tool' ? 'mandateCard.untilPastMandate' : null;
    // 앞에 「최대 7일 허락」이 붙으면 기간을 되풀이하지 않는다.
    const bare = !named ? null : key === 'mandateCard.untilWithMandate' ? 'mandateCard.untilMandateEnds' as const : key === 'mandateCard.untilPastMandate' ? 'mandateCard.untilMandateOutlasts' as const : null;
    out.push(bare ? t(bare) : key ? t(key, { span }) : span);
  }
  return out;
}

const WORK = 'approve_work';
export const STANDING = ['approve_mandate', 'approve_new_mandate', 'approve', WORK];
const MANDATE_STANDING = ['approve_mandate', 'approve_new_mandate'];

const CAP_LABEL = { tool: 'mandateCard.cap.tool', merge: 'mandateCard.cap.merge', command: 'mandateCard.cap.command', bypass: 'mandateCard.cap.bypass' } as const;

export function MandateChip({ mandate }: { mandate: PermissionCardMandate | null }) {
  const t = useT();
  const owner = useActiveStore((s) => (mandate?.ownerId ? s.accounts[mandate.ownerId]?.handle ?? null : null));
  if (!mandate) {
    return <div className="text-meta text-fg-muted" data-testid="mandate-chip" data-none><span className="rounded-row border border-border px-1.5 py-0.5">🔑 {t('mandateCard.noMandate')}</span> <span className="text-fg-subtle">{t('mandateCard.noMandateHint')}</span></div>;
  }
  const date = mmdd(mandate.startedAt);
  const parts = [mandate.name || t('mandateCard.mandate'), owner, date ? t('mandateCard.started', { date }) : null].filter(Boolean);
  return (
    <div className="text-meta" data-testid="mandate-chip" data-nameless={mandate.name ? undefined : true}>
      <span className="rounded-row border border-border bg-surface-raised px-1.5 py-0.5 text-fg">🔑 {parts.join(' · ')}</span>
    </div>
  );
}

/** 무엇을·어디까지·언제까지. 버튼이 둘 이상이면 `names` 로 어느 버튼의 기한인지 같이 적는다. */
export function LineBox({ line, show, names, omitPr = false, elsewhere = false, columns = 'grid-cols-[auto_minmax(0,1fr)]', warnings = [], notes, placed = false, noUntil = false }: { line: PermissionCardLine; show: string[]; names?: Readonly<Record<string, string>>; omitPr?: boolean; elsewhere?: boolean; columns?: string; warnings?: readonly ToolRuleWarning[]; notes?: ReactNode; /** 7일이 위치에 묶인 카드. */ placed?: boolean; noUntil?: boolean }) {
  const t = useT();
  const limitsOf = (id: string) => line.limits[id as keyof PermissionCardLine['limits']];
  // 버튼마다 닿는 데가 다르다 — 둘 이상이면 어느 버튼의 것인지 이름을 붙인다.
  const where = show.flatMap((id) => {
    const chips = scopeChips(limitsOf(id), t, omitPr);
    if (line.cap === 'tool' && STANDING.includes(id)) {
      // 위치에 묶인 허락을 「채널 전체」라고 하면 아래의 「이 폴더에서만」과 어긋나게 읽힌다.
      if (placed) chips.push(t(elsewhere ? 'grantPlace.scopeChannelElsewhere' : 'grantPlace.scopeChannel'));
      else chips.push(t(elsewhere ? 'mandateCard.scopeChannelElsewhere' : 'mandateCard.scopeChannel'));
    }
    const name = names?.[id];
    return name && chips.length > 0 ? [`${name}: ${chips.join(' · ')}`] : chips;
  });
  const until = noUntil ? [] : show.map((id) => ({ id, name: names?.[id], text: untilChips(id, limitsOf(id), line.cap, t, !!names?.[id], placed).join(' · ') })).filter((x) => x.text);
  const dt = 'text-fg-muted';
  return (
    <div className="mt-1 rounded-row border border-border bg-surface-raised px-2 py-1.5" data-testid="mandate-line" data-cap={line.cap}>
      <dl className={`grid ${columns} items-baseline gap-x-3 gap-y-1 text-meta`}>
        <dt className={dt}>{t('mandateCard.row.what')}</dt>
        <dd>
          <span className={`rounded-row border px-1.5 font-semibold ${CAP_CLASS[line.cap] ?? CAP_CLASS.tool}`} data-testid="mandate-line-cap">{line.cap in CAP_LABEL ? t(CAP_LABEL[line.cap]) : line.cap}</span>
        </dd>
        <dt className={dt}>{t('mandateCard.row.scope')}</dt>
        <dd className="flex flex-wrap items-baseline gap-1.5">
          <span className="break-all font-mono text-fg" data-testid="mandate-line-scope">{line.scope}</span>
          {where.map((c) => <span key={c} className="max-w-full break-keep rounded-row bg-surface-sunken px-1.5 text-fg-muted [overflow-wrap:anywhere]" data-testid="mandate-line-where">{c}</span>)}
        </dd>
        {until.length > 0 && (
          <>
            <dt className={dt}>{t('mandateCard.row.until')}</dt>
            <dd data-testid="mandate-line-limits" className="min-w-0 break-keep text-fg [overflow-wrap:anywhere]">
              {until.map((x) => <div key={x.id} data-option={x.id}>{x.name && <b className="font-semibold">{x.name}: </b>}{x.text}</div>)}
            </dd>
          </>
        )}
      </dl>
      {/* H4(designer 시안 v1): 한계 칩 아래 점선 뒤, 「⚠ 머리 — 까닭」 문장 목록. 위험한 것부터, 색은 경고색 하나. */}
      {warnings.length > 0 && (
        <ul className="mt-1.5 border-t border-dashed border-border pt-1.5" data-testid="mandate-line-warnings">
          {warnings.map((w) => (
            <li key={w} className="mt-0.5 flex gap-1.5 text-meta text-warning" data-warning={w}>
              <span aria-hidden>⚠</span>
              <span><b className="font-semibold">{t(`mandateCard.warn.${w}.head`)}</b> — {t(`mandateCard.warn.${w}.why`)}</span>
            </li>
          ))}
        </ul>
      )}
      {notes}
    </div>
  );
}

/** 월·일·시·분 — 7일짜리 허락이라 며칠 뒤에 봐도 언제인지 읽힌다. */
export function monthDayTime(iso: string, locale: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? '' : d.toLocaleString(locale, { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' });
}

/** 어느 일에 더하나 — 볼 수 있는 사람에게만 이름과 링크. 볼 수 없으면 볼 수 없다는 말만 한다. `denyOnly` 면 [거절]만 남은 까닭과 다음 길을 적는다. */
function WorkBox({ card, agent, everyone, ended, mine, denyOnly, canDecide }: { card: CardWorkState; agent: string; everyone: boolean; ended: boolean; mine: boolean; denyOnly: boolean; canDecide: boolean }) {
  const t = useT();
  const { state, work } = card;
  const name = work?.name || t('mandateCard.work.unnamed');
  const note = ended || !work?.visible || !work.why ? null : WORK_NOTE[work.why];
  return (
    <div className="mt-1 rounded-row border border-border bg-surface-raised px-2 py-1.5" data-testid="card-work" data-state={state} data-visible={work?.visible ?? undefined}>
      <dl className={`grid ${WORK_COLUMNS} items-baseline gap-x-3 gap-y-1 text-meta`}>
        <dt className="text-fg-muted">{t('mandateCard.work.row')}</dt>
        <dd className="min-w-0 break-words text-fg" data-testid="card-work-name">
          {state === 'loading' ? <span className="text-fg-muted" role="status">{t('mandateCard.work.loading')}</span>
            : !work ? (
              <span className="text-fg-muted">
                {t('mandateCard.work.failed')}{' '}
                <button type="button" data-testid="card-work-retry" onClick={card.retry} className="text-accent underline underline-offset-2">{t('common.retry')}</button>
              </span>
            )
              : !work.visible ? <span className="text-fg-muted">{t(ended ? 'mandateCard.work.hiddenEnded' : 'mandateCard.work.hidden')}</span>
                : messageLinkFromMeta(work.messageId)
                  ? <CardMessageLink messageId={work.messageId} className="text-accent underline" testId="card-work-link">{name}</CardMessageLink>
                  : name}
        </dd>
        {/* 더할 수 있는 사람과 더한 뒤에만 — 버튼 없는 사람에게는 [이번 한 번]의 범위로 읽힌다. */}
        {(ended || work?.canAdd) && <>
        <dt className="text-fg-muted">{t('mandateCard.work.applies')}</dt>
        <dd className="min-w-0 break-keep break-words text-fg" data-testid="card-work-applies">
          {!ended && <b className="font-semibold">{t('mandateCard.work.add')}: </b>}
          {t(mine ? 'mandateCard.work.appliesMine' : 'mandateCard.work.appliesTheirs')}
          {everyone
            ? <span className="block" data-testid="card-work-everyone">{t('mandateCard.work.appliesEveryone')}</span>
            : <span className="block text-fg-muted">{t('mandateCard.work.appliesAgent', { agent })}</span>}
        </dd>
        </>}
      </dl>
      {note && <p className="mt-1 text-meta text-fg-muted" data-testid="card-work-note" data-why={work?.why ?? undefined}>{t(note)}</p>}
      {denyOnly && <p className="mt-1 text-meta text-fg" data-testid="card-work-deny-only">{t(work?.why === 'closed' ? 'mandateCard.work.denyOnlyClosed' : canDecide ? 'mandateCard.work.denyOnly' : 'mandateCard.work.denyOnlyRequester')}</p>}
    </div>
  );
}

const WORK_NOTE = {
  closed: 'mandateCard.work.closed',
  not_requester: 'mandateCard.work.notMine',
  not_pending: 'mandateCard.work.notPending',
  cannot_decide: 'mandateCard.errForbidden',
} as const;
/** 일 칸과 권한 칸의 값이 같은 자리에서 시작하게 하는 이름표 폭. */
const WORK_COLUMNS = 'grid-cols-[4.5rem_minmax(0,1fr)]';

/**
 * 줄 상자와 버튼. `canChoose` 는 `AskCard` 가 정한다(내 차례이고 열려 있음).
 * `onceByPanel` — 원본 머지 거절 카드라 [이번 한 번]은 계정을 실어 `approvePermissionOnce` 로 보낸다(선택지 답이 아니다).
 */
export function MandateLineBody({ message, src, canChoose, optionIds, answeredWith, closedReason, supersededBy, onOpenSettings, headSaysResult = false, decideHere, mirrorRoot = null, decideTarget, contextText, cardWork = null, onWorkRevoked }: {
  message: MessageRow; src: CardSource; canChoose: boolean; optionIds: string[];
  answeredWith: string | null; closedReason: string | null; supersededBy: string | null;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
  /** r5: 머리가 이미 결과(「거절함 · X」 등)를 말한다 — 같은 말만 하는 상태 줄은 뺀다(시각·계정·줄 끝·[줄 빼기] 같은 덧말은 남긴다). */
  headSaysResult?: boolean;
  /** 묶음 줄 — 답·[이번 한 번]을 묶음 길로 보내고, 버튼 줄 끝에 원 스레드 링크를 둔다. */
  decideHere?: {
    answer: (optionId: string) => Promise<{ status: number; code: string; message: string } | null>;
    once: (body: { ghUser?: string; relaxChecks: boolean; number: number; headSha: string; failedChecks?: string[] }) => Promise<{ approvalExpiresAt?: string }>;
    trailing?: ReactNode;
  };
  /** 거울 — 이 사람이 읽은 원본(못 읽었으면 null). 내용을 펼치지 못하는 원본이면 원래 카드로 가는 링크를 그린다. */
  mirrorRoot?: MessageRow | null;
  /** 거울 — 원본을 읽을 수 있으면 그 요청의 (에이전트, 채널). 받으면 소유자 아닌 결정권자에게도 버튼이 선다. */
  decideTarget?: { agentId: string; channelId: string; requestId: string | null } | null;
  /** 본문이 따로 서지 않는 자리(묶음 줄·중립 거울)에서 줄 상자 밑에 그릴 원본 본문. 평문이다. */
  contextText?: string;
  /** 일에 더하는 **원본** 카드 — `AskCard` 가 물어 준다(머리와 몸이 같은 답을 본다). 거울·묶음 줄에는 없다. */
  cardWork?: CardWorkState | null;
  /** 일에 더한 허락을 이 화면에서 뺐다 — 머리도 같이 바뀌게 `AskCard` 에 시각을 알린다. */
  onWorkRevoked?: (at: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const me = useActiveStore((s) => s.me);
  const [confirmingRevoke, setConfirmingRevoke] = useState(false);
  const [revokeBusy, setRevokeBusy] = useState(false);
  const [revokeError, setRevokeError] = useState<string | null>(null);
  const [revokedLocal, setRevokedLocal] = useState<string | null>(null);
  // 정할 사람: 원본 카드는 요청의 소유자, 거울은 서버가 원본 요청 행에서 채운 소유자(위임장 없는 카드도 서도록), 그다음 위임장 칩.
  const ownerOf = src.request && typeof src.request.ownerAccountId === 'string' ? src.request.ownerAccountId
    : typeof src.mirror?.ownerAccountId === 'string' ? src.mirror.ownerAccountId
      : src.mandate?.ownerId ?? null;
  const mirrorHref = messageLinkFromMeta(src.mirror?.rootId);
  // 원본을 읽을 수 있는 사람에게만 원래 카드로 가는 길을 준다 — 못 보는 사람에게는 눌러도 열리지 않는다.
  const mirrorAgentId = mirrorRoot ? requestTargetOf(mirrorRoot)?.agentId ?? null : null;
  const mirrorAgent = useActiveStore((s) => {
    const a = mirrorAgentId ? s.accounts[mirrorAgentId] : undefined;
    return a?.displayName || a?.handle || null;
  }) ?? t('common.someone');
  const supersededHref = messageLinkFromMeta(supersededBy);
  const ownerHandle = useActiveStore((s) => (ownerOf ? s.accounts[ownerOf]?.handle ?? null : null));
  const onceByPanel = !!src.request && src.request.kind === 'merge' && !!src.request.once;
  const once = useOnceApproval(onceByPanel ? message : null, true, decideHere?.once);
  // P3: 정할 수 있는 사람(그 채널에서 이 에이전트를 부를 수 있는 사람)에게도 버튼을 그린다. 언제나 **요청 채널**로 묻는다 — 거울·묶음 채널로
  // 물으면 범위가 channel 인 에이전트에서 버튼과 서버 판정이 어긋난다. 거울은 원본을 읽었을 때만 안다. 받기 전·옛 서버·실패면 null → 소유자만 꼴.
  const reqAgentId = src.request && typeof src.request.agentId === 'string' ? src.request.agentId : null;
  const reqChannelId = src.request && typeof src.request.channelId === 'string' ? src.request.channelId : message.channelId;
  const reqId = src.mirror ? decideTarget?.requestId ?? null : typeof src.request?.requestId === 'string' ? src.request.requestId : null;
  const openNow = answeredWith == null && closedReason == null && (typeof src.request?.status !== 'string' || src.request.status === 'pending');
  // 소유자를 모르면 **소유자가 아니라고 본다** — 버튼 없이 읽기 전용(「소유자만」 줄)으로 그린다.
  const viewerIsOwner = !!ownerOf && !!me && me.id === ownerOf;
  const d = useCardDecision({
    agentId: src.mirror ? decideTarget?.agentId ?? null : reqAgentId, channelId: src.mirror ? decideTarget?.channelId ?? null : reqChannelId,
    requestId: openNow ? reqId : null, rev: (src.mirror ? mirrorRoot : message)?.meta,
    isOwner: viewerIsOwner, owner: ownerHandle, approvals: approvalsOf(src, optionIds),
  });
  const { check, card } = d;
  // [이번 한 번 머지]는 다른 길로 보낸다 — 거기서 거절돼도 같은 줄로 말한다.
  const onceRefused = once.error?.code === 'forbidden' ? once.error : null;
  const onForbidden = useRef(d.onForbidden);
  onForbidden.current = d.onForbidden;
  useEffect(() => { if (onceRefused) void onForbidden.current(); }, [onceRefused]);
  const [answerError, setAnswerError] = useState<string | null>(null);
  // 일에 더하는 카드 — 원본 카드에서만 묻고 더한다. 거울·묶음 줄에는 어느 일인지도 더하기 버튼도 두지 않는다(원래 카드로 간다).
  const forWork = optionIds.includes(WORK);
  const workHere = forWork && !!src.request && !decideHere && !!cardWork;
  const work = workHere ? cardWork.work : null;
  const agentHandle = useActiveStore((s) => (reqAgentId ? s.accounts[reqAgentId]?.handle ?? null : null));

  if (src.mirror?.neutral) {
    return (
      <div className="px-3 pb-2 pt-1 text-meta" data-testid="mandate-mirror-neutral">
        {mirrorRoot && mirrorHref ? (
          <>
            <p className="font-semibold text-fg">{t('mandateCard.mirrorTitle', { agent: mirrorAgent })}</p>
            {answeredWith == null && closedReason == null && <p className="mt-0.5 text-fg-muted">{t('mandateCard.mirrorDecide')}</p>}
            <p className="mt-1"><CardMessageLink messageId={src.mirror.rootId} className="text-accent underline" testId="mandate-mirror-link">{t('mandateCard.openOriginalCard')}</CardMessageLink></p>
          </>
        ) : <p className="text-fg-muted">{t('mandateCard.mirrorNeutral')}</p>}
      </div>
    );
  }
  const line = src.line;
  const status = typeof src.request?.status === 'string' ? src.request.status : null;
  const onceAvailable = !!line?.limits.approve_once && d.may('approve_once');
  // t1(designer A안): 서버가 선택지를 실을 때만 [이번 실행만 허락]을 그린다 — 흐린 버튼은 두지 않는다.
  const turnAvailable = optionIds.includes('approve_turn') && d.may('approve_turn');
  // 단추가 셋인 명령 카드(designer 시안 v2) — 좁은 것부터이고 [이번 한 번]이 주 단추다. 한도 칩은 한 단추의 것이라 두지 않는다.
  const approval = readApproval(src);
  const byLine = !!approval;
  // 위치가 적힌 도구 카드 — 오래 가는 허락이 위임장이 아니라 7일 허락으로만 저장된다. 이름과 기한도 명령 카드의 7일과 같게 쓴다.
  const placedTool = line?.cap === 'tool' && !!readPlace(src);
  // 켜기 전에 선, 표지 없는 머지 카드 — 오래 가는 허락은 서버가 거절하므로 버튼도 두지 않는다.
  const oldMergeCard = check?.mergeByWork === true && line?.cap === 'merge' && !forWork && !src.request?.work && answeredWith == null
    && optionIds.some((id) => STANDING.includes(id));
  const offered = oldMergeCard ? null : optionIds.find((id) => STANDING.includes(id)) ?? null;
  // 어느 일인지 모르는 동안(받기 전·못 받음)에도 더하기 버튼의 자리는 잡아 둔다(잠근 채) — 답이 온 순간 [이번 한 번]이 있던 자리에
  // 오래 가는 허락이 서면 잘못 누른다. [이번 한 번]은 받기 전에만 잠근다.
  const locked = workHere && cardWork.state === 'loading' && answeredWith == null;
  const standingLocked = workHere && cardWork.state !== 'ready' && answeredWith == null;
  const longOffer = offered === WORK && !standingLocked && !(workHere && work?.canAdd) && answeredWith == null ? null : offered;
  const standing = longOffer && (answeredWith != null || d.may(longOffer)) ? longOffer : null;
  const weekAvailable = byLine && optionIds.includes(OPTION_WEEK) && d.may(OPTION_WEEK);
  const canAllow = onceAvailable || turnAvailable || weekAvailable || !!standing;
  const canDeny = optionIds.includes('deny') && d.may('deny');
  // 버튼을 그릴 사람. 위임장 칩·줄 빼기·[계정 바꾸기]는 이 값이 아니라 소유자만이다.
  const canDecide = viewerIsOwner || (card ? canAllow || canDeny : d.hold === null && check?.viewerCanDecide === true);
  // 오래 가는 허락이 실린 카드인데 이 사람은 줄 수 없다 — 단추 대신 까닭을 적는다.
  const noWeek = card && canDecide && ((longOffer && !standing) || (byLine && optionIds.includes(OPTION_WEEK) && !weekAvailable)) ? card : null;
  const pending = answeredWith == null && closedReason == null && (status == null || status === 'pending') && !(onceByPanel && once.done);
  const ended = !pending;
  // 7일 이야기는 아직 고를 수 있거나 7일을 고른 카드에만 — 한 번·이번 실행·거절로 끝났으면 일어나지 않은 허락의 설명이다.
  const tellWeek = canDecide && !noWeek && (pending || (canChoose && answeredWith == null) || answeredWith === OPTION_WEEK || (placedTool && !!answeredWith && STANDING.includes(answeredWith)))
    && !(placedTool && !standing);
  // 거울에는 기한이 없어 원본의 것을 쓴다. 기한을 모르면 지났다고 보지 않는다.
  const weekUntil = (src.request ?? (mirrorRoot?.meta.permissionRequest as Record<string, unknown> | undefined))?.grantExpiresAt;
  const weekOver = ended && typeof weekUntil === 'string' && new Date(weekUntil).getTime() <= Date.now();
  // 미리 청한 카드에는 [이번 한 번]이 없다 — 더할 수 없으면 [거절]만 남으므로 까닭과 다음 길을 적는다.
  const denyOnly = pending && !!work && !work.canAdd && !onceAvailable && work.why !== 'not_pending' && work.why !== 'cannot_decide';
  // 끝난 카드는 고른 선택지의 한도만, 열린 카드는 서 있는 허락 버튼마다의 한도를 보인다.
  const shownLimits = byLine ? [] : ended
    ? [answeredWith ?? (status === 'approved_once' ? 'approve_once' : '')].filter(Boolean)
    : [...(turnAvailable ? ['approve_turn'] : []), ...(standing ? [standing] : []), ...(onceAvailable ? ['approve_once'] : [])];
  const elsewhere = !!decideHere || !!src.mirror;
  const standingName = standing && placedTool ? t('commandCard.week.button') : standing ? standingLabel(standing, line?.limits[standing as keyof PermissionCardLine['limits']], elsewhere, t, line?.cap) : '';
  // 상자 안에서는 짧은 이름만 — 긴 이름은 버튼이 말한다. 기간을 모르면 버튼 이름 그대로다.
  const standingMs = standing ? line?.limits[standing as keyof PermissionCardLine['limits']]?.untilMs : null;
  const standingShort = placedTool ? standingName : standing === WORK ? t('mandateCard.work.add') : typeof standingMs === 'number' && standingMs > 0 ? t('mandateCard.allowUpTo', { span: untilText(standingMs, t) }) : standingName;
  const onceName = t(once.ci || line?.limits.approve_once?.ciOverride ? 'mandateCard.onceCi' : 'mandateCard.once');
  const limitNames = !ended && [turnAvailable, !!standing, onceAvailable].filter(Boolean).length > 1
    ? { approve_turn: t('mandateCard.turn'), approve_once: onceName, ...(standing ? { [standing]: standingShort } : {}) } : undefined;
  // 계정 고르기는 소유자만이다(서버도 소유자가 아니면 계정을 비운다). 소유자 아닌 결정권자에게는 누가 고르는지만 말한다.
  const canPickAccount = check ? check.asOwner : viewerIsOwner;
  const answer = (id: string) => {
    setAnswerError(null);
    d.clearRefused();
    const sent = decideHere ? decideHere.answer(id) : getController().answerAsk(message.id, id, message.channelId);
    void sent.then(async (err) => {
      if (err && !(err.code === 'forbidden' && await d.onForbidden())) setAnswerError(answerErrorText(err, t));
    });
  };

  // 줄 빼기(g1) — 카드가 자기 줄 id(`lineId`, 새 서버만 싣는다)를 가질 때만. 원본 카드에서 소유자에게만(거울에는 없다).
  const lineId = typeof src.request?.lineId === 'string' ? src.request.lineId : null;
  const revokedAt = revokedLocal ?? (typeof src.request?.lineRevokedAt === 'string' ? src.request.lineRevokedAt : null);
  // 일에 더한 허락은 서버가 뺄 수 있다고 한 사람에게만. 카드에 위임장 id 가 없어 요청 id 로 뺀다.
  const addedWork = answeredWith === WORK;
  const requestId = typeof src.request?.requestId === 'string' ? src.request.requestId : null;
  const canRevoke = addedWork
    ? workHere && !!requestId && cardWork.work?.canRevoke === true
    : !!lineId && !!src.mandate?.id && !src.mirror && !!me && me.id === ownerOf;
  // 뺀 허락의 「어느 일」·「적용」·「언제까지」는 그리지 않는다 — 아직 살아 있는 허락으로 읽힌다.
  const workRevoked = addedWork && !!revokedAt;
  // 더했지만 주인이 아닌 사람 — 스스로 거둘 수 없다는 것을 알린다.
  const ownerRemoves = addedWork && workHere && !!me && src.request?.decidedBy === me.id && !!ownerOf && me.id !== ownerOf;
  const revokedTime = (iso: string) => {
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? '' : d.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
  };
  // 같은 결정으로 준 7일 허락(account_grant)이 아직 살아 있는가(designer s1, G1-b). 카드 meta 의 `grantExpiresAt` 은
  // 7일 승인이면 그 grant 의 기한이다(줄의 `limits.until` 과 같은 값). 명령 카드의 기한은 command_grant(한 번·한 시간)라 뺀다.
  // 설정에서 따로 거둔 뒤인지는 카드가 모른다 — 기한만 본다.
  const grantExpiresAt = typeof src.request?.grantExpiresAt === 'string' ? src.request.grantExpiresAt : null;
  // 일에 더한 허락과 위임장에 더한 머지는 7일 허락(account_grant)을 만들지 않는다 — 머지 카드의 기한은 그 줄의 것이다.
  // 옛 답 `approve` 로 준 머지는 7일 허락이 따로 남는다.
  const mergeLineOnly = src.request?.kind === 'merge' && !!answeredWith && MANDATE_STANDING.includes(answeredWith);
  const grantLive = !addedWork && !mergeLineOnly && !!grantExpiresAt && src.request?.kind !== 'command' && status === 'granted'
    && !(answeredWith && !STANDING.includes(answeredWith)) && new Date(grantExpiresAt).getTime() > Date.now();
  const grantAgentId = typeof src.request?.agentId === 'string' ? src.request.agentId : null;
  const grantDate = (iso: string) => monthDayTime(iso, locale);
  const revoke = async () => {
    const api = getController().api;
    const mandateId = src.mandate?.id;
    const send = addedWork ? (requestId ? () => api.revokeWorkLine(requestId) : null)
      : lineId && mandateId ? () => api.revokeMandateLine(mandateId, lineId) : null;
    if (!send) return;
    setRevokeBusy(true); setRevokeError(null);
    try {
      const r = await send();
      setRevokedLocal(r.revokedAt);
      if (addedWork) onWorkRevoked?.(r.revokedAt);
      setConfirmingRevoke(false);
    } catch (err) {
      if (err instanceof ApiError && err.code === 'already_revoked') { const at = new Date().toISOString(); setRevokedLocal(at); if (addedWork) onWorkRevoked?.(at); setConfirmingRevoke(false); }
      else setRevokeError(err instanceof ApiError && err.code === 'standing_line' ? t('mandateCard.revokeStanding') : t(addedWork ? 'mandateCard.work.revokeFailed' : 'mandateCard.revokeFailed'));
    } finally {
      setRevokeBusy(false);
    }
  };

  const endedLine = (() => {
    if (!ended) return null;
    if (closedReason === 'superseded' || status === 'superseded') {
      return (
        <p className="text-fg-subtle" data-testid="mandate-ended" data-state="superseded">
          {t('mandateCard.ended.superseded')}{' '}
          {supersededHref ? <CardMessageLink messageId={supersededBy} className="text-accent underline" testId="mandate-new-card">{t('mandateCard.openNewCard')}</CardMessageLink> : t('mandateCard.askAgain')}
        </p>
      );
    }
    if (closedReason === 'expired' || status === 'expired') {
      return <p className="text-fg-subtle" data-testid="mandate-ended" data-state="expired">{t('mandateCard.ended.expired')} · {t('mandateCard.askAgain')}</p>;
    }
    if (status === 'denied' || answeredWith === 'deny') return headSaysResult ? null : <p className="text-fg-muted" data-testid="mandate-ended" data-state="denied">✕ {t('mandateCard.ended.denied')}</p>;
    if (onceByPanel && (status === 'approved_once' || once.done)) return null; // OnceCardRows 가 계정·기한과 함께 그린다.
    if (status === 'approved_once' || answeredWith === 'approve_once' || answeredWith === 'approve_hour') {
      const used = typeof src.request?.ghUserUsed === 'string' ? src.request.ghUserUsed : typeof src.mirror?.ghUserUsed === 'string' ? src.mirror.ghUserUsed : null;
      if (headSaysResult) return used ? <p className="text-fg" data-testid="mandate-ended" data-state="once">gh {used}</p> : null;
      return <p className="text-fg" data-testid="mandate-ended" data-state="once">✓ {t('mandateCard.ended.once')}{used ? ` · gh ${used}` : ''}</p>;
    }
    if (status === 'obsolete') return null; // PermissionOncePanel 이 머지·닫힘 줄을 그린다.
    // t1: 「이번 실행만 허락」은 그 턴이 끝나면 저절로 빠진다 — [줄 빼기]를 두지 않는다.
    if (answeredWith === 'approve_turn') return headSaysResult ? null : <p className="text-fg" data-testid="mandate-ended" data-state="turn">✓ {t('mandateCard.ended.turn')}</p>;
    if (status === 'granted' || (answeredWith && STANDING.includes(answeredWith))) {
      const mandateEnded = typeof (src.mandate as { endedAt?: unknown } | null)?.endedAt === 'string';
      return mandateEnded
        ? <p className="text-fg-subtle" data-testid="mandate-ended" data-state="mandate-ended">{t('mandateCard.ended.mandateEnded')}</p>
        : revokedAt
          ? workRevoked && headSaysResult ? null : <p className="text-fg-subtle" data-testid="mandate-ended" data-state="revoked" data-grant-live={grantLive ? true : undefined}>
              {t(addedWork ? 'mandateCard.work.revoked' : grantLive ? 'mandateCard.ended.revokedGrantLive' : 'mandateCard.ended.revoked', { time: addedWork ? monthDayTime(revokedAt, locale) : revokedTime(revokedAt) })}
            </p>
          : (
            headSaysResult && !canRevoke && !ownerRemoves ? null : <p className="text-fg" data-testid="mandate-ended" data-state="added">
              {!headSaysResult && <>✓ {t(placedTool ? 'grantPlace.ended' : answeredWith === WORK ? 'mandateCard.ended.addedWork' : elsewhere ? 'mandateCard.ended.addedElsewhere' : 'mandateCard.ended.added')}</>}
              {ownerRemoves && <span className="text-fg-muted" data-testid="card-work-owner-removes">{t('mandateCard.work.ownerRemoves')}</span>}
              {canRevoke && (
                <>
                  {' '}
                  <button type="button" data-testid="mandate-line-revoke" aria-label={t(addedWork ? 'mandateCard.work.revokeTitle' : 'mandateCard.revokeAria')}
                    onClick={() => { setRevokeError(null); setConfirmingRevoke(true); }}
                    className="rounded-sm px-1 py-0.5 text-meta text-fg-subtle underline underline-offset-2 hover:bg-surface-hover hover:text-fg-muted">
                    {t(addedWork ? 'mandateCard.work.revoke' : 'mandateCard.revoke')}
                  </button>
                </>
              )}
            </p>
          );
    }
    return null;
  })();

  return (
    <div className="px-3 pb-2 pt-1" data-testid="mandate-body">
      {src.mirror && (
        <p className="mb-1 text-meta text-fg-subtle" data-testid="mandate-mirror-genuine">
          ↪ {t('mandateCard.mirror')}{' '}
          {mirrorHref && <CardMessageLink messageId={src.mirror?.rootId} className="text-accent underline" testId="mandate-mirror-link">{t('mandateCard.openOriginal')}</CardMessageLink>}
        </p>
      )}
      {/* 칩은 소유자에게만 보인다(시안 「남이 볼 때」 — 다른 채널의 위임장이 드러나지 않게). */}
      {viewerIsOwner && !(byLine && !src.mandate) && !placedTool && !forWork && !src.request?.work && <MandateChip mandate={src.mandate} />}
      {/* 거울에서는 정할 수 있는 사람에게만 — 다른 채널에 시킨 사람을 드러내지 않게(designer 시안 v2). */}
      {(!src.mirror || canDecide) && <AskerRow src={src} ownerId={ownerOf} />}
      {workHere && !workRevoked && (pending || answeredWith === WORK) && <WorkBox card={noWeek && cardWork.work ? { ...cardWork, work: { ...cardWork.work, canAdd: false } } : cardWork} agent={agentHandle ?? t('common.someone')} ended={ended}
        everyone={(ended ? (src.request?.work as { everyone?: unknown } | undefined)?.everyone : work?.everyone) === true} denyOnly={denyOnly} canDecide={canDecide}
        mine={ended ? !!me && src.request?.decidedBy === me.id : work?.canAdd === true} />}
      {forWork && !workHere && pending && <p className="text-meta text-fg-muted" data-testid="card-work-elsewhere">{t('mandateCard.work.elsewhere')}</p>}
      {pending && !!(src.request?.work as { closed?: unknown } | undefined)?.closed && <p className="text-meta text-fg-muted" data-testid="card-work-none">{t('mandateCard.work.none')}</p>}
      {pending && oldMergeCard && <p className="text-meta text-fg-muted" data-testid="card-old-merge">{t(onceAvailable ? 'mandateCard.oldMerge' : 'mandateCard.oldMergeDenyOnly')}</p>}
      {line && <LineBox line={line} show={workRevoked ? [] : shownLimits} names={limitNames} omitPr={onceByPanel && !!once.d} elsewhere={elsewhere} {...(workHere ? { columns: WORK_COLUMNS } : {})} warnings={cardWarnings(src)} placed={placedTool} noUntil={placedTool && ended} notes={<>
        <WeekNotes src={src} deciding={tellWeek} over={weekOver} joined={cardWarnings(src).length > 0} />
        {pending && noWeek && <NoWeekLine card={noWeek} owner={ownerHandle} left={canAllow} {...(cardWarnings(src).length > 0 || approval?.filesUnchecked ? {} : { className: 'mt-1.5 border-t border-dashed border-border pt-1.5' })} />}
      </>} />}
      {contextText && <p className="mt-1.5 whitespace-pre-wrap break-words border-l-2 border-border pl-2 text-meta text-fg-muted" data-testid="mandate-context">{contextText}</p>}
      {onceByPanel && <OnceCardRows s={onceRefused && (d.refused || d.locked) ? { ...once, error: null } : once} canAct={canChoose && canPickAccount && once.isOwner} />}
      {onceByPanel && pending && canChoose && canDecide && !canPickAccount && <p className="mt-1 text-meta text-fg-subtle" data-testid="merge-once-operator-picks">{t('mergeOnce.rowAccount')}: {t('mergeOnce.pick')}</p>}
      {pending && !canDecide && !denyOnly && (card || d.hold) && <DecideWaiting d={d} owner={ownerHandle} />}
      {pending && !canDecide && (card || d.hold) && decideHere?.trailing && <div className="mt-1 flex justify-end">{decideHere.trailing}</div>}
      {pending && !canDecide && !denyOnly && !card && !d.hold && (
        <p className="mt-1 text-meta text-fg-subtle" data-testid="mandate-owner-only" data-scope={check?.decideScope ?? undefined}>{waitingText(check, ownerHandle, t)}</p>
      )}
      {pending && canChoose && canDecide && !src.mirror && !decideHere && src.request?.kind === 'tool' && (
        <CardAlsoThreads ids={src.request.alsoThreads} channelId={message.channelId} narrow={turnAvailable ? t('mandateCard.turn') : null} wide={standing ? standingShort : null} />
      )}
      {pending && canChoose && canDecide && !src.mirror && decideHere && src.request?.kind === 'tool' && <BundleReach ids={src.request.alsoThreads} wide={standing ? standingShort : null} canDeny={canDeny} />}
      {pending && canChoose && canDecide && (
        // 긴 버튼 이름(영어 「…in the original channel」)은 좁은 칸에서 카드 밖으로 넘치지 않고 두 줄로 접힌다.
        <div className="mt-2 flex flex-wrap items-center gap-2 [&_.action-button]:h-auto [&_.action-button]:min-h-[32px] [&_.action-button]:max-w-full [&_.action-button]:shrink [&_.action-button]:whitespace-normal">
          {/* 좁은 허락이 먼저다(시안 6판) — 이번 실행만이 있으면 그것이 주 버튼이고, 오래 가는 허락은 그 옆이다. */}
          {byLine && onceAvailable && (
            <ActionButton variant="primary" data-testid="ask-option-approve_once" disabled={d.locked} onClick={() => answer('approve_once')}>
              {t('mandateCard.once')}
            </ActionButton>
          )}
          {turnAvailable && (
            <ActionButton variant={byLine ? 'normal' : 'primary'} data-testid="ask-option-approve_turn" disabled={d.locked} onClick={() => answer('approve_turn')}
              title={t('mandateCard.turnTitle')} aria-label={`${t('mandateCard.turn')} — ${t('mandateCard.turnTitle')}`}>
              {t('mandateCard.turn')}
            </ActionButton>
          )}
          {weekAvailable && (
            <ActionButton variant="normal" data-testid={`ask-option-${OPTION_WEEK}`} disabled={d.locked} onClick={() => answer(OPTION_WEEK)}>
              {t('commandCard.week.button')}
            </ActionButton>
          )}
          {standing && (
            <ActionButton variant={turnAvailable ? 'normal' : 'primary'} data-testid={`ask-option-${standing}`} disabled={standingLocked || d.locked} onClick={() => answer(standing)}>
              {standingName}
            </ActionButton>
          )}
          {onceAvailable && !onceByPanel && !byLine && (
            <ActionButton variant={standing || turnAvailable ? 'normal' : 'primary'} data-testid="ask-option-approve_once" disabled={locked || d.locked} onClick={() => answer('approve_once')}>
              {line?.limits.approve_once?.ciOverride ? t('mandateCard.onceCi') : t('mandateCard.once')}
            </ActionButton>
          )}
          {onceByPanel && d.may('approve_once') && (
            <ActionButton variant={standing || turnAvailable ? 'normal' : 'primary'} data-testid="ask-option-approve_once" data-once-panel disabled={locked || d.locked} busy={once.busy} onClick={() => { d.clearRefused(); void once.submit(); }}>
              {once.ci || line?.limits.approve_once?.ciOverride ? t('mandateCard.onceCi') : t('mandateCard.once')}
            </ActionButton>
          )}
          {canDeny && (
            <ActionButton variant="quiet" data-testid="ask-option-deny" disabled={d.locked} aria-label={t('mandateCard.denyAria')} onClick={() => answer('deny')}>
              {t('mandateCard.deny')}
            </ActionButton>
          )}
          {decideHere?.trailing && <span className="ml-auto">{decideHere.trailing}</span>}
        </div>
      )}
      {pending && <RefusedLine d={d} />}
      {pending && answerError && <p className="mt-1 text-meta text-danger" role="alert" data-testid="mandate-answer-error">{answerError}</p>}
      {endedLine && <div className="mt-1.5 text-meta">{endedLine}</div>}
      {confirmingRevoke && (
        <ConfirmDialog
          title={t(addedWork ? 'mandateCard.work.revokeTitle' : 'mandateCard.revokeTitle')}
          detail={grantLive && grantExpiresAt
            ? (
              <span data-testid="mandate-revoke-grant-live">
                {t('mandateCard.revokeDetailGrantLive', { date: grantDate(grantExpiresAt) })}
                {onOpenSettings && grantAgentId && (
                  <>
                    {' '}
                    <button type="button" data-testid="mandate-revoke-open-grants"
                      onClick={() => { setConfirmingRevoke(false); onOpenSettings('agents', `${grantAgentId}#permissions`); }}
                      className="text-accent underline underline-offset-2">
                      {t('mandateCard.revokeOpenGrants')}
                    </button>
                  </>
                )}
              </span>
            )
            : t(addedWork ? 'mandateCard.work.revokeDetail' : 'mandateCard.revokeDetail')}
          detailKind="note"
          confirmLabel={t(addedWork ? 'mandateCard.work.revoke' : 'mandateCard.revokeConfirm')}
          cancelLabel={t('mandateCard.revokeCancel')}
          danger
          busy={revokeBusy}
          error={revokeError}
          onConfirm={() => { void revoke(); }}
          onCancel={() => setConfirmingRevoke(false)}
        />
      )}
    </div>
  );
}

/**
 * 정할 수 없는 사람에게 보이는 「누가 정하나」 줄(designer 시안 v2 ③). 서버 값(`decideScope`)이 없으면(받기 전·옛 서버) 전처럼 소유자 줄.
 */
function waitingText(check: DecideCheck | null, owner: string | null, t: Translate): string {
  const scope = check?.decideScope ?? null;
  // n1(designer): 소유자 이름을 모르면 범위를 아는 만큼만 말한다 — 「부를 수 있는 사람」은 owner·switchOff 범위면 사실이 아니다.
  if (!owner) {
    switch (scope) {
      case 'owner': return t('decideBy.unnamed.owner');
      case 'switchOff': return t('decideBy.unnamed.switchOff');
      case 'list': return t('decideBy.unnamed.list');
      case 'channel': return t('decideBy.unnamed.channel');
      case 'community': return t('decideBy.unnamed.community');
      default: return t('mandateCard.ownerOnlyUnknown');
    }
  }
  switch (scope) {
    case 'list': return t('decideBy.list', { owner });
    case 'channel': return t('decideBy.channel', { owner });
    case 'community': return t('decideBy.community', { owner });
    case 'switchOff': return t('decideBy.switchOff', { owner });
    case 'owner': return t('decideBy.owner', { owner });
    default: return t('mandateCard.ownerOnly', { owner });
  }
}

/** 카드 답이 거절됐을 때 사람이 읽을 이유 — 이미 정해진 카드(409 경합)는 다시 받은 카드가 말하므로 줄을 달지 않는다. */
export function answerErrorText(err: { status: number; code: string; message: string }, t: Translate): string | null {
  if (err.code === 'already_answered' || err.code === 'already_decided' || err.code === 'superseded') return null;
  if (err.code === 'mandate_unavailable') return t('mandateCard.errMandateUnavailable');
  if (err.code === 'old_card') return t('mandateCard.oldMergeRefused');
  if (err.code === 'work_closed') return t('mandateCard.work.closed');
  if (err.code === 'not_requester') return t('mandateCard.work.notMine');
  if (err.code === 'forbidden') return t('mandateCard.errForbidden');
  return t('mandateCard.errFailed', { reason: err.message || err.code });
}

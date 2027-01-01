import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import {
  ASK_TEXT_MAX_CHARS,
  PERMISSION_CARD_OPTION,
  readAskBundleMeta,
  readAskMeta,
  readLoopStall,
  readStuckCard,
  type MessageRow,
} from '@harkroom/shared';
import {
  A2UI_ROOT_ID,
  A2UI_GRANT_KINDS,
  a2uiChildIds,
  pressRoute,
  type A2uiComponent,
  type A2uiGrantKind,
  type A2uiOrigin,
  type A2uiPressValues,
} from '@harkroom/shared/a2ui';
import { getController } from '../state/controller';
import { askHoldable } from '../lib/askHold';
import { HoldLine } from './HoldLine';
import { LoopStallGoal, LoopStallWhy, StuckCardThread } from './LoopStallNote';
import { stallChoiceText } from '../lib/stallChoice';
import type { Translate } from '../i18n';
import { optionLimits, standingLabel } from '../lib/mandateLabels';
import { isMergeCard, mergeExpiryText, mergeOptionText, mergeReasonText } from '../lib/mergeCardText';
import { myPressOf } from '../lib/cardPressLine';
import { isSendEnter } from '../lib/enterSend';
import { useActiveStore } from '../state/communities';
import type { DecideScopeCard } from '../lib/api';
import { DecideWaiting, NoWeekLine, RefusedLine, useCardDecision, type CardDecision } from './useCardDecision';
import { useLocale, useT } from '../i18n/useT';
import {
  A2uiCardBox,
  A2uiDivider,
  A2uiTable,
  A2uiText,
  RejectBox,
  StatBlock,
  columnLayoutClass,
  groupShapes,
  judgeTree,
  openA2uiLink,
  shapeOf,
} from './A2uiPicture';
import { A2uiRowBox, InRowCell } from './A2uiRow';
import { A2uiImage } from './A2uiImage';
import { A2uiAudio, A2uiAuthor, A2uiIcon, A2uiListBox, A2uiModalBox, A2uiModalOpenLabel, A2uiTabsBox, A2uiVideo, InModalTrigger } from './A2uiV9';
import { needsAppCard } from './MandateLineBody';
import { readMergeDenial } from './MergeDenialPanel';
import { A2uiChecklist } from './A2uiChecklist';
import { readPermissionOnce } from './PermissionOncePanel';
import {
  A2uiData,
  A2uiInput,
  ValuesHint,
  carriesValues,
  failingCheck,
  initialDataModel,
  isA2uiInput,
  linkButtonHref,
  pressValues,
  resolveText,
  setPath,
  type A2uiDataCtx,
  type DataModel,
} from './A2uiV10';
import { useWindowView, type WindowView } from '../state/windowView';

/**
 * 카드 B(R5, 플래그 `cardUiB` 뒤) — 한 틀(`CardFrame`) 안에 A2UI 트리를 층(tier)으로 그린다.
 *
 * - 층은 서버가 준 `uiOrigin` 이다. `cardUi` 는 그 층으로만, `message.ui` 는 언제나 agent 층으로만 본다.
 * - 누름은 닫힌 표 `pressRoute(origin, component)` 로만 간다. 표에 없는 쌍은 아무것도 하지 않는다.
 * - 트리의 value 는 보내지 않는다(server 층) — 위치(index)를 같은 글의 meta 로 바꿔 보낸다(Q0 ②).
 * - 레코드 id·head 는 같은 글의 meta 에서만 읽는다(B2).
 */

export type CardHost = 'message' | 'plan';

/** 누름이 실제로 부르는 것 — 시험이 갈아 끼운다. 기본은 컨트롤러의 기존 API 다. */
export interface PressDeps {
  uiAction(messageId: string, body: { componentId: string; value?: string; values?: A2uiPressValues; uiRev: number }): Promise<unknown>;
  answerAsk(messageId: string, optionId: string, channelId: string): Promise<unknown>;
  answerAskText(messageId: string, text: string, channelId: string): Promise<unknown>;
  openMessage(messageId: string): Promise<unknown> | void;
  planStart(message: MessageRow, componentId: string): Promise<unknown>;
  grantFromMergeDenial(agentId: string, denialId: string): Promise<unknown>;
  approvePermissionOnce(
    agentId: string, requestId: string,
    body: { ghUser?: string; relaxChecks: boolean; number: number; headSha: string; failedChecks?: string[] },
  ): Promise<unknown>;
  getMergeAccounts(agentId: string): Promise<{ report?: { logins?: string[] | null } | null }>;
}

/**
 * `view` 는 카드가 놓인 창이다. 「원래 카드 열기」(open_bundle_source)는 **누른 창만** 움직인다 —
 * 예전에는 메인 `controller.openMessage` 를 불러 새 창에서 눌러도 메인이 그 글로 옮겨 갔다(2026-12-09 소유자 신고).
 * 없으면 메인이다(지금까지와 같다).
 */
export function defaultPressDeps(view?: Pick<WindowView, 'openMessage'>): PressDeps {
  const c = getController();
  return {
    uiAction: (id, body) => c.api.uiAction(id, body),
    answerAsk: (id, opt, ch) => c.answerAsk(id, opt, ch),
    answerAskText: (id, text, ch) => c.answerAskText(id, text, ch),
    openMessage: (id) => (view ? view.openMessage(id) : c.openMessage(id)),
    // 계획판 「시작」은 계획판이 스스로 미리보기·확인을 거친다 — 카드는 그 길(`startPlanAsk`)만 연다.
    planStart: async (m) => { c.startPlanAsk(m.threadRootId ?? m.id, String(m.meta.planStepId ?? '')); },
    grantFromMergeDenial: (a, d) => c.grantFromMergeDenial(a, d),
    approvePermissionOnce: (a, r, b) => c.approvePermissionOnce(a, r, b),
    getMergeAccounts: (a) => c.getMergeAccounts(a) as Promise<{ report?: { logins?: string[] | null } | null }>,
  };
}

/**
 * B2 — GrantButton 의 결정 종류가 이 글의 meta 가 내미는 결정과 맞는지. 어긋나면 버튼을 그리지 않는다.
 * approve·decline·reapprove 는 permissionRequest, grant_7d 는 mergeDenial, approve_once 는 한 번 승인 meta.
 */
export function grantMatchesMeta(grant: unknown, meta: Record<string, unknown>): grant is A2uiGrantKind {
  if (typeof grant !== 'string' || !(A2UI_GRANT_KINDS as readonly string[]).includes(grant)) return false;
  switch (grant as A2uiGrantKind) {
    case 'approve':
    case 'decline':
    case 'reapprove':
      return meta.permissionRequest !== null && typeof meta.permissionRequest === 'object';
    case 'grant_7d':
      return readMergeDenial(meta) !== null;
    case 'approve_once':
      return readPermissionOnce(meta) !== null;
    case 'approve_turn':
      // 옛 권한 카드의 [이번 턴만] 과 같다 — 권한 카드(permissionRequest)이고 같은 글의 ask 가 그 선택지를 내밀 때만(모바일 card_press 와 같다).
      return (
        meta.permissionRequest !== null &&
        typeof meta.permissionRequest === 'object' &&
        (readAskMeta(meta)?.options.some((o) => o.id === PERMISSION_CARD_OPTION.approveTurn) ?? false)
      );
  }
}

/** 권한 카드의 ask 선택지 중 결정 종류에 맞는 것(서버가 적은 id). 없으면 null. */
function permissionOptionFor(grant: 'approve' | 'decline' | 'reapprove', meta: Record<string, unknown>): string | null {
  const ask = readAskMeta(meta);
  if (!ask) return null;
  const want: string[] = grant === 'decline'
    ? [PERMISSION_CARD_OPTION.deny]
    : [PERMISSION_CARD_OPTION.approveMandate, PERMISSION_CARD_OPTION.approveNewMandate, PERMISSION_CARD_OPTION.approveLegacy];
  for (const id of want) if (ask.options.some((o) => o.id === id)) return id;
  return null;
}

/**
 * 결정 버튼의 이름 — [승인]은 실제로 답할 선택지 이름을 쓴다(옛 줄 카드 `MandateLineBody` 와 같은 키).
 * 같은 「승인」이 위임장 줄(7일)과 이번 한 번으로 갈리던 것을 화면에서 드러낸다.
 */
export function grantLabel(grant: A2uiGrantKind, meta: Record<string, unknown>, t: Translate): string {
  // [다시 승인]도 같은 standing 선택지를 답한다 — 서버는 만료 카드에만 싣고 [승인]과 한 카드에 같이 오지 않는다(card_ui.rs).
  if (grant === 'approve' || grant === 'reapprove') {
    const opt = permissionOptionFor(grant, meta);
    if (opt === PERMISSION_CARD_OPTION.approveMandate || opt === PERMISSION_CARD_OPTION.approveNewMandate) return standingLabel(opt, optionLimits(meta, opt), false, t);
  }
  return t(`cardUi.grant.${grant}`);
}

/** 결정 버튼이 답하는 선택지 id. 카드의 선택지로 답하지 않는 `grant_7d` 는 null. */
function grantOptionId(grant: A2uiGrantKind, meta: Record<string, unknown>): string | null {
  switch (grant) {
    case 'approve': case 'reapprove': case 'decline': return permissionOptionFor(grant, meta);
    case 'approve_once': return PERMISSION_CARD_OPTION.approveOnce;
    case 'approve_turn': return PERMISSION_CARD_OPTION.approveTurn;
    default: return null;
  }
}

/**
 * 채운(주) 버튼인가 — 한 카드에 하나만. 서버가 추천한 standing 선택지([이 위임장 동안]·[위임장 만들고 더하기])가
 * 있으면 그것이고, 없으면(위임장이 끝난 스레드·CI 카드) [이번 한 번 머지]다(소유자 결정 W4 유지, 2026-12-04).
 */
export function grantIsPrimary(grant: A2uiGrantKind, meta: Record<string, unknown>, mandateDown = false): boolean {
  switch (grant) {
    case 'approve':
    case 'reapprove':
      // 409 `mandate_unavailable` 뒤에는 standing 버튼을 보조로 내리고 [이번 한 번 머지]를 채운다(같은 카드의 화면 상태).
      return !mandateDown;
    case 'grant_7d':
      return true;
    case 'approve_once':
      return mandateDown || permissionOptionFor('approve', meta) === null;
    default:
      return false;
  }
}

/**
 * 이 결정 버튼이 보내는 답이 이미 답해진 선택지(`ask.answeredWith`)인가 — 닫힌 카드에서 고른 버튼에 ✓ 를 단다.
 * grant_7d 는 ask 답이 아니니 늘 false.
 */
export function grantIsAnswered(grant: A2uiGrantKind, meta: Record<string, unknown>): boolean {
  const chose = readAskMeta(meta)?.answeredWith;
  if (chose == null) return false;
  switch (grant) {
    case 'approve':
    case 'reapprove':
    case 'decline':
      return permissionOptionFor(grant, meta) === chose;
    case 'approve_once':
      return chose === 'approve_once';
    case 'approve_turn':
      return chose === PERMISSION_CARD_OPTION.approveTurn;
    default:
      return false;
  }
}

/**
 * 버튼 묶음의 순서: 주 버튼 → 보조 → 거절(맨 끝). 같은 무리 안은 서버 순서 그대로.
 * 409 뒤 주 버튼이 바뀌어도 순서는 meta 만으로 정한다 — 방금 누른 자리에 다른 버튼이 오지 않게.
 */
export function grantOrder(grant: A2uiGrantKind, meta: Record<string, unknown>, noStanding = false): number {
  if (grant === 'decline') return 2;
  return grantIsPrimary(grant, meta, noStanding) ? 0 : 1;
}

export interface Press {
  origin: A2uiOrigin;
  host: CardHost;
  message: MessageRow;
  node: A2uiComponent;
  /** ChoicePicker: 고른 선택지의 위치. */
  index?: number;
  /** TextField: 쓴 글. */
  text?: string;
  /** approve_once: AccountSelect 에서 고른 계정(없으면 오퍼레이터가 고른다). */
  ghUser?: string;
  /** v10 Button `context` — 이 보는 사람의 입력 값(키 → 값). */
  values?: A2uiPressValues;
}

/** 누름 길. 표에 없는 쌍·meta 에 없는 값은 아무것도 하지 않는다(요청 0). 보낸 요청의 약속을 돌려준다. */
export function routePress(p: Press, deps: PressDeps): Promise<unknown> | null {
  const route = pressRoute(p.origin, p.node.component);
  const m = p.message;
  switch (route) {
    case 'ui_action': {
      // 에이전트 그림 버튼(P4) — 값은 서버가 저장된 ui 에서 다시 꺼낸다. ChoicePicker 는 고른 값만 싣는다.
      // 서버의 그림 세대 = 그 글의 edited_at 밀리초, 안 고쳤으면 0(migration 210 `ui_rev`).
      const uiRev = uiRevOf(m.editedAt);
      if (p.node.component === 'ChoicePicker') {
        const opt = p.index !== undefined ? p.node.options?.[p.index] : undefined;
        if (!opt) return null;
        return deps.uiAction(m.id, { componentId: p.node.id, value: opt.value, uiRev });
      }
      // v10: context 가 있는 버튼은 입력 값을 함께 싣는다 — 서버가 저장된 그림의 입력 제약으로 다시 본다.
      return deps.uiAction(m.id, { componentId: p.node.id, ...(p.values ? { values: p.values } : {}), uiRev });
    }
    case 'ask_answer': {
      const ask = readAskMeta(m.meta);
      if (!ask) return null;
      if (p.node.component === 'TextField') {
        const text = [...(p.text ?? '').trim()].slice(0, ASK_TEXT_MAX_CHARS).join('');
        if (!text) return null;
        return deps.answerAskText(m.id, text, m.channelId);
      }
      // 트리의 value 가 아니라 위치 → meta 의 선택지 id(Q0 ②).
      const opt = p.index !== undefined ? ask.options[p.index] : undefined;
      if (!opt) return null;
      return deps.answerAsk(m.id, opt.id, m.channelId);
    }
    case 'plan_start':
      // 메시지 카드 안에서는 요청 없음(계획판에서만 시작).
      if (p.host !== 'plan') return null;
      return deps.planStart(m, p.node.id);
    case 'open_bundle_source': {
      const items = readAskBundleMeta(m.meta)?.items;
      const item = typeof p.node.item === 'number' ? items?.[p.node.item] : undefined;
      if (!item) return null;
      return Promise.resolve(deps.openMessage(item.rootId));
    }
    case 'grant_decision': {
      const grant = p.node.grant;
      if (!grantMatchesMeta(grant, m.meta)) return null;
      if (grant === 'grant_7d') {
        const d = readMergeDenial(m.meta);
        return d ? deps.grantFromMergeDenial(d.agentId, d.denialId) : null;
      }
      if (grant === 'approve_once') {
        const d = readPermissionOnce(m.meta);
        if (!d) return null;
        const ci = d.reason === 'ci_not_green';
        return deps.approvePermissionOnce(d.agentId, d.requestId, {
          ...(p.ghUser ? { ghUser: p.ghUser } : {}),
          relaxChecks: ci, number: d.number, headSha: d.headSha, ...(ci ? { failedChecks: d.failedChecks } : {}),
        });
      }
      if (grant === 'approve_turn') return deps.answerAsk(m.id, PERMISSION_CARD_OPTION.approveTurn, m.channelId);
      const opt = permissionOptionFor(grant, m.meta);
      return opt ? deps.answerAsk(m.id, opt, m.channelId) : null;
    }
    default:
      return null;
  }
}

// ---------------------------------------------------------------- 틀

const BADGE: Record<A2uiOrigin, { glyph: string; key: 'cardUi.badge.agent' | 'cardUi.badge.choice' | 'cardUi.badge.grant' }> = {
  agent: { glyph: '①', key: 'cardUi.badge.agent' },
  server_choice: { glyph: '②', key: 'cardUi.badge.choice' },
  // 🔒 는 봉인 머리에 한 번만(designer Q3-3).
  server_grant: { glyph: '③', key: 'cardUi.badge.grant' },
};

/** 그 카드 권한의 소유자 계정 id — 같은 글의 meta 에서만 읽는다. */
export function ownerIdOf(meta: Record<string, unknown>): string | null {
  for (const k of ['mergeDenial', 'permissionOnce', 'permissionRequest'] as const) {
    const v = meta[k];
    if (v && typeof v === 'object' && typeof (v as { ownerAccountId?: unknown }).ownerAccountId === 'string') {
      return (v as { ownerAccountId: string }).ownerAccountId;
    }
  }
  return null;
}

/**
 * 공통 골격 + 등급 배지 + 고정 캡션(C1). server_grant 는 첫 줄이 warning-surface 봉인이고, 에이전트 글(agent-*)은
 * 그 **아래**다(designer Q2-3). 노란 띠·채운 버튼도 server_grant 에만.
 */
export function CardFrame({ origin, children, agentText, agentName, ownerName, grantCaption, viewerUpTo, mine = false, dimmed = false, status, foot, noCaption = false, size }: {
  origin: A2uiOrigin; children: ReactNode; agentText?: ReactNode; agentName?: string; ownerName?: string; viewerUpTo?: DecideScopeCard['upTo'];
  /** 정하는 사람이 에이전트 책임자가 아닌 카드(비밀·연결의 소유자)의 캡션. */
  grantCaption?: string;
  /** v11 — 에이전트 그림의 createSurface `width`·`height`. 폭은 글 칸을 넘지 않고, 높이는 고정 틀이라 넘치면 안에서 세로 스크롤. */
  size?: { width?: number; height?: number };
  /** ② 선택 카드가 지금 나를 기다린다 — 주황(state-turn) 띠. 노랑(warning)은 ③ 봉인만 갖는다(designer Q4 B1). */
  mine?: boolean;
  /** ① 그림 버튼을 누른 뒤 — 띠를 흐리게(designer Q4 B4). */
  dimmed?: boolean;
  /** 눌린 뒤·닫힌 뒤의 상태 줄(designer Q4-a). */
  status?: ReactNode;
  /** ① 그림의 꼬리 — 고정 캡션 아래에 덧붙는 줄(누름 실패 등). 접힌 카드에는 캡션째 없다. */
  foot?: ReactNode;
  /** ① 그림에 서버로 가는 누름이 없다(Modal trigger 의 열기 버튼뿐) — 「고르면 바로 보냄」 캡션을 달지 않는다. */
  noCaption?: boolean;
}) {
  const t = useT();
  const grant = origin === 'server_grant';
  const b = BADGE[origin];
  const caption = origin === 'agent'
    ? t('cardUi.caption.agent', { agent: agentName ?? '?' })
    : origin === 'server_choice'
      ? t('cardUi.caption.choice')
      : viewerUpTo === 'once' ? t('cardUi.caption.grantOnce')
        : viewerUpTo === 'week' ? t('cardUi.caption.grantWeek')
          : grantCaption ?? t('cardUi.caption.grant', { owner: ownerName ?? '?' });
  return (
    <div
      data-testid="card-frame"
      data-origin={origin}
      data-mine={mine ? 'true' : undefined}
      data-dimmed={dimmed ? 'true' : undefined}
      data-width={size?.width}
      data-height={size?.height}
      style={size?.width !== undefined || size?.height !== undefined ? { width: size.width, height: size.height } : undefined}
      className={`mt-2 ${size?.width === undefined ? 'w-fit min-w-[min(320px,100%)]' : ''} max-w-full ${size?.height === undefined ? 'overflow-hidden' : 'overflow-y-auto overflow-x-hidden overscroll-contain'} rounded-row border border-border text-body ${grant ? 'border-l-4 border-l-warning-border bg-surface-raised' : mine ? 'border-l-4 border-l-state-turn bg-accent-surface' : 'bg-surface-raised'} ${dimmed ? 'opacity-70' : ''}`}
    >
      {grant && (
        <div data-testid="card-seal" className="bg-warning-surface px-3.5 py-1.5 text-meta font-medium text-warning">
          {t('cardUi.seal')}
        </div>
      )}
      {/* B9: 에이전트가 쓴 글은 평문, 봉인 머리 아래·배지 줄 위. */}
      {agentText && <div data-testid="card-agent-text" className="px-3.5 pt-3">{agentText}</div>}
      {/* ① 그림은 머리(배지·캡션)가 없다 — 고정 캡션은 선택지 아래 꼬리 한 줄로 간다(선택지 A안 #4). ②·③ 은 그대로. */}
      {origin !== 'agent' && (
        <div data-testid="card-head" className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 px-3.5 pt-2.5 text-meta text-fg-muted">
          <span data-testid="card-badge" className="rounded-sm border border-border-strong px-1 font-bold">{b.glyph}</span>
          <span className={grant ? 'font-medium text-fg' : ''}>{t(b.key)}</span>
          <span aria-hidden="true" className="text-fg-subtle">·</span>
          <span data-testid="card-caption" className="text-fg-subtle">{caption}</span>
        </div>
      )}
      <div className={`px-3.5 pb-3 ${origin === 'agent' && !agentText ? 'pt-3' : 'pt-2'}`}>
        {children}
        {origin === 'agent' && !status && !noCaption && (
          <p data-testid="card-caption" className="mt-2 text-meta text-fg-muted">{caption}</p>
        )}
        {foot}
        {status}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- 렌더러

interface Ctx {
  origin: A2uiOrigin;
  host: CardHost;
  message: MessageRow;
  deps: PressDeps;
  byId: Map<string, A2uiComponent>;
  ghUser: string;
  setGhUser(v: string): void;
  /** ask 가 답해졌거나 닫혔다 — 누를 것은 모두 죽는다(designer Q4-d). */
  settled: boolean;
  /** 답해진 선택지의 위치(ChoicePicker ◉). */
  answeredIndex: number | null;
  /** ① 그림 버튼 누름이 성공했다 — 로컬 「✓ 라벨 시각」(designer Q4 B4). 누름 줄이 오면 그 기록이 대신한다. */
  markDone(label: string): void;
  /** ① 그림 누름이 실패했다 — 꼬리에 한 줄(선택지 A안 #3). null 이면 지운다. */
  markFailed(kind: PressFailure | null): void;
  /** 내가 누른 ① 그림 — 버튼·선택지를 거두고 ✓ 줄만 남긴다(선택지 A안 #5). */
  folded: boolean;
  /** standing 결정이 409 `mandate_unavailable` 로 거절됐다 — [이번 한 번 머지]가 주 버튼이 된다. meta 가 다시 오면 풀린다. */
  mandateDown: boolean;
  markMandateDown(): void;
  /** 이 사람이 이 카드를 어디까지 정할 수 있나. 권한 카드가 아니면 null. */
  decide: { d: CardDecision; owner: string | null; may: (grant: A2uiGrantKind) => boolean; canAllow: boolean; noWeek: boolean } | null;
}
const CardCtx = createContext<Ctx | null>(null);

/** 결정 버튼 줄(card-grant-row) — 거절 까닭 한 줄을 버튼 칸 밖, 줄 아래 전체 폭에 그리게 버튼이 알린다. */
interface GrantRowSink { report(kind: PressFailure | null, code: string | null): void }
const GrantRowCtx = createContext<GrantRowSink | null>(null);

/** 이어진 결정 버튼 한 줄 + 그 아래 전체 폭 까닭 줄(긴 ko 문장이 옆 버튼을 다음 줄로 밀지 않게). */
function GrantRow({ children }: { children: ReactNode }) {
  const [fail, setFail] = useState<{ kind: PressFailure | null; code: string | null }>({ kind: null, code: null });
  const sink = useMemo<GrantRowSink>(() => ({ report: (kind, code) => setFail({ kind, code }) }), []);
  const { decide, settled } = useCard();
  const open = decide && !settled ? decide : null;
  const card = open?.d.card ?? null;
  // 거절된 까닭을 다시 읽어 말하는 동안에는 「부를 수 있는 사람만」을 같이 적지 않는다.
  const told = fail.code === 'forbidden' && !!open && (open.d.locked || !!open.d.refused);
  const waiting = !!open && (open.d.hold !== null || (!!card && !open.canAllow && !open.may('decline')));
  return (
    <GrantRowCtx.Provider value={sink}>
      <div data-testid="card-grant-row" className="flex flex-wrap items-start gap-2">
        {children}
        {waiting && <div className="basis-full"><DecideWaiting d={open.d} owner={open.owner} /></div>}
        {card && !waiting && open?.noWeek && <NoWeekLine card={card} owner={open.owner} left={open.canAllow} className="basis-full" />}
        {open?.d.refused && <div className="basis-full"><RefusedLine d={open.d} /></div>}
        {fail.kind && !told && <div data-testid="card-grant-reason" className="basis-full"><PressError kind={fail.kind} code={fail.code} /></div>}
        {!(open && (waiting || (card && !open.canAllow))) && <GrantHints />}
      </div>
    </GrantRowCtx.Provider>
  );
}

/**
 * 서버가 권한 카드 meta 에 실은 안내 칸(B3) → 결정 버튼 줄 아래 muted 한 줄씩. 열린 카드에만.
 * - `chatApproves: approve_once` — 이 스레드에 글로 「승인」이라고 쓰면 [이번 한 번 머지]로 정해진다.
 * - `standingNote` — `mandate_ended`(위임장이 끝나 [위임장 만들고 더하기]가 새 위임장을 만든다) · `thread_closed`(위임장을 만들 수 없다).
 * 모르는 값은 그리지 않는다.
 */
export function grantHintKeys(meta: Record<string, unknown>): string[] {
  const pr = meta.permissionRequest;
  if (!pr || typeof pr !== 'object') return [];
  const r = pr as Record<string, unknown>;
  const out: string[] = [];
  if (r.standingNote === 'mandate_ended') out.push('cardUi.hint.mandateEnded');
  else if (r.standingNote === 'thread_closed') out.push('cardUi.hint.threadClosed');
  if (r.chatApproves === 'approve_once') out.push('cardUi.hint.chatOnce');
  return out;
}

function GrantHints() {
  const t = useT();
  const ctx = useCard();
  if (ctx.origin !== 'server_grant' || ctx.settled) return null;
  const keys = grantHintKeys(ctx.message.meta);
  if (keys.length === 0) return null;
  return (
    <div data-testid="card-grant-hints" className="basis-full">
      {keys.map((k) => (
        <p key={k} data-testid="card-grant-hint" data-hint={k} className="text-meta text-fg-muted">
          {t(k as Parameters<typeof t>[0])}
        </p>
      ))}
    </div>
  );
}

function useCard(): Ctx {
  const c = useContext(CardCtx);
  if (!c) throw new Error('card ctx');
  return c;
}

const btnBase = 'rounded px-2 py-1 font-medium disabled:opacity-60';
// 조작 경계는 fg-subtle(라디오 원과 같은 값) — border-border 는 카드 면과 1.2~1.3:1 이라 안 보였다(WCAG 1.4.11 3:1).
const OUTLINE_BTN = 'border border-fg-subtle bg-surface-raised text-fg hover:border-fg-muted hover:bg-surface-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-1 focus-visible:ring-offset-surface-raised disabled:border-border';
function btnClass(origin: A2uiOrigin, outline = false): string {
  // 채운 버튼은 server_grant 의 결정 버튼뿐 — 거절은 outline(designer Q2-4).
  return origin === 'server_grant' && !outline
    ? `${btnBase} bg-accent text-fg-on-strong`
    : `${btnBase} ${OUTLINE_BTN}`;
}

function usePress(onOk?: (extra: Partial<Press>) => void, onFail?: (code: string | null) => void) {
  const ctx = useCard();
  const [busy, setBusy] = useState(false);
  // 'rejected' = 서버가 답하고 거절({status,code} 또는 ApiError), 'network' = 닿지 못함.
  const [failed, setFailed] = useState<PressFailure | null>(null);
  // 거절 코드(409 `mandate_unavailable` 등) — server_grant 버튼이 까닭 한 줄을 고르는 데 쓴다.
  const [code, setCode] = useState<string | null>(null);
  const press = (node: A2uiComponent, extra: Partial<Press> = {}) => {
    const r = routePress({ origin: ctx.origin, host: ctx.host, message: ctx.message, node, ghUser: ctx.ghUser || undefined, ...extra }, ctx.deps);
    if (!r) return;
    setBusy(true); setFailed(null); setCode(null);
    r.then(
      (v) => {
        setBusy(false);
        if (v && typeof v === 'object' && 'status' in v && 'code' in v) { setCode(rejectCode(v)); setFailed('rejected'); onFail?.(rejectCode(v)); }
        else onOk?.(extra);
      },
      (e: unknown) => { setBusy(false); onFail?.(rejectCode(e)); setCode(rejectCode(e)); setFailed(e && typeof e === 'object' && typeof (e as { status?: unknown }).status === 'number' ? 'rejected' : 'network'); },
    );
  };
  return { press, busy, failed, code };
}

function rejectCode(v: unknown): string | null {
  const c = v && typeof v === 'object' ? (v as { code?: unknown }).code : undefined;
  return typeof c === 'string' && c ? c : null;
}

/**
 * 결정 버튼 거절 코드 → 까닭 한 줄(designer 시안 v1 표). null = 줄 없음(다시 받은 카드가 결과를 보여 준다).
 * 코드를 모르면 일반 「서버가 받지 않았습니다」.
 */
export function grantRejectKey(code: string | null): string | null | undefined {
  switch (code) {
    case 'already_answered':
    case 'already_decided':
    case 'superseded':
      return null;
    case 'mandate_unavailable':
      return 'cardUi.grantErr.mandateUnavailable';
    case 'mandate_line_failed':
      return 'cardUi.grantErr.mandateLineFailed';
    case 'not_once':
      return 'cardUi.grantErr.notOnce';
    case 'forbidden':
      return 'mandateCard.errForbidden';
    default:
      return undefined;
  }
}

type PressFailure = 'rejected' | 'network';

/** 서버 거절은 muted ⓘ 한 줄, 빨강은 연결 실패에만(designer Q2-6). */
function PressError({ kind, code = null }: { kind: PressFailure | null; code?: string | null }) {
  const t = useT();
  if (!kind) return null;
  if (kind === 'rejected') {
    const key = grantRejectKey(code);
    if (key === null) return null;
    const text = key ? t(key as Parameters<typeof t>[0]) : code ? t('cardUi.grantErr.other', { code }) : t('cardUi.pressRejected');
    return <p role="status" data-testid="card-press-rejected" data-code={code ?? undefined} className="mt-1 text-meta text-fg-muted">ⓘ {text}</p>;
  }
  return <p role="alert" data-testid="card-press-error" className="mt-1 text-meta text-danger">{t('cardUi.pressFailed')}</p>;
}

function Node({ id }: { id: string }) {
  const ctx = useCard();
  const node = ctx.byId.get(id);
  if (!node) return null;
  switch (node.component) {
    case 'Row':
      // v6: 직계 자식은 묶지 않는다(StatBlock·card-grant-row 없음) — Row 규칙(A2uiRow)대로 칸에 놓는다.
      return <A2uiRowBox node={node} lookup={(c) => ctx.byId.get(c)} shape={shapeOf} render={(c) => <Node id={c} />} />;
    case 'Column':
      return (
        <InRowCell.Provider value={false}>
        <div data-a2ui="Column" className={`flex min-w-0 flex-col gap-2.5${columnLayoutClass(node)}`}>
          {groupStats(groupGrants(node.children ?? [], ctx.byId), ctx.byId).map((g) => (typeof g === 'string'
            ? <Node key={g} id={g} />
            : 'stats' in g
              // 이어진 같은 성격 Stat 은 예전 그림(A2uiPicture Column)처럼 한 덩이(12-02 mock2 T1·T2).
              ? <StatBlock key={g.stats.join('|')} nodes={g.stats.map((id) => ({ id, node: ctx.byId.get(id)! }))} />
              // 결정 버튼(승인·거절 …)은 한 가로 줄(designer Q4-e).
              : <GrantRow key={g.grants.join('|')}>
                  {sortGrants(g.grants, ctx.byId, ctx.message.meta, ctx.decide?.noWeek).map((c) => <Node key={c} id={c} />)}
                </GrantRow>))}
        </div>
        </InRowCell.Provider>
      );
    case 'Divider':
      return <A2uiDivider vertical={node.axis === 'vertical'} />;
    case 'Image':
      // v8 — 첨부 id 로 기존 첨부 받기 길에서만 그린다(외부 URL 칸 없음).
      return <A2uiImage node={node} />;
    case 'List':
      // v9 — 칸 그림은 A2uiPicture 와 같은 위젯(A2uiV9).
      return <A2uiListBox ids={node.children ?? []} direction={node.direction} align={node.align} render={(c) => <Node id={c} />} />;
    case 'Tabs':
      return <A2uiTabsBox tabs={node.tabs ?? []} render={(c) => <Node id={c} />} />;
    case 'Modal':
      return typeof node.trigger === 'string' && typeof node.content === 'string'
        ? (
          <A2uiModalBox
            trigger={<Node id={node.trigger} />}
            content={<Node id={node.content} />}
            buttonLike={triggerHasButton(ctx.byId, node.trigger)}
          />
        )
        : null;
    case 'Icon':
      return <A2uiIcon name={node.name} />;
    case 'Video':
      return <A2uiVideo node={node} />;
    case 'AudioPlayer':
      return <A2uiAudio node={node} />;
    case 'Card':
      // v7 표준 Card — 테두리 상자뿐(권한 카드 머리·버튼 줄 흉내 없음).
      return typeof node.child === 'string' ? <A2uiCardBox><Node id={node.child} /></A2uiCardBox> : null;
    case 'Text':
      // B9: agent-* 는 평문(React 텍스트 노드, 자동 링크 없음) — A2uiText 는 원래 텍스트 노드로만 그린다.
      // v10: text 가 {path}·표시 함수면 이 자리에서 평가한 평문으로 바꿔 넘긴다.
      return <CardText node={node} />;
    case 'CheckBox':
    case 'DateTimeInput':
    case 'Slider':
      return ctx.folded ? null : <A2uiInput node={node} disabled={ctx.settled} />;
    case 'Table':
      return <A2uiTable node={node} />;
    case 'Stat':
      // 예전 그림과 같은 판정·위젯 — 홀로 선 Stat 도 덩이 한 칸.
      return <StatBlock nodes={[{ id, node }]} />;
    case 'Checklist':
      return <A2uiChecklist node={node} message={ctx.message} />;
    case 'Button':
      return <CardButton node={node} />;
    case 'ChoicePicker':
      return <CardChoice node={node} />;
    default: {
      // v10: agent 층 TextField 는 {path} 에 묶인 입력 칸이다(server_choice 의 답 칸과 이름만 같다).
      if (ctx.origin === 'agent' && node.component === 'TextField') return ctx.folded ? null : <A2uiInput node={node} disabled={ctx.settled} />;
      // 서버 전용 5종 — server 층에서만 렌더러가 등록돼 있다(B1 둘째 겹). agent 층이면 아무것도 그리지 않는다.
      const R = serverOnlyRenderer(ctx.origin, node.component);
      return R ? <R node={node} /> : null;
    }
  }
}

type NodeRenderer = (p: { node: A2uiComponent }) => ReactNode;

/**
 * 서버 전용 컴포넌트의 렌더러 표 — 층마다 따로 둔다. agent 층 표는 비어 있다: 판정(`judgeTree`)을 지나온
 * 트리라도 agent 층에서는 이 5종을 그릴 길이 없다. 층 허용 목록(`x-harkroom-tiers`)과 같은 모양이다.
 */
const SERVER_ONLY_RENDERERS: Readonly<Record<A2uiOrigin, Readonly<Record<string, NodeRenderer>>>> = {
  agent: {},
  server_choice: { TextField, BundleRow },
  server_grant: { ScopeList, GrantButton, AccountSelect },
};

export function serverOnlyRenderer(origin: A2uiOrigin, component: string): NodeRenderer | null {
  const table = SERVER_ONLY_RENDERERS[origin];
  return Object.hasOwn(table, component) ? table[component]! : null;
}

/**
 * Modal trigger 칸이 그리는 id 들 — trigger 에서 자식을 따라가되, 그 아래 Modal 을 만나면 그 `trigger` 만 따라가고
 * `content` 는 세지 않는다(content 는 겹창 안에서 InModalTrigger=false 로 그려져 원래 누름 길을 탄다).
 * 모바일 `modalTriggerSubtree` 와 같은 규칙(security #2794 n1).
 */
export function modalTriggerSubtree(byId: ReadonlyMap<string, A2uiComponent>, triggerId: string, out = new Set<string>()): Set<string> {
  const walk = (id: string) => {
    if (out.has(id)) return;
    out.add(id);
    const c = byId.get(id);
    if (c?.component === 'Modal') {
      if (typeof c.trigger === 'string') walk(c.trigger);
      return;
    }
    for (const k of a2uiChildIds(c)) walk(k);
  };
  walk(triggerId);
  return out;
}

/** trigger 아래 어디든 Button·ChoicePicker 가 있다 — 그 자리가 이미 ⧉ 를 단 열기 꼴이라 칸 뒤 덧표지를 달지 않는다(designer n8). */
function triggerHasButton(byId: ReadonlyMap<string, A2uiComponent>, triggerId: string): boolean {
  for (const id of modalTriggerSubtree(byId, triggerId)) {
    const k = byId.get(id)?.component;
    if (k === 'Button' || k === 'ChoicePicker') return true;
  }
  return false;
}

/** Modal trigger 칸 안의 Button·ChoicePicker — 라벨만 빌린 열기 자리(누름 길·접힘·✓ 상태 없음, 카탈로그 v9 계약). */
function triggerLabel(node: A2uiComponent, fallback: string): string {
  // 라벨 없는 ChoicePicker 는 첫 선택지 이름을 빌리지 않는다 — 그 선택지를 고르는 것처럼 읽힌다(designer n9).
  const label = typeof node.label === 'string' ? node.label.trim() : '';
  return label || fallback;
}

function CardText({ node }: { node: A2uiComponent }) {
  const data = useContext(A2uiData);
  const locale = useLocale();
  const t = useT();
  const card = useContext(CardCtx);
  // 머지 카드의 이유 글(서버 층) — 서버가 쓴 틀만 앱 언어로 바꾼다. 에이전트 그림의 글은 건드리지 않는다.
  if (typeof node.text === 'string' && card?.origin === 'server_grant' && isMergeCard(card.message.meta)) {
    return <A2uiText node={{ ...node, text: mergeReasonText(node.text, card.message.meta, t) }} />;
  }
  if (typeof node.text === 'string' || node.text === undefined) return <A2uiText node={node} />;
  return <A2uiText node={{ ...node, text: resolveText(data, node.text, locale) ?? '' }} />;
}

function CardButton({ node }: { node: A2uiComponent }) {
  const t = useT();
  if (useContext(InModalTrigger)) return <A2uiModalOpenLabel label={triggerLabel(node, t('message.a2ui.modal.open'))} />;
  return <PressButton node={node} />;
}

function PressButton({ node }: { node: A2uiComponent }) {
  if (node.action !== undefined) return <LinkButton node={node} />;
  return <ServerButton node={node} />;
}

/**
 * v10 링크 버튼(`action.functionCall` openUrl) — 이 자리에서 연다. 서버로 가는 요청은 없다(누름 길 없음).
 * 목적지는 Text 링크(v4)와 같은 규칙으로 다시 본다: https·harkroom:// 만, https 는 목적지 host 를 늘 보인다.
 */
function LinkButton({ node }: { node: A2uiComponent }) {
  const t = useT();
  const view = useWindowView();
  const ctx = useCard();
  const h = linkButtonHref(node);
  const label = String(node.label ?? '');
  if (!h) return null;
  return (
    <div data-a2ui="LinkButton">
      <button type="button" data-testid="card-link-button" className={btnClass(ctx.origin)}
        onClick={() => { void openA2uiLink(h, (href) => t('chat.openLinkFailed', { href }), view); }}>
        {label} <span aria-hidden="true">↗</span>
      </button>
      {h.kind === 'https' && (
        <span data-testid="card-link-host" className="ml-1.5 text-meta text-fg-muted"><bdi dir="ltr">{h.host}</bdi></span>
      )}
    </div>
  );
}

function ServerButton({ node }: { node: A2uiComponent }) {
  const ctx = useCard();
  const data = useContext(A2uiData);
  const locale = useLocale();
  const label = String(node.label ?? '');
  const { press, busy, failed } = usePress(() => { if (ctx.origin === 'agent') ctx.markDone(label); });
  // 글 카드 안의 계획 시작은 요청이 없으므로(Q0 ①) 버튼도 죽여 둔다(designer Q2-7).
  const inert = pressRoute(ctx.origin, 'Button') === 'plan_start' && ctx.host !== 'plan';
  if (ctx.folded) return null;
  // v10: checks 가 하나라도 실패하면 누르지 못한다(클라이언트만 — 서버는 values 를 따로 다시 본다).
  const checkFail = data ? failingCheck(data, node.checks, locale) : null;
  const withValues = ctx.origin === 'agent' && carriesValues(node);
  return (
    <div>
      <button type="button" data-testid="card-button" disabled={busy || inert || ctx.settled || checkFail !== null} className={btnClass(ctx.origin)}
        aria-describedby={checkFail !== null ? `${node.id}-check` : undefined}
        onClick={() => press(node, data ? { values: pressValues(data, node.context) } : {})}>
        {label}
      </button>
      {checkFail !== null && checkFail !== '' && (
        <p id={`${node.id}-check`} data-testid="card-button-check" className="mt-1 text-meta text-danger">ⓘ {checkFail}</p>
      )}
      {withValues && <ValuesHint />}
      <PressError kind={failed} />
    </div>
  );
}

/**
 * ② 선택 카드의 선택지 이름·설명 — meta 의 선택지 수가 트리와 같을 때만 위치로 잇는다(어긋나면 서버 트리 그대로 그린다).
 * 멈춤 카드는 `stall` 이 주는 앱 문구가 먼저다. 이름이 `null` 이면 트리의 이름을 쓴다.
 */
export function choiceTexts(
  meta: Record<string, unknown>,
  count: number,
  stall: (id: string) => { label: string; hint: string | null } | null,
): { label: string | null; hint: string | null }[] | null {
  const ask = readAskMeta(meta);
  if (!ask || ask.options.length !== count) return null;
  const out = ask.options.map((o) => {
    const s = stall(o.id);
    return { label: s?.label ?? null, hint: s?.hint ?? (typeof o.hint === 'string' && o.hint.trim() ? o.hint : null) };
  });
  return out.some((x) => x.label !== null || x.hint !== null) ? out : null;
}

function CardChoice({ node }: { node: A2uiComponent }) {
  const t = useT();
  if (useContext(InModalTrigger)) return <A2uiModalOpenLabel label={triggerLabel(node, t('message.a2ui.modal.open'))} />;
  return <PressChoice node={node} />;
}

function PressChoice({ node }: { node: A2uiComponent }) {
  const t = useT();
  const ctx = useCard();
  const agent = ctx.origin === 'agent';
  const [picked, setPicked] = useState<number | null>(null);
  // 누름이 실패하면 ◉ 를 되돌린다(designer Q4 n1). ① 그림의 실패는 꼬리 한 줄로(선택지 A안 #3).
  const { press, busy, failed } = usePress(
    (x) => { if (agent && typeof x.index === 'number') ctx.markDone(String(node.options?.[x.index]?.label ?? '')); },
    () => setPicked(null),
  );
  const { markFailed } = ctx;
  useEffect(() => { if (agent) markFailed(failed); }, [agent, failed, markFailed]);
  // 내가 누른 ① 그림, 또는 답했거나 닫힌 물음 — 선택지를 거두고 「✓ 라벨 시각」 상태 줄만 남긴다(모바일 #2669 `_folded` 와 같다).
  if (ctx.folded || ctx.settled) return null;
  // 서버 층은 meta 의 답, 아니면 방금 누른 것이 고름(designer Q4-b).
  const on = ctx.answeredIndex ?? picked;
  // 선택지 설명 — 서버 트리의 선택지는 이름과 위치뿐이라, ② 선택 카드는 같은 글 meta 의 같은 위치 선택지에서 읽는다(Q0 ②).
  // 하나를 고르면 바로 보내지므로 누르기 전에 보여야 한다. 멈춤 카드는 이름·설명 모두 선택지 id 로 앱 사전에서 찾는다(옛 AskCard 와 같다).
  const texts = ctx.origin === 'server_choice' ? choiceTexts(ctx.message.meta, node.options?.length ?? 0, (id) => stallChoiceText(ctx.message.meta, id, t)) : null;
  // 선택지 A안(#1·#2) — 테두리 하나로 묶은 목록, 줄 사이 1px 선, 왼쪽 정렬, 줄 높이 36, 그린 원 18.
  return (
    <div data-a2ui="ChoicePicker">
      {typeof node.label === 'string' && <div className="mb-1 text-meta text-fg-muted">{node.label}</div>}
      <div data-testid="card-choice-list" role="radiogroup" data-busy={busy ? 'true' : undefined} className={`flex flex-col overflow-hidden rounded-row border ${busy ? 'border-border' : 'border-fg-subtle'}`}>
        {(node.options ?? []).map((o, i) => {
          const sel = on === i;
          const pending = busy && picked === i;
          const muted = busy && picked !== i;
          return (
            <button key={i} type="button" role="radio" data-testid="card-choice" aria-checked={sel} aria-pressed={sel} disabled={busy || ctx.settled}
              className={`flex min-h-9 w-full items-center gap-2.5 px-3 py-[7px] text-left first:rounded-t-row last:rounded-b-row ${i > 0 ? 'border-t border-border' : ''} ${pending ? 'bg-surface-hover' : 'hover:bg-surface-hover'} ${muted ? 'text-fg-muted' : 'text-fg'} ${sel ? 'font-medium' : ''} focus-visible:bg-surface-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent disabled:cursor-default`}
              onClick={() => { setPicked(i); press(node, { index: i }); }}>
              {pending
                ? <span aria-hidden="true" data-testid="card-choice-spin" className="m-px size-4 shrink-0 animate-spin rounded-full border-2 border-border border-t-accent" />
                : <span aria-hidden="true" data-testid="card-choice-mark" data-on={sel ? 'true' : undefined}
                    className={`grid size-[18px] shrink-0 place-items-center rounded-full border-[1.5px] ${sel ? 'border-accent' : 'border-fg-subtle'} ${muted ? 'opacity-50' : ''}`}>
                    {sel && <span className="size-2 rounded-full bg-accent" />}
                  </span>}
              <span className="min-w-0 break-words">
                {texts?.[i]?.label ?? o.label}
                {texts?.[i]?.hint && <span data-testid="card-choice-option-hint" className="ml-2 text-meta font-normal text-fg-muted">{texts[i]!.hint}</span>}
              </span>
            </button>
          );
        })}
      </div>
      {/* ② 선택 카드는 힌트 한 줄을 그대로 둔다 — ① 그림은 꼬리가 대신한다(선택지 A안 #4). */}
      {!agent && <p data-testid="card-choice-hint" className="mt-1 text-meta text-fg-subtle">{t('cardUi.choiceHint')}</p>}
      {!agent && <PressError kind={failed} />}
    </div>
  );
}

export function TextField({ node }: { node: A2uiComponent }) {
  const t = useT();
  const ctx = useCard();
  const [text, setText] = useState('');
  // 보낸 뒤 입력칸을 비운다 — 보내는 사이에 고쳐 쓴 글은 지우지 않는다(모바일 `_CardTextField` 와 같다).
  const { press, busy, failed } = usePress((x) => { if (typeof x.text === 'string') setText((cur) => (cur === x.text ? '' : cur)); });
  // 답했거나 닫힌 물음에서는 Reply 칸도 접는다 — 답은 상태 줄이 말한다(모바일 #2669 와 같다).
  if (ctx.settled) return null;
  return (
    <div data-a2ui="TextField" className="flex flex-col gap-1">
      <textarea
        data-testid="card-textfield"
        aria-label={t('cardUi.reply')}
        placeholder={typeof node.placeholder === 'string' ? node.placeholder : t('cardUi.reply')}
        value={text}
        onChange={(e) => setText([...e.target.value].slice(0, ASK_TEXT_MAX_CHARS).join(''))}
        onKeyDown={(e) => {
          // Enter = 보내기(Send 와 같다), Shift+Enter = 줄바꿈. 한글 조합을 끝내는 Enter 는 보내지 않는다.
          if (!isSendEnter({ key: e.key, shiftKey: e.shiftKey, isComposing: e.nativeEvent.isComposing, keyCode: e.keyCode })) return;
          e.preventDefault();
          if (busy || !text.trim()) return;
          press(node, { text });
        }}
        className="min-h-[3em] rounded-row border border-fg-subtle bg-surface px-2 py-1 text-body text-fg"
      />
      <button type="button" data-testid="card-textfield-send" disabled={busy || ctx.settled || !text.trim()} className={`self-start ${btnClass(ctx.origin)}`}
        onClick={() => press(node, { text })}>
        {t('cardUi.send')}
      </button>
      <PressError kind={failed} />
    </div>
  );
}

export function BundleRow({ node }: { node: A2uiComponent }) {
  const t = useT();
  const ctx = useCard();
  const { press } = usePress();
  const items = readAskBundleMeta(ctx.message.meta)?.items;
  const item = typeof node.item === 'number' ? items?.[node.item] : undefined;
  if (!item) return null;
  const prompt = typeof (item as { prompt?: unknown }).prompt === 'string' ? (item as { prompt: string }).prompt : '';
  return (
    <button type="button" data-testid="card-bundle-row" onClick={() => press(node)}
      className="flex w-full items-center justify-between gap-2 rounded-row border border-fg-subtle px-2 py-1 text-left text-fg hover:border-fg-muted hover:bg-surface-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent">
      <span className="truncate">{prompt || t('cardUi.bundleItem', { n: String((node.item ?? 0) + 1) })}</span>
      <span className="text-meta text-link">{t('cardUi.openSource')}</span>
    </button>
  );
}

const SCOPE_FIELDS = ['repo', 'pr', 'head', 'rule', 'account', 'channel', 'expires'] as const;
type ScopeField = (typeof SCOPE_FIELDS)[number];

export function ScopeList({ node }: { node: A2uiComponent }) {
  const t = useT();
  const locale = useLocale();
  const merge = isMergeCard(useContext(CardCtx)?.message.meta);
  const rows = Array.isArray(node.rows) ? (node.rows as unknown[]) : [];
  return (
    <dl data-a2ui="ScopeList" data-testid="card-scope" className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 text-meta">
      {rows.map((r, i) => {
        const row = r as { field?: unknown; value?: unknown };
        const field = typeof row.field === 'string' && (SCOPE_FIELDS as readonly string[]).includes(row.field) ? (row.field as ScopeField) : null;
        if (!field) return null;
        const value = String(row.value ?? '');
        return (
          <div key={i} className="contents">
            <dt className="text-fg-subtle">{t(`cardUi.scope.${field}`)}</dt>
            <dd className="break-all font-mono text-fg">{merge && field === 'expires' ? mergeExpiryText(value, locale) : value}</dd>
          </div>
        );
      })}
    </dl>
  );
}

export function GrantButton({ node }: { node: A2uiComponent }) {
  const t = useT();
  const ctx = useCard();
  const row = useContext(GrantRowCtx);
  const standing = node.grant === 'approve' || node.grant === 'reapprove';
  const { press, busy, failed, code } = usePress(undefined, (c) => {
    if (standing && c === 'mandate_unavailable') ctx.markMandateDown();
    if (c === 'forbidden') void ctx.decide?.d.onForbidden();
  });
  // 줄 안의 버튼은 까닭을 줄 아래 전체 폭으로 올린다. 마지막에 누른 버튼의 결과가 그 줄을 정한다(누르면 지워진다).
  useEffect(() => {
    if (!row) return;
    if (busy) row.report(null, null);
    else if (failed) row.report(failed, code);
  }, [row, busy, failed, code]);
  // B2: 결정 종류가 이 글의 meta 와 맞지 않으면 버튼 없음.
  if (!grantMatchesMeta(node.grant, ctx.message.meta)) return null;
  if (ctx.decide && !ctx.settled && !ctx.decide.may(node.grant)) return null;
  const primary = grantIsPrimary(node.grant, ctx.message.meta, ctx.mandateDown || !!ctx.decide?.noWeek);
  // 닫힌 카드: 고른 버튼에 ✓(상태 줄만이 아니라 버튼에서도 무엇을 골랐는지 보이게).
  const chosen = ctx.settled && grantIsAnswered(node.grant, ctx.message.meta);
  return (
    <div>
      <button type="button" data-testid="card-grant" data-grant={node.grant} data-primary={primary ? 'true' : undefined} data-chosen={chosen ? 'true' : undefined} disabled={busy || ctx.settled || !!ctx.decide?.d.locked}
        className={`${btnClass(ctx.origin, !primary)}${chosen ? ' disabled:opacity-100' : ''}`}
        onClick={() => { ctx.decide?.d.clearRefused(); press(node); }}>
        {chosen && <span aria-hidden="true" className="mr-1 text-success">✓</span>}
        {grantLabel(node.grant, ctx.message.meta, t)}
        {/* n5: ✓ 는 그림뿐이라 화면 읽기에는 「고름」을 글로 붙인다. */}
        {chosen && <span data-testid="card-grant-chosen-sr" className="sr-only"> ({t('cardUi.grantChosen')})</span>}
      </button>
      {!row && <PressError kind={failed} code={code} />}
    </div>
  );
}

export function AccountSelect({ node: _node }: { node: A2uiComponent }) {
  const t = useT();
  const ctx = useCard();
  const d = readPermissionOnce(ctx.message.meta);
  const [logins, setLogins] = useState<string[] | 'loading' | 'error' | null>(null);
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const ownerId = ownerIdOf(ctx.message.meta);
  if (!d || (ctx.decide && !ctx.settled && !ctx.decide.may('approve_once'))) return null;
  // 계정은 책임자만 고른다 — 서버가 목록을 책임자에게만 준다. 다른 사람에게는 줄 카드처럼 누가 고르는지만 적는다.
  if (!(ctx.decide?.d.check ? ctx.decide.d.check.asOwner : !!ownerId && ownerId === meId)) {
    return ctx.settled ? null : <p className="text-meta text-fg-subtle" data-testid="merge-once-operator-picks">{t('mergeOnce.rowAccount')}: {t('mergeOnce.pick')}</p>;
  }
  // B3: 계정 목록은 누를 때만 묻는다. 서버가 고른 값을 다시 판정한다.
  const load = () => {
    setLogins('loading');
    ctx.deps.getMergeAccounts(d.agentId).then(
      (r) => setLogins(r.report?.logins ?? []),
      () => setLogins('error'),
    );
  };
  if (logins === null) {
    return (
      <button type="button" data-testid="card-account-open" className={`${btnBase} ${OUTLINE_BTN}`} onClick={load}>
        {t('cardUi.account.pick')}
      </button>
    );
  }
  if (logins === 'loading') return <p className="text-meta text-fg-muted">{t('cardUi.account.loading')}</p>;
  if (logins === 'error') return <p className="text-meta text-danger">{t('cardUi.account.failed')}</p>;
  return (
    <select data-testid="card-account-select" aria-label={t('cardUi.account.pick')} value={ctx.ghUser}
      onChange={(e) => ctx.setGhUser(e.target.value)}
      className="rounded-row border border-fg-subtle bg-surface px-2 py-1 text-body text-fg">
      <option value="">{t('cardUi.account.auto')}</option>
      {logins.map((l) => <option key={l} value={l}>{l}</option>)}
    </select>
  );
}

/** 열린 권한 카드(③)에서 이 사람이 누를 수 있는 결정 버튼. 서버가 그 값을 주지 않으면 전처럼 모두 그린다. */
function useGrantDecision(message: MessageRow, origin: A2uiOrigin): Ctx['decide'] {
  const { meta } = message;
  const myId = useActiveStore((s) => s.me?.id ?? null);
  const ownerId = ownerIdOf(meta);
  const owner = useActiveStore((s) => (ownerId ? s.accounts[ownerId]?.handle ?? null : null));
  const ask = readAskMeta(meta);
  const pr = origin === 'server_grant' ? meta.permissionRequest as Record<string, unknown> | undefined : undefined;
  const open = !!ask && ask.answeredWith == null && ask.closedAt == null;
  const str = (v: unknown) => (typeof v === 'string' ? v : null);
  const approvals = [...(ask?.options.map((o) => o.id).filter((id) => id !== PERMISSION_CARD_OPTION.deny) ?? []), ...(grantMatchesMeta('approve_once', meta) ? ['approve_once'] : [])];
  const d = useCardDecision({
    agentId: open ? str(pr?.agentId) : null, channelId: str(pr?.channelId) ?? message.channelId, requestId: open ? str(pr?.requestId) : null,
    rev: meta, isOwner: !!ownerId && ownerId === myId, owner, approvals,
  });
  if (!pr || !open) return null;
  const may = (grant: A2uiGrantKind) => { const id = grantOptionId(grant, meta); return id === null || d.may(id); };
  const standing = permissionOptionFor('approve', meta);
  return { d, owner, may, canAllow: approvals.some(d.may), noWeek: !!d.card && standing !== null && !d.may(standing) };
}

/**
 * 트리를 층으로 판정해 틀 안에 그린다. 판정이 거절이면 `fallback` 을 그린다 — server 층은 옛 카드(B6),
 * agent 층은 트리 전체 거절 상자.
 *
 * @internal 화면은 `A2uiView` 입구로만 그린다(카드 통합 P4, security n1). `src/` 에서 이것을 가져다 쓰는 곳은
 * `A2uiView.tsx` 하나뿐이어야 한다 — `test/cardUiBoundary.test.ts` 가 막는다. 시험만 바로 부른다.
 */
export function CardUi({ ui, origin, message, host = 'message', deps, fallback }: {
  ui: unknown; origin: A2uiOrigin; message: MessageRow; host?: CardHost; deps?: PressDeps; fallback: ReactNode;
}) {
  const verdict = useMemo(() => judgeTree(ui, origin), [ui, origin]);
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const myId = useActiveStore((s) => s.me?.id ?? null);
  const [ghUser, setGhUser] = useState('');
  const [done, setDone] = useState<{ label: string; at: Date } | null>(null);
  const [pressFail, setPressFail] = useState<PressFailure | null>(null);
  // standing 결정이 409 `mandate_unavailable` 로 거절된 meta — 같은 meta 객체일 동안만 산다(meta 가 다시 오면 풀린다).
  const [mandateDownFor, setMandateDownFor] = useState<Record<string, unknown> | null>(null);
  const mandateDown = mandateDownFor !== null && mandateDownFor === message.meta;
  // 글로 답해 닫힌(`replied`) ② 카드를 「그래도 고르기」로 다시 펼쳤다 — 옛 AskCard 의 `pickAnyway` 와 같다(소유자 지적 2026-12-02).
  const [pickAnyway, setPickAnyway] = useState(false);
  // 보류를 보내는 동안 선택지·보내기도 같이 막는다(시안 v1 ②).
  const [holding, setHolding] = useState(false);
  const meIsHuman = useActiveStore((s) => s.me?.kind === 'human');
  // ① 그림 — 같은 스레드의 내 누름 줄(선택지 A안 #5). 문자열로 골라 다른 글이 올 때마다 다시 그리지 않는다.
  const pressKey = useActiveStore((s) => {
    if (origin !== 'agent') return null;
    const p = myPressOf(s.messages[message.channelId], message, s.me?.id);
    return p ? `${p.at}\u0000${p.label}` : null;
  });
  const view = useWindowView();
  const usedDeps = useMemo(() => deps ?? defaultPressDeps(view), [deps, view]);
  // v10 데이터 모델 — 이 보는 사람의 그림 안에만 산다. 처음 값은 셋째 메시지 updateDataModel.
  const [data, setData] = useState<DataModel>(() => (origin === 'agent' ? initialDataModel(ui) : {}));
  const dataCtx = useMemo<A2uiDataCtx | null>(
    () => (verdict.ok && origin === 'agent'
      ? { data, set: (path, v) => setData((cur) => setPath(cur, path, v)), byId: verdict.byId }
      : null),
    [verdict, origin, data],
  );
  const decide = useGrantDecision(message, origin);
  if (!verdict.ok) return <>{fallback}</>;
  const root = verdict.byId.get(A2UI_ROOT_ID);
  // B9: 뿌리 Column 의 agent-* Text 는 봉인 머리 밖으로 뺀다.
  const top = root?.component === 'Column' ? root.children ?? [] : [];
  const agentIds = top.filter((id) => id.startsWith('agent-') && verdict.byId.get(id)?.component === 'Text');
  const byId = new Map(verdict.byId);
  if (root && agentIds.length > 0) byId.set(A2UI_ROOT_ID, { ...root, children: top.filter((id) => !agentIds.includes(id)) });
  // Modal trigger 아래 Button·ChoicePicker 는 열기만 한다 — 그것뿐이면 서버로 갈 누름이 없으니 보냄 캡션을 뺀다.
  const inTrigger = new Set<string>();
  for (const c of byId.values()) if (c.component === 'Modal' && typeof c.trigger === 'string') modalTriggerSubtree(byId, c.trigger, inTrigger);
  // v10 링크 버튼(action)은 이 자리에서 열 뿐 — 서버로 가는 누름이 아니다.
  const pressable = [...byId.entries()].some(([id, c]) => ((c.component === 'Button' && c.action === undefined) || c.component === 'ChoicePicker') && !inTrigger.has(id));
  // 서버 층만 같은 글의 ask 상태를 본다 — 에이전트 그림의 누름은 ask 와 무관하다.
  const ask = origin === 'agent' ? null : readAskMeta(message.meta);
  const answered = ask?.answeredWith != null;
  const closed = ask?.closedAt != null;
  // 다시 열 수 있는 것은 **글로 답해 닫혔거나(`replied`) 보류한(`held`) ② 선택 카드**뿐이다 — 서버가 이 두 사유로 닫힌 카드의 늦은 답만 받는다
  // (ask.rs `answer_ask_row`). 답한 카드·대체·만료·답하지 않기는 그대로 잠근다. 차례 강조(`mine`)는 주지 않는다: 차례는 이미 넘어갔다.
  const canReopen = origin === 'server_choice' && !!ask && !answered && closed && (ask.closedReason === 'replied' || ask.closedReason === 'held') && askIsForMe(ask.to, myId);
  const settled = answered || (closed && !(canReopen && pickAnyway));
  const answeredIndex = answered && ask ? ask.options.findIndex((o) => o.id === ask.answeredWith) : -1;
  const ctx: Ctx = {
    origin, host, message, deps: usedDeps, byId, ghUser, setGhUser, settled,
    answeredIndex: answeredIndex >= 0 ? answeredIndex : null,
    markDone: (label) => setDone({ label, at: new Date() }),
    markFailed: setPressFail,
    folded: false,
    mandateDown,
    markMandateDown: () => setMandateDownFor(message.meta),
    decide,
  };
  const pressed = pressKey
    ? { label: pressKey.slice(pressKey.indexOf('\u0000') + 1), at: new Date(pressKey.slice(0, pressKey.indexOf('\u0000'))) }
    : origin === 'agent' ? done : null;
  ctx.folded = !!pressed;
  // 접혀서 그릴 것이 하나도 안 남은 뿌리는 그리지 않는다 — 빈 Column 자리만큼 머리와 「✓」 상태 줄 사이가 뜨던 것(#2678 캡처).
  const foldsAway = (c: A2uiComponent): boolean =>
    c.component === 'Column' || c.component === 'Row' || c.component === 'Card'
      ? a2uiChildIds(c).every((id) => { const n = byId.get(id); return !n || foldsAway(n); })
      : (ctx.folded && (c.component === 'Button' || c.component === 'ChoicePicker' || (origin === 'agent' && isA2uiInput(c))))
        || (settled && (c.component === 'ChoicePicker' || c.component === 'TextField'));
  const bodyGone = !!root && (ctx.folded || settled) && foldsAway(byId.get(A2UI_ROOT_ID) ?? root);
  const ownerId = ownerIdOf(message.meta);
  const mine = origin === 'server_choice' && !!ask && !answered && !closed && askIsForMe(ask.to, myId);
  // 막힘 카드는 받는 사람만 답한다 — 다른 사람에게는 선택지·답 칸 대신 누가 고르는지 적는다.
  const pickerId = origin === 'server_choice' && ask && !answered && !closed && !mine && ask.to.kind === 'account' && readStuckCard(message.meta) ? ask.to.accountId : null;
  const reopen = canReopen && !pickAnyway && ask
    ? (
      <button type="button" data-testid="card-pick-anyway" onClick={() => setPickAnyway(true)}
        className="mt-1 rounded-sm px-1 py-0.5 text-meta text-fg-muted underline decoration-dotted underline-offset-2 hover:bg-surface-hover hover:text-fg">
        {t('speech.ask.pickAnyway', { n: ask.options.length })}
      </button>
    )
    : null;
  const status = ask && (answered || closed)
    ? <><CardStatus ask={ask} meta={message.meta} myId={myId} nameOf={(id) => nameOf(accounts, id)} />{reopen}</>
    : pressed ? <PressedStatus label={pressed.label} at={pressed.at} who={myId ? nameOf(accounts, myId) : ''} /> : undefined;
  // 「지금은 안 고름(보류)」 줄 — 열린 ② 카드의 맨 끝, 내가 고를 사람일 때만. 「그래도 고르기」로 편 카드에는 다시 서지 않는다(이미 닫힌 카드다).
  const canHold = mine && meIsHuman && !!ask && askHoldable(message, ask.to);
  const foot = origin === 'agent' && !pressed && pressFail
    ? <PressError kind={pressFail} />
    : canHold
      ? <HoldLine messageId={message.id} channelId={message.channelId} onBusy={setHolding} className="-mx-3.5 -mb-3 mt-3 px-3.5 pb-2 pt-1.5" />
      : undefined;
  return (
    <CardCtx.Provider value={ctx}>
      <A2uiData.Provider value={dataCtx}>
      <A2uiAuthor.Provider value={message.authorId}>
      <CardFrame origin={origin} size={origin === 'agent' ? surfaceSizeOf(ui) : undefined} mine={mine} status={status} foot={foot} noCaption={origin === 'agent' && !pressable} agentName={nameOf(accounts, message.authorId)} ownerName={ownerId ? nameOf(accounts, ownerId) : undefined} viewerUpTo={!settled && decide?.canAllow ? decide.d.card?.upTo : undefined} agentText={agentIds.length > 0 ? agentIds.map((id) => <Node key={id} id={id} />) : undefined}>
        {/* 멈춤 카드(`meta.loopStall`) — 까닭 한 줄과 목적 글 링크. 서버 트리에는 없는 줄이라 같은 글의 meta·본문에서 그린다(옛 AskCard 와 같은 줄). */}
        {origin === 'server_choice' && ask?.closedReason !== 'superseded' && <LoopStallWhy message={message} className="mb-1.5" />}
        {origin === 'server_choice' && <LoopStallGoal message={message} className="mb-1.5" />}
        {origin === 'server_choice' && <StuckCardThread message={message} className="mb-1.5" />}
        {pickerId && <p data-testid="card-other-picks" className="text-meta text-fg-muted">{t('speech.ask.agentPicks', { name: nameOf(accounts, pickerId) })}</p>}
        {!bodyGone && !pickerId && (holding
          ? <div data-testid="card-holding" aria-busy="true" className="pointer-events-none opacity-60"><Node id={A2UI_ROOT_ID} /></div>
          : <Node id={A2UI_ROOT_ID} />)}
      </CardFrame>
      </A2uiAuthor.Provider>
      </A2uiData.Provider>
    </CardCtx.Provider>
  );
}

type AskState = NonNullable<ReturnType<typeof readAskMeta>>;

/** AskCard 의 `isForMe` 와 같다 — 'human' 은 사람 아무나라 사람인 나에게는 내 차례다. */
function askIsForMe(to: AskState['to'], myId: string | null): boolean {
  if (!myId) return false;
  return to.kind === 'human' ? true : (to as { accountId?: unknown }).accountId === myId;
}

/** Column 아이들 중 이어진 GrantButton 을 한 묶음으로. */
function groupGrants(children: string[], byId: Map<string, A2uiComponent>): (string | string[])[] {
  const out: (string | string[])[] = [];
  for (const c of children) {
    if (byId.get(c)?.component === 'GrantButton') {
      const last = out[out.length - 1];
      if (Array.isArray(last)) last.push(c);
      else out.push([c]);
    } else {
      out.push(c);
    }
  }
  return out;
}

/** 이어진 GrantButton 묶음을 주 버튼 → 보조 → 거절 순으로(시안 v1). 같은 무리 안은 서버 순서 그대로(안정 정렬). */
function sortGrants(ids: string[], byId: Map<string, A2uiComponent>, meta: Record<string, unknown>, noStanding = false): string[] {
  const rank = (id: string) => {
    const g = byId.get(id)?.grant;
    return grantMatchesMeta(g, meta) ? grantOrder(g, meta, noStanding) : 1;
  };
  return ids.map((id, i) => ({ id, i, r: rank(id) })).sort((a, b) => a.r - b.r || a.i - b.i).map((x) => x.id);
}

/** groupGrants 결과에서 이어진 같은 성격([shapeOf]) Stat 을 한 덩이로 묶는다. Stat 밖은 그대로. */
function groupStats(items: (string | string[])[], byId: Map<string, A2uiComponent>): (string | { grants: string[] } | { stats: string[] })[] {
  const shapes = items.map((g) => {
    const n = typeof g === 'string' ? byId.get(g) : undefined;
    return n?.component === 'Stat' ? shapeOf(n) : 'text';
  });
  return groupShapes(shapes).map((b) => {
    const first = items[b.indexes[0]!]!;
    if (b.shape === 'text') return typeof first === 'string' ? first : { grants: first };
    return { stats: b.indexes.map((i) => items[i] as string) };
  });
}

/** ask 선택지에 없는 결정 답 → 「무엇을 허락했는지」 이름표 키. 모르는 값이면 null(「글로 답함」). */
function grantAnsweredKey(id: string | undefined): 'cardUi.status.grantedOnce' | null {
  return id === 'approve_once' ? 'cardUi.status.grantedOnce' : null;
}

/** 「✓ {label} {time}」(남이 답했으면 · 누가) 또는 닫힌 줄 — 같은 글의 ask meta 에서만(새 요청 없음). */
function CardStatus({ ask, meta, myId, nameOf: name }: { ask: AskState; meta: Record<string, unknown>; myId: string | null; nameOf(id: string): string }) {
  const t = useT();
  const locale = useLocale();
  const timeOf = (iso: string | undefined) => {
    if (!iso) return '';
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? '' : d.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
  };
  if (ask.answeredWith != null) {
    // 멈춤 카드는 고른 선택지 이름도 앱 사전에서 찾는다(선택지 목록과 같은 글자).
    const mergeName = isMergeCard(meta) ? mergeOptionText(ask.answeredWith, meta, t) : null;
    const opt = stallChoiceText(meta, ask.answeredWith, t)?.label ?? (mergeName ?? undefined) ?? ask.options.find((o) => o.id === ask.answeredWith)?.label;
    // 글 「승인」은 이번 한 번(`approve_once`)으로 닫힌다 — ask 선택지에 없으니 grant 이름표로 무엇을 허락했는지 적는다(시안 v1 ⑤).
    const granted = opt === undefined ? grantAnsweredKey(ask.answeredWith) : null;
    if (granted) {
      const who = ask.answeredBy ? name(ask.answeredBy) : '';
      const time = timeOf(ask.answeredAt);
      const when = ask.answeredVia === 'chat' ? t('cardUi.status.viaChat', { time }).trim() : time;
      // 누구도 시각도 없으면 꼬리 칸을 그리지 않는다(빈 「 · 」 없음).
      const tail = who || time ? [who, when].filter(Boolean).join(' · ') : '';
      return (
        <p role="status" data-testid="card-status" data-state="answered" className="mt-2 first:mt-0 flex flex-wrap items-baseline gap-x-1.5 text-meta text-fg-muted">
          <span aria-hidden="true" className="font-semibold text-success">✓</span>
          <span className="font-medium text-fg">{t(granted)}</span>
          {tail && <span data-testid="card-status-tail">· {tail}</span>}
        </p>
      );
    }
    const label = opt ?? t('cardUi.status.answeredText');
    const by = ask.answeredBy && ask.answeredBy !== myId ? name(ask.answeredBy) : null;
    return (
      <p role="status" data-testid="card-status" data-state="answered" className="mt-2 first:mt-0 text-meta text-fg-muted">
        {t('cardUi.status.answered', { label, time: timeOf(ask.answeredAt) })}
        {by && <span data-testid="card-status-by"> · {t('cardUi.status.by', { name: by })}</span>}
      </p>
    );
  }
  const by = ask.closedBy && ask.closedBy !== myId ? name(ask.closedBy) : null;
  // 보류 — 닫힘과 다른 끝이다: 카드는 남고 고를 사람은 나중에 고를 수 있다. 남이 보류했으면 누가 했는지를 말한다.
  if (ask.closedReason === 'held') {
    const tail = [by ? t('cardUi.status.heldBy', { name: by }) : '', askIsForMe(ask.to, myId) ? t('cardUi.status.heldWhy') : ''].filter(Boolean).join(' · ');
    return (
      <p role="status" data-testid="card-status" data-state="held" className="mt-2 first:mt-0 flex flex-wrap items-baseline gap-x-1.5 text-meta text-fg-muted">
        <span className="font-medium text-fg">{t('cardUi.status.held', { time: timeOf(ask.closedAt) }).trim()}</span>
        {tail && <span data-testid="card-status-tail">· {tail}</span>}
      </p>
    );
  }
  // 막힘 카드를 서버가 닫았으면 까닭(풀림·끝남)을 말한다.
  const ended = readStuckCard(meta)?.ended;
  return (
    <p role="status" data-testid="card-status" data-state="closed" className="mt-2 first:mt-0 text-meta text-fg-muted">
      {ended ? `${t(`ask.stuck.ended.${ended}` as const)} ${timeOf(ask.closedAt)}`.trim() : t('cardUi.status.closed', { time: timeOf(ask.closedAt) })}
      {by && <span data-testid="card-status-by"> · {t('cardUi.status.closedBy', { name: by })}</span>}
    </p>
  );
}

/** 접힌 ① 그림 — 「✓ 라벨 · 누른 사람 시각」(선택지 A안 #5). 내 누름 줄이 있으면 그것, 오기 전에는 방금 누른 로컬 값. */
function PressedStatus({ label, at, who }: { label: string; at: Date; who: string }) {
  const locale = useLocale();
  const time = Number.isNaN(at.getTime()) ? '' : at.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
  return (
    <p role="status" data-testid="card-status" data-state="pressed" className="mt-2 first:mt-0 flex flex-wrap items-baseline gap-x-1.5 text-meta text-fg-muted">
      <span aria-hidden="true" className="font-semibold text-success">✓</span>
      <span className="font-medium text-fg">{label}</span>
      <span>· {[who, time].filter(Boolean).join(' ')}</span>
    </p>
  );
}

function nameOf(accounts: Record<string, { displayName?: string | null; handle?: string } | undefined>, id: string): string {
  const a = Object.hasOwn(accounts, id) ? accounts[id] : undefined;
  return a?.displayName || a?.handle || id.slice(0, 8);
}

const ORIGINS: readonly string[] = ['agent', 'server_choice', 'server_grant'];
/** 메시지의 `uiOrigin` 을 읽는다(옛 서버에는 없다 = null). */
export function readUiOrigin(m: MessageRow): A2uiOrigin | null {
  const o = (m as { uiOrigin?: unknown }).uiOrigin;
  return typeof o === 'string' && ORIGINS.includes(o) ? (o as A2uiOrigin) : null;
}

/** server 층 카드를 새 렌더러로 그릴 수 있는지(플래그는 부르는 쪽이 본다). 아니면 옛 카드. */
/** ui-action 의 `uiRev` — 서버(ui_action.rs)와 같게 edited_at 밀리초, 없거나 못 읽으면 0. */
export function uiRevOf(editedAt: string | null | undefined): number {
  if (!editedAt) return 0;
  const t = Date.parse(editedAt);
  return Number.isFinite(t) ? t : 0;
}

export function serverCardUi(m: MessageRow): { origin: 'server_choice' | 'server_grant'; ui: unknown[] } | null {
  const origin = readUiOrigin(m);
  const ui = (m as { cardUi?: unknown }).cardUi;
  if ((origin !== 'server_choice' && origin !== 'server_grant') || !Array.isArray(ui) || needsAppCard(m.meta)) return null;
  return judgeTree(ui, origin).ok ? { origin, ui } : null;
}

/** v11 — 검증을 지난 에이전트 그림의 createSurface `width`·`height`(없으면 undefined). */
function surfaceSizeOf(ui: unknown): { width?: number; height?: number } | undefined {
  const cs = Array.isArray(ui) ? (ui[0] as { createSurface?: { width?: unknown; height?: unknown } } | undefined)?.createSurface : undefined;
  const width = typeof cs?.width === 'number' ? cs.width : undefined;
  const height = typeof cs?.height === 'number' ? cs.height : undefined;
  return width === undefined && height === undefined ? undefined : { width, height };
}

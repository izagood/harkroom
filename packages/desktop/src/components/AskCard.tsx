import { useEffect, useRef, useState } from 'react';
import { ASK_TEXT_MAX_CHARS, ASK_TEXT_OPTION_ID, askClosable, askTakesText, isPermissionCardMeta, readAskMeta, readLoopStall, readStuckCard, type AskAudience, type MessageRow, type PermissionMirrorMeta } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { selectAccountNames } from '../lib/accountNames';
import { getController } from '../state/controller';
import { useLocale, useT } from '../i18n/useT';
import type { Translate } from '../i18n';
import { isMergeCard, mergePromptText } from '../lib/mergeCardText';
import { OPTION_WEEK, readApproval } from './CommandApproval';
import { approvalsOf, cardContextText, MandateLineBody, monthDayTime, readCardSource, requestTargetOf, type CardSource } from './MandateLineBody';
import { messageLinkFromMeta } from '../lib/link';
import { CardMessageLink } from './CardMessageLink';
import { LoopStallGoal, LoopStallWhy, StuckCardThread } from './LoopStallNote';
import { stallChoiceText } from '../lib/stallChoice';
import { useDecideCheck } from './useDecideCheck';
import { readDecideCard } from '../lib/cardDecide';
import { useCardWork } from './useCardWork';
import { CARD_FRAME, CARD_KIND } from './ui/cardFrame';
import { LockGlyph, QuestionGlyph } from './ui/glyphs';
import { serverCardClose } from '../lib/cardClose';
import { askHoldable } from '../lib/askHold';
import { HoldLine } from './HoldLine';
import { isSendEnter } from '../lib/enterSend';
import type { SectionId } from './settings/sections';
import { SameRequestLine, sameRequestOf } from './SameRequest';

/**
 * 선택 요청 카드 — 이 디자인 언어에서 **대화 안의 유일한 "상자"**다(상자 예산 1개).
 *
 * 지금까지 에이전트는 갈림길을 평문으로 쓰고 사람이 다시 타이핑해 답했다. 이 카드가
 * 그 왕복을 없앤다: 옵션이 고를 수 있는 형태로 렌더되고 클릭 한 번이 곧 답이다(규칙 05).
 *
 * ## 두 얼굴
 *
 * 같은 카드가 **수신자에 따라 다르게 대접받는다**(규칙 04). 나에게 온 것만 강조를 받고,
 * 에이전트끼리의 선택은 무채색으로 앉아 읽히기만 한다 — 진행을 막지만 나를 막지는 않기
 * 때문이다. 이 구별이 없으면 에이전트 셋이 도는 스레드는 상시 빨갛고, 빨강은 그 순간
 * 신호이기를 멈춘다.
 *
 * ## 모르는 형식은 그리지 않는다
 *
 * 판정은 `readAskMeta`(shared) 하나로 한다. 형식을 못 알아보면 `null` 을 돌려주고 이
 * 컴포넌트는 아무것도 그리지 않는다 — `MessageItem` 이 본문을 이미 그렸으므로 사람은
 * 평문으로 읽는다. **빈 상자는 "여기 뭔가 있다"는 거짓 신호다.**
 */
export function AskCard({ message, onOpenSettings }: { message: MessageRow; onOpenSettings?: (section?: SectionId, targetId?: string) => void }) {
  const same = sameRequestOf(message.meta);
  return same ? <SameRequestLine message={message} mirror={same} /> : <ChoiceCard message={message} {...(onOpenSettings ? { onOpenSettings } : {})} />;
}

function ChoiceCard({ message, onOpenSettings }: { message: MessageRow; onOpenSettings?: (section?: SectionId, targetId?: string) => void }) {
  const t = useT();
  // 백스톱 카드(147)는 서버가 세운다 — 머리·선택지를 서버의 한국어 고정 문구 대신 앱 언어로 그린다. 모르는 선택지는 그대로.
  const backstop = message.meta?.chainBackstop !== undefined;
  const backstopLabel = (o: { id: string }, part: '' | 'Hint' = ''): string | null =>
    backstop && (o.id === 'continue' || o.id === 'stop') ? t(`ask.chainBackstop.${o.id}${part}` as const) : null;
  // 목적 확인 멈춤 카드(`meta.loopStall`) — 선택지 id 로 사전을 찾는다. 모르는 id 면 서버 글자 그대로다.
  const stall = readLoopStall(message.meta);
  // 막힘 카드(`meta.stuckCard`) — 물음은 멈춤 카드와 같고, 서버가 닫았으면 머리가 까닭(풀림·끝남)을 말한다.
  const stuck = readStuckCard(message.meta);
  const loopStall = stall !== null || stuck !== null;
  // 회차 상한 카드의 [계속]은 회차를 0 으로 돌린다 — 그 뜻을 이름에 적는다.
  const stallLabel = (o: { id: string }): string | null => stallChoiceText(message.meta, o.id, t)?.label ?? null;
  const stallHint = (o: { id: string }): string | null => stallChoiceText(message.meta, o.id, t)?.hint ?? null;
  const myId = useActiveStore((s) => s.me?.id ?? null);
  // 이름 쪽만 구독한다 — 상태·아바타 이벤트에 행마다 다시 그려지지 않도록(`lib/accountNames`).
  const accounts = useActiveStore(selectAccountNames);
  const locale = useLocale();
  const ask = readAskMeta(message.meta);
  // 카드를 닫은 사람 글(A′). 같은 채널 목록에서 찾는다 — 못 찾으면 인용 줄만 빠진다.
  // **같은 스레드의 지워지지 않은 글만** 인용한다: id 가 다른 스레드를 가리키거나 그 글이
  // 지워졌으면 인용 줄을 그리지 않는다(#1259 security 2b 확인 항목).
  const replyId = ask?.closedReason === 'replied' ? ask.replyMessageId ?? null : null;
  const replyBody = useActiveStore((s) => {
    if (!replyId) return null;
    const hit = s.messages[message.channelId]?.find((m) => m.id === replyId);
    if (!hit || hit.deletedAt) return null;
    const root = message.threadRootId ?? message.id;
    return (hit.threadRootId ?? hit.id) === root ? hit.body : null;
  });
  const [pickAnyway, setPickAnyway] = useState(false);
  // 보류를 보내는 동안 선택지도 같이 막는다(s406).
  const [holding, setHolding] = useState(false);
  const meIsHuman = useActiveStore((s) => s.me?.kind === 'human');
  // 거울이면 보는 사람 권한으로 원본을 읽는다 — 못 보면 null(서버가 403). 결정권 판정과 중립 거울의 내용에 쓴다.
  const rawMirrorRootId = (message.meta?.permissionMirror as PermissionMirrorMeta | undefined)?.rootId ?? null;
  // uuid 꼴이 아닌 값은 묻지 않는다(`messageLinkFromMeta` 가 링크를 그리지 않는 것과 같다).
  const mirrorRootId = messageLinkFromMeta(rawMirrorRootId) ? rawMirrorRootId : null;
  const mirrorRoot = useReadableRoot(mirrorRootId, message);
  const mirrorTarget = mirrorRoot ? requestTargetOf(mirrorRoot) : null;
  // P3 ②: 이 사람이 정할 수 있는지 **요청 채널**로 묻는다(`MandateLineBody` 와 같다).
  const reqMeta = message.meta?.permissionRequest as { agentId?: unknown; channelId?: unknown; requestId?: unknown; status?: unknown } | undefined;
  const reqOpen = !!ask && ask.answeredWith == null && ask.closedAt == null && serverCardClose(ask, reqMeta) == null && (typeof reqMeta?.status !== 'string' || reqMeta.status === 'pending');
  const { state: decideState, check: decide } = useDecideCheck(
    mirrorRootId ? mirrorTarget?.agentId ?? null : typeof reqMeta?.agentId === 'string' ? reqMeta.agentId : null,
    mirrorRootId ? mirrorTarget?.channelId ?? null : typeof reqMeta?.channelId === 'string' ? reqMeta.channelId : message.channelId,
    !reqOpen ? null : mirrorRootId ? mirrorTarget?.requestId ?? null : typeof reqMeta?.requestId === 'string' ? reqMeta.requestId : null,
    (mirrorRootId ? mirrorRoot : message)?.meta,
  );
  // 일에 더하는 원본 카드 — 거울에는 `permissionRequest` 가 없어 묻지 않는다.
  const workReq = message.meta?.permissionRequest as { requestId?: unknown } | undefined;
  const forWork = !!ask?.options.some((o) => o.id === 'approve_work');
  const askWork = forWork && !!workReq && !mirrorRootId;
  /** 방금 이 화면에서 뺀 시각 — 카드가 새로 오기 전에도 머리가 「뺐다」로 바뀐다. */
  const [workRevokedHere, setWorkRevokedHere] = useState<string | null>(null);
  const cardWork = useCardWork(askWork && typeof reqMeta?.agentId === 'string' ? reqMeta.agentId : null, askWork && typeof workReq?.requestId === 'string' ? workReq.requestId : null, message.meta);
  if (!ask) return null;
  // W4: 위임장 줄 카드(또는 권한 카드 거울)는 선택지 목록 대신 줄 상자와 버튼을 그린다.
  const lined = revealNeutralMirror(readCardSource(message.meta), mirrorRoot);
  const neutralRevealed = !!mirrorRoot && !!(message.meta?.permissionMirror as PermissionMirrorMeta | undefined)?.neutral && !!lined && !lined.mirror?.neutral;
  const decidedVia = (message.meta?.permissionRequest as { decidedVia?: { kind?: unknown; messageId?: unknown } } | undefined)?.decidedVia;
  const chatVia = decidedVia?.kind === 'chat' ? { messageId: typeof decidedVia.messageId === 'string' ? decidedVia.messageId : null }
    : ask.answeredVia === 'chat' ? { messageId: null } : null;
  const chatViaHref = messageLinkFromMeta(chatVia?.messageId);

  // r3: 줄 있는 권한 카드의 머리는 서버의 `ask.prompt`(한국어 고정) 대신 i18n 키로 그린다 — CI 거절 카드(줄 더하기 아님)는 그대로.
  const ciOnce = (lined?.mirror?.once ?? (lined?.request?.once as { reason?: unknown } | undefined))?.reason === 'ci_not_green';
  const lineHeadOwnerId = typeof lined?.request?.ownerAccountId === 'string' ? lined.request.ownerAccountId : lined?.mandate?.ownerId ?? null;
  const iAmOwner = !!lineHeadOwnerId && lineHeadOwnerId === myId;
  const range = iAmOwner ? null : readDecideCard(decide);
  /** 서버 값으로 허락할 것이 남았나. [거절]만 할 수 있으면 「정할 수 있다」고 하지 않는다. */
  const rangeAllows = !!range && approvalsOf(lined, ask.options.map((o) => o.id)).some((id) => range.options.includes(id));
  const asking = !iAmOwner && reqOpen && (decideState === 'loading' || decideState === 'failed');
  const lineHead = lined?.line && !ciOnce
    ? (() => {
      // 단추가 셋인 명령 카드는 위임장에 줄을 더하지 않는다.
      if (readApproval(lined)) return t(rangeAllows ? 'mandateCard.headNewCanDecide' : 'speech.ask.permission');
      // r5(designer s1): 소유자 이름을 모르면 「· {owner} 차례」 꼬리 없이(모바일과 같다).
      // designer 시안 v2 ②: 서버 값이 있으면 보는 사람마다 — 정할 수 있으면 「· 네가 정할 수 있다」, 없으면 꼬리 없음.
      // 받기 전·옛 서버는 전처럼 「· {owner} 차례」(소유자면 버튼이 이미 서 있다).
      // 여기서 허락할 길이 하나도 없으면(더할 수 없고 [이번 한 번]도 없음) 누구 차례라고도, 네가 정할 수 있다고도 하지 않는다.
      if (forWork && !lined.line?.limits.approve_once && cardWork.work?.canAdd !== true) return t('mandateCard.headNew');
      // 묻는 중이거나 못 받았으면 누구 차례라고도, 네가 정할 수 있다고도 하지 않는다.
      if (asking) return t(lined.mandate ? 'mandateCard.headNoOwner' : 'mandateCard.headNew');
      if (decide) {
        const mine = iAmOwner || (range ? rangeAllows : decide.viewerCanDecide);
        if (lined.mandate) return mine ? t('mandateCard.headCanDecide') : t('mandateCard.headNoOwner');
        return mine ? t('mandateCard.headNewCanDecide') : t('mandateCard.headNew');
      }
      const owner = lineHeadOwnerId ? accounts[lineHeadOwnerId]?.handle ?? null : null;
      if (lined.mandate) return owner ? t('mandateCard.head', { owner }) : t('mandateCard.headNoOwner');
      return owner ? t('mandateCard.headNewOwner', { owner }) : t('mandateCard.headNew');
    })()
    : null;

  const answered = ask.answeredWith != null;
  /**
   * **답하지 않기로 했다**(2026-09-09). 고른 것이 없는 끝이다 — 답과 갈라 두는 이유는
   * 화면이 말할 것이 다르기 때문이다: 하나는 "이것으로 정해졌다", 다른 하나는 "이 물음은
   * 답 없이 닫혔다". 카드는 **지워지지 않는다** — 무엇을 물었는지는 기록이다.
   */
  /**
   * **닫힘은 서버 칸으로만 읽는다**(s216 N14g). 권한 요청 시한은 서버 sweep 이 1분마다 닫는다(`closedReason: 'expired'`) —
   * 클라이언트 시계로 먼저 닫지 않는다. 선택 카드 사본이 열려 있어도 권한 요청 사본이 끝났으면(`expired`·`superseded`) 그것을 따른다.
   */
  const serverClose = answered ? null : serverCardClose(ask, message.meta?.permissionRequest);
  const closed = ask.closedAt != null || serverClose != null;
  const closedReason = serverClose ?? ask.closedReason;
  const expired = !answered && closed && closedReason === 'expired';
  /**
   * **글로 답했다**(A′, 2026-10-09). 사람이 카드를 누르지 않고 같은 스레드에 글을 써서 서버가
   * 닫은 카드다. 차례는 이미 물어본 쪽으로 넘어갔으므로 강조는 거두되, 고를 길은 남긴다
   * (「그래도 고르기」 — 서버는 이 사유로 닫힌 카드의 늦은 답을 받는다).
   */
  const replied = !answered && closed && closedReason === 'replied';
  /** 물어본 쪽이 새 카드로 대신했다(`supersedes`). 한 줄로 접힌다 — 고를 것은 새 카드에 있다. */
  const superseded = !answered && closed && closedReason === 'superseded';
  const forMe = isForMe(ask.to, myId);
  /**
   * 누를 수 있는가. **답이 이미 있으면 아무도 못 누른다** — 기록은 남되 다시 고를 수는
   * 없다. 나에게 온 것이 아니면 읽히되 누를 수 없다(옵션에 `disabled` 가 붙는다).
   * 닫힌 물음도 같다 — 그만두기로 한 것을 되돌리는 것은 새 물음이다.
   */
  /** 막힘 카드는 받는 사람만 답한다 — 다른 사람에게는 선택지를 그리지 않는다. */
  const notMine = stuck !== null && !forMe && !answered;
  const canChoose = !answered && !closed && forMe && !holding;
  /** 사람이 「지금은 안 고름(보류)」으로 닫았다(s406). `replied` 처럼 늦게 골라도 서버가 받는다. */
  const held = !answered && closed && closedReason === 'held';
  // 늦게 고르기 — 펼친 뒤에만 누를 수 있다. 강조(내 차례)는 주지 않는다: 차례는 이미 넘어갔다.
  const canPickLate = (replied || held) && forMe && pickAnyway;
  // 보류 줄은 사람 앞 보통 카드에만 선다(서버 `may_hold`) — 그 밖의 카드(특정 계정 앞·멈춤 카드)는 옛 「답하지 않기」가 남는다.
  const canHold = !answered && !closed && forMe && meIsHuman && askHoldable(message, ask.to);

  const chosen = answered ? ask.options.find((o) => o.id === ask.answeredWith) : undefined;
  // 선택지 대신 이 카드에 직접 쓴 답. 평문이다 — 마크다운·멘션으로 해석하지 않는다.
  const written = answered && ask.answeredWith === ASK_TEXT_OPTION_ID;
  const writtenText = written && typeof ask.answeredText === 'string' ? ask.answeredText : null;
  // 거울에는 글이 없다 — 글은 원본 카드에만 있고, 그 채널을 볼 수 있는 사람만 연다.
  const writtenSourceId = written && writtenText == null ? ask.mirrorOf ?? null : null;
  // 이름을 모르면 **이름 자리에 보통명사가 온다** — 그 낱말이 `common.someone` 에 있는
  // 이유이고, 조사는 번역기가 그것을 보고 고른다(`{name:이가}`).
  const answeredByName = ask.answeredBy
    ? (accounts[ask.answeredBy]?.handle ?? t('common.someone'))
    : null;
  const closedByName = ask.closedBy
    ? (accounts[ask.closedBy]?.handle ?? t('common.someone'))
    : null;

  // r5: 끝난 줄 카드의 머리는 「정해졌다 · X 골랐다」(선택지가 접혀 빈말) 대신 결과를 쓴다.
  // S2: 카드 답은 카드 선택지로만 적힌다 — 위임장을 못 세워 7일로 다시 한 카드도 「위임장 만들고 더하기」로 적힌다.
  // 원본 meta 에 줄(lineId)이 없고 7일 기한만 있으면 「7일 허락함」으로 그린다.
  // #1713 designer nit 1: 「7일」을 박지 않고 기한(`grantExpiresAt`)을 쓴다 — 지났으면 「7일 허락 끝남」.
  // 거울 meta 에는 grant 기한이 없다 — 원본을 읽었으면 원본 요청으로 같은 판정을 한다.
  const standing = lined?.line && answered
    ? standingResultOf(lined.request ?? (mirrorRoot?.meta.permissionRequest as Record<string, unknown> | undefined), ask.answeredWith ?? null)
    : null;
  const resultKey = lined?.line && answered
    ? (standing?.key ?? elsewhereResult(lineResultKey(ask.answeredWith ?? null), !!lined.mirror))
    : null;
  const standingDate = standing?.date ?? '';
  // 일에 더한 허락을 뺐으면 머리가 그것을 말한다 — 「더함」으로 남으면 허락이 살아 있는 것으로 읽힌다(모바일과 같다).
  const metaRevokedAt = (message.meta?.permissionRequest as { lineRevokedAt?: unknown } | undefined)?.lineRevokedAt;
  const workRevokedAt = ask.answeredWith === 'approve_work' ? (typeof metaRevokedAt === 'string' ? metaRevokedAt : workRevokedHere) : null;
  const resultHead = resultKey && workRevokedAt ? t('mandateCard.work.revoked', { time: monthDayTime(workRevokedAt, locale) }) : resultKey ? t(resultKey, { who: answeredByName ?? t('common.someone'), date: standingDate }) : null;

  const permission = isPermissionCardMeta(message.meta ?? {});
  // 여기서 누를 것이 없는 권한 카드는 나를 부르는 테두리를 두르지 않는다.
  const idle = permission && !!lined?.line && (asking || range?.upTo === 'none');
  const head = resultHead ?? (expired && stuck?.ended ? t(`ask.stuck.ended.${stuck.ended}` as const) : null) ?? (lineHead && !answered && !closed ? lineHead
    : permission && canChoose ? t('speech.ask.permission')
      : headline(ask.to, myId, accounts, answered, closed, t, closedReason));

  /* 폭 상한을 여기서 다시 두지 않는다 — 부모(`MessageItem` 의 본문 열)가 이미 상한을 쥐고
     있고, 여기 `max-w-prose`(65ch)를 남기면 열을 넓혀도 이 카드만 옛 폭에 남아 한 화면에
     폭이 둘 선다(`messageWidth.test.tsx`). */
  return (
    <div
      data-testid="ask-card"
      data-for-me={forMe}
      data-answered={answered}
      data-closed={closed}
      data-closed-reason={closed && !answered ? (closedReason ?? 'declined') : undefined}
      data-kind={permission ? 'permission' : 'question'}
      data-idle={canChoose && idle ? 'true' : undefined}
      className={`mt-1.5 rounded-card ${
        // 강조는 **답을 기다리는 내 차례**에만 간다. 답이 끝난 카드는 기록이므로 강조를
        // 거둔다 — 안 그러면 끝난 스레드가 계속 나를 부른다.
        canChoose ? CARD_FRAME[idle ? 'report' : permission ? 'permission' : 'question'] : 'border border-border-agent bg-surface-agent'
      }`}
    >
      <div className="flex flex-wrap items-baseline gap-x-2 px-3 pt-2">
        <span
          className={canChoose ? `${CARD_KIND} max-w-full ${idle ? 'text-fg-muted' : permission ? 'text-state-active' : 'text-state-turn'}` : 'text-meta font-semibold text-fg-agent'}
        >
          {canChoose && (permission ? <LockGlyph /> : <QuestionGlyph size={14} />)}
          {head}
        </span>
        {canChoose && (
          <span className="min-w-0 text-sub text-fg-muted">· {t(permission ? 'speech.ask.permissionHint' : 'speech.ask.pickHint')}</span>
        )}
        {answered && answeredByName && !resultHead && (
          <span className="text-meta text-fg-subtle">{t(written ? 'speech.ask.writtenBy' : 'speech.ask.answeredBy', { name: answeredByName })}</span>
        )}
        {/* designer n3 — 글로 정한 카드는 답한 사람 뒤에 「· 글로 답함」(그 글로 가는 링크). */}
        {answered && chatVia && (
          <span className="text-meta text-fg-subtle" data-testid="ask-answered-via-chat">
            {'· '}
            {chatViaHref
              ? <CardMessageLink messageId={chatVia?.messageId} className="underline decoration-dotted underline-offset-2" testId="ask-via-chat-link">{t('speech.ask.viaChat')}</CardMessageLink>
              : t('speech.ask.viaChat')}
          </span>
        )}
        {expired && !stuck && <span className="text-meta text-fg-subtle">{t('speech.ask.expiredHint')}</span>}
        {held && closedByName && <span className="text-meta text-fg-subtle" data-testid="ask-held-by">{t('cardUi.status.heldBy', { name: closedByName })}</span>}
        {!answered && closed && !replied && !held && !superseded && !expired && closedByName && (
          <span className="text-meta text-fg-subtle">{t('speech.ask.declinedBy', { name: closedByName })}</span>
        )}
        {replied && closedByName && <span className="text-meta text-fg-subtle">{closedByName}</span>}
      </div>
      {/* V7 — 멈춘 까닭 한 줄. 고르기 전에 읽히게 물음 위에 둔다. 회차 상한 카드는 머리가 이미 까닭이라 싣지 않는다. */}
      {!superseded && <LoopStallWhy message={message} className="mx-3 mt-1" />}
      {ask.prompt && !superseded && !lineHead && <p className="px-3 pt-1 text-body text-fg-muted">{backstop ? t('ask.chainBackstop.prompt') : loopStall ? t('ask.loopStall.prompt') : message.meta?.deviceWaitCard !== undefined ? t('deviceWait.card.prompt') : isMergeCard(message.meta) ? mergePromptText(ask.prompt, t) : ask.prompt}</p>}
      <LoopStallGoal message={message} className="px-3 pt-0.5" />
      <StuckCardThread message={message} className="px-3 pt-0.5" />
      {replied && replyBody && (
        <p
          data-testid="ask-reply-quote"
          className="mx-3 mt-1.5 truncate border-l-2 border-border pl-2 text-meta text-fg-muted"
        >
          {quoteLine(replyBody)}
        </p>
      )}

      {lined && (
        <MandateLineBody message={message} src={lined} canChoose={canChoose} optionIds={ask.options.map((o) => o.id)}
          answeredWith={ask.answeredWith ?? null} closedReason={closed && !answered ? (closedReason ?? 'declined') : null}
          supersededBy={ask.supersededBy ?? null} onOpenSettings={onOpenSettings} headSaysResult={resultHead != null} onWorkRevoked={setWorkRevokedHere}
          mirrorRoot={mirrorRoot} decideTarget={mirrorTarget} cardWork={askWork ? cardWork : null} {...(neutralRevealed && mirrorRoot ? { contextText: cardContextText(mirrorRoot, t) } : {})} />
      )}
      {!lined && (replied || held) && !pickAnyway && forMe && (
        <div className="px-2 pb-2 pt-1">
          <button
            type="button"
            data-testid="ask-pick-anyway"
            className="rounded-sm px-1 py-0.5 text-meta text-fg-muted underline decoration-dotted
                       underline-offset-2 hover:bg-surface-hover hover:text-fg"
            onClick={() => setPickAnyway(true)}
          >
            {t('speech.ask.pickAnyway', { n: ask.options.length })}
          </button>
        </div>
      )}
      {!lined && <div className={`flex flex-col gap-1 ${(closed && !canPickLate) || notMine ? 'px-2 pb-1' : 'p-2'}`}>
        {writtenText != null && (
          <p data-testid="ask-written-answer" className="whitespace-pre-wrap break-words rounded-row border border-border-agent px-2.5 py-1.5 text-body text-fg-agent">
            {writtenText}
          </p>
        )}
        {writtenSourceId && (
          <CardMessageLink messageId={writtenSourceId} testId="ask-written-source" className="px-1 text-meta text-fg-muted underline decoration-dotted underline-offset-2">
            {t('speech.ask.writtenSource')}
          </CardMessageLink>
        )}
        {ask.options.map((o) => {
          const isChosen = chosen?.id === o.id;
          // 답이 끝나면 고른 것만 남긴다 — 안 고른 선택지를 계속 보여 주면 무엇으로
          // 정해졌는지가 흐려진다. 기록은 남되 목록은 접힌다.
          if (answered && !isChosen) return null;
          // 닫힌 물음은 **선택지를 접는다** — 고른 것이 없으므로 남길 것이 없고, 남겨 두면
          // 아직 고를 수 있는 것처럼 보인다(누를 수는 없으니 더 나쁘다: 눌러 보고 안다).
          // 글로 답한 카드는 「그래도 고르기」를 펼쳤을 때만 다시 보인다.
          if ((closed && !canPickLate) || notMine) return null;
          return (
            <button
              key={o.id}
              type="button"
              disabled={!canChoose && !canPickLate}
              data-testid={`ask-option-${o.id}`}
              // 옵션은 **본문 크기**로 그린다 — 읽고 골라야 하는 글이지 라벨이 아니다.
              className={`rounded-row border px-2.5 py-1.5 text-left text-body ${
                canChoose || canPickLate
                  ? 'border-border bg-surface-raised hover:border-state-turn hover:bg-surface-hover'
                  : 'border-border-agent bg-transparent'
              }`}
              onClick={() => { void getController().answerAsk(message.id, o.id, message.channelId); }}
            >
              <span className={`font-medium ${canChoose || canPickLate ? 'text-fg' : 'text-fg-agent'}`}>{backstopLabel(o) ?? stallLabel(o) ?? o.label}</span>
              {(o.hint || stallHint(o)) && <span className="ml-2 text-meta text-fg-subtle">{backstopLabel(o, 'Hint') ?? stallHint(o) ?? o.hint}</span>}
            </button>
          );
        })}
        {(canChoose || canPickLate) && askTakesText(message.meta) && <AskWriteAnswer messageId={message.id} channelId={message.channelId} />}
      </div>}
      {/*
        **답하지 않는 길**(2026-09-09). 이것이 없으면 그 작업을 그만두기로 한 사람에게 남는
        수단이 **물음을 지우는 것**뿐이었고, 지우면 무엇을 물었는지까지 사라졌다. 턴을
        중단해도 이 물음은 그대로여서 대기 줄이 물어본 턴보다 오래 살았다.

        **선택지와 같은 무게로 그리지 않는다** — 이것은 여섯째 선택지가 아니라 이 물음을
        끝내는 다른 종류의 행동이다. 그래서 카드 바닥에 한 줄로, 밑줄만 두고 앉는다.
      */}
      {canHold && !lined && (
        <HoldLine messageId={message.id} channelId={message.channelId} onBusy={setHolding} className="mt-1 px-3 pb-2 pt-1.5" />
      )}
      {canChoose && !canHold && !lined && askClosable(message.meta) && (
        <div className="px-2 pb-2">
          <button
            type="button"
            data-testid="ask-decline"
            className="rounded-sm px-1 py-0.5 text-meta text-fg-subtle underline decoration-dotted
                       underline-offset-2 hover:bg-surface-hover hover:text-fg-muted"
            onClick={() => { void getController().closeAsk(message.id, message.channelId); }}
          >
            {t('speech.ask.decline')}
          </button>
        </div>
      )}
    </div>
  );
}

/**
 * **선택지에 없는 답을 이 카드에 직접 쓴다.** 스레드 글과 달리 이 카드 하나의 답이라 같은 스레드의 다른 카드를 닫지 않는다.
 * 보내지 못하면 쓴 글을 지우지 않는다 — 다시 쳐야 하는 것이 답을 포기하게 만든다.
 */
function AskWriteAnswer({ messageId, channelId }: { messageId: string; channelId: string }) {
  const t = useT();
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  const trimmed = text.trim();
  const over = trimmed.length > ASK_TEXT_MAX_CHARS;
  const canSend = trimmed !== '' && !over && !busy;
  const send = async () => {
    if (!canSend) return;
    setBusy(true);
    setFailed(false);
    const err = await getController().answerAskText(messageId, trimmed, channelId);
    setBusy(false);
    // 이미 답한 카드(409)는 컨트롤러가 다시 받아 맞춘다 — 카드가 답한 모습으로 바뀌니 실패로 말하지 않는다.
    if (err && err.status !== 409) setFailed(true);
  };
  return (
    <div className="mt-0.5">
      <div className="flex items-end gap-1">
        <textarea
          ref={area}
          rows={1}
          value={text}
          data-testid="ask-write-input"
          aria-label={t('speech.ask.writePlaceholder')}
          placeholder={t('speech.ask.writePlaceholder')}
          className="max-h-40 min-w-0 flex-1 resize-none rounded-row border border-border bg-surface-raised px-2.5 py-1.5 text-body text-fg
                     placeholder:text-fg-subtle focus:border-state-turn focus:outline-none"
          onChange={(e) => {
            setText(e.target.value);
            setFailed(false);
            e.target.style.height = 'auto';
            e.target.style.height = `${e.target.scrollHeight + 2}px`;
          }}
          onKeyDown={(e) => {
            // 한글 조합을 끝내는 Enter 는 보내기가 아니다(`isSendEnter` — 카드 답 칸과 같은 규칙).
            if (!isSendEnter({ key: e.key, shiftKey: e.shiftKey, isComposing: e.nativeEvent.isComposing, keyCode: e.keyCode })) return;
            e.preventDefault();
            void send();
          }}
        />
        <button
          type="button"
          data-testid="ask-write-send"
          disabled={!canSend}
          className={`shrink-0 rounded-row border px-2.5 py-1.5 text-body font-medium ${
            canSend ? 'border-border bg-surface-raised text-fg hover:border-state-turn hover:bg-surface-hover' : 'border-border-agent bg-transparent text-fg-subtle'
          }`}
          onClick={() => { void send(); }}
        >
          {t('speech.ask.writeSend')}
        </button>
      </div>
      {trimmed.length > ASK_TEXT_MAX_CHARS - 200 && (
        <p data-testid="ask-write-count" className={`mt-0.5 text-meta ${over ? 'text-danger' : 'text-fg-subtle'}`}>{trimmed.length} / {ASK_TEXT_MAX_CHARS}</p>
      )}
      {failed && <p data-testid="ask-write-failed" role="alert" className="mt-0.5 text-meta text-danger">{t('speech.ask.writeFailed')}</p>}
    </div>
  );
}

/**
 * 원본을 보는 사람 권한으로 읽는다(`GET /messages/:id`, 못 보면 403 → null). 거울 행이 바뀔 때마다 다시 읽는다 — 원본이 바뀌면
 * 서버가 거울을 맞추며 `message.updated` 를 보낸다. 거울이 아니면 아무것도 묻지 않는다.
 */
function useReadableRoot(rootId: string | null, message: MessageRow): MessageRow | null {
  const [root, setRoot] = useState<{ id: string; row: MessageRow | null } | null>(null);
  useEffect(() => {
    if (!rootId) return;
    let alive = true;
    getController().api.message(rootId).then(
      (row) => { if (alive) setRoot({ id: rootId, row }); },
      () => { if (alive) setRoot({ id: rootId, row: null }); },
    );
    return () => { alive = false; };
    // 거울 행이 바뀌면(원본이 바뀌었다는 알림) 다시 읽는다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rootId, message]);
  return rootId && root?.id === rootId ? root.row : null;
}

/**
 * 중립 거울은 청중 일부가 원본 채널을 못 봐서 내용을 뺀 것이다. 이 사람이 원본을 읽었으면 원본 내용으로 다시 그린다 — 글에 실리지 않고 이 사람
 * 화면에만 그려지므로 못 보는 사람에게 새지 않는다. 버튼은 그대로 거울 글로 답한다(서버가 원본에 적고 `via: mirror` 로 남긴다).
 */
function revealNeutralMirror(src: CardSource | null, root: MessageRow | null): CardSource | null {
  if (!src?.mirror?.neutral || !root) return src;
  const from = readCardSource(root.meta);
  if (!from?.line || !from.request) return src;
  const pr = from.request as { kind?: PermissionMirrorMeta['kind']; ownerAccountId?: unknown; once?: PermissionMirrorMeta['once']; warnings?: string[]; askerAccountId?: string | null; approval?: Record<string, unknown>; place?: PermissionMirrorMeta['place']; noWeek?: string };
  return {
    line: from.line, mandate: from.mandate, request: null,
    mirror: {
      rootId: src.mirror.rootId, neutral: false,
      ...(pr.kind ? { kind: pr.kind } : {}),
      ...(typeof pr.ownerAccountId === 'string' ? { ownerAccountId: pr.ownerAccountId } : {}),
      ...(pr.once ? { once: pr.once } : {}),
      line: from.line,
      ...(pr.warnings ? { warnings: pr.warnings } : {}),
      ...(pr.askerAccountId !== undefined ? { askerAccountId: pr.askerAccountId } : {}),
      ...(pr.approval ? { approval: pr.approval } : {}),
      ...(pr.place ? { place: pr.place } : {}),
      ...(pr.noWeek ? { noWeek: pr.noWeek } : {}),
    },
  };
}

/** 「11/09」 — 두 앱이 같은 꼴(designer nit 1). 내 시간대 기준. */
function mmdd(d: Date): string {
  return Number.isNaN(d.getTime()) ? '' : `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')}`;
}

/** S2: 승인됐지만 위임장 줄 없이 7일 허락만 남은 원본 카드인가(거울은 원본 meta 가 없어 거짓). */
export function grantedWithoutLine(request: Record<string, unknown> | null | undefined): boolean {
  if (!request) return false;
  return request.status === 'granted' && request.kind !== 'command' && request.lineId == null && typeof request.grantExpiresAt === 'string';
}

function isStandingAnswer(id: string | null): boolean {
  return id === 'approve_new_mandate' || id === 'approve_mandate' || id === 'approve' || id === 'approve_work';
}

/** r5: 줄 카드에서 고른 선택지 → 결과 머리 키. 모르는 선택지면 null(옛 머리). */
export function lineResultKey(id: string | null): 'mandateCard.result.denied' | 'mandateCard.result.added' | 'mandateCard.result.once' | 'mandateCard.result.newAdded' | 'mandateCard.result.turn' | 'mandateCard.result.addedWork' | null {
  if (id === 'deny') return 'mandateCard.result.denied';
  if (id === 'approve_turn') return 'mandateCard.result.turn';
  if (id === 'approve_work') return 'mandateCard.result.addedWork';
  if (id === 'approve_new_mandate') return 'mandateCard.result.newAdded';
  if (id === 'approve_mandate' || id === 'approve') return 'mandateCard.result.added';
  if (id === 'approve_once' || id === 'approve_hour') return 'mandateCard.result.once';
  return null;
}

/**
 * 승인이 위임장 줄 없이 7일 허락으로 끝난 카드의 결과 — 원 카드·거울 머리와 묶음 접힌 줄이 같은 판정을 쓴다. 「위임장에 더함」이라 쓰면
 * 허락한 범위를 실제보다 좁게 말한다(#1713 designer nit 1: 기한으로 쓴다, 지났으면 「7일 허락 끝남」).
 */
export function standingResultOf(request: Record<string, unknown> | null | undefined, answeredWith: string | null): { key: 'mandateCard.result.standingUntil' | 'mandateCard.result.standingEnded'; date: string } | null {
  // 명령 카드의 7일은 답이 말한다 — 같은 카드의 다른 답은 1회·이번 실행이라 기한을 7일로 읽지 않는다.
  const week = answeredWith === OPTION_WEEK && request?.status === 'granted' && typeof request.grantExpiresAt === 'string';
  if (!week && (!grantedWithoutLine(request) || !isStandingAnswer(answeredWith))) return null;
  const until = new Date(String(request!.grantExpiresAt));
  return { key: until.getTime() > Date.now() ? 'mandateCard.result.standingUntil' : 'mandateCard.result.standingEnded', date: mmdd(until) };
}

/** 「이 위임장」은 보고 있는 스레드로 읽힌다 — 원 스레드가 아닌 자리에서는 어느 스레드의 위임장인지 쓴다(원 카드는 그대로). */
export function elsewhereResult(key: ReturnType<typeof lineResultKey>, elsewhere: boolean) {
  if (elsewhere && key === 'mandateCard.result.added') return 'mandateCard.result.addedElsewhere' as const;
  if (elsewhere && key === 'mandateCard.result.newAdded') return 'mandateCard.result.newAddedElsewhere' as const;
  return key;
}

/**
 * 이 물음이 나를 막는가. `'human'` 은 **사람 아무나**이므로 사람인 나에게는 내 차례다 —
 * 특정인을 지목하고 싶으면 보내는 쪽이 `account` 로 싣는다.
 */
function isForMe(to: AskAudience, myId: string | null): boolean {
  if (!myId) return false;
  return to.kind === 'human' ? true : to.accountId === myId;
}

/** 머리글은 **누가 답해야 하는지**를 말한다. 그것이 이 카드가 답하는 유일한 질문이다. */
function headline(
  to: AskAudience,
  myId: string | null,
  accounts: Record<string, { handle: string } | undefined>,
  answered: boolean,
  closed: boolean,
  t: Translate,
  closedReason?: 'declined' | 'replied' | 'superseded' | 'expired' | 'held',
): string {
  if (answered) return t('speech.ask.decided');
  if (closed && closedReason === 'replied') return t('speech.ask.replied');
  if (closed && closedReason === 'superseded') return t('speech.ask.superseded');
  if (closed && closedReason === 'expired') return t('speech.ask.expired');
  if (closed && closedReason === 'held') return `⏸ ${t('speech.ask.held')}`;
  // 답 없이 닫힌 물음. `decided` 를 쓸 수 없다 — 정해진 것이 없다.
  if (closed) return t('speech.ask.declined');
  if (isForMe(to, myId)) return t('speech.ask.pickOne');
  if (to.kind === 'account') {
    return t('speech.ask.agentPicks', {
      name: accounts[to.accountId]?.handle ?? t('speech.ask.unknownAgent'),
    });
  }
  return t('speech.ask.personPicks');
}

/**
 * 인용 한 줄 — 카드를 닫은 글의 첫 줄을 80자까지(designer 시안 6절). 멘션 토큰(`<@id>`)은
 * 화면이 이름으로 바꾸지 못하는 자리라 지운다 — 날 id 가 보이는 것보다 빠지는 편이 덜 틀리다.
 */
export function quoteLine(body: string): string {
  const first = body.replace(/<@[0-9a-f-]{36}>\s*/g, '').split('\n').find((l) => l.trim() !== '') ?? '';
  const line = first.trim();
  return line.length > 80 ? `${line.slice(0, 79)}…` : line;
}

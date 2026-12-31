import { CARD_FRAME, CARD_KIND } from './ui/cardFrame';
import { CrossGlyph, StopGlyph } from './ui/glyphs';
import { isAccountRank, isPoolRank, readFailureMeta, type MessageRow } from '@harkroom/shared';
import { accountChipOf } from '../lib/accountChip';
import { useActiveStore } from '../state/communities';
import { TerminalChip, canOpenTerminal } from './TerminalChip';
import { useT } from '../i18n/useT';
import { getController } from '../state/controller';
import { threadRowFor } from '../lib/threadModels';
import { AgentModelChip } from './AgentModelChip';
import { GateTerminalButton } from './GateTerminalButton';
import { laneCodeName, laneCodeText, modelMismatchText } from '../lib/laneCodes';
import { providerLaneRecallable } from '@harkroom/shared/providerLane';
import { GrantFailure, useAgentPause } from './GrantFailure';
import { useLocalLane } from '../lib/localLanes';
import { bodyRepeatsHarnessError, readHarnessError } from '../lib/harnessError';
import { HarnessErrorText } from './HarnessErrorText';
import type { SectionId } from './settings/sections';

/**
 * 실패 카드 — 에이전트가 **스스로 못 끝냈다**(규칙 03).
 *
 * 여덟 가지 말 중 유일하게 에이전트가 먼저 사람을 부르는 말이고, 그래서 **언제나 강조를
 * 받는다.** 수신자를 따질 필요가 없다: 실패의 수신자는 언제나 사람이다.
 *
 * 강조는 `state-stuck`(= danger 축)이다. `state-turn`(주황)과 갈라 두는 이유는 뜻이 다르기
 * 때문이다 — "네 차례다"와 "망가졌다"는 사람이 해야 할 일이 다르다.
 *
 * ## 고치는 경로가 같은 자리에
 *
 * 디자인 문서의 요구다. 실패를 알리기만 하고 다음 수를 사람이 찾아 헤매게 하면 개입 비용이
 * 올라가고, 사람은 스레드 대신 터미널로 도망간다(규칙 05).
 *
 * - **터미널** — `TerminalChip` 을 그대로 재사용한다. 소유자가 아니면 스스로 렌더하지 않는다
 * - **다시 부르기** — `retryable` 일 때만. 눌러도 안 되는 버튼은 없는 문을 그리는 것이다(규칙 06)
 *
 * 형식을 못 알아보면 아무것도 그리지 않는다 — `MessageItem` 이 본문을 이미 그렸으므로
 * 사람은 평문으로 읽는다. 빈 상자는 거짓 신호다.
 */
export function FailureCard({ message, inThread = false, onOpenSettings }: {
  message: MessageRow;
  /** 스레드 안이면 작성창의 scope 가 다르다 — 채널 작성창을 채우면 사람이 그것을 못 본다. */
  inThread?: boolean;
  /** API 키 연결 실패의 [에이전트 설정 열기]. 없는 자리(미리보기 등)면 버튼을 그리지 않는다. */
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}) {
  const t = useT();
  const author = useActiveStore((s) => s.accounts[message.authorId]);
  const me = useActiveStore((s) => s.me);
  const setDraft = useActiveStore((s) => s.setDraft);
  const failure = readFailureMeta(message.meta);
  const rootId = message.threadRootId ?? message.id;
  // 이 스레드에 그 에이전트의 모델 지정이 살아 있나(079). 있으면 실패 원인일 수 있다 — 하네스가
  // 그 모델을 거절했으면 러너가 재시도하지 않고 여기로 온다(결정 6).
  const modelRow = useActiveStore((s) => threadRowFor(s.threadAgentModels[rootId], message.authorId));
  // 훅은 아래 `return null` 보다 먼저다 — 이 맥에서 API 키로 도는 에이전트인가(n17).
  const localLane = useLocalLane(message.authorId);
  // 키 허락이 멈춰 못 띄운 턴 — 서버가 지금 상태를 답할 때만 그 카드로 바꾼다. 옛 서버·읽기 실패면 아래 지금 카드 그대로다.
  const pause = useAgentPause(message, failure);
  if (!failure) return null;
  /*
    **표지로 가른다**(designer 검토 1). 러너가 스레드 지정 모델 거절을 알릴 때 `code` 를 싣는다 —
    한도·정지 같은 다른 실패에 되돌리기를 띄우면 멀쩡한 지정을 풀게 된다. 문구(`what`)로 가르면
    문구를 다듬는 순간 조용히 안 맞는다.
  */
  const modelRejected = failure.code === 'thread_model_rejected';
  /*
    **계정 관문은 실패가 아니라 내 차례다**(designer #1053 F1). 서버(#1039)가 🙋 로 읽는 상태라 카드도 선택
    카드(AskCard)의 내 차례 모양을 쓴다 — 빨간 "끝내지 못했다"는 고장으로 읽힌다(10-01 오독). 이유 줄도
    러너의 what·reason 대신 계정 이름을 말하는 한 줄로 대신한다(F2).
  */
  const gate = failure.code === 'account_gate';
  /*
    **폴더 신뢰**: 턴 시작 때 「이 폴더를 신뢰할지」 창이 사람을 기다린다. 관문과 같은 내 차례 카드지만 여는 곳은
    계정 터미널이 아니라 **이 턴의 터미널**이다 — 그래서 계정 칩·계정 터미널·[다시 부르기]가 없다(designer v1).
  */
  const folderTrust = failure.code === 'folder_trust';
  /* **늦은 시작**: 물음이 보이지 않는 알림일 뿐이다 — 회색 조용한 카드, [터미널 보기] 하나(designer v1 안 A). */
  const slowStart = failure.code === 'slow_start';
  /* **사람이 멈췄다**: 고장이 아니다 — 회색 조용한 카드에 「멈춤」과 [다시 부르기]만 둔다. 까닭은 바로 위 본문이 말한다. */
  const stopped = failure.code === 'canceled';
  const quietCard = slowStart || stopped;
  /*
    **풀렸다**(designer v1 안 2): 작성자 에이전트가 그 글에 ✅ 를 달았으면 관문 셋은 한 줄로 접고 버튼을 다 숨긴다.
    사람의 ✅ 는 풀림의 증거가 아니다 — 작성자만 본다.
  */
  const resolvedKey = gate ? 'gate.resolved.account' as const
    : folderTrust ? 'gate.resolved.folderTrust' as const
    : slowStart ? 'gate.resolved.slowStart' as const : null;
  if (resolvedKey && message.reactions?.some((r) => r.emoji === '✅' && r.accountIds.includes(message.authorId))) {
    return (
      <div data-testid="failure-card" data-resolved="true" className="mt-1.5 rounded-card border border-border bg-surface-raised">
        <p data-testid="gate-resolved-line" className="px-3 py-1.5 text-meta font-semibold text-state-done">✓ {t(resolvedKey)}</p>
      </div>
    );
  }
  if (pause) {
    return (
      <GrantFailure
        message={message}
        pause={pause}
        code={laneCodeName(failure.laneCode ?? failure.code)}
        onOpenSettings={onOpenSettings}
        onRetry={author ? () => setDraft(inThread ? `thread:${rootId}` : message.channelId, t('speech.failure.retryDraft', { handle: author.handle })) : undefined}
      />
    );
  }
  /* 내 차례 모양(주황)은 관문 둘이 같이 쓴다. */
  const turnCard = gate || folderTrust;
  /*
    관문이 선 계정은 **순번**으로만 온다(칩 ②) — 글은 턴 줄 칩과 같은 `accountChipOf` 로 만든다(「풀 2 · 계정 1」).
    순번이 없으면(옛 러너·기본 로그인) 계정 없이 말하는 줄로 물러선다. 옛 카드의 이름표는 169 가 지웠다.
  */
  const gateAccountRank = isAccountRank(failure.claudeAccountRank) ? failure.claudeAccountRank : null;
  const gatePoolRank = isPoolRank(failure.claudePoolRank) ? failure.claudePoolRank : undefined;
  const gateChip = gate && gateAccountRank !== null ? accountChipOf(t, gatePoolRank ?? null, gateAccountRank) : null;
  /*
    **API 키 연결 실패**(designer v3 ④). 턴이 아예 안 떴다 — 러너의 what·reason 대신 까닭 코드를 표(`laneCodes`)로
    사람 말로 바꾸고, 계정 로그인으로 넘어가지 않는다는 것을 같은 줄에 둔다. 고칠 곳은 이 맥의 에이전트 설정이다.
  */
  const lane = failure.code === 'provider_lane';
  /*
    **고칠 설정이 없는 lane 실패**(designer #1584): 그 멘션의 임대가 없거나 요청이 너무 오래됐다. 할 일은 다시 부르는 것뿐이라
    [에이전트 설정 열기]를 감추고 [다시 부르기]를 주 버튼으로 세운다 — 설정을 열게 두면 사람은 고칠 것 없는 칸을 뒤진다.
  */
  const recallable = lane && providerLaneRecallable(failure.laneCode);
  /*
    **API 키로 도는 에이전트의 그 밖의 실패**(designer n17) — 키는 받았는데 그 턴이 API 오류 등으로 끝났다. 가장 흔한 원인이 API 주소라
    그 연결을 가리키는 한 줄과 [에이전트 설정 열기]를 붙인다. 이 맥 설정만 안다(터미널 꺼짐과 같은 한계) — 서버 표지는 바꾸지 않는다.
  */
  const laneAgent = localLane !== null && !lane && !gate && !folderTrust && !quietCard;
  /* AI 서비스의 영어 오류 원문이 까닭으로 온 실패 — 사람 말로 바꾸고 원문은 접는다. */
  const harnessError = readHarnessError(failure.reason);
  const scope = inThread ? `thread:${rootId}` : message.channelId;

  /* 폭 상한을 여기서 다시 두지 않는다 — 부모(`MessageItem` 의 본문 열)가 이미 상한을 쥐고
     있고, 여기 `max-w-prose`(65ch)를 남기면 열을 넓혀도 이 카드만 옛 폭에 남아 한 화면에
     폭이 둘 선다(`messageWidth.test.tsx`). */
  return (
    <div
      data-testid="failure-card"
      data-retryable={failure.retryable}
      data-gate={turnCard || undefined}
      data-code={folderTrust || quietCard ? failure.code : undefined}
      className={`mt-1.5 rounded-card ${turnCard ? CARD_FRAME.question
        : quietCard ? 'border border-border bg-surface-raised'
        : CARD_FRAME.stuck}`}
    >
      <div className="flex flex-wrap items-baseline gap-x-2 px-3 pt-2">
        <span className={`${CARD_KIND} max-w-full break-keep ${turnCard ? 'text-state-turn' : slowStart ? 'text-state-running' : stopped ? 'text-fg-muted' : 'text-danger'}`}>
          {stopped && <StopGlyph size={14} />}
          {!turnCard && !quietCard && <CrossGlyph size={14} />}
          {gate ? t('gate.card.title')
            : folderTrust ? t('gate.folderTrust.title')
            : slowStart ? t('slowStart.title')
            : stopped ? t('speech.stopped.title')
            : lane ? t('agents.lane.failTitle', { handle: author?.handle ?? '' })
            : t('speech.failure.title')}
        </span>
        {/* AI 서비스 오류면 아래 까닭이 다 말한다 — 러너의 우리말 한 줄은 영어 화면에도 그대로 서서 뺀다. */}
        {!turnCard && !quietCard && !lane && !harnessError && failure.what && <span className="text-meta text-fg-muted">{failure.what}</span>}
      </div>
      {folderTrust ? (
        <p data-testid="gate-card-line" className="px-3 pt-1 text-body text-fg-muted">{t('gate.folderTrust.line')}</p>
      ) : slowStart ? (
        <p data-testid="slow-start-line" className="px-3 pt-1 text-body text-fg-muted">{t('slowStart.line')}</p>
      ) : gate ? (
        <p data-testid="gate-card-line" className="px-3 pt-1 text-body text-fg-muted">
          {gateChip
            ? gateLine(t('gate.card.line', { account: GATE_ACCOUNT_SLOT }), gateChip.label)
            : t('gate.card.lineNoAccount')}
        </p>
      ) : lane ? (
        <p data-testid="lane-failure-line" data-lane-code={failure.laneCode ?? 'unknown'} className="px-3 pt-1 text-body text-fg-muted">
          {modelMismatchText(t, failure.modelMismatch) ?? `${laneCodeText(t, failure.laneCode)} · ${t('agents.lane.failNoFallback')}`}
        </p>
      ) : !stopped && (
        /* 이유는 **사람이 읽는 말**이다 — 스택트레이스가 아니다. 자세한 것은 터미널이 답한다. */
        harnessError
          ? <div className="px-3 pt-1 text-body text-fg-muted"><HarnessErrorText error={harnessError} retrying={bodyRepeatsHarnessError(message)} /></div>
          : failure.reason && <p className="px-3 pt-1 text-body text-fg-muted">{failure.reason}</p>
      )}
      {laneAgent && <p data-testid="lane-agent-hint" className="px-3 pt-1 text-meta text-fg-muted">{t('agents.lane.failHint')}</p>}

      <div className="flex flex-wrap items-center gap-2 p-2 pt-1.5">
        {/* API 키 연결 에이전트는 아직 터미널을 못 연다 — 눌러도 안 되는 문을 그리지 않는다. 다른 자리(참여자 메뉴·터미널 칩)는
            「꺼 두고 보이기」지만, 실패 카드는 터미널 진입점이 아니라 고칠 곳([에이전트 설정 열기])을 가리키는 자리라 숨긴다. */}
        {/* 폴더 신뢰는 이 턴의 터미널이 고칠 곳이라 주 버튼으로 세운다. 못 여는 사람은 어디서도 못 여니 「소유자가 답한다」고만 말한다. */}
        {folderTrust
          ? (canOpenTerminal(author, me)
            ? <TerminalChip account={author} message={message} variant="primary" />
            : <span data-testid="folder-trust-owner-answers" className="text-meta text-fg-muted">{t('gate.folderTrust.ownerAnswers')}</span>)
          : !lane && !stopped && <TerminalChip account={author} message={message} variant={slowStart ? 'secondary' : 'chip'} />}
        {(lane || laneAgent) && !recallable && onOpenSettings && (
          <button
            type="button"
            data-testid="lane-open-settings"
            className="rounded-row bg-accent px-2 py-0.5 text-meta font-medium text-fg-on-strong hover:bg-accent-hover"
            onClick={() => onOpenSettings('agents', `${message.authorId}#run`)}
          >
            {t('agents.lane.openSettings')}
          </button>
        )}
        {/* 코드는 맨 끝에 작게(designer v3 ④) — 문장은 사람 말, 코드는 물어볼 때 쓸 이름표. 허용 목록 밖은 unknown 으로 접힌다. */}
        {lane && <span data-testid="lane-failure-code" className="ml-auto font-mono text-meta text-fg-subtle">{laneCodeName(failure.laneCode)}</span>}
        {/*
          **계정 관문**(2026-10-02, 관문 대응 PR-4): 턴 시작 때 그 계정의 설정 확인 화면이 사람을 기다린다.
          그 계정의 터미널을 열면 사람이 거기서 고르고, 러너가 같은 멘션을 다시 띄운다(#1047).
        */}
        {gate && gateAccountRank !== null && (
          <GateTerminalButton poolRank={gatePoolRank} accountRank={gateAccountRank} agentId={message.authorId} />
        )}
        {/*
          다시 부르기는 **작성창을 채우는 방식**으로 둔다(완료 보고의 다음 제안 칩과 같은 규약):
          누르자마자 보내면 사람이 무엇이 나갈지 보지 못한 채 러너가 또 돈다. 한 번의 확인을 남긴다.
        */}
        {/* 모델 거절이면 [다시 부르기]를 숨긴다 — 같은 모델로 또 실패한다. */}
        {failure.retryable && author && !modelRejected && !folderTrust && !slowStart && (
          <button
            data-testid="failure-retry"
            className={recallable
              ? 'rounded-row bg-accent px-2 py-0.5 text-meta font-medium text-fg-on-strong hover:bg-accent-hover'
              : `rounded-row border border-border bg-surface-raised px-2 py-0.5 text-meta
                       font-medium text-fg hover:bg-surface-hover`}
            onClick={() => setDraft(
              // 작성창의 scope 는 채널이면 채널 id, 스레드면 `thread:<rootId>` 다
              // (`ChannelPane`·`ThreadPanel` 의 `scopeKey`). 여기서 다른 식을 쓰면 채운 초안이
              // 아무 작성창에도 안 나타난다.
              inThread ? `thread:${message.threadRootId ?? message.id}` : message.channelId,
              // **초안이지 화면 문구가 아니다** — 사람이 보내기 전에 읽고 고칠 글이라
              // 사전에서도 부탁의 말투를 진다.
              t('speech.failure.retryDraft', { handle: author.handle }),
            )}
          >
            {t('speech.failure.callAgain')}
          </button>
        )}
        {/*
          **기본으로 되돌리고 다시 부르기**(결정 6 · designer 구체화). 버튼 하나로 묶는다 — 되돌리기만
          두면 사람은 다시 부르는 것을 잊고, 다시 부르기만 두면 같은 모델로 또 실패한다. 다시 부르기는
          위 버튼과 같은 규약이다: 보내지 않고 작성창만 채운다.
        */}
        {modelRejected && author && (
          <button
            data-testid="failure-reset-model"
            className="rounded-row bg-accent px-2 py-0.5 text-meta font-medium text-fg-on-strong hover:bg-accent-hover"
            onClick={() => {
              void getController().setThreadAgentModel(message.channelId, rootId, message.authorId, null, null)
                .then(() => setDraft(scope, t('speech.failure.retryDraft', { handle: author.handle })))
                .catch(() => { /* 실패하면 칩이 옛 값을 그대로 보여 준다 — 사람이 칩에서 다시 고친다 */ });
            }}
          >
            {t('failure.resetModelAndRetry')}
          </button>
        )}
        {/* 모델이 연결과 안 맞거나 아직 고르지 않았다 — 막힌 그 연결을 골라 둔 채 고르개를 연다. 고르면 작성창만 채운다. */}
        {lane && failure.modelMismatch && author && (
          <AgentModelChip
            agentId={message.authorId}
            handle={author.handle}
            value={null}
            mode="thread"
            thread={{ channelId: message.channelId, rootId }}
            connectionId={failure.credentialId ?? null}
            trigger={t('threadModel.pickModel')}
            onApply={(v) => (v.credentialId
              ? getController().setThreadAgentModel(message.channelId, rootId, message.authorId, v.model, v.effort, null, v.credentialId)
              : getController().setThreadAgentModel(message.channelId, rootId, message.authorId, v.model, v.effort, v.harness))
              .then(() => setDraft(scope, t('speech.failure.retryDraft', { handle: author.handle })))}
            onReset={() => getController().setThreadAgentModel(message.channelId, rootId, message.authorId, null, null)}
          />
        )}
        {/* 다른 모델로 바꾸는 길 — 스레드 머리의 칩과 같은 고르개다. */}
        {modelRejected && author && (
          <AgentModelChip
            agentId={message.authorId}
            handle={author.handle}
            value={modelRow}
            mode="thread"
            trigger={t('threadModel.pickModel')}
            onApply={(v) => getController().setThreadAgentModel(message.channelId, rootId, message.authorId, v.model, v.effort)
              .then(() => setDraft(scope, t('speech.failure.retryDraft', { handle: author.handle })))}
            onReset={() => getController().setThreadAgentModel(message.channelId, rootId, message.authorId, null, null)}
          />
        )}
      </div>
    </div>
  );
}

/** 번역문 안의 계정 자리. 번역기가 넣은 이 표식을 굵은 계정 이름으로 바꾼다(문장 순서는 언어마다 다르다). */
const GATE_ACCOUNT_SLOT = '\u0001';
function gateLine(text: string, account: string) {
  const [before, after] = text.split(GATE_ACCOUNT_SLOT);
  return <>{before}<strong className="font-semibold text-fg">{account}</strong>{after ?? ''}</>;
}

import { Fragment, useEffect, useState } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import {
  exchangeParticipants, laneParticipants, exchangeConclusion, exchangeLastLine, isSpeech, bandChips, bandWindow,
} from '../lib/agentExchange';
import type { Slot } from '../lib/progressGroup';
import { elapsedMs } from '../lib/progressGroup';
import { selectAccountNames, shownHandle } from '../lib/accountNames';
import { displayBody } from '../lib/mention';
import { durationLabel } from '../lib/time';
import { useMinuteTick } from '../lib/useMinuteTick';
import { MessageItem } from './MessageItem';
import { ProgressRow } from './ProgressRow';
import { LANE_HOUR_GROUP_MIN, LaneLogList, laneKindCounts } from './LaneLogList';
import type { SectionId } from './settings/sections';
import { useT, useLocale } from '../i18n/useT';
import { stampLabel, timeRangeLabels } from '../lib/day';
import { useLaneView } from '../lib/laneView';
import { useWindowKey } from '../state/windowView';

/**
 * 에이전트 둘 사이의 주고받기를 **접힌 한 줄**로 그린다(규칙 04 · 계획 Task 5).
 *
 * `forge ↔ codex · 끝냈다 타입체크 통과 · 4번 주고받음 · 마지막 4:09`
 *
 * 이것이 없으면 스레드는 정확히 우리가 피하려던 그 로그가 된다 — 에이전트 둘이 열 번
 * 주고받으면 그 열 번이 그대로 흐르고, 사람이 읽어야 할 말이 그 사이에 묻힌다.
 *
 * ## 줄은 결론을 먼저 말한다(#488 C1)
 *
 * 처방: *"접힌 줄은 결론을 담는다. 둘이 주고받아 **무엇이 정해졌는지**가 접힘의 값이다.
 * 횟수는 그 뒤에 붙는 부수적인 숫자다."* 그전 줄은 `2번 주고받음 · 마지막 오후 12:57` 이라
 * **횟수뿐**이었고, 문서는 그것을 답글 스택의 이름 나열과 같은 문제로 짚었다 — *"열어야
 * 하나"에 답하지 않는다.*
 *
 * 결론은 `exchangeConclusion` 이 이미 있는 `meta` 에서 낸다. **횟수를 지우지 않는다** —
 * 순서를 바꾼 것이고, 그래서 결론이 없는 구간에서도 횟수는 그대로 남는다.
 *
 * **펼침은 기기의 속성이다** — 로컬 상태로만 두고 서버에 동기화하지 않는다. 내가 펼쳐 본
 * 것이 남의 화면에서도 펼쳐질 이유가 없다.
 *
 * 색은 강조가 아니라 `fg-agent`·`border-agent` 다. 진행을 막지만 나를 막지는 않으므로
 * 무채색이고, 회색이 아니라 채도 낮춘 청록인 이유는 '비활성'이 아니라 **남의 일**이기 때문이다.
 */
const NO_TEAMS_FALLBACK: never[] = [];

export function AgentExchange({ messages, items, onOpenProfile, onOpenSettings, inThread = false, lane = false, runningBelow }: {
  /** 구간의 말(예약 줄 포함). 횟수·참여자·마지막 말은 이 가운데 **말**만 센다(`isSpeech`). */
  messages: MessageRow[];
  /**
   * 구간의 자리 전부 — 진행 묶음까지 원래 순서로(`groupAgentExchanges` 가 낸다). 없으면
   * `messages` 만으로 그린다(견본 화면처럼 진행이 없는 자리).
   */
  items?: Slot[];
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
  inThread?: boolean;
  /** 서버 칸 표지(`work`)로 접은 구간 — 「작업 로그 N줄」로 센다(CL-5, s350 시안 A안). */
  lane?: boolean;
  /** 목록 끝줄이 「일하는 중」을 말하는 에이전트들 — 접힌 줄의 칩에서 뺀다. */
  runningBelow?: ReadonlySet<string>;
}) {
  const t = useT();
  const locale = useLocale();
  /**
   * **강조 점프(saved·검색·링크)의 대상이 이 안에 있으면 펼친다**(2026-10-01, Saved 클릭 이동이
   * 중간에 멈춤 — 원인 3). 접힌 줄은 `MessageItem` 을 그리지 않으므로 그 말의 강조도
   * `scrollIntoView` 도 일어나지 않았다 — 점프가 아무 데도 닿지 않고 패널은 열 때 간 바닥에
   * 남았다. 에이전트 답을 담아 두는 일이 많고, 그 답은 흔히 이 접힌 구간 안에 있다.
   *
   * 고르는 값은 불리언이라 다른 강조·스토어 변화에는 다시 그려지지 않는다. 처음부터 강조된
   * 채로 마운트되면(창 밖에서 들어온 줄) 첫 렌더부터 펼친다 — 접힌 한 프레임을 건너뛴다.
   * 강조가 풀려도 **다시 접지 않는다** — 사람은 아직 그것을 읽는 중이고, 접고 펴는 것은
   * 그 뒤로 사람의 손이다.
   */
  const slots: Slot[] = items ?? messages.map((m) => ({ kind: 'message' as const, message: m }));
  // 이 창의 강조만 본다(`highlightIn`, `state/windowView` 의 `useHighlightedId`).
  const highlightKey = useWindowKey();
  const highlightIndex = useActiveStore((s) => {
    const h = s.highlightIn === highlightKey ? s.highlightedMessageId : null;
    return h === null ? -1 : slots.findIndex((it) => (it.kind === 'message' ? it.message.id === h : it.messages.some((m) => m.id === h)));
  });
  const holdsHighlight = highlightIndex >= 0;
  /** 긴 띠(> 20줄)의 가운데를 손으로 다 펼쳤나(s127 A ⑥). */
  const [showAllLines, setShowAllLines] = useState(false);
  const [open, setOpen] = useState(holdsHighlight);
  useEffect(() => { if (holdsHighlight) setOpen(true); }, [holdsHighlight]);
  /**
   * 머리 「전체」면 모든 접힌 줄을 펼친다(⑥ 시안 s350 D3). 「대화」로 돌아오면 손으로 펼친 구간도
   * 접는다 — 「대화」는 접힌 모습이라는 약속이다. 강조 점프 대상이 든 구간은 그대로 둔다.
   */
  // 「전체」 보기는 스레드의 ⋯ 메뉴에만 있다(대화 쪽 시안 11판) — 채널은 그 기억을 읽지 않는다. 읽으면 접을 손잡이 없이 다 펼쳐진다.
  const laneView = useLaneView(useActiveStore((s) => s.me?.id ?? null));
  const viewAll = inThread && laneView === 'all';
  // deps 에 holdsHighlight 를 넣지 않는다 — 강조가 풀릴 때 접히면 읽던 구간이 사라진다(위 「다시 접지 않는다」).
  // 이 효과는 스위치를 「대화」로 돌린 그 순간에만 돈다.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { if (!viewAll && !holdsHighlight) setOpen(false); }, [viewAll]);
  const accounts = useActiveStore((s) => s.accounts);
  const names = useActiveStore(selectAccountNames);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS_FALLBACK;

  /** 채널에 선 작업 글 묶음 — 스레드의 작업 로그 띠와 다른 꼴로 선다(시안 11판). */
  const channelLane = lane && !inThread;
  const speech = messages.filter(isSpeech);
  /** 칸 접힘은 **줄 수**를 센다 — 한 줄 목록의 줄(말·진행 묶음·예약)이 그대로 「N줄」이다(시안 s350 A안). */
  const laneLines = slots.length;
  /**
   * **긴 작업 로그 구간(≥ 50줄)은 띠에 기간과 종류별 수를 싣는다**(시안 s350 ④ D2) — 「214줄」만으로는
   * 밤새인지 5분인지 모른다. 참여자·마지막 말 대신 「00:10–07:40 (7시간 30분) · 위임 31 · 보고 28 · 머지 13」.
   */
  const longLane = lane && laneLines >= LANE_HOUR_GROUP_MIN;
  const laneFirst = slots[0] ? (slots[0].kind === 'message' ? slots[0].message : slots[0].messages[0]!) : null;
  const laneLast = messages[messages.length - 1]!;
  const lanePeriod = longLane && laneFirst
    ? t('speech.lane.period', {
      ...timeRangeLabels(laneFirst.createdAt, laneLast.createdAt, locale),
      // 분까지(시안 「7시간 30분」) — 초는 버린다. coarse 는 1시간 58분을 「1시간」으로 줄여 거짓에 가깝다.
      duration: durationLabel(Math.floor(Math.max(0, Date.parse(laneLast.createdAt) - Date.parse(laneFirst.createdAt)) / 60_000) * 60_000, locale),
    })
    : null;
  const laneCounts = longLane
    ? laneKindCounts(slots.map((it) => (it.kind === 'message' ? it.message : it.messages[0]!)))
    : [];
  /** 띠의 기간·종류 수 — 접혔을 때도 펼쳤을 때도 같은 글이다(펼쳐 훑는 동안 전체 규모가 머리에 남게, designer #2954 n1). */
  const laneSummary = lanePeriod !== null
    ? `${lanePeriod}${laneCounts.map((c) => ` · ${t(`speech.lane.kind.${c.kind}`)} ${c.count}`).join('')}`
    : null;
  const participants = (lane ? laneParticipants(messages) : exchangeParticipants(messages)).map((id) => shownHandle(accounts[id], t));
  // 시각도 **마지막 말**의 것이다 — 뒤에 붙은 예약 줄이 "마지막"을 끌고 가지 않게.
  const last = speech[speech.length - 1] ?? messages[messages.length - 1]!;
  const lastTime = stampLabel(last.createdAt, locale);
  const conclusion = exchangeConclusion(messages);
  const lastLine = conclusion ? null : exchangeLastLine(messages, (m) => displayBody(m, names, groups, teams));
  /**
   * 구간 안에서 **아직 도는** 진행(판정 ③). 끝난 진행은 접힌 줄에 흔적을 남기지 않는다 —
   * 펼치면 원래 자리에 보인다. 도는 것만 말하는 이유: 그것이 "지금 기다리는 중인가"에 대한
   * 답이고, 끝난 진행 줄 셋은 그 답에 보탤 것이 없다.
   */
  const running = slots.flatMap((it) => (it.kind === 'progress' && it.endedAt === null && !runningBelow?.has(it.messages[0]!.authorId) ? [it] : []));
  // 칩의 「N분」도 `ProgressRow` 와 같은 틱으로 간다. 펼친 뒤에는 진행 줄이 스스로 구독한다.
  useMinuteTick(!open && running.length > 0);

  function runningChip(first: MessageRow, handle: string): string {
    const ms = elapsedMs(first.createdAt, Date.now());
    return ms === null
      ? t('speech.exchange.running', { handle })
      : t('speech.exchange.runningFor', { handle, duration: durationLabel(ms, locale, 'coarse') });
  }

  const chips = bandChips(slots.map((it) => (it.kind === 'message' ? it.message : it.messages[0]!)));
  const chipText = [
    chips.previews > 0 ? t('speech.band.chip.preview', { count: chips.previews }) : null,
    chips.merges > 0 ? t('speech.band.chip.merge', { count: chips.merges }) : null,
    chips.cards > 0 ? t('speech.band.chip.card', { count: chips.cards }) : null,
  ].filter((x): x is string => x !== null).join(' · ');

  const renderSlots = (part: Slot[]) => (lane ? (
    <LaneLogList items={part} look={channelLane ? 'posts' : 'thread'} inThread={inThread} viewAll={viewAll} runningBelow={runningBelow} onOpenProfile={onOpenProfile} onOpenSettings={onOpenSettings} />
  ) : (
    <div className="border-l-2 border-border-agent">
      {/* 진행은 원래 자리에 **평소의 진행 줄** 그대로 선다(판정 ③) — 따로 조판하지 않는다. */}
      {part.map((it) => (it.kind === 'progress'
        ? <ProgressRow key={it.messages[0]!.id} messages={it.messages} endedAt={it.endedAt} saidBelow={runningBelow?.has(it.messages[0]!.authorId)} keepLine />
        : (
          <MessageItem
            key={it.message.id}
            message={it.message}
            inThread={inThread}
            onOpenProfile={onOpenProfile}
            onOpenSettings={onOpenSettings}
          />
        )))}
    </div>
  ));

  if (open || viewAll) {
    /**
     * 긴 띠는 앞 3줄 + 뒤 3줄과 「N줄 더 보기」만 보인다(s127 A ⑥). 링크로 연 자리면 그 줄 앞뒤 3줄도 보인다.
     * 「전체」 보기는 모두 펼친다는 약속이라 걷지 않는다. 50줄 넘는 작업 띠는 `LaneLogList` 의 시간 묶음이 맡는다.
     */
    const windows = viewAll || showAllLines || longLane ? [[0, slots.length] as [number, number]] : bandWindow(slots.length, highlightIndex >= 0 ? highlightIndex : null);
    const head = lane ? t('speech.lane.workLog', { count: laneLines }) : participants.join(' ↔ ');
    return (
      <div data-testid="agent-exchange" data-open="true" className={channelLane ? 'px-4 py-1' : undefined}>
        {!channelLane && (<>
        {/* 한 줄로 둔다(designer nit n2) — 종류가 많아 좁은 패널(480px)에서 넘치면 말줄임, 전체는 title.
            「전체」 보기에서는 접기가 머리 스위치 몫이라 이 줄은 누를 수 없는 머리말이다. */}
        <button
          data-testid="agent-exchange-toggle"
          aria-expanded
          disabled={viewAll}
          title={laneSummary !== null ? `${head} · ${laneSummary}` : head}
          className="mx-4 my-0.5 block max-w-[calc(100%-2rem)] truncate rounded-sm px-1 text-left text-meta text-fg-agent enabled:hover:bg-surface-hover"
          onClick={() => setOpen(false)}
        >
          {head}
          {laneSummary !== null && <span data-testid="lane-period" className="text-fg-muted"> · {laneSummary}</span>}
          {!viewAll && <>{' · '}{t('speech.exchange.collapse')}</>}
        </button>
        </>)}
        {/* 펼치면 **평소의 메시지 그대로** 보인다 — 접힘은 표시 단계의 일이고, 펼친 뒤에는
            다른 말과 같은 대접을 받아야 한다(별도 조판을 두면 어휘가 하나 더 늘어난다). */}
        {windows.map(([start, end], i) => (
          <Fragment key={start}>
            {i > 0 && (
              <button
                type="button"
                data-testid="band-more"
                className="mx-4 my-0.5 block rounded-sm px-1 text-left text-meta text-fg-muted hover:bg-surface-hover"
                onClick={() => setShowAllLines(true)}
              >
                {t('speech.band.more', { count: start - windows[i - 1]![1] })}
              </button>
            )}
            {renderSlots(slots.slice(start, end))}
          </Fragment>
        ))}
        {channelLane && (
          <button
            type="button"
            data-testid="agent-exchange-toggle"
            aria-expanded
            className="mt-1 rounded-sm px-1 text-sub text-link hover:underline"
            onClick={() => setOpen(false)}
          >
            {t('channel.workPosts.hide')}
          </button>
        )}
      </div>
    );
  }

  if (channelLane) {
    return (
      <div data-testid="agent-exchange" data-open="false" data-lane="work" className="px-4 py-1">
        <button
          type="button"
          data-testid="agent-exchange-toggle"
          aria-expanded={false}
          title={laneSummary ?? undefined}
          className="flex max-w-full items-center gap-2 rounded-row border border-dashed border-border-strong px-2.5 py-1 text-left text-sub text-fg-muted hover:bg-surface-hover"
          onClick={() => setOpen(true)}
        >
          <span aria-hidden="true">›</span>
          {/* 좁으면 이름이 먼저 줄어든다 — 몇 줄인지와 시각은 남는다. */}
          <span data-testid="exchange-participants" className="min-w-0 truncate">
            {participants.length > 0 ? t('channel.workPosts.show', { names: participants.join(' · ') }) : t('channel.workPosts.showSystem')}
          </span>
          <span className="shrink-0 text-meta">
            {t('speech.lane.lines', { count: laneLines })} · {t('speech.exchange.last', { time: stampLabel(laneLast.createdAt, locale) })}
          </span>
          {chipText !== '' && <span data-testid="band-chips" className="shrink-0 text-meta">· {chipText}</span>}
          {running.length > 0 && (
            <span data-testid="exchange-running" className="flex shrink-0 items-center gap-1 text-meta">
              <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-state-running" />
              {t('speech.exchange.runningMany', { count: running.length })}
            </span>
          )}
        </button>
      </div>
    );
  }

  return (
    <div data-testid="agent-exchange" data-open="false" data-lane={lane ? 'work' : undefined} className="@container px-4 py-0.5">
      {/*
        **줄 전체가 손잡이다.** 문서: *"지금은 긴 메타 줄 맨 끝의 세 글자가 유일한
        손잡이다."* 실측하면 이 `<button>` 은 처음부터 줄 전체를 감쌌으므로 클릭 자체는
        되고 있었다 — 문서가 본 증상의 원인은 **`펼치기` 라는 글자**였다. 손잡이처럼
        보이는 세 글자가 줄 끝에 있으면 사람은 그것만 손잡이라고 배우고, 눌러 보지 않은
        나머지 줄은 눌리지 않는다고 믿는다. 그래서 그 세 글자를 **지웠다** — 줄 전체가
        손잡이인데 일부만 손잡이처럼 그리면 그것이 거짓 신호다.

        `w-full` 을 주는 것이 그 대신의 처방이다: hover 배경이 줄 끝까지 차서 **어디까지
        눌리는지**를 색이 말한다. 글자로 알려 주지 않고 면으로 알려 준다.
      */}
      <button
        data-testid="agent-exchange-toggle"
        aria-expanded={false}
        className="flex w-full min-w-0 items-center gap-1.5 rounded-sm px-1 text-left text-meta
                   text-fg-agent hover:bg-surface-hover"
        onClick={() => setOpen(true)}
      >
        <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 rounded-sm bg-border-agent" />
        {lane && <span className="shrink-0 font-medium">{t('speech.lane.workLog', { count: laneLines })}</span>}
        {/* 칸 접힘은 참여자를 줄이지 않고 다 적는 대신 **이 칸이 먼저 줄어든다** — 「작업 기록 N줄」과
            시각(`shrink-0`)은 남는다(designer #2952 판정 3). */}
        {lanePeriod !== null ? (
          <span data-testid="lane-period" className="min-w-0 truncate text-fg-muted">
            · {laneSummary}
          </span>
        ) : <>
        {/* 칸 참여자는 쉼표로 잇는다 — 필드 구분자 「·」와 같으면 참여자가 어디서 끝나는지 안 갈린다(designer #2959 n1). */}
        <span data-testid="exchange-participants" className={lane ? 'min-w-0 truncate' : 'shrink-0 font-medium'}>
          {lane && '· '}{participants.join(lane ? ', ' : ' ↔ ')}
        </span>
        {conclusion ? (
          <>
            {/*
              머리말은 **결론의 종류**를 말한다 — `AskCard` 가 답한 카드에 쓰는 `정해졌다`
              와 `inboxRow` 가 보고에 쓰는 `끝냈다` 를 그대로 가져온다. 같은 사실을 세
              화면이 다른 말로 부르면 어휘가 그만큼 늘어난다.
            */}
            <span className="shrink-0 text-fg-subtle">
              · {t(conclusion.source === 'ask' ? 'speech.exchange.decided' : 'speech.exchange.finished')}
            </span>
            {/*
              결론만 `text-fg-muted` 다 — 이 줄에서 **읽으라고 있는 유일한 글자**이므로
              옆의 회색보다 한 단 진하다. 강조색은 아니다: 접힌 대화는 나를 막지 않고
              (막으면 `addressesHuman` 이 애초에 접지 않는다), 규칙 04 는 강조를 나를 막는
              것에만 쓴다.

              `truncate` 는 글자 수 상한(`EXCHANGE_CONCLUSION_MAX`) 뒤의 두 번째 겹이다 —
              좁은 스레드 패널에서 40 자도 넘치는 경우를 여기서 받는다. `min-w-0` 이
              없으면 flex 자식은 줄어들지 않아 `truncate` 가 듣지 않는다.
            */}
            <span data-testid="exchange-conclusion" className="min-w-0 truncate text-fg-muted">
              {conclusion.text}
            </span>
          </>
        ) : lastLine && (
          /*
            결론이 없으면 **마지막 말의 첫 줄**을 `handle: 첫 줄` 로 싣는다(2026-10-06, designer
            판정 ②). 예전에는 「아직 정해진 것 없음」이었는데, 에이전트가 거의 `message.post`
            로만 말해서 접힌 줄 거의 전부가 그 문구였다 — "열어야 하나"에 아무것도 답하지
            못했다. 동사 머리말을 붙이지 않는 것이 결론과의 경계다: 이름과 글만 있으면
            "정해졌다"로 읽히지 않는다. 색은 결론과 같다(이름은 subtle, 글은 muted).
          */
          <>
            {/* 좁은 작업 기록 줄에서는 조각만 남으므로 숨긴다 — 줄 수·참여자·시각이 남는다. */}
            <span className={`min-w-0 truncate text-fg-subtle ${lane ? '@max-[24rem]:hidden' : ''}`}>
              · {shownHandle(accounts[lastLine.authorId], t)}:
            </span>
            <span data-testid="exchange-last-line" className={`min-w-0 truncate text-fg-muted ${lane ? '@max-[24rem]:hidden' : ''}`}>
              {'text' in lastLine
                ? lastLine.text
                : t('speech.exchange.attachments', { count: lastLine.attachments })}
            </span>
          </>
        )}
        {/* 횟수와 시각은 **결론 뒤**다. 지우지 않는다 — 문서가 "부수적인 숫자"라고 한 것은
            없애라는 말이 아니라 앞자리를 내주라는 말이다. `ml-auto` 로 줄 끝에 붙여
            결론이 짧을 때도 두 숫자가 같은 자리에서 읽히게 한다. */}
        {/*
          **아직 도는 진행이 있을 때만** 칩 하나(판정 ③). 점은 `ProgressRow` 와 같은
          `state-running` 이다 — 같은 상태를 두 자리가 같은 색으로 말한다. 여럿이면 이름 대신
          수로 합친다: 칩이 이름을 줄줄이 늘어놓으면 참여자 줄과 겹쳐 읽힌다.
        */}
        </>}
        {chipText !== '' && (
          <span data-testid="band-chips" className="shrink-0 text-fg-muted">· {chipText}</span>
        )}
        {running.length > 0 && (
          <span data-testid="exchange-running" className="ml-auto flex shrink-0 items-center gap-1 text-fg-muted">
            <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-state-running" />
            {running.length === 1
              ? runningChip(running[0]!.messages[0]!, shownHandle(accounts[running[0]!.messages[0]!.authorId], t))
              : t('speech.exchange.runningMany', { count: running.length })}
          </span>
        )}
        {/* 횟수는 **말만** 센다 — 진행·예약 줄은 주고받은 말이 아니다(판정 ③). */}
        <span className={`${running.length > 0 ? '' : 'ml-auto '}shrink-0 text-fg-subtle`}>
          {!lane && <>· {t('speech.exchange.count', { count: speech.length })}</>}
        </span>
        {/* 시각은 `stampLabel` 이 그 언어로 낸다 — 사전은 앞의 낱말만 진다. */}
        {lanePeriod === null && <span className="shrink-0 text-fg-subtle">· {t('speech.exchange.last', { time: lastTime })}</span>}
      </button>
    </div>
  );
}

import { ASK_TEXT_OPTION_ID, parseSystemI18n,
  isAskOpen, isServerLine, mentionedIds, mentionScanText, readAskMeta, readDelegationMeta, readFailureMeta, readReportMeta, readStuckCard,
  type AskMeta, type MessageRow,
} from '@harkroom/shared';
import type { Slot } from './progressGroup';

/**
 * 에이전트 둘 사이의 주고받기를 접은 자리(규칙 04 · 계획 Task 5).
 *
 * `Slot` 을 확장하지 않고 별도 타입으로 두는 이유: 진행 접힘(`progressGroup`)과 이 접힘은
 * **묶는 근거가 다르다** — 하나는 "말의 종류"(progress)이고 하나는 "말의 수신자"(에이전트끼리)다.
 * 한 함수에 섞으면 어느 규칙이 어느 줄을 접었는지 나중에 알 수 없다.
 */
export type ExchangeSlot =
  | Slot
  | {
      kind: 'exchange';
      /**
       * 구간 안의 **말**(진행이 아닌 발화 — 예약 줄 `wake` 포함), 순서대로. 강조 찾기·키는
       * `exchangeRows` 로 진행까지 함께 본다.
       */
      messages: MessageRow[];
      /**
       * 구간을 이루는 자리 전부 — 말과 **진행 묶음**이 원래 순서로(2026-10-06). 진행은 구간을
       * 끊지 않고 이 안에 든다: 펼치면 원래 자리에 평소의 `ProgressRow` 로 선다.
       */
      items: Slot[];
      /**
       * 서버 칸 표지(`message.lane = 'work'`)로 접은 구간인가(CL-5, s350 시안 A안). 참이면 접힌 줄이
       * 「작업 로그 N줄」 문구를 쓰고, 혼잣말·한 줄짜리도 접는다 — 칸 표지는 서버가 정한 사실이라
       * 클라이언트 추측(참여자 둘 이상)이 필요 없다. 거짓이면 옛 규칙 04 접힘(표지 없는 옛 글).
       */
      lane?: boolean;
    };

/** 구간이 담은 행 전부(진행 포함) — 키·날짜·강조 점프가 이것으로 찾는다. */
export function exchangeRows(slot: Extract<ExchangeSlot, { kind: 'exchange' }>): MessageRow[] {
  return slot.items.flatMap((it) => (it.kind === 'message' ? [it.message] : it.messages));
}

/**
 * 접힌 줄이 **세는 말**인가. 진행(`progress`)과 예약 줄(`wake`)은 일하는 중이라는 상태이지
 * 누구에게 하는 말이 아니다 — 횟수·참여자·"둘 이상" 문턱·마지막 말에서 뺀다(designer 판정 ③).
 */
export function isSpeech(m: MessageRow): boolean {
  return m.kind !== 'progress' && m.kind !== 'wake';
}

/** 이 계정이 에이전트인가. 모르는 계정은 에이전트로 치지 않는다 — 접으면 안 되는 것을 접느니 안 접는다. */
type IsAgent = (accountId: string) => boolean;

/**
 * 사람이 끼지 않은 **에이전트끼리의 연속 구간**을 한 줄로 접는다.
 *
 * 규칙 04 가 화면에서 만드는 결과다: 에이전트끼리 주고받는 물음도 진행을 막지만 **나를
 * 막지는 않는다.** 접지 않으면 스레드는 정확히 우리가 피하려던 그 로그가 된다 —
 * forge ↔ codex 가 열 번 주고받으면 그 열 번이 그대로 흐른다.
 *
 * ## 접는 조건
 *
 * - 저자가 **전부 에이전트**이고
 * - 서로 **다른 에이전트가 둘 이상** 참여하고(혼잣말은 주고받기가 아니다)
 * - 구간 안에 **사람에게 온 말이 없다**
 *
 * 세는 것은 **말**뿐이다(`isSpeech`). 진행 묶음과 예약 줄(`wake`)은 구간을 끊지 않고 그 안에
 * 들되, 횟수·참여자·"둘 이상" 문턱에는 들지 않는다. 스레드의 **루트는 접지 않는다**(`rootId`).
 * 둘 다 2026-10-06 최소 수정안이다 — 그전에는 진행 줄마다 구간이 쪼개지고 루트가 첫 접힌
 * 줄 안으로 사라져, 같은 대화가 어디서 잘리는지가 진행 글의 타이밍에 달려 있었다.
 *
 * ## 접지 않는 예외 ① — 사람에게 온 말
 *
 * 구간 안에 수신자가 사람인 선택 요청(`to.kind === 'human'`)이 있으면 **접지 않는다.**
 * 그것은 에이전트끼리의 대화가 아니라 사람을 부르는 말이고, 접으면 "내 차례"가 접힌 줄
 * 뒤로 사라진다 — 규칙 04 가 지키려는 것과 정반대다.
 *
 * **실패도 같은 예외에 든다**(`FailureMeta`). 실패는 언제나 사람에게 오는 말이므로 접으면
 * 사람이 그것을 못 본다 — 에이전트가 먼저 사람을 부르는 유일한 경우다. **본문이 사람
 * 계정을 멘션한 말**도 같다 — 에이전트가 요청자를 이름으로 부른 말은 그 사람에게 온
 * 말이다. 세 판정을 `addressesHuman` 한 곳에 모아 두어 "이 말이 사람에게 오는가"라는
 * 하나의 질문으로 답하게 한다.
 *
 * ## 접지 않는 예외 ② — 사람이 부른 뒤 각 에이전트의 첫 답
 *
 * 이 예외가 없어서 실제로 답이 사라졌다(2026-09-08 실측). 사람이 한 스레드에서 에이전트
 * 넷을 부르면 넷이 각자 **사람에게** 답하는데, 그 넷이 연속이고 저자가 전부 에이전트라
 * 위 조건에 그대로 걸려 `avcs ↔ avcs-server ↔ avcshub ↔ harkroom · 12번 주고받음 · 펼치기`
 * 한 줄로 접혔다. 화면에 남은 글자가 문자 그대로 "에이전트끼리 대화했다" 였고, 정밀 검토
 * 다섯 건이 전부 그 줄 뒤에 있었다.
 *
 * 원인은 판정에 **수신자가 없었다**는 것이다. 저자만 보면 "나에게 온 답"과 "자기들끼리 한
 * 말"이 같은 값이 된다. 그래서 사람의 발화를 기준선으로 둔다:
 *
 * > **사람이 말한 뒤, 각 에이전트의 첫 발화는 접지 않는다.** 같은 에이전트의 두 번째
 * > 발화부터, 그리고 그 뒤 에이전트끼리 주고받는 말은 접는다.
 *
 * 이 규칙이 규칙 04 의 원래 의도를 그대로 적은 것이다 — **나에게 온 답은 내 것이고, 그
 * 뒤 자기들끼리 하는 말은 그들 것이다.**
 *
 * 왜 "사람이 부른 에이전트"(사람 발화의 멘션)로 좁히지 않는가: 화면은 `@channel` 과 집합
 * (`@team`)을 펼칠 수 없다 — 그 명단은 서버에만 있다. 멘션으로 재면 그 두 경로의 답이
 * 다시 조용히 접히고, 그것은 지금 고치는 결함과 같은 종류다. 대신 사람이 말한 적이
 * **없으면** 이 예외는 아예 켜지지 않는다(`turnOpen`) — 그래야 사람 없이 흐르는
 * 에이전트끼리의 로그가 예전대로 접힌다.
 *
 * 이 예외가 틀리는 방향은 **너무 많이 보여 주는 쪽**이다(사람이 "고맙다"만 써도 그 뒤 첫
 * 발화들이 펼쳐진다). 이 파일이 이미 택한 방향이 그쪽이다 — *접으면 안 되는 것을 접느니
 * 안 접는다*.
 */
export function groupAgentExchanges(
  slots: Slot[],
  isAgent: IsAgent,
  /**
   * 스레드 패널의 루트 id. **루트는 접지 않는다**(2026-10-06) — 루트가 무엇에 대한 스레드인지를
   * 말하는데, 에이전트가 연 스레드에서는 그것이 첫 접힌 줄 안으로 사라졌다. 채널 목록은 모든
   * 줄이 루트라 이 인자를 주지 않는다.
   */
  rootId?: string,
): ExchangeSlot[] {
  const out: ExchangeSlot[] = [];
  /** 모으는 구간 — 말과 진행 묶음이 섞여 원래 순서로 든다. */
  let run: Slot[] = [];

  /**
   * 사람이 이 목록에서 말한 적이 있는가. 예외 ②는 이것이 참일 때만 켜진다 — 기준선이
   * 없으면 "답"이라고 부를 대상이 없다.
   */
  let turnOpen = false;
  /** 사람이 마지막으로 말한 뒤 이미 답한 에이전트. 첫 답만 예외로 빼기 위한 장부다. */
  const answered = new Set<string>();

  /**
   * 모인 구간을 확정한다. 접을 값이 없으면 원래 자리로 되돌린다.
   *
   * `atEnd` 는 목록의 맨 끝에서 닫을 때다: 거기서 **아직 도는 진행**은 구간 밖에 둔다 —
   * 사람이 지금 보고 있는 자리이고, 접힌 줄의 칩 하나보다 평소 진행 줄이 낫다(판정 ③).
   */
  /** 지금 모으는 구간에 서버가 작업 로그 칸(`work`)으로 찍은 글이 있는가. */
  let laneRun = false;
  const flush = (atEnd = false): void => {
    if (run.length === 0) { laneRun = false; return; }
    const tail: Slot[] = [];
    if (atEnd) {
      while (run.length > 0) {
        const last = run[run.length - 1]!;
        if (last.kind !== 'progress' || last.endedAt !== null) break;
        tail.unshift(run.pop()!);
      }
    }
    const messages = run.flatMap((it) => (it.kind === 'message' ? [it.message] : []));
    // 문턱은 **말만** 센다 — 진행만 남긴 에이전트는 주고받기의 참여자가 아니다(판정 ③).
    const speech = messages.filter(isSpeech);
    const authors = new Set(speech.map((m) => m.authorId));
    // 혼잣말은 주고받기가 아니다. 말 한 줄짜리도 접을 것이 없다 —
    // 접은 줄이 원래 줄보다 길어지면 접는 뜻이 없다.
    if (laneRun && messages.some((m) => m.lane === 'work')) {
      // 칸 표지로 접는 구간 — 말 한 줄·혼잣말도 접는다(서버 판정이라 문턱이 필요 없다).
      out.push({ kind: 'exchange', messages, items: run, lane: true });
    } else if (authors.size >= 2 && speech.length >= 2) {
      out.push({ kind: 'exchange', messages, items: run });
    } else {
      out.push(...run);
    }
    out.push(...tail);
    run = [];
    laneRun = false;
  };

  for (const slot of slots) {
    /**
     * **진행 묶음은 구간을 끊지 않는다**(2026-10-06). 예전에는 끊었다 — 그래서 한 스레드의
     * 주고받기가 진행 줄이 끼는 자리마다 쪼개져 「A ↔ B」 줄이 다섯 개, 진행 줄 세 개가
     * 번갈아 섰고, 쪼개지는 자리가 누가 언제 진행을 남겼는지에 따라 달라져 "규칙이 없다"로
     * 읽혔다. 이제 구간 안에 들고, 접힌 줄은 도는 것만 칩으로 말한다.
     *
     * 진행은 **사람의 차례를 닫지 않는다**: 에이전트가 일하는 중이라는 말이고, 그 뒤에 오는
     * 결과 발화가 여전히 사람에게 온 첫 답이다. 그래서 `answered` 를 건드리지 않는다.
     */
    if (slot.kind !== 'message') { run.push(slot); continue; }
    const m = slot.message;

    // 루트 — 무엇에 대한 스레드인지 말하는 자리다. 저자가 에이전트여도 펼친다.
    // **사람이 쓴 루트는 사람의 발화다**(2026-10-13, 소유자 A) — 기준선을 연다. 전에는 이 분기가
    // 사람 분기보다 먼저라 기준선이 열리지 않아, 사람이 원글로 에이전트 둘을 부르면 두 첫 답이
    // 「에이전트끼리」로 접혔다.
    if (m.id === rootId) {
      flush();
      if (!isAgent(m.authorId)) {
        turnOpen = true;
        answered.clear();
      }
      out.push(slot);
      continue;
    }

    // 서버가 세운 알림 줄은 사람이 읽을 소식이다 — 접지 않고, 누구의 답으로도 세지 않는다.
    if (isServerLine(m)) { flush(); out.push(slot); continue; }

    /**
     * **결과는 언제나 채팅 칸에 선다**(s127 A). 미리보기·사람에게 온 카드·머지 줄·실패는 작업 칸
     * 글이어도 띠에 들지 않는다 — 띠가 그 자리에서 둘로 갈라지고 시간 순서는 그대로다.
     */
    if (m.lane != null && isAgent(m.authorId) && isResult(m)) {
      flush();
      answered.add(m.authorId);
      out.push(slot);
      continue;
    }

    /**
     * **서버 칸 표지가 있으면 그것을 따른다**(CL-5, s350 시안 A안 · 소유자 결정 2026-12-04).
     * `work` 글은 작업 로그 구간에 들고, `human` 글은 사람 칸이라 접지 않는다. 표지가 없는
     * 옛 글(`null`)만 아래 규칙 04 추측으로 간다. 사람이 쓴 글은 서버가 늘 `human` 으로 찍는다.
     */
    if (m.lane === 'work' && isAgent(m.authorId)) {
      /**
       * **표지 없는 옛 run 은 첫 표지 글에서 끊는다**(⑥ designer nit n1). 안 끊으면 옛 줄과 새 줄이
       * 한 작업 로그 묶음이 되고, 경계 줄(「위는 표지 없는 옛 글」)이 그 묶음 **앞**에 서서 옛 줄이
       * 경계 아래로 내려간다. 옛 run 은 따로 확정돼 규칙 04 문턱으로 접히거나 원래 자리에 선다.
       */
      if (!laneRun && run.some((it) => it.kind === 'message' && it.message.lane == null)) flush();
      if (readDelegationMeta(m.meta)) { turnOpen = false; answered.clear(); }
      laneRun = true;
      run.push(slot);
      continue;
    }
    if (m.lane === 'human' && isAgent(m.authorId)) {
      flush();
      answered.add(m.authorId);
      out.push(slot);
      continue;
    }

    // 사람의 발화 — 새 기준선이다. 앞의 구간을 닫고 장부를 비운다.
    if (!isAgent(m.authorId)) {
      flush();
      turnOpen = true;
      answered.clear();
      out.push(slot);
      continue;
    }

    // 예약 줄(`wake`)도 진행과 같다 — 기다린다는 상태이지 누구에게 하는 말이 아니다. 첫 답
    // 장부를 쓰지 않는다(쓰면 그 에이전트의 진짜 답이 "두 번째 발화"로 접힌다).
    if (m.kind === 'wake') { run.push(slot); continue; }

    /**
     * **위임은 사람의 차례를 닫는다**(050 · 3-2).
     *
     * 예외 ②("사람이 말한 뒤 각 에이전트의 첫 발화는 접지 않는다")가 위임에서는 반대로
     * 작동한다: 팀장이 셋에게 넘기면 그 셋의 보고가 **저마다 "사람 뒤의 첫 발화"** 라서
     * 하나도 접히지 않는다. 그러면 창구를 팀장 하나로 좁힌 뜻이 화면에서 사라진다 —
     * 소유자의 최초 진단(*"에이전트들이 모두 이야기하니까 정신없다"*)이 그대로 남는다.
     *
     * 위임 메시지 **자신**은 접지 않는다(팀장이 사람에게 하는 답이다 — "이렇게 나눴다").
     * 그 뒤부터가 팀 안의 이야기이므로 기준선을 닫는다. 다시 열리는 자리는 둘이다:
     * 사람이 말하거나(위 분기), 누군가 사람을 부르거나(`addressesHuman` — 팀장의 최종
     * 답과 팀원의 실패가 그것이다).
     *
     * **예외 ②를 지우지 않고 이 자리만 닫는 이유**: 그 예외는 위임이 아닌 스레드에서
     * 여전히 옳다(사람이 넷을 부르면 넷의 답은 전부 사람에게 온 것이다). 판정을 뒤집는
     * 것이 아니라 *"위임 뒤는 사람의 차례가 아니다"* 라는 사실 하나를 더하는 것이다.
     */
    const delegation = readDelegationMeta(m.meta);
    if (delegation) {
      flush();
      turnOpen = false;
      answered.clear();
      out.push(slot);
      continue;
    }

    // 예외 ① 사람에게 오는 말, 예외 ② 사람이 부른 뒤 이 에이전트의 첫 발화.
    const firstAnswer = turnOpen && !answered.has(m.authorId);
    if (addressesHuman(m, isAgent) || firstAnswer) {
      flush();
      answered.add(m.authorId);
      out.push(slot);
      continue;
    }

    run.push(slot);
  }
  flush(true);
  return out;
}

/** 사람에게 온 선택인가 — 사람 아무나 앞이거나, 요청한 사람 계정 앞에 서는 막힘 카드다. */
function askToPerson(m: MessageRow, ask: AskMeta['ask']): boolean {
  return ask.to.kind === 'human' || readStuckCard(m.meta) !== null;
}

/**
 * 이 말이 **사람에게 오는가**. 온다면 에이전트가 쓴 말이라도 접지 않는다 — 사슬의 끝은
 * 언제나 사람이고, 사람에게 온 말이 접힌 줄 뒤로 사라지면 안 된다.
 *
 * 판정이 셋이다:
 * - **실패**는 언제나 사람에게 오는 말이다 — 접으면 사람이 그것을 못 본다.
 * - **사람에게 온 미답 선택**은 사람의 차례다. 이미 답한 선택은 기록일 뿐이라 접혀도 된다.
 * - **본문이 사람 계정을 멘션한 말**은 그 사람을 이름으로 부른 것이다. 에이전트가 요청자를
 *   `@handle` 로 부르며 쓴 답이 여기 걸린다(`packages/agent/src/prompt.ts` 가 그렇게 쓰라고
 *   지시한다 — 이 판정과 그 지시가 한 쌍이다).
 *
 * 멘션 판정을 서버와 같은 규칙으로 한다: `mentionScanText` 를 먼저 거쳐 **코드·인용 안의 토큰은
 * 부름이 아니다**(#298). 그래야 코드를 인용한 말이 "사람을 불렀다"로 오인되지 않는다.
 *
 * `isAgent` 가 모르는 계정은 에이전트로 치지 않으므로 사람 쪽으로 센다 — 이 파일이 택한
 * 방향(접으면 안 되는 것을 접느니 안 접는다)과 같다.
 */
function addressesHuman(m: MessageRow, isAgent: IsAgent): boolean {
  // 실패는 언제나 사람에게 오는 말이다 — 접으면 사람이 그것을 못 본다.
  if (readFailureMeta(m.meta) != null) return true;
  const ask = readAskMeta(m.meta);
  // 답했거나 닫힌 선택은 더 이상 아무도 막지 않는다 — 기록일 뿐이므로 접혀도 된다.
  if (ask != null && isAskOpen(ask) && askToPerson(m, ask)) return true;
  // 자기 자신을 부른 것은 사람을 부른 것이 아니다(에이전트가 제 handle 을 인용할 수 있다).
  return mentionedIds(mentionScanText(m.body)).some((id) => id !== m.authorId && !isAgent(id));
}

/** 접힌 줄이 말할 참여자 — 등장 순서를 지킨다(먼저 말한 쪽이 먼저 읽힌다). */
/**
 * 작업 로그 띠의 참여자 — **말한 줄이 많은 순**(같으면 처음 나온 순)이다(⑥, designer #2952 nit).
 * 처음 나온 순서를 「A → B → C」로 이으면 위임 경로처럼 읽혔다. 칸 접힘은 순서가 아니라 누가
 * 주로 일했는지를 말하고, 화살표 대신 「·」로 잇는다.
 */
export function laneParticipants(messages: MessageRow[]): string[] {
  const count = new Map<string, number>();
  for (const m of messages) if (isSpeech(m)) count.set(m.authorId, (count.get(m.authorId) ?? 0) + 1);
  const first = exchangeParticipants(messages);
  return [...first].sort((a, b) => (count.get(b)! - count.get(a)!) || (first.indexOf(a) - first.indexOf(b)));
}

export function exchangeParticipants(messages: MessageRow[]): string[] {
  const seen: string[] = [];
  // 말한 쪽만 — 예약 줄만 세운 에이전트는 주고받기의 참여자가 아니다(판정 ③).
  for (const m of messages) if (isSpeech(m) && !seen.includes(m.authorId)) seen.push(m.authorId);
  return seen;
}

/**
 * 결론 글자 수의 상한. 넘으면 `…` 로 자른다.
 *
 * **40 자를 고른 근거**(실측): 접힌 줄은 참여자(`forge ↔ codex` — handle 두 개 + 화살표,
 * 대략 15~25 자)와 `· 12번 주고받음 · 마지막 오후 12:57`(대략 25 자)을 이미 싣는다. 스레드
 * 패널의 폭은 채널 패널보다 좁고, 11px 로 그 폭에 들어가는 글자는 90 자 안쪽이다. 40 자면
 * 참여자·횟수를 밀어내지 않고 남는 자리를 다 쓴다.
 *
 * **왜 CSS `truncate` 만으로 두지 않는가:** 이 저장소의 관례는 *"자르는 폭은 화면이
 * 정한다"*(`Inbox.tsx`)이고 실제로 대부분 `truncate` 다. 여기는 다르다 — 결론은 **줄 하나를
 * 혼자 쓰지 않고** 횟수·시각과 같은 줄을 나눠 쓴다. flex 안에서 `truncate` 에만 맡기면
 * 결론이 긴 구간에서 뒤의 횟수·시각이 0 폭까지 밀려 사라지고, 문서가 *"횟수는 그 뒤에 붙는
 * 부수적인 숫자다"* 라고 한 그 숫자가 없어진다. 그래서 **글자 수로 먼저 재고**(여기)
 * 그래도 넘치는 경우를 `truncate` 가 받는다(화면). 두 겹인 것이 의도다.
 */
export const EXCHANGE_CONCLUSION_MAX = 40;

/**
 * 접힌 구간의 **결론** — 둘이 주고받아 무엇이 정해졌는가.
 *
 * `source` 를 함께 내는 이유: 화면이 결론 앞에 붙일 말(`정했다`·`끝냈다`)을 고르는 데
 * 쓴다. 판정은 여기 한 곳에서 하고 화면은 그린다 — `inboxRow` 가 인박스 줄에 대해
 * 같은 모양을 갖고 있고, `threadState` 를 순수 함수로 뽑은 것과 같은 이유다.
 */
export interface ExchangeConclusion {
  source: 'ask' | 'report';
  text: string;
}

/**
 * 접힌 구간이 **무엇을 정했는지** 낸다(#488 C1).
 *
 * 문서의 진단: *"컨셉의 '접힘'이 구현돼 있는 셈인데, 말하는 것은 횟수뿐이다. 답글 스택에서
 * 이름 나열을 버린 이유와 같은 문제다 — '열어야 하나'에 답하지 않는다."* 처방: *"접힌 줄은
 * 결론을 담는다. 둘이 주고받아 무엇이 정해졌는지가 접힘의 값이다."*
 *
 * ## 새 어휘를 만들지 않는다
 *
 * 문서의 실행 순서는 C1 앞에 *"`meta` 에 말의 종류"* 를 문턱으로 뒀고 **그 문턱은 이미
 * 넘었다** — `AskMeta`·`FailureMeta`·`ReportMeta` 가 shared 에 있고 `inboxRow` 가 그것으로
 * 인박스 네 줄을 갈랐다(C2). 그래서 결론도 그 둘에서 나온다:
 *
 * - **답한 선택**(`AskMeta.answeredWith`) → 고른 옵션의 `label`. 에이전트끼리 갈림길에서
 *   하나를 고른 것이 정확히 "무엇이 정해졌는지"다. `AskCard` 가 답한 카드의 머리글을
 *   `정해졌다` 로 그리는 그 사실을 접힌 줄에서도 쓴다
 * - **완료 보고**(`ReportMeta.checks[0]`) → 확인한 것의 첫 줄. `checks` 는 보고의 **유일한
 *   필수 항목**이고(*"무엇을 확인했는지 없는 보고는 보고가 아니다"*), 그중 첫 줄이 그
 *   구간의 성과다
 *
 * `files`·`remaining` 을 쓰지 않는 이유: 경로는 결론이 아니라 증거이고(`ReportCard` 도
 * 그것만 고정폭으로 따로 그린다), `remaining` 은 **닫지 못한 것**이라 결론과 반대말이다.
 *
 * ## 실패는 여기 오지 않는다
 *
 * `FailureMeta` 를 보지 않는 것은 누락이 아니다 — 실패가 있는 구간은 `addressesHuman` 이
 * **애초에 접지 않는다**. 여기서 실패를 읽으면 그 판정이 두 벌이 되고, 접히지도 않는 말의
 * 결론을 계산하는 죽은 가지가 남는다.
 *
 * ## 마지막에 정해진 것이 이긴다
 *
 * 뒤에서부터 훑는다. 한 구간 안에 답한 선택과 보고가 둘 다 있으면 **나중 것**이 결론이다 —
 * 앞의 결정 위에 뒤의 결정이 쌓이므로, 앞을 말하면 이미 지난 사실을 말하는 것이 된다.
 *
 * ## 없으면 `null` 이다
 *
 * 주고받기만 있고 아무것도 정해지지 않은 구간이 실제로 있다(서로 자리를 나누기만 한 경우).
 * 그때 본문 첫 줄을 결론처럼 싣지 **않는다** — 그것은 결론이 아니라 마지막 발언이고,
 * "정해졌다"는 거짓 신호를 준다. 빈 상자를 그리지 않는 이 저장소의 규약과 같은 태도다.
 * 화면은 `null` 을 받아 "아직 정해진 것 없음"으로 그린다.
 */
export function exchangeConclusion(messages: MessageRow[]): ExchangeConclusion | null {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const m = messages[i]!;

    const ask = readAskMeta(m.meta);
    if (ask?.answeredWith != null) {
      // 직접 쓴 답은 그 글이 결론이다.
      if (ask.answeredWith === ASK_TEXT_OPTION_ID && ask.answeredText) return { source: 'ask', text: clamp(ask.answeredText) };
      const chosen = ask.options.find((o) => o.id === ask.answeredWith);
      // 고른 `id` 가 옵션에 없으면 무엇으로 정해졌는지 말할 수 없다 — 옛 서버나 손으로 쓴
      // meta 가 그럴 수 있고, 그때는 결론이 없는 것으로 친다(모르는 것을 지어내지 않는다).
      if (chosen) return { source: 'ask', text: clamp(chosen.label) };
    }

    const report = readReportMeta(m.meta);
    // `readReportMeta` 가 `checks` 가 비면 null 을 주므로 `[0]` 은 항상 있다.
    if (report) return { source: 'report', text: clamp(report.checks[0]!) };
  }
  return null;
}

/**
 * 한 줄로 만들고 상한에서 자른다.
 *
 * 줄바꿈을 먼저 없애는 이유: `checks` 한 항목이 여러 줄일 수 있고(에이전트가 발행하는
 * 문자열이므로 형식을 믿을 수 없다), 그대로 넣으면 접힌 "한 줄"이 두 줄이 된다.
 */
function clamp(text: string): string {
  const flat = text.replace(/\s+/g, ' ').trim();
  return flat.length > EXCHANGE_CONCLUSION_MAX
    ? `${flat.slice(0, EXCHANGE_CONCLUSION_MAX)}…`
    : flat;
}

/**
 * 결론이 없는 구간의 **마지막 말 한 줄**(2026-10-06, designer 판정 ②).
 *
 * 「아직 정해진 것 없음」을 이것으로 바꿨다. 에이전트는 거의 `message.post` 로만 말하므로
 * 결론(답한 ask·완료 보고)이 있는 구간이 드물었고, 그래서 접힌 줄 거의 전부가 같은 문구라
 * "열어야 하나"에 아무것도 답하지 못했다. 동사 머리말(정했다·끝냈다)은 붙이지 않는다 —
 * 화면이 `handle: 첫 줄` 로만 그려 "정해졌다"로 읽히지 않게 한다.
 *
 * 대상은 구간의 **마지막 말**이다(진행·예약 줄은 건너뛴다). 본문은 `display` 가 사람이 읽는
 * 꼴(`@handle`)로 바꿔 준 것을 받는다 — 토큰(`<@uuid>`)을 그대로 자르면 줄에 uuid 가 선다.
 * 본문이 비면 첨부 개수를, 그것도 없으면 `null`(칸을 비운다).
 */
export type ExchangeLastLine =
  | { authorId: string; text: string }
  | { authorId: string; attachments: number }
  | null;

export function exchangeLastLine(
  messages: MessageRow[],
  display: (m: MessageRow) => string,
): ExchangeLastLine {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const m = messages[i]!;
    if (!isSpeech(m)) continue;
    const text = firstLine(display(m));
    if (text) return { authorId: m.authorId, text: clamp(text) };
    const n = m.attachments?.length ?? 0;
    return n > 0 ? { authorId: m.authorId, attachments: n } : null;
  }
  return null;
}

/**
 * 본문의 **읽을 첫 줄**. 순서는 판정 ② 그대로다:
 * 맨 앞의 `@멘션` 들을 빼고 → 코드 블록과 인용 줄을 건너뛰고 → 마크다운 기호를 벗기고 →
 * 비어 있지 않은 첫 줄을 골라 공백을 하나로 접는다.
 */
export function firstLine(body: string): string {
  let inFence = false;
  let head = true;
  for (const whole of body.split('\n')) {
    // 접힌 줄에 실리는 것은 40 자다 — 한 줄을 끝까지 훑을 이유가 없다. 아래 식들이 줄 길이에
    // 비례해 돌도록 앞부분만 본다.
    const raw = whole.slice(0, FIRST_LINE_SCAN_MAX);
    if (/^\s*(```|~~~)/.test(raw)) { inFence = !inFence; continue; }
    if (inFence) continue;
    if (/^\s*>/.test(raw)) continue;
    // 가로줄(`---`·`***`)은 글이 아니다.
    if (/^\s*([-*_])(?:\s*\1){2,}\s*$/.test(raw)) continue;
    // 표의 구분 행(`|---|:--:|`)도 글이 아니다. 정규식 대신 글자 집합으로 본다 — 칸마다
    // 반복을 겹쳐 쓰면 #1188 의 머리 멘션 식과 같은 꼴이 된다.
    if (isTableRule(raw)) continue;
    // 머리 멘션은 **본문 맨 앞**에서만 뺀다 — 문장 가운데의 `@handle` 은 말의 일부다.
    const rest = head ? raw.replace(HEAD_MENTIONS, '') : raw;
    const line = stripMarkdown(tableCells(rest)).replace(/\s+/g, ' ').trim();
    if (line) return line;
    // 멘션만 있던 줄(빼고 나니 비었다)이면 다음 줄도 아직 머리다.
    if (rest.trim() !== '') head = false;
  }
  return '';
}

/** 표의 구분 행인가 — `|`·`-`·`:`·공백만 있고 `|` 와 `-` 가 다 있다. */
function isTableRule(line: string): boolean {
  return line.includes('|') && line.includes('-') && line.replace(/[\s|:-]/g, '') === '';
}

/**
 * 표의 행(`| a | b |`)이면 칸을 ` · ` 로 잇는다(#1188 후속 n2). 앞 `|` 만 떼면 가운데 `|` 가
 * 줄에 그대로 섰다 — 접힌 줄에서는 칸 경계가 글로 읽혀야 한다. 빈 칸은 버린다.
 */
function tableCells(line: string): string {
  if (!line.trimStart().startsWith('|')) return line;
  return line.split('|').map((c) => c.trim()).filter(Boolean).join(' · ');
}

/** `firstLine` 이 한 줄에서 보는 앞부분의 길이. */
const FIRST_LINE_SCAN_MAX = 500;

/**
 * 본문 맨 앞의 멘션들. handle 자리(`[^\s@,]`)와 구분 자리(`[\s,]`)가 **글자를 나눠 갖지
 * 않는다** — 겹치면 한 입력을 나누는 방법이 여럿이 되어 매치가 실패할 때 되짚는 길이 불어난다.
 */
const HEAD_MENTIONS = /^\s*(?:@[^\s@,]+[\s,]*)+/;

/** 한 줄의 마크다운 기호를 벗긴다. 링크·그림은 글만 남긴다. */
function stripMarkdown(line: string): string {
  return line
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^\s{0,3}#{1,6}\s+/, '')
    .replace(/^\s*(?:[-*+]|\d+[.)])\s+/, '')
    .replace(/^\s*\|/, '')
    .replace(/(\*\*|__|~~|`)/g, '')
    .replace(/(^|\s)[*_](\S)/g, '$1$2')
    .replace(/(\S)[*_](?=\s|$)/g, '$1');
}

/** 머지 결과 줄인가 — 서버가 `meta.merge` 또는 `system.merge.merged*` 키를 싣는다. */
export function isMergeLine(m: MessageRow): boolean {
  const meta = m.meta as { merge?: unknown; i18n?: unknown } | null;
  if (meta?.merge != null) return true;
  if (m.kind !== 'system') return false;
  return parseSystemI18n(meta?.i18n)?.key.startsWith('system.merge.merged') ?? false;
}

/** 미리보기(아티팩트) 첨부의 버전 표지 — 없으면 `null`. */
export function artifactOf(m: MessageRow): NonNullable<NonNullable<MessageRow['attachments']>[number]['artifact']> | null {
  return m.attachments?.find((a) => a.artifact != null)?.artifact ?? null;
}

/**
 * **결과**인가(s127 A) — 띠에 접히지 않고 채팅 칸에 서는 글. 미리보기 카드, 사람에게 온 선택 카드,
 * 머지 줄, 실패가 그것이다. 판정은 이 한 곳에서 한다(접힘·칩이 같은 질문에 같은 답을 하게).
 */
export function isResult(m: MessageRow): boolean {
  if (artifactOf(m) != null) return true;
  if (readFailureMeta(m.meta) != null) return true;
  if (isMergeLine(m)) return true;
  const ask = readAskMeta(m.meta);
  return ask != null && askToPerson(m, ask);
}

/** 접힌 띠에 붙는 칩 — 안에 든 미리보기·머지·카드 수(0이면 그리지 않는다). */
export interface BandChips { previews: number; merges: number; cards: number }

export function bandChips(rows: readonly MessageRow[]): BandChips {
  const c: BandChips = { previews: 0, merges: 0, cards: 0 };
  for (const m of rows) {
    if (artifactOf(m) != null) c.previews += 1;
    else if (isMergeLine(m)) c.merges += 1;
    else if (readAskMeta(m.meta) != null) c.cards += 1;
  }
  return c;
}

/** 같은 미리보기의 최신 카드에 붙는 표지 — 「v3 · 3개 버전」. */
export interface VersionTag { version: number; count: number }

/**
 * **같은 미리보기의 여러 버전은 최신 카드 하나만 선다**(s127 A ④). 결과 자리에 선 미리보기 카드 중
 * 같은 `artifactId` 를 가진 옛 버전은 띠(작업 칸 접힘) 안으로 옮기고 — 바로 앞뒤에 띠가 있으면 거기에
 * 합친다 — 최신 카드에 버전 표지를 단다. 시간 순서는 그대로다.
 */
export function collapseArtifactVersions<S extends ExchangeSlot>(slots: S[]): { slots: (S | ExchangeSlot)[]; tags: Map<string, VersionTag> } {
  const lastOf = new Map<string, string>();
  const count = new Map<string, number>();
  for (const s of slots) {
    if (s.kind !== 'message') continue;
    const a = artifactOf(s.message);
    if (!a) continue;
    lastOf.set(a.artifactId, s.message.id);
    count.set(a.artifactId, (count.get(a.artifactId) ?? 0) + 1);
  }
  const tags = new Map<string, VersionTag>();
  const out: (S | ExchangeSlot)[] = [];
  const pushBand = (band: Extract<ExchangeSlot, { kind: 'exchange' }>): void => {
    const prev = out[out.length - 1];
    if (prev && prev.kind === 'exchange' && prev.lane) {
      out[out.length - 1] = { kind: 'exchange', lane: true, messages: [...prev.messages, ...band.messages], items: [...prev.items, ...band.items] };
    } else out.push(band);
  };
  for (const s of slots) {
    if (s.kind === 'message') {
      const a = artifactOf(s.message);
      if (a && (count.get(a.artifactId) ?? 0) > 1) {
        if (lastOf.get(a.artifactId) === s.message.id) {
          tags.set(s.message.id, { version: a.version, count: count.get(a.artifactId)! });
          out.push(s);
        } else {
          pushBand({ kind: 'exchange', lane: true, messages: [s.message], items: [s] });
        }
        continue;
      }
    }
    if (s.kind === 'exchange' && s.lane) { pushBand(s); continue; }
    out.push(s);
  }
  return { slots: out, tags };
}

const MESSAGE_LINK = /harkroom:\/\/message\/([0-9A-Za-z_-]+)/g;

/** 결과물 밑 「✓답함」 줄의 재료 — 고른 선택지 라벨(글로 답했으면 `null`). */
export interface ResultAnswer { label: string | null }

/**
 * **답한 결과물**(s127 A ⑤) — 사람이 답한 선택 카드의 물음(본문·`prompt`)이 `harkroom://message/<id>` 로
 * 가리킨 **미리보기 글**과 그 답. 링크로 이어진 것만 센다 — 시간이 가깝다는 것으로 짐작하지 않는다.
 *
 * 답의 **뜻은 판정하지 않는다**(security #3021·#3022 막음 1): 「거절」·「다시 해」·글 답도 있으니 「승인됨」이 아니라
 * 고른 라벨을 그대로 보인다. 답한 이(`answeredBy`)가 사람 계정일 때만, 가리킨 글이 미리보기일 때만 붙는다
 * — 카드가 「근거: harkroom://message/<보고>」로 보고·판정 글을 가리켜도 그 글에는 붙지 않는다(designer 1).
 * 같은 글을 여러 카드가 가리키면 나중 카드의 답이 선다.
 */
export function answeredResults(
  rows: readonly MessageRow[],
  isHuman: (accountId: string) => boolean,
): Map<string, ResultAnswer> {
  const byId = new Map(rows.map((r) => [r.id, r] as const));
  const out = new Map<string, ResultAnswer>();
  for (const m of rows) {
    const ask = readAskMeta(m.meta);
    if (ask?.answeredWith == null || !ask.answeredBy || !isHuman(ask.answeredBy)) continue;
    const label = ask.answeredWith === ASK_TEXT_OPTION_ID
      ? null
      : ask.options.find((o) => o.id === ask.answeredWith)?.label ?? null;
    for (const text of [m.body, ask.prompt ?? '']) {
      for (const hit of text.matchAll(MESSAGE_LINK)) {
        const target = byId.get(hit[1]!);
        if (target && artifactOf(target) != null) out.set(target.id, { label });
      }
    }
  }
  return out;
}

/** 펼친 띠가 이보다 길면 앞뒤만 보이고 가운데를 「N개 더」로 접는다(s127 A ⑥). */
export const BAND_LONG_MIN = 21;
const BAND_EDGE = 3;

/**
 * 긴 띠에서 보일 자리 — `[start, end)` 구간들(오름차순). 짧으면 전체 하나. 강조 대상이 있으면
 * 그 앞뒤 3줄을 함께 보인다(링크로 연 자리).
 */
export function bandWindow(length: number, highlightIndex: number | null): [number, number][] {
  if (length < BAND_LONG_MIN) return [[0, length]];
  const ranges: [number, number][] = [[0, BAND_EDGE], [length - BAND_EDGE, length]];
  if (highlightIndex !== null && highlightIndex >= 0) {
    ranges.push([Math.max(0, highlightIndex - BAND_EDGE), Math.min(length, highlightIndex + BAND_EDGE + 1)]);
  }
  ranges.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const r of ranges) {
    const last = merged[merged.length - 1];
    if (last && r[0] <= last[1]) last[1] = Math.max(last[1], r[1]);
    else merged.push([r[0], r[1]]);
  }
  return merged;
}

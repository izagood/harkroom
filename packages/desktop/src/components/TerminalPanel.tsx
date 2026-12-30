import { useCallback, useEffect, useRef, useState } from 'react';
import type { AgentSessionState, AgentSessionView, WriterDeniedReason } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { useWindowTerminal, useWindowView } from '../state/windowView';
import { connectAgentAttach, type AttachHandle } from '../lib/agentTerminal';
import { getTerminalSinkFactory, type TerminalSink, type TerminalDiagnostics, type TerminalFollowView } from '../lib/terminalSink';
import { PaneResizer } from './PaneResizer';
import { ConfirmDialog } from './ConfirmDialog';
import { paneStorage, paneMaxWidth, MIN_TERMINAL_WIDTH, MAX_TERMINAL_WIDTH, MIN_CHANNEL_WIDTH, MIN_THREAD_WIDTH } from '../lib/prefs';
import { isInteractiveUnsupported } from '../lib/laneCodes';
import { useT } from '../i18n/useT';
import type { MessageKey, Translate } from '../i18n';
import { errorText } from '../lib/errorText';
import { resyncOperatorRelay } from '../lib/operatorLink';
import type { GateItem } from '../state/appStore';

/**
 * 진행 중인 에이전트 터미널 패널(#141 Phase 2, 스펙 §5).
 *
 * **채널 레이아웃에 심지 않았다.** `#189`(앱 안 터미널 패널이 어디서 도는가)가 아직 열려
 * 있어서, 지금 채널 안에 터미널을 넣으면 그 결정이 코드로 먼저 굳는다. 오른쪽에서 열리는
 * 별도 패널은 스레드 패널과 같은 자리를 쓰므로 레이아웃 결정을 선점하지 않는다.
 *
 * **입력은 #315 에서 열렸다.** 위 문단은 Phase 2 당시 "입력창이 없는 것은 범위다"였고,
 * 그 범위가 닫혔으므로 여기 적어 둔다: 소유자는 이 패널의 터미널에 직접 타이핑해 개입한다.
 * 멘션 턴이어도 마찬가지다 — `mention_permission` 은 에이전트가 스스로 넘지 못하는
 * 선이지 사람이 넘지 못하는 선이 아니다(운영자 결정).
 *
 * **그래도 이 패널은 `TurnMode` 도 `mentionPermission` 도 읽지 않는다.** 그 문장은 여전히
 * 참이어야 한다: 입력을 여는 것은 턴 모드를 바꾸는 것이 아니고, 바뀌는 것은 그 PTY 에
 * 바이트를 넣을 수 있는 주체뿐이다. 이 패널이 그 값을 읽기 시작하면 그때부터 화면이
 * 모드에 관여할 길이 생긴다.
 *
 * **쓰기 차례는 서버가 `writer` 프레임으로 알린다**(스펙 §5-2 결정 2 — 마지막 attach 가
 * writer). 이 패널은 그 통지를 그대로 들고만 있는다: writer 가 아니면 입력을 보내지 않고
 * 그 사실을 글로 적는다 — 눌러도 아무 일이 없는 입력창이 최악이다. 프레임이 한 번도
 * 안 오는 구 서버에서는 자연스럽게 읽기 전용으로 남는다.
 *
 * **관찰 전용 배지는 남는다.** 그 사유(`'observe-only'`)는 codex 가 아직 `exec` + stdin
 * 파일로 돌아 그 세션에 사람이 칠 수 없다는 사실이다 — P5 가 끝나면 그때 지운다. claude
 * 멘션 턴은 TUI 라 사람이 그대로 칠 수 있고, 그래서 이어받기라는 우회로가 없어졌다
 * (2026-09-08 철거).
 *
 * 이 패널이 `TurnMode` 를 읽지 않는다는 위 문장은 **여전히 참이다**: 입력이 열리는 근거는
 * 서버의 `writer` 프레임 하나다(#369 의 판정) — 화면은 그것을 다시 재지 않는다.
 *
 * **문이 하나 줄었다**(2026-09-09). 진행 중인 세션이 없을 때 이 패널은 「진행 중인 턴이
 * 없다」를 적고 [터미널 열기] 를 한 번 더 눌리게 했다. 그 버튼은 *묻는* 문이었고, 물어야
 * 했던 이유는 인터랙티브가 예외였기 때문이다 — 멘션 턴이 TUI 로 돌게 된 뒤로 그 전제가
 * 없어졌다. 그래서 조회에서 세션을 못 찾으면 같은 자리에서 바로 인터랙티브 턴을 연다.
 * 러너 쪽이 이미 멱등해서(`interactiveTurn.ts` 의 3분기) 자동으로 타도 PTY 가 늘지 않고,
 * 두 경로가 같은 attach 흐름으로 수렴하므로 사람에게는 턴이 돌고 있었는지가 화면 차이로
 * 보이지 않는다. [터미널 열기] 는 **실패 화면에만** 남는다(러너를 올린 뒤 다시 누를 자리).
 */
/**
 * 터미널 바이트가 지나는 길. 지금은 언제나 서버를 거친다(앱 → 서버 → 러너). 같은 맥의
 * 러너에 직결하는 길(R1)이 들어오면 붙은 경로에 따라 이 값이 갈린다.
 */
const TERMINAL_PATH: 'server' | 'local' = 'server';

/** [다시 연결] 뒤 오퍼레이터의 announce 가 서버에 닿기를 기다리는 틈. 다시 붙기 전에 둔다. */
export const RESYNC_SETTLE_MS = 1_500;
/** [다시 연결]을 실패로 볼 때까지(시안 2절 ①: 최대 10초). */
export const RECONNECT_TIMEOUT_MS = 10_000;
/** 성공 배너(초록)가 보이는 시간(시안 2절 ②). */
export const RECONNECT_OK_MS = 3_000;

/** 이 터미널 자리(에이전트·채널·스레드)의 관문인가. */
function sameSpot(g: GateItem, t: { agentAccountId: string; channelId: string; threadRootId: string }): boolean {
  return g.agentAccountId === t.agentAccountId && g.channelId === t.channelId && g.threadRootId === t.threadRootId;
}

/**
 * 한 번 붙었던 자리. 사람이 터미널을 열 때마다 자리 객체는 새로 생기므로, 같은 객체로 다시 붙는 것은 탭을 오갔을 뿐이다 —
 * 그 사이 실행이 끝났으면 묻지 않고 새 세션을 띄우지 않는다.
 */
const shownTargets = new WeakSet<object>();

export function TerminalPanel({ fill = false, embedded = false, covered = false }: {
  /**
   * 창을 채운다 — 스레드 창(420)처럼 곁에 둘 폭이 없을 때. 폭 손잡이를 그리지 않고 사람이 고른 폭을 쓰지 않는다.
   */
  fill?: boolean;
  /** 스레드의 옆 칸 안 — 닫기는 옆 칸 머리의 ✕ 하나다. */
  embedded?: boolean;
  /** 좁은 창에서 다른 화면이 이 칸을 덮었다(`lib/channelFold`) — 크기는 그대로 두고 감춘다. */
  covered?: boolean;
} = {}) {
  // **이 창의** 터미널 자리(`useWindowTerminal`) — 새 창에서 연 터미널은 그 창에 선다. 메인은 스토어 그대로다.
  const terminal = useWindowTerminal();
  const target = terminal.target;
  const agent = useActiveStore((s) => (target ? s.accounts[target.agentAccountId] : undefined));
  const channel = useActiveStore((s) =>
    (target ? s.channels.find((c) => c.id === target.channelId) : undefined));
  /**
   * 스레드 루트 메시지 — 헤더의 스레드 표기에 쓴다(#339). 스토어에 **이미 있으면** 본문
   * 한 줄을 보여 주고, 없으면(스크롤 밖·다른 채널) 스레드라는 사실만 적는다. 이 표기
   * 하나 때문에 메시지를 새로 받아오지는 않는다 — 헤더는 방향 표지판이지 본문이 아니다.
   */
  const threadRoot = useActiveStore((s) => {
    const t = target;
    if (!t) return undefined;
    return s.messages[t.channelId]?.find((m) => m.id === t.threadRootId);
  });
  /**
   * 스레드 패널이 **함께 떠 있는가**(`Workspace` 가 `threadRootId` 로 판정해 그린다).
   * `terminalTarget.threadRootId` 와 다른 물음이다 — 그것은 "이 터미널이 어느 스레드의
   * 것인가"이고, 패널이 닫힌 채로도 값이 남는다.
   */
  // 이 창의 스레드 자리 — 메인이면 스토어의 `threadRootId` 그대로다(`useWindowView`).
  const threadOpen = useWindowView().threadRootId !== null;
  /**
   * **러너가 사람 손을 청해 연 창(관문)인가**(C안). 카드가 서 있거나, 이 터미널을 열어 카드를 내렸어도
   * `agent.attention.cleared` 가 오기 전이면 관문이다. 같은 읽기 전용이라도 관문이면 사람이 지금 막혀 있다 — 붉게,
   * 아니면 주황으로 그린다(늘 붉으면 무뎌진다).
   */
  const gateWaiting = useActiveStore((s) => {
    const t = target;
    if (!t) return false;
    return s.gates.some((g) => sameSpot(g, t)) || s.openedGates.some((g) => sameSpot(g, t));
  });
  const hostRef = useRef<HTMLDivElement | null>(null);
  /**
   * 네 가지를 갈라 말한다(docs/design.md §4). 'loading' 은 "진행 중인 세션이 있는지 아직
   * 모른다"이고, 'opening' 은 "없어서 지금 띄우는 중"이며, 'error' 는 "못 물어봤다"다.
   * 하나로 뭉치면 러너가 죽은 것과 한가한 것이 같은 화면이 된다.
   *
   * **'no-session' 은 없어졌다**(2026-09-09). 진행 중인 턴이 없다는 사실이 화면의 종점이
   * 아니게 됐기 때문이다 — 아래 조회 경로가 그 자리에서 바로 인터랙티브 턴을 연다.
   */
  const [phase, setPhase] = useState<'loading' | 'opening' | 'attached' | 'error' | 'left'>('loading');
  const [state, setState] = useState<AgentSessionState | null>(null);
  const [error, setError] = useState<string | null>(null);
  /**
   * 지금 이 창이 **writer 인가**(스펙 §5-2 결정 2). 서버가 `writer` 프레임으로 알려 준
   * 값을 그대로 들고 있는다 — 화면이 차례 판정을 다시 하지 않는다. `null` 은 "아직 통지가
   * 없다"이고(구 서버에서는 영원히 null = 읽기 전용), `false` 는 "다른 창이 차례다"다.
   */
  const [writer, setWriter] = useState<boolean | null>(null);
  /**
   * **왜** 못 치는가(#369). 서버가 준 이유를 그대로 들고 있는다 — 화면이 지어내지 않는다.
   * 진행 중인 멘션 턴은 프롬프트를 파일로 받아 PTY 입력이 자식에게 닿지 않으므로,
   * "다른 창이 입력 중"과 같은 문장으로 뭉치면 없는 사람을 만들어 낸다.
   */
  const [writerReason, setWriterReason] = useState<WriterDeniedReason | null>(null);
  /** 남(폭의 주인)의 크기로 그리는 중이면 그 모양(터미널 T2). 배지가 크기를 덧붙인다. */
  const [followView, setFollowView] = useState<TerminalFollowView | null>(null);
  /**
   * **화면에서 실제로 벌어지는 일**(2026-09-12). 두 사실이 지금까지 아무 데도 안 보였다:
   * 렌더러가 WebGL 로 켜졌는지(못 켜면 조용히 DOM 으로 남는다)와, IME 조합 이벤트가 오기는
   * 하는지. 둘 다 실패를 삼키는 자리라 사람이 "빠른 것 같지 않다"·"한글이 안 된다"를 느낌
   * 으로만 말할 수밖에 없었다 — 이 줄이 그 느낌을 사실로 바꾼다.
   */
  const [diagnostics, setDiagnostics] = useState<TerminalDiagnostics | null>(null);
  /**
   * `onInput` 콜백이 읽는 최신 writer 값. state 만 쓰면 sink 생성 시점의 클로저에 옛
   * 값이 얼어붙어, 승격·강등이 입력 가드에 반영되지 않는다.
   */
  const writerRef = useRef(false);
  /**
   * 최신 **폭 주인** 여부(#369). `writerRef` 와 갈라 둔다: 관찰 전용 세션은 못 치지만
   * 폭은 정한다 — 여기서 둘을 한 값으로 뭉치면 진행 중인 멘션 턴을 보는 창이 러너의
   * spawn 기본값(120x40)에 영원히 갇혀 화면이 접힌 채로 남는다(#335 회귀).
   */
  const resizeRef = useRef(false);
  /**
   * 서버가 마지막으로 알려 준 PTY 크기(`size` 프레임, 터미널 T2). 폭의 주인이 아닌 창은 이 크기로
   * 그린다 — 자기 패널로 접으면 PTY 와 줄 폭이 달라 줄이 꺾인다. 구 서버면 끝까지 `null` 이다.
   */
  const ptySizeRef = useRef<{ cols: number; rows: number } | null>(null);
  /**
   * 인터랙티브 열기(#337)의 손잡이. effect 안의 attach 경로를 **조회 경로와 실패 뒤의
   * 다시 열기가 함께** 재사용해야 해서(인터랙티브 open 도 결국 티켓 하나로 수렴한다 —
   * 서버가 그렇게 설계됐다) effect 가 자기 클로저를 여기 걸어 둔다. 열기 경로를 밖에
   * 따로 만들면 소켓·sink 정리가 두 벌이 된다.
   */
  const openRef = useRef<(() => void) | null>(null);
  /**
   * **지금 붙은 세션**(2026-10-09). attach 와 인터랙티브 열기가 둘 다 세션 뷰를 돌려주는데
   * 지금까지는 티켓만 쓰고 버렸다 — 그래서 이 창에는 턴을 끝낼 손잡이가 없었고, 사람은 그
   * TUI 에 Ctrl-C 를 두 번 쳐야 했다. 관제탑의 `조종 끝내기`·`멈추기` 와 **같은 문**
   * (`cancelAgentTurns` → 러너 SIGTERM)을 여기서도 열려면 세션 id 가 있어야 한다.
   */
  const [session, setSession] = useState<AgentSessionView | null>(null);
  /**
   * 끝내기 확인 겹창이 **어느 세션을 끝내려고** 열렸는가(열려 있지 않으면 `null`).
   * 불리언이 아니라 id 를 쥔다(security #1260 n1): 겹창이 열린 사이 그 턴이 끝나고 패널이
   * 다음 세션으로 갈아타면, 렌더 시점의 `session` 을 읽는 확인 버튼이 **사람이 보지 않은
   * 새 턴**을 멈춘다. 연 순간의 id 로만 보낸다 — 그리고 `ended` 가 오면 겹창을 내린다.
   */
  const [confirmEnd, setConfirmEnd] = useState<string | null>(null);
  /**
   * 끝내기를 **보냈다**. `202` 는 끝났다는 뜻이 아니다(`api.cancelAgentSession` 주석) — 끝의
   * 증거는 서버의 `ended` 프레임이고, 그 사이 버튼을 다시 누를 수 있게 두면 같은 SIGTERM 이
   * 두 번 간다. 그래서 프레임이 올 때까지 버튼을 「끝내는 중」으로 묶는다.
   */
  const [ending, setEnding] = useState(false);
  /**
   * [다시 연결](C안)의 상태. 'pending' 은 오퍼레이터에 announce 를 다시 내게 하고 다시 붙는 중, 'ok' 는 다시 붙은 뒤
   * 입력이 열렸다(초록 3초), 'failed' 는 다시 붙어도 서버가 여전히 러너의 입력 능력을 모른다.
   */
  const [reconnect, setReconnect] = useState<'idle' | 'pending' | 'ok' | 'failed'>('idle');
  /** 다시 붙이기 — 값이 바뀌면 attach effect 가 같은 자리에 새로 붙는다(서버는 붙을 때 caps 로 차례를 정한다). */
  const [reattach, setReattach] = useState(0);
  /** 다시 붙은 뒤 **첫 writer 프레임**이 [다시 연결]의 결과다. */
  const reconnectWaitRef = useRef(false);
  const reconnectTimers = useRef<ReturnType<typeof setTimeout>[]>([]);
  const sinkRef = useRef<TerminalSink | null>(null);
  /** 커서를 숨겨야 하는가(흐림과 같은 조건) — 새로 만든 sink 에도 그 값으로 건다. */
  const cursorHiddenRef = useRef(false);

  /** 패널 폭. 스레드 패널과 같은 규약이다 — 바꿀 때마다 기기 로컬에 적는다. */
  const [terminalWidth, setWidth] = useState(() => paneStorage.loadTerminalWidth());
  const setTerminalWidth = useCallback((next: number) => {
    setWidth(next);
    paneStorage.saveTerminalWidth(next);
  }, []);
  // 훅은 아래 `if (!target) return null` 보다 먼저여야 한다.
  const t = useT();

  /**
   * 지금 자리의 **마지막** 객체. 같은 자리를 다시 누르면 객체만 바뀌고 아래 effect 는 다시 돌지 않는다 — 정리할 때 effect 가
   * 쥔 옛 객체를 적으면 돌아왔을 때 알아보지 못한다. effect 로 적으므로 자리가 바뀔 때 정리는 아직 앞 자리의 객체를 본다.
   */
  const latestTargetRef = useRef(target);
  useEffect(() => { latestTargetRef.current = target; }, [target]);

  useEffect(() => {
    if (!target) return;
    const cameBack = reattach === 0 && shownTargets.has(target);
    // 개발 모드의 StrictMode 는 effect 를 한 번 버리고 다시 돈다 — 실제로 붙거나 띄운 자리만 적는다.
    let reached = false;
    let disposed = false;
    let attach: AttachHandle | null = null;
    let sink: TerminalSink | null = null;
    const api = getController().api;

    /**
     * xterm 배선 → attach 소켓. attach 와 [터미널 열기]가 이 하나로 수렴한다 —
     * 갈라 두면 소켓·sink 정리가 여러 벌이 되고, 한 벌만 고치는 사고가 난다.
     */
    const attachTo = (ticket: string, attached: AgentSessionView): void => {
      // **다시** 붙을 수 있다([터미널 열기]가 같은 자리에서 새 세션을 연다) — 앞의 소켓과
      // 화면을 먼저 놓는다. 남겨 두면 끝난 세션의 바이트가 계속 흘러들고, sink 가 둘이면
      // 같은 host 에 xterm 이 두 번 붙어 화면이 겹친다.
      attach?.close();
      attach = null;
      sink?.dispose();
      sink = null;
      // 앞 세션의 PTY 크기를 버린다(security n1) — 새 세션의 `writer` 는 `size` 보다 먼저 오므로,
      // 남겨 두면 그 사이(서버가 새 세션 크기를 모르면 계속) 앞 세션 크기로 그린다.
      ptySizeRef.current = null;
      setFollowView(null);
      const host = hostRef.current;
      if (!host) { setPhase('error'); setError(t('terminal.session.noHost')); return; }
      // 입력은 항상 배선하되 **writer 일 때만 흘린다.** 차례는 attach 뒤에도 오간다
      // (다른 창이 붙으면 강등, 그 창이 닫히면 승계) — sink 를 그때마다 다시 만들면
      // 화면이 통째로 리셋되므로, 배선은 한 번 하고 가드가 최신 차례(writerRef)를 읽는다.
      // writer 가 아닐 때 친 것은 여기서 버려진다: xterm 은 로컬 에코가 없어 글자도
      // 찍히지 않고, 왜 안 찍히는지는 패널이 배지로 적는다.
      sink = getTerminalSinkFactory()(host, {
        onInput: (data) => {
          if (!writerRef.current) return;
          attach?.sendInput(new TextEncoder().encode(data));
        },
        // 크기는 **입력과 다른 가드를 탄다**(#369). `#335`+`#346` 은 둘을 한 가드에 묶었고
        // 그 근거는 "읽기 전용 창의 크기가 흘러가면 그 창은 더 이상 읽기 전용이 아니다"
        // 였다 — 그 문장은 *다른 창이 치고 있을 때* 참이다. 관찰 전용 세션(#369)에는 칠
        // 사람이 아예 없어 침범할 작업 환경이 없고, 폭은 stdin 과 무관하게 ioctl 로 자식에
        // 그대로 닿는다. 그래서 여기만 `resizeRef` 를 읽는다.
        onResize: (cols, rows) => {
          if (!resizeRef.current) return;
          attach?.sendResize(cols, rows);
        },
        onDiagnostics: setDiagnostics,
        onFollow: setFollowView,
      });
      // **차례를 받기 전에는 접어 둔다**(#369). sink 는 `onInput` 이 배선돼 있어 xterm 의
      // stdin 이 켜진 채로 뜨는데, 서버의 첫 `writer` 프레임은 소켓이 붙은 **뒤에** 온다 —
      // 그 사이 커서가 깜빡여 "칠 수 있다"고 말한다. 이 결함이 정확히 그 거짓말이다.
      // 프레임이 영영 안 와도(구 서버) 읽기 전용으로 남는 규칙과도 같은 방향이다.
      sink.setReadOnly?.(true);
      sink.setCursorHidden?.(cursorHiddenRef.current);
      sinkRef.current = sink;
      setSession(attached);
      setEnding(false);
      setPhase('attached');
      attach = connectAgentAttach(api.accessUrl, ticket, {
        onOutput: (bytes) => sink?.write(bytes),
        onStatus: (next) => {
          setState(next);
          if (next === 'ended') {
            // **턴이 끝나면 마우스 추적을 푼다**(2026-10-09). TUI 가 켠 추적 모드(`?1000`·
            // `?1002`·`?1003` + SGR `?1006`)는 그 TUI 가 끄고 나가야 풀리는데, SIGTERM·
            // Ctrl-C 로 끝나면 끄지 못한 채 죽는다 — xterm 은 그 뒤에도 마우스를 움직일
            // 때마다 `ESC[<35;x;yM` 보고를 입력으로 내보냈고, 남은 tty 가 그것을
            // `^[[<35;23;67M` 글자로 되찍었다(실측 그림). 끄는 바이트를 **이 화면에만**
            // 쓴다: PTY 로 보내는 것이 아니라 xterm 이 자기 모드를 내려놓게 하는 것이다.
            sink?.write(MOUSE_MODES_OFF);
            // 끝난 턴에 친 것은 갈 곳이 없다 — 입력도 접는다(커서가 "칠 수 있다"고 말하지 않게).
            writerRef.current = false;
            sink?.setReadOnly?.(true);
            // 차례 줄도 내린다(designer #1260 d1) — 입력을 실제로 닫았는데 「입력 가능」이 남으면
            // 그 줄이 거짓말이 된다. 끝났다는 사실은 아래 `state === 'ended'` 줄이 적는다.
            setWriter(null);
            setEnding(false);
            setConfirmEnd(null);
          }
          // 갈아탄다. 러너는 이미 예약대로 그 턴을 띄웠거나 띄우는 중이고, 이 요청이
          // 그 세션의 티켓을 받아 온다. **끝났다는 사실은 이미 오는 프레임이 알려 준다** —
          // 폴링을 새로 만들지 않는다.
        },
        onWriter: (turn) => {
          if (reconnectWaitRef.current) {
            reconnectWaitRef.current = false;
            // 초록은 정말 칠 수 있을 때만(designer #2965 1). caps 는 되살아났지만 다른 까닭(other-writer 등)으로
            // 못 치면 배너를 걷고 원래 writer 줄이 까닭을 말하게 한다.
            settleReconnect(turn.writer ? 'ok' : turn.reason === 'runner-outdated' ? 'failed' : 'idle');
          }
          writerRef.current = turn.writer;
          resizeRef.current = turn.resize;
          setWriter(turn.writer);
          setWriterReason(turn.reason);
          // 화면도 함께 접는다(#369): 가드가 바이트를 버리는 것만으로는 커서가 계속
          // 깜빡여 "칠 수 있다"로 보인다. xterm 의 stdin 자체를 끄면 화면이 스스로
          // 읽기 전용임을 말하고, **왜**는 아래 배지가 글로 적는다.
          sink?.setReadOnly?.(!turn.writer);
          // 폭의 주인이면 자기 패널로, 아니면 서버가 알려 준 PTY 크기로 그린다(터미널 T2).
          // 크기를 아직 모르면(구 서버) 지금처럼 자기 패널로 둔다.
          sink?.follow?.(turn.resize ? null : ptySizeRef.current);
          // 폭 주인이 된 직후 자기 크기를 한 번 보고한다(스펙 §5 "attach 시 writer 의
          // 크기로 resize"). 그 전의 fit 은 위 가드가 버렸으므로, 여기서 다시 재지 않으면
          // PTY 가 이전 주인(또는 spawn 기본값)의 크기로 남는다. **`writer` 가 아니라
          // `resize` 를 본다**(#369) — 관찰 전용 창도 폭의 주인이다.
          if (turn.resize) sink?.refit?.();
        },
        onSize: (cols, rows) => {
          ptySizeRef.current = { cols, rows };
          // 폭의 주인은 이 값의 출처다 — 자기 fit 을 계속 쓴다.
          if (!resizeRef.current) sink?.follow?.({ cols, rows });
        },
        // 재접속하지 않는다(agentTerminal.ts 머리 주석) — 끊긴 사실만 그린다.
        onClosed: () => setState('runner-offline'),
      });
    };

    /** 티켓 획득 → 배선. 실패는 서버가 쓴 문구를 그대로 올린다. */
    const begin = async (
      issueTicket: () => Promise<{ ticket: string; session: AgentSessionView }>,
    ): Promise<void> => {
      try {
        const { ticket, session: attached } = await issueTicket();
        // 티켓을 받은 사이에 패널이 닫혔을 수 있다. 여기서 안 막으면 닫은 뒤에 소켓이
        // 열리고, 그 소켓은 아무도 닫지 않는다(`ws.ts` 의 같은 가드와 같은 이유다).
        if (disposed) return;
        attachTo(ticket, attached);
      } catch (err) {
        if (disposed) return;
        // 러너 오프라인(404)·구버전(409)·codex 거절(409)·타임아웃(504)의 서버 문구가
        // 그대로 온다(api.ts) — 화면이 다시 쓰지 않는다: 서버가 원인을 정확히 안다.
        setPhase('error');
        setError(errorText(err, t));
      }
    };

    // 인터랙티브 열기(#337) — 진행 중인 턴이 없어도 러너가 세션을 확보해 인터랙티브 PTY 를
    // 띄우고, 그 티켓으로 위와 같은 attach 흐름에 합류한다.
    //
    // **러너 쪽이 이미 멱등하다**(`interactiveTurn.ts` 3분기): 그 스레드에 멘션 턴이나
    // 인터랙티브 턴이 돌고 있으면 기존 세션을 그대로 돌려주고, 아무 턴도 없을 때만 새
    // PTY 를 띄운다. 그래서 이 경로를 조회 실패 직후에 자동으로 타도 PTY 가 둘로 늘지 않는다.
    const openInteractive = () => {
      setPhase('opening');
      reached = true;
      void begin(() => api.openInteractiveSession(target.agentAccountId, target.channelId, target.threadRootId));
    };
    openRef.current = openInteractive;

    void (async () => {
      try {
        const sessions = await api.agentSessions();
        // 세 필드 **전부** 일치해야 한다(#339). 에이전트만 보면 같은 에이전트가 스레드
        // 여럿에서 돌 때 임의의 첫 세션에 붙는다 — A 스레드에서 눌렀는데 B 스레드의
        // PTY 가 열리는 결함이 이것이었다. 세션의 threadRootId 가 null 이면 러너가 어느
        // 스레드의 것인지 말하지 않은 것이므로 붙지 않는다 — target.threadRootId 는
        // 항상 문자열이라(#98 앵커식) 엄격 비교가 그 거절을 그대로 담는다.
        const session = sessions.find((s) =>
          s.agentAccountId === target.agentAccountId
          && s.channelId === target.channelId
          && s.threadRootId === target.threadRootId);
        if (disposed) return;
        // **진행 중인 턴이 없으면 바로 연다**(2026-09-09). 예전에는 여기서 멈춰
        // "진행 중인 턴이 없다"를 적고 [터미널 열기] 버튼을 하나 더 눌리게 했다. 그
        // 버튼은 *묻는* 문이었는데, 멘션 턴이 TUI 로 돌게 된 뒤로는 물을 것이 없다 —
        // 「터미널 보기」를 누른 사람이 원하는 것은 예외 없이 그 터미널이다. 진행 중인
        // 세션에 붙는 위 경로와 여기가 **같은 attach 흐름**으로 수렴하므로, 사람에게는
        // 턴이 돌고 있었는지 여부가 화면 차이로 보이지 않는다(그것이 이 변경의 요점이다).
        if (!session) {
          if (cameBack) setPhase('left');
          else openInteractive();
          return;
        }
        reached = true;
        await begin(() => api.attachAgentSession(session.sessionId));
      } catch (err) {
        if (disposed) return;
        setPhase('error');
        setError(errorText(err, t));
      }
    })();

    return () => {
      // 패널을 닫으면 **구독을 끊는다.** 소켓을 열어 둔 채 두면 PTY 바이트가 계속
      // 흘러들고, 그것은 사람이 보지 않는 화면으로 비밀이 계속 오간다는 뜻이다.
      disposed = true;
      openRef.current = null;
      if (sinkRef.current === sink) sinkRef.current = null;
      attach?.close();
      sink?.dispose();
      if (reached) shownTargets.add(latestTargetRef.current ?? target);
    };
    // 객체가 아니라 필드 셋을 의존성으로 둔다 — 칩을 누를 때마다 target 은 새 객체인데,
    // 같은 대상을 다시 눌렀다는 이유로 attach 를 끊고 다시 여는 것은 낭비이자 화면 깜빡임이다.
    // `reattach` 는 [다시 연결](C안)이 올린다 — 같은 자리에 새로 붙어 서버가 caps 로 차례를 다시 정하게 한다.
  }, [target?.agentAccountId, target?.channelId, target?.threadRootId, reattach]);

  /** 자리가 바뀌거나 패널이 내려가면 [다시 연결]의 진행을 버린다. */
  useEffect(() => () => {
    reconnectWaitRef.current = false;
    for (const id of reconnectTimers.current) clearTimeout(id);
    reconnectTimers.current = [];
    setReconnect('idle');
  }, [target?.agentAccountId, target?.channelId, target?.threadRootId]);

  function later(ms: number, fn: () => void): void {
    reconnectTimers.current.push(setTimeout(fn, ms));
  }

  /** 다시 붙은 뒤 첫 writer 프레임(또는 시간 초과)으로 [다시 연결]을 닫는다. */
  function settleReconnect(outcome: 'ok' | 'failed' | 'idle'): void {
    for (const id of reconnectTimers.current) clearTimeout(id);
    reconnectTimers.current = [];
    if (outcome !== 'ok') { setReconnect(outcome); return; }
    setReconnect('ok');
    later(RECONNECT_OK_MS, () => setReconnect('idle'));
  }

  /**
   * [다시 연결] — 이 머신 오퍼레이터에 러너 announce(caps)를 다시 내게 하고(#2961 의 `reannounce` 와 같은 프레임),
   * 잠깐 뒤 같은 자리에 다시 붙는다. 서버는 붙을 때 caps 로 차례를 정하므로 결과는 다시 붙은 뒤의 writer 프레임이
   * 말한다. 오퍼레이터가 다른 기기에 있으면(표면 없음) 다시 붙기만 한다 — 그래도 결과는 같은 곳에서 읽는다.
   */
  const onReconnect = (): void => {
    if (reconnect === 'pending') return;
    for (const id of reconnectTimers.current) clearTimeout(id);
    reconnectTimers.current = [];
    setReconnect('pending');
    void resyncOperatorRelay().then(() => {
      later(RESYNC_SETTLE_MS, () => {
        reconnectWaitRef.current = true;
        setReattach((n) => n + 1);
        later(RECONNECT_TIMEOUT_MS, () => {
          if (!reconnectWaitRef.current) return;
          reconnectWaitRef.current = false;
          setReconnect('failed');
        });
      });
    });
  };

  /**
   * 이 패널 **왼쪽에 반드시 남길 폭**. `PaneResizer` 에 넘기는 것과 같은 값이고, 아래
   * `maxWidth` 도 같은 값을 쓴다 — 끌 때만 지키고 창 크기에는 안 지키면 그 약속은 절반만
   * 참이다(그 절반이 이 결함이었다).
   */
  const roomLeftReserve = MIN_CHANNEL_WIDTH + (threadOpen ? MIN_THREAD_WIDTH : 0);

  /*
    **읽기 전용 배너(C안).** 서버가 러너의 입력 능력을 모른다(`runner-outdated`)는 이유로 못 칠 때 선다. 관문이면 붉게 +
    터미널 흐림·커서 숨김·🔒 칩, 관문이 아니면 주황에 흐림 없음. 성공(초록)은 3초만 보이고 걷힌다.
  */
  const capsLost = phase === 'attached' && writer === false && writerReason === 'runner-outdated' && state !== 'ended';
  const bannerKind: 'gate' | 'observe' | 'ok' | null = reconnect === 'ok'
    ? 'ok'
    : capsLost ? (gateWaiting ? 'gate' : 'observe') : null;
  const dimmed = bannerKind === 'gate';
  useEffect(() => {
    cursorHiddenRef.current = dimmed;
    sinkRef.current?.setCursorHidden?.(dimmed);
  }, [dimmed]);

  if (!target) return null;

  /*
    **끝낼 손잡이는 턴이 돌 때만 선다.** 끝난 턴·러너가 끊긴 턴에 서면 눌러도 아무 일이 없는
    버튼이 된다(design.md §4). 이름은 관제탑과 **같은 말**을 쓴다: 사람이 조종하는 턴은
    `조종 끝내기`, 멘션 턴은 `멈추기` — 두 화면에서 같은 일을 다른 이름으로 부르면 사람은
    둘이 다른 일인 줄 안다. `mode` 가 없는(구 러너) 턴은 관제탑처럼 멘션 턴 쪽으로 읽는다.

    **확인을 받는다** — 관제탑은 줄 단위 `멈추기` 에 확인이 없지만 여기는 사정이 다르다:
    바로 옆이 `닫기`(창만 닫는다, 되돌릴 수 있다)이고, 둘을 헷갈려 누른 한 번이 하네스를
    죽인다.
  */
  const interactive = session?.mode === 'interactive';
  const canEnd = phase === 'attached' && state === 'running' && session !== null;
  const endLabel = t(interactive ? 'agentTurns.endControl' : 'agentTurns.cancel');
  const handle = agent?.handle ?? target.agentAccountId;

  return (
    <aside
      /* `shrink-0` 은 남긴다: 터미널은 줄어들면 줄이 접히거나 잘려서 읽던 출력이 망가진다
         — 스레드처럼 창 사정에 맞춰 양보할 대상이 아니다. 폭은 사람이 고른 값 그대로다.
         xterm 은 `terminalSink` 의 `ResizeObserver` 가 스스로 다시 맞추고 새 크기를
         PTY 에 알리므로, 여기서 refit 을 따로 부르지 않는다. */
      inert={covered}
      aria-hidden={covered || undefined}
      className={`${fill
        ? 'relative flex min-w-0 flex-1 flex-col bg-surface-sunken'
        : 'relative flex shrink-0 flex-col border-l border-border bg-surface-sunken'}${covered ? ' invisible' : ''}`}
      style={fill ? undefined : { width: terminalWidth, maxWidth: paneMaxWidth(MIN_TERMINAL_WIDTH, roomLeftReserve) }}
      aria-label={t('terminal.header.panel')}
      data-testid="terminal-panel"
    >
      {!fill && <PaneResizer
        label={t('terminal.header.resize')}
        width={terminalWidth}
        min={MIN_TERMINAL_WIDTH}
        max={MAX_TERMINAL_WIDTH}
        /* 이 구분선 왼쪽에는 대화**와 스레드**가 있다. 스레드는 `min-width` 아래로는
           줄지 않으므로 그 몫까지 남겨야 한다 — 대화 몫만 남기면 요구한 폭이 실제로
           안 나오고, 줄이 넘쳐 `overflow-hidden` 에 조용히 잘린다. */
        minRoomLeft={roomLeftReserve}
        onWidth={setTerminalWidth}
      />}
      {/* 머리띠는 **아랫단 11px** — 여기 있는 것은 전부 꼬리표다(에이전트 핸들·어느 스레드·
          상태 칩·닫기). 아래 문구들은 반대로 본문단이다: 세션이 없거나 실패했을 때 사람이
          다음에 무엇을 할 수 있는지가 그 문장에만 적혀 있다. */}
      {/* **줄이 넘치면 잘린다**(`min-w-0` + `overflow-hidden`). 이 줄에는 길이를 우리가
          모르는 것이 둘 있다 — 에이전트 핸들과 스레드 표기다. 넘치는 것을 그냥 두면 flex
          가 줄을 늘려 오른쪽 끝의 닫기가 패널 밖으로 밀려나고, 부모가 잘라 내므로 **닫을
          손잡이가 화면에서 사라진다.** 좁은 창에서 실제로 그렇게 됐다. */}
      <div className="flex min-w-0 items-center gap-2 overflow-hidden border-b border-border px-3 py-2 text-meta text-fg-muted">
        <span className="shrink-0 font-semibold">{t('terminal.header.title')}</span>
        <span className="min-w-0 truncate text-fg-subtle">@{agent?.handle ?? target.agentAccountId}</span>
        {/* 어느 채널·스레드의 터미널인지 항상 적는다(#339). 같은 에이전트의 세션이 여럿일
            수 있는데 이 표기가 없으면 사람은 지금 보는 화면이 어느 스레드의 것인지 알 길이
            없다 — 스코프를 고치고도 화면이 침묵하면 결함이 반쯤 남는 셈이다. */}
        <span className="min-w-0 truncate text-fg-subtle" data-testid="terminal-scope">
          {channel?.name ? `#${channel.name}` : 'DM'}
          {' · '}
          {threadRoot ? threadExcerpt(threadRoot.body) : t('terminal.header.thread')}
        </span>
        {state && (gateWaiting && state === 'running' ? (
          <span data-testid="terminal-state" data-state="waiting-input" className="shrink-0 rounded-row bg-warning-surface px-1.5 py-0.5 text-warning">
            {t('terminal.state.waitingInput')}
          </span>
        ) : (
          <span data-testid="terminal-state" data-state={state} className="shrink-0 rounded-row bg-surface-raised px-1.5 py-0.5">{t(STATE_LABEL[state])}</span>
        ))}
        {canEnd && (
          <button
            type="button"
            data-testid="terminal-end-turn"
            disabled={ending}
            onClick={() => setConfirmEnd(session?.sessionId ?? null)}
            className="shrink-0 rounded-row px-2 py-0.5 text-danger hover:bg-danger-surface disabled:opacity-60"
          >
            {ending ? t('terminal.end.pending') : endLabel}
          </button>
        )}
        {/* **닫기는 줄지 않는다**(`shrink-0`). 이 줄에서 마지막까지 남아야 하는 것은 이
            버튼 하나다 — 꼬리표(핸들·스코프)는 줄어들거나 말줄임표가 되면 그만이지만,
            이것이 사라지면 패널을 닫을 길이 없어진다. */}
        {!embedded && <button
          onClick={() => terminal.close()}
          className="ml-auto shrink-0 rounded-row px-2 py-0.5 text-fg-muted hover:bg-surface-raised"
          aria-label={t('terminal.header.closeAction')}
        >
          {t('terminal.header.close')}
        </button>}
      </div>
      {confirmEnd && (
        <ConfirmDialog
          title={interactive
            ? t('agentTurns.endControlTitle', { handle })
            : t('terminal.end.cancelTitle', { handle })}
          /* 관제탑 문구(`agentTurns.endControlDetail`)는 "터미널이 닫히고"로 시작한다 — 이 창은 닫히지
             않고 「턴 종료」를 단 채 남으므로 이 자리의 말을 따로 둔다(designer #1260 d2). */
          detail={t(interactive ? 'terminal.end.controlDetail' : 'terminal.end.cancelDetail')}
          detailKind="note"
          confirmLabel={t(interactive ? 'agentTurns.endControlConfirm' : 'agentTurns.cancelConfirm')}
          cancelLabel={t('agentTurns.cancelKeep')}
          danger
          onConfirm={() => {
            const sessionId = confirmEnd;
            setConfirmEnd(null);
            setEnding(true);
            // 실패는 컨트롤러가 통지로 올린다(관제탑과 같은 길) — 그때는 버튼을 다시 푼다.
            void getController().cancelAgentTurns([sessionId]).then((sent) => {
              if (!sent) setEnding(false);
            });
          }}
          onCancel={() => setConfirmEnd(null)}
        />
      )}
      {phase === 'loading' && <p className="px-3 py-2 text-fg-subtle">{t('terminal.session.checking')}</p>}
      {/* 조회와 열기를 **갈라 적는다.** 둘 다 "기다려라"이지만 기다리는 대상이 다르다 —
          앞은 서버의 세션 목록이고 뒤는 러너가 띄우는 PTY 다(뒤가 몇 초 더 걸린다).
          한 문구로 뭉치면 러너가 늦을 때 "확인 중"이 몇 초 멈춰 있는 화면이 된다. */}
      {phase === 'opening' && <p className="px-3 py-2 text-fg-subtle">{t('terminal.session.opening')}</p>}
      {phase === 'left' && (
        <div className="px-3 py-2" data-testid="terminal-left">
          <p className="text-fg-muted">{t('thread.side.terminal.left')}</p>
          <button type="button" onClick={() => openRef.current?.()} className="mt-2 rounded-row bg-surface-raised px-2 py-1 text-fg hover:bg-surface-hover">
            {t('terminal.session.open')}
          </button>
        </div>
      )}
      {phase === 'error' && (
        <div className="px-3 py-2">
          {/* 러너가 API 키 연결 에이전트의 터미널을 거절했다(`interactive_unsupported: …`) — 다른 기기에서 도는 lane 에이전트라
              화면이 미리 못 끈 경우다. 러너 원문 대신 진입점과 같은 문장을 쓰고, 다시 눌러도 같으니 [열기]를 그리지 않는다. */}
          {error && isInteractiveUnsupported(error) ? (
            <p data-testid="terminal-lane-blocked" className="text-fg-muted">{t('agents.lane.terminalBlocked')}</p>
          ) : (<>
          <p className="text-warning">{t('terminal.session.openFailed', { reason: error ?? '' })}</p>
          {/* **실패에만 남는 버튼이다.** 자동 열기가 지운 것은 "턴이 없다"는 막다른 길
              하나이고, 실패는 다르다 — 러너를 올린 뒤 다시 누를 자리가 없으면 사람은
              패널을 닫고 다시 여는 우회로를 알아내야 한다. */}
          <button
            onClick={() => openRef.current?.()}
            className="mt-2 rounded-row bg-surface-raised px-2 py-1 text-fg hover:bg-surface-hover"
          >
            {t('terminal.session.open')}
          </button>
          </>)}
        </div>
      )}
      {/* **차례를 항상 적는다.** writer 통지가 온 뒤에만 그린다(null 이면 아직 모르거나
          구 서버다 — 그때 "다른 창이 입력 중"이라 적으면 없는 사람을 만들어 낸다).
          강등(false)만 적고 승격을 침묵하면, 두 창을 쓰는 사람이 어느 쪽이 살아 있는지
          화면에서 알 수 없다. */}
      {phase === 'attached' && state === 'ended' && (
        <p className="px-3 py-2 text-fg-subtle" role="note" data-testid="writer-note" data-writer-reason="ended">
          {t('terminal.writer.ended')}
        </p>
      )}
      {phase === 'attached' && writer === true && (
        <p className="px-3 py-2 text-fg-subtle" role="note" data-testid="writer-note">
          {t('terminal.writer.can')}
        </p>
      )}
      {bannerKind && (
        <GateBanner
          kind={bannerKind}
          handle={handle}
          reconnect={reconnect}
          canStop={canEnd && !ending}
          onReconnect={onReconnect}
          onStop={() => setConfirmEnd(session?.sessionId ?? null)}
          t={t}
        />
      )}
      {phase === 'attached' && writer === false && !capsLost && (
        <div className="px-3 py-2 text-fg-subtle">
          <p role="note" data-testid="writer-note" data-writer-reason={writerReason ?? 'unknown'}>
            {writerDeniedText(writerReason, t)}
          </p>
          {/* 크기가 같으면 덧붙일 말이 없다(designer) — 실제로 남의 크기로 그릴 때만. 문장 뒤에 잇지 않고
              둘째 줄로 내린다(designer s2) — 좁은 패널에서 한 줄이 끝없이 길어진다. */}
          {followView?.differs && (
            <p className="text-meta" data-testid="terminal-follow-note" title={t('terminal.follow.tooltip')}>
              {t('terminal.follow.size', { cols: String(followView.cols), rows: String(followView.rows) })}
            </p>
          )}
        </div>
      )}
      {/* 실제로 무엇이 도는지 한 줄. 위 `diagnostics` 주석에 이 줄이 있는 이유가 있다. */}
      {phase === 'attached' && diagnostics && (
        <p
          className="px-3 pb-1 text-meta text-fg-subtle"
          data-testid="terminal-diagnostics"
          data-renderer={diagnostics.renderer}
          data-compositions={diagnostics.compositions}
          data-ime-keys={diagnostics.imeKeys}
          data-hangul-keys={diagnostics.hangulKeys}
        >
          {t('terminal.diagnostics', {
            renderer: t(`terminal.renderer.${diagnostics.renderer}` as MessageKey),
            compositions: String(diagnostics.compositions),
            imeKeys: String(diagnostics.imeKeys),
            hangulKeys: String(diagnostics.hangulKeys),
          })}
          {/* 입력 → 첫 출력 지연과 **그 바이트가 지나는 길**(2026-10-10). 경로는 아직 한 가지
              (서버 경유)뿐이다 — 로컬 직결이 들어오면 그 자리가 이 값을 바꾼다. 둘을 한 줄에
              두는 이유: 숫자만 보이면 "어느 길에서 잰 숫자인가"를 사람이 따로 알아야 한다. */}
          <span
            data-testid="terminal-latency"
            data-path={TERMINAL_PATH}
            data-echo-p50={diagnostics.echo?.p50 ?? ''}
            data-echo-p95={diagnostics.echo?.p95 ?? ''}
          >
            {' · '}
            {diagnostics.echo
              ? t('terminal.latency', {
                path: t(`terminal.path.${TERMINAL_PATH}`),
                p50: String(Math.round(diagnostics.echo.p50)),
                p95: String(Math.round(diagnostics.echo.p95)),
                count: String(diagnostics.echo.count),
              })
              : t('terminal.latency.none', { path: t(`terminal.path.${TERMINAL_PATH}`) })}
          </span>
        </p>
      )}
      {/* 이 자리는 항상 렌더한다 — 조건부로 만들면 세션을 찾은 순간 ref 가 아직 null 이라
          xterm 을 붙일 곳이 없다. */}
      <div className="relative flex min-h-0 flex-1 flex-col">
        {/* 흐림은 xterm 을 싸는 칸에만 건다 — 글은 읽혀야 한다(무엇을 묻는지 보고 멈출지 정한다). 스크롤·선택 복사는 그대로. */}
        <div
          ref={hostRef}
          data-testid="terminal-host"
          data-dimmed={dimmed ? 'true' : undefined}
          className="min-h-0 flex-1 overflow-hidden"
          style={dimmed ? { opacity: 0.42, filter: 'grayscale(1)' } : undefined}
        />
        {dimmed && (
          <span
            data-testid="terminal-lock-chip"
            className="pointer-events-none absolute bottom-2.5 right-2.5 rounded-full border border-danger-border bg-danger-surface px-2.5 py-0.5 text-meta font-semibold text-danger"
          >
            {t('terminal.gate.lock')}
          </span>
        )}
      </div>
    </aside>
  );
}

/**
 * 읽기 전용 배너(C안, designer 시안1). 서버가 러너의 입력 능력을 모를 때 사람이 막다른 길에 서지 않게 다음 행동을 단다.
 *
 * - `gate`: 러너가 사람 손을 청한 창 — 붉게, [다시 연결]·[턴 멈추기]. 다시 연결해도 그대로면 주 버튼이 [턴 멈추기]로 바뀐다.
 * - `observe`: 관문이 아닌 관찰 창 — 같은 원인이어도 주황, [다시 연결]만(실패하고 턴이 돌면 [턴 멈추기]도).
 * - `ok`: 다시 연결 뒤 입력이 열렸다 — 초록, 3초 뒤 걷힌다.
 *
 * 관문만 `role="alert"` 다 — 관찰 창까지 소리 내면 무뎌진다.
 */
export function GateBanner({ kind, handle, reconnect, canStop, onReconnect, onStop, t }: {
  kind: 'gate' | 'observe' | 'ok';
  handle: string;
  reconnect: 'idle' | 'pending' | 'ok' | 'failed';
  canStop: boolean;
  onReconnect: () => void;
  onStop: () => void;
  t: Translate;
}) {
  const failed = reconnect === 'failed';
  const pending = reconnect === 'pending';
  const tone = kind === 'ok'
    ? 'border-success bg-success-surface'
    : kind === 'gate' ? 'border-danger-border bg-danger-surface' : 'border-warning-border bg-warning-surface';
  const icon = kind === 'ok' ? 'bg-success' : kind === 'gate' ? 'bg-danger' : 'bg-warning';
  const title = kind === 'ok'
    ? t('terminal.gate.okTitle')
    : failed ? t('terminal.gate.failedTitle')
      : kind === 'gate' ? t('terminal.gate.title') : t('terminal.gate.observeTitle');
  const detail = kind === 'ok'
    ? t('terminal.gate.okDetail')
    : failed ? t('terminal.gate.failedDetail')
      : kind === 'gate' ? t('terminal.gate.detail', { handle }) : t('terminal.gate.observeDetail');
  const primary = 'rounded-row px-2.5 py-1 text-meta font-semibold text-fg-on-strong disabled:opacity-60';
  const secondary = 'rounded-row border border-border px-2.5 py-1 text-meta font-semibold text-fg hover:bg-surface-raised disabled:opacity-60';
  const reconnectBtn = (main: boolean) => (
    <button
      key="reconnect"
      type="button"
      data-testid="terminal-gate-reconnect"
      data-primary={main ? 'true' : undefined}
      disabled={pending}
      onClick={onReconnect}
      className={main ? `${primary} ${kind === 'gate' ? 'bg-danger' : 'bg-warning'}` : secondary}
    >
      {pending ? t('terminal.gate.reconnecting') : t('terminal.gate.reconnect')}
    </button>
  );
  const stopBtn = (main: boolean) => (
    <button
      key="stop"
      type="button"
      data-testid="terminal-gate-stop"
      data-primary={main ? 'true' : undefined}
      disabled={!canStop}
      onClick={onStop}
      className={main ? `${primary} bg-danger` : secondary}
    >
      {t('terminal.gate.stopTurn')}
    </button>
  );
  // 다시 연결해도 그대로면 주 버튼이 [턴 멈추기]다 — 막다른 길을 남기지 않는다(시안 2절 ③).
  const actions = kind === 'ok'
    ? []
    : kind === 'gate'
      ? (failed ? [stopBtn(true), reconnectBtn(false)] : [reconnectBtn(true), stopBtn(false)])
      : (failed && canStop ? [stopBtn(true), reconnectBtn(false)] : [reconnectBtn(false)]);
  return (
    <div
      data-testid="terminal-gate-banner"
      data-kind={kind}
      data-reconnect={reconnect}
      role={kind === 'gate' ? 'alert' : 'status'}
      className={`mx-2.5 my-2 flex items-start gap-2.5 rounded-row border px-3 py-2.5 text-fg ${tone}`}
    >
      <span aria-hidden className={`mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-full text-meta font-bold text-fg-on-strong ${icon}`}>
        {kind === 'ok' ? '✓' : kind === 'gate' ? '!' : 'i'}
      </span>
      <div className="min-w-0 flex-1">
        <p className="font-semibold" data-testid="terminal-gate-title">{title}</p>
        <p className="mt-0.5 text-fg-muted">{detail}</p>
        {actions.length > 0 && <div className="mt-2 flex flex-wrap gap-1.5">{actions}</div>}
      </div>
    </div>
  );
}

/**
 * 읽기 전용의 **이유**를 사람 문장으로(#369).
 *
 * **원인마다 다음 행동이 다르다** — 그래서 한 문장으로 뭉치지 않는다. 다른 창이 가져간
 * 것이면 그 창을 닫으면 되고, 진행 중인 멘션 턴이면 기다리거나 따로 터미널을 열어야
 * 하며, 구 러너면 러너를 올려야 한다. "읽기 전용이다"만 적으면 셋 다 막다른 길로 보인다.
 *
 * 멘션 턴 문구가 **원인을 그대로 말하는** 이유: "관찰 전용"만 적으면 임의의 제약으로
 * 읽혀 "왜 안 되냐"가 결함으로 다시 올라온다. 프롬프트를 파일로 받는다는 사실이 이
 * 제약의 전부이고, 그 사실을 아는 사람은 다른 길(터미널 열기)을 스스로 찾는다.
 *
 * ## `if` 사슬을 **표로 바꿨다** (`Sidebar::NOTIFY_LEVEL_KEY` 판례)
 *
 * 사전을 지나면서 넷이 전부 자리표시자 없는 상수 문구가 되어 표가 성립했고, 표가
 * 사슬보다 낫다: **서버가 다섯 번째 사유를 만들면 여기서 컴파일이 막힌다.** `if` 사슬은
 * 그것을 조용히 마지막 `return`(= "모른다")으로 흘려보내고, 그러면 이 함수가 지키려던
 * *"원인마다 다음 행동이 다르다"* 가 그 사유 하나에 대해 거짓이 된다.
 *
 * `null` 은 표 밖에 남는다 — 구 서버가 이유를 **안 실은 것**이지 `WriterDeniedReason` 의
 * 값이 아니다. 그 둘을 표 안에서 합치면 "서버가 모른다고 했다"와 "서버가 말을 안 했다"가
 * 같은 칸이 된다.
 */
const WRITER_DENIED_KEY: Record<WriterDeniedReason, MessageKey> = {
  'observe-only': 'terminal.writer.observeOnly',
  'other-writer': 'terminal.writer.otherWriter',
  'runner-outdated': 'terminal.writer.runnerOutdated',
};

// **회귀선이 부를 수 있게 내보낸다.** 사전만 읽는 축은 이 표가 잘못 배선돼도(두 사유가
// 같은 키를 가리켜도) 초록으로 남는다 — 실제로 RED 프로브에서 그것을 확인했다.
// 지키려는 것은 사전에 문장 넷이 있다가 아니라 **네 사유가 서로 다른 말에 닿는다**이다.
export function writerDeniedText(reason: WriterDeniedReason | null, t: Translate): string {
  // 구 서버는 이유를 안 싣는다 — 그때 원인을 지어내지 않고 "모른다"를 그대로 적는다.
  return t(reason === null ? 'terminal.writer.unknown' : WRITER_DENIED_KEY[reason]);
}

/**
 * 헤더에 넣을 스레드 루트 본문 한 줄(#339). 줄바꿈을 접고 앞머리만 남긴다 —
 * 헤더는 방향 표지판이라, 긴 본문이 그대로 오면 상태 배지와 닫기 버튼을 밀어낸다.
 */
function threadExcerpt(body: string): string {
  const flat = body.replace(/\s+/g, ' ').trim();
  return flat.length > 24 ? `${flat.slice(0, 24)}…` : flat;
}

/**
 * 상태 문구. 'runner-offline' 을 '끝났다'로 쓰지 않는다 — 다른 사실이다.
 *
 * **값이 아니라 키를 든다**(위 `WRITER_DENIED_KEY` 와 같은 판례). 문구를 들면 모듈
 * 로드 시점 언어로 굳어 `t()` 를 지나도 안 바뀐다 — 키는 언어를 안 지니므로 상수여도
 * 안전하다. `AgentSessionState` 로 색인된 채로 두는 이유는 **네 번째 상태가 생기면
 * 여기서 컴파일이 막히기** 때문이다.
 */
/**
 * xterm 의 마우스 보고 모드를 전부 끄는 바이트. 1000(누름)·1002(끌기)·1003(모든 움직임)과
 * 인코딩 1005·1006(SGR)·1015 를 함께 내린다 — 하나만 내리면 남은 것이 보고를 계속 낸다.
 */
const MOUSE_MODES_OFF = new TextEncoder().encode(
  '\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l',
);

const STATE_LABEL: Record<AgentSessionState, MessageKey> = {
  running: 'terminal.state.running',
  ended: 'terminal.state.ended',
  'runner-offline': 'terminal.state.runnerOffline',
};

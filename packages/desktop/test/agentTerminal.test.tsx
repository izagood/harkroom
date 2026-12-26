// #141 Phase 2 — 데스크탑 쪽 회귀선. 두 가지를 지킨다:
//   4. 소유자가 아니면 진입점이 **렌더되지 않는다**(비활성 아님 — 부재).
//   8. 패널을 닫으면 구독이 끊긴다(WS 메시지가 더 오지 않는다).
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, act, within } from '@testing-library/react';
import type { AgentSessionView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { TerminalChip } from '../src/components/TerminalChip';
import { TerminalPanel } from '../src/components/TerminalPanel';
import { setTerminalSinkFactory, type TerminalSinkOptions } from '../src/lib/terminalSink';
import { Workspace } from '../src/components/Workspace';
import { acc, chan, fakeApi, msg } from './helpers/fakeApi';

const agent = (id: string, handle: string, ownerAccountId: string | null) =>
  ({ ...acc(id, handle, 'agent'), ownerAccountId });

// #339: 칩은 이제 눌린 메시지를 안다 — 렌더 판정만 보는 테스트도 메시지를 넘겨야 한다.
// 채널 최상위 메시지라 앵커는 자기 자신(m1)이다.
const chipMsg = msg('m1', 'c1', 1, '다 됐다', 'a1');

const session = (overrides: Partial<AgentSessionView> = {}): AgentSessionView => ({
  sessionId: 'sess-1',
  // #369: 기본은 입력이 닿는 세션이다 — 관찰 전용(멘션 턴)은 테스트가 명시한다.
  acceptsInput: true,
  agentAccountId: 'a1',
  channelId: 'c1',
  threadRootId: 'm1',
  harness: 'claude-code',
  startedAt: '2026-09-04T00:00:00.000Z',
  ...overrides,
});

/**
 * jsdom 에는 `WebSocket` 이 있지만 실제로 접속을 시도한다. 여기서 필요한 것은 접속이
 * 아니라 **닫혔는지**와 **닫힌 뒤에도 프레임이 화면에 닿는지**이므로 가짜로 바꾼다.
 */
class FakeSocket {
  static last: FakeSocket | null = null;
  /** 브라우저 WebSocket 의 상수. `sendInput` 이 이 값으로 열림을 판정한다(#315). */
  static readonly OPEN = 1;
  onmessage: ((ev: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  closed = false;
  readyState = 1;
  /** 클라이언트가 서버로 보낸 원문 프레임들(#315 — 사람이 친 것이 여기 실린다). */
  sent: string[] = [];
  constructor(public url: string) { FakeSocket.last = this; }
  send(data: string): void { this.sent.push(data); }
  close(): void { this.closed = true; this.readyState = 3; }
  /** 서버가 프레임을 보낸 것처럼 흉내낸다. */
  deliver(frame: unknown): void { this.onmessage?.({ data: JSON.stringify(frame) }); }
}

const b64 = (s: string): string => Buffer.from(s, 'utf8').toString('base64');

// **언어를 `ko` 로 고정한다.** 이 파일의 축들이 한국어 문구를 직접 재는데, 그 문구가
// 지키는 것은 언어가 아니라 **그 언어로 표현된 규율**이다(`gallery`·`agentGrid`·
// `skillsSettings` 회귀선이 같은 이유로 고정한다). 영어가 원본이 되면서 기본값이
// 영어가 됐으므로, 한국어를 재려면 한국어라고 말해야 한다.
beforeEach(() => {
  useAppStore.getState().reset();
  usePrefsStore.getState().setLocale('ko');
  FakeSocket.last = null;
  vi.stubGlobal('WebSocket', FakeSocket as unknown as typeof WebSocket);
});
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  setController(null as unknown as Controller);
});

describe('#141-4 진입점은 소유자에게만 렌더된다', () => {
  it('소유자에게는 칩이 뜬다', () => {
    useAppStore.getState().set({ me: acc('u1', 'owner'), accounts: { a1: agent('a1', 'forge', 'u1') } });
    render(<TerminalChip account={agent('a1', 'forge', 'u1')} message={chipMsg} />);
    expect(screen.getByText('터미널 보기')).toBeTruthy();
  });

  it('소유자가 아닌 admin 에게는 없다 — 서버의 터미널 문과 같은 판정이어야 한다', () => {
    useAppStore.getState().set({ me: acc('u9', 'admin', 'human', true) });
    const { container } = render(<TerminalChip account={agent('a1', 'forge', 'u1')} message={chipMsg} />);
    expect(container.innerHTML).toBe('');
  });

  it('소유자인 admin 에게는 뜬다', () => {
    useAppStore.getState().set({ me: acc('u9', 'admin', 'human', true) });
    render(<TerminalChip account={agent('a1', 'forge', 'u9')} message={chipMsg} />);
    expect(screen.getByText('터미널 보기')).toBeTruthy();
  });

  it('소유자가 바뀌면 옛 소유자에게서 사라지고 새 소유자에게 뜬다', () => {
    useAppStore.getState().set({ me: acc('u1', 'owner') });
    const view = render(<TerminalChip account={agent('a1', 'forge', 'u1')} message={chipMsg} />);
    expect(screen.getByText('터미널 보기')).toBeTruthy();
    view.rerender(<TerminalChip account={agent('a1', 'forge', 'u2')} message={chipMsg} />);
    expect(view.container.innerHTML).toBe('');
  });

  it('소유자가 아니면 **아무것도 렌더하지 않는다** — 비활성 버튼이 아니다', () => {
    useAppStore.getState().set({ me: acc('u2', 'stranger') });
    const { container } = render(<TerminalChip account={agent('a1', 'forge', 'u1')} message={chipMsg} />);
    // 부재를 본다. `disabled` 버튼을 찾는 방식으로 쓰면 "비활성으로 보여 주기"가 통과한다 —
    // 그것은 남의 러너 셸이 여기 있다는 사실을 새게 하므로 스펙 §5 의 요구가 아니다.
    expect(container.innerHTML).toBe('');
    expect(screen.queryByRole('button')).toBeNull();
  });

  it('소유자가 없는 에이전트(null)에는 아무에게도 안 뜬다', () => {
    // null 은 "아무나"가 아니라 "아직 아무도"다. null 을 "일치"로 읽으면 소유자 미지정 에이전트가 전원에게 열린다.
    useAppStore.getState().set({ me: acc('u1', 'owner') });
    const { container } = render(<TerminalChip account={agent('a2', 'orphan', null)} message={chipMsg} />);
    expect(container.innerHTML).toBe('');

    cleanup();
    useAppStore.getState().set({ me: acc('u9', 'admin', 'human', true) });
    const again = render(<TerminalChip account={agent('a2', 'orphan', null)} message={chipMsg} />);
    expect(again.container.innerHTML).toBe('');
  });

  it('사람 계정에는 칩을 만들지 않는다', () => {
    useAppStore.getState().set({ me: acc('u9', 'admin', 'human', true) });
    const { container } = render(<TerminalChip account={acc('u3', 'alice')} message={chipMsg} />);
    expect(container.innerHTML).toBe('');
  });
});

describe('#141-8 패널을 닫으면 구독이 끊긴다', () => {
  const mountPanel = async (sessions: AgentSessionView[] = [session()]) => {
    const written: Uint8Array[] = [];
    setTerminalSinkFactory(() => ({
      write: (bytes) => written.push(bytes),
      dispose: () => { /* 가짜라 정리할 것이 없다 */ },
    }));
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => sessions),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_x', session: sessions[0]! })),
      // 조회가 빈손이면 패널이 스스로 이것을 부른다(2026-09-09) — 없으면 그 경로가
      // TypeError 로 죽어 "열지 않는다"와 구별되지 않는다.
      openInteractiveSession: vi.fn(async () => ({ ticket: 'murt_opened', session: session(), waiting: false })),
    };
    setController({ api } as unknown as Controller);
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    const view = render(<TerminalPanel />);
    // attach 왕복(두 번의 await)이 끝날 때까지 마이크로태스크를 흘린다.
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    return { written, api, view };
  };

  it('열려 있는 동안 받은 바이트는 터미널에 쓰인다', async () => {
    const { written } = await mountPanel();
    expect(FakeSocket.last).not.toBeNull();
    await act(async () => { FakeSocket.last!.deliver({ type: 'output', data: b64('이전 화면') }); });
    expect(written).toHaveLength(1);
    expect(Buffer.from(written[0]!).toString('utf8')).toBe('이전 화면');
  });

  it('닫기를 누르면 소켓이 닫히고, 그 뒤 프레임은 터미널에 닿지 않는다', async () => {
    const { written } = await mountPanel();
    const socket = FakeSocket.last!;
    await act(async () => { socket.deliver({ type: 'output', data: b64('전') }); });
    expect(written).toHaveLength(1);

    await act(async () => { screen.getByLabelText('터미널 닫기').click(); });

    // 소켓이 실제로 닫혔다. 이것만 보면 "닫았다고 주장하지만 계속 받는" 경우를 못 잡는다.
    expect(socket.closed).toBe(true);
    // 그래서 닫힌 뒤에 프레임을 하나 더 밀어 넣어 본다 — 늘어나면 구독이 살아 있는 것이다.
    await act(async () => { socket.deliver({ type: 'output', data: b64('후') }); });
    expect(written).toHaveLength(1);
    // 패널 자체도 사라진다(스토어의 terminalTarget 이 null 이 된다).
    expect(screen.queryByLabelText('에이전트 터미널')).toBeNull();
  });

  it('진행 중인 턴이 없으면 **바로 연다** — 「터미널 열기」를 한 번 더 누르지 않는다', async () => {
    // 2026-09-09: 예전에는 여기서 「진행 중인 턴이 없다」를 적고 멈췄다. 멘션 턴이 TUI 로
    // 돌게 된 뒤로 물을 것이 없어져, 조회가 빈손이면 패널이 그 자리에서 인터랙티브 턴을
    // 연다. 화면에 버튼이 없다는 것만 보면 부족하다 — 열지 **않고** 버튼만 지운 회귀가
    // 그 검사를 통과하므로, 소켓이 실제로 열리는 것까지 본다.
    const { api } = await mountPanel([]);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(api.openInteractiveSession).toHaveBeenCalledWith('a1', 'c1', 'm1');
    expect(FakeSocket.last).not.toBeNull();
    expect(FakeSocket.last!.url).toContain('murt_opened');
    expect(screen.queryByText('터미널 열기')).toBeNull();
  });
});

/**
 * #337 — 진행 중인 턴이 없어도 터미널이 열린다. REST 로 러너에 인터랙티브 PTY 를 띄우게
 * 하고, 돌아온 티켓으로 **기존 attach 흐름에 합류한다** — 열기 전용 소켓 경로를 따로
 * 만들지 않는 것이 이 배선의 요점이다.
 *
 * **2026-09-09: 그 열기를 사람이 아니라 패널이 한다.** 예전에는 no-session 화면의
 * [터미널 열기] 를 눌러야 했고, 그 한 번의 물음이 이 축들이 재던 것이었다. 멘션 턴이 TUI
 * 로 돌게 된 뒤로 물을 것이 없어져 버튼이 실패 화면으로 옮겨 갔다 — 축들은 남고(배선은
 * 그대로다) **누가 그 경로를 타는가**만 바뀐다.
 */
describe('#337 인터랙티브 열기 — 세션이 없으면 패널이 스스로 연다', () => {
  const mountNoSession = async (api: Record<string, unknown>) => {
    setTerminalSinkFactory(() => ({ write: () => { /* 배선만 본다 */ }, dispose: () => {} }));
    setController({ api } as unknown as Controller);
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    render(<TerminalPanel />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
  };

  it('스토어의 target 세 필드로 REST 를 부르고, 받은 티켓으로 attach 소켓이 열린다', async () => {
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => []),
      attachAgentSession: vi.fn(),
      openInteractiveSession: vi.fn(async () => ({ ticket: 'murt_opened', session: session() })),
    };
    await mountNoSession(api);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    // 스레드 스코프 그대로 — 세션이 없으므로 세션 id 가 아니라 (에이전트, 채널, 스레드)다.
    expect(api.openInteractiveSession).toHaveBeenCalledWith('a1', 'c1', 'm1');
    // 한 번만 부른다. 조회 경로와 버튼 경로가 둘 다 살아 있으면 러너에 같은 요청이 두 번
    // 가고, 러너가 멱등하다는 사실 뒤에 그 낭비가 숨는다.
    expect(api.openInteractiveSession).toHaveBeenCalledTimes(1);
    // 기존 attach 경로에 합류했다 — 별도 소켓 경로가 아니라 같은 티켓 소켓이다.
    expect(FakeSocket.last).not.toBeNull();
    expect(FakeSocket.last!.url).toContain('murt_opened');
    // attach REST 는 부르지 않는다 — 인터랙티브 open 의 응답이 이미 티켓이다.
    expect(api.attachAgentSession).not.toHaveBeenCalled();
  });

  it('열기 실패(러너 오프라인·구버전·codex 거절)는 서버 문구 그대로 error 화면에 온다', async () => {
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => []),
      openInteractiveSession: vi.fn(async () => {
        throw new Error('codex 인터랙티브 턴은 지원하지 않는다');
      }),
    };
    await mountNoSession(api);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    // 화면이 문구를 다시 쓰지 않는다 — 원인을 아는 것은 서버(러너)다.
    expect(screen.getByText(/codex 인터랙티브 턴은 지원하지 않는다/)).toBeTruthy();
    expect(FakeSocket.last).toBeNull();
  });

  it('다른 탭에 다녀온 사이 실행이 끝났으면 저절로 새로 띄우지 않는다 — [터미널 열기]를 눌러야 연다', async () => {
    let live = [session()];
    const api = {
      baseUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => live),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_a', session: session() })),
      openInteractiveSession: vi.fn(async () => ({ ticket: 'murt_new', session: session() })),
    };
    const flush = () => act(async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); });
    await mountNoSession(api);
    await flush();
    expect(api.attachAgentSession).toHaveBeenCalledTimes(1);
    cleanup();
    // 아직 돌고 있으면 그대로 다시 붙는다.
    render(<TerminalPanel fill embedded />);
    await flush();
    expect(api.attachAgentSession).toHaveBeenCalledTimes(2);
    cleanup();
    live = [];
    render(<TerminalPanel fill embedded />);
    await flush();
    expect(screen.getByTestId('terminal-left')).toBeTruthy();
    expect(api.openInteractiveSession).not.toHaveBeenCalled();
    await act(async () => { screen.getByText('터미널 열기').click(); });
    await flush();
    expect(api.openInteractiveSession).toHaveBeenCalledTimes(1);
  });

  it('붙어 있는 채 같은 자리를 다시 눌렀어도, 돌아왔을 때 실행이 끝났으면 저절로 새로 띄우지 않는다', async () => {
    let live = [session()];
    const api = {
      baseUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => live),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_a', session: session() })),
      openInteractiveSession: vi.fn(async () => ({ ticket: 'murt_new', session: session() })),
    };
    const flush = () => act(async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); });
    const spot = (threadRootId: string) => act(async () => {
      useAppStore.getState().set({ terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId } });
    });
    await mountNoSession(api);
    await flush();
    await spot('m1');
    await flush();
    expect(api.attachAgentSession).toHaveBeenCalledTimes(1);
    cleanup();
    live = [];
    render(<TerminalPanel fill embedded />);
    await flush();
    expect(screen.getByTestId('terminal-left')).toBeTruthy();
    expect(api.openInteractiveSession).not.toHaveBeenCalled();
    // 처음 여는 다른 자리는 지금처럼 바로 띄운다 — 앞 자리를 정리하며 새 자리를 적지 않는다.
    await spot('m2');
    await flush();
    expect(api.openInteractiveSession).toHaveBeenCalledTimes(1);
  });

  it('붙어 있다가 처음 여는 다른 자리로 옮기면 그 자리는 바로 띄운다', async () => {
    const api = {
      baseUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => [session()]),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_a', session: session() })),
      openInteractiveSession: vi.fn(async () => ({ ticket: 'murt_new', session: session() })),
    };
    const flush = () => act(async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); });
    await mountNoSession(api);
    await flush();
    expect(api.attachAgentSession).toHaveBeenCalledTimes(1);
    await act(async () => {
      useAppStore.getState().set({ terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm9' } });
    });
    await flush();
    expect(screen.queryByTestId('terminal-left')).toBeNull();
    expect(api.openInteractiveSession).toHaveBeenCalledTimes(1);
  });

  it('실패 화면에는 다시 열기가 남는다 — 러너를 올린 뒤 누를 자리가 없으면 막다른 길이다', async () => {
    // 자동 열기가 지운 것은 「턴이 없다」는 막다른 길 하나다. 실패는 다르다: 사람이
    // 러너를 올리고 다시 누를 수 있어야 하고, 그 두 번째 시도는 같은 열기 경로를 탄다.
    let attempt = 0;
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => []),
      openInteractiveSession: vi.fn(async () => {
        attempt += 1;
        if (attempt === 1) throw new Error('러너가 붙어 있지 않다');
        return { ticket: 'murt_retry', session: session() };
      }),
    };
    await mountNoSession(api);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(screen.getByText(/러너가 붙어 있지 않다/)).toBeTruthy();

    await act(async () => { screen.getByText('터미널 열기').click(); });
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    expect(api.openInteractiveSession).toHaveBeenCalledTimes(2);
    expect(FakeSocket.last).not.toBeNull();
    expect(FakeSocket.last!.url).toContain('murt_retry');
  });

  it('세션이 이미 있으면 곧장 붙는다 — 열기는 턴이 없을 때만이다', async () => {
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => [session()]),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_x', session: session() })),
      openInteractiveSession: vi.fn(),
    };
    await mountNoSession(api);
    expect(screen.queryByText('터미널 열기')).toBeNull();
    expect(api.openInteractiveSession).not.toHaveBeenCalled();
    expect(api.attachAgentSession).toHaveBeenCalledWith('sess-1');
  });
});

/**
 * #315·#346 — 사람이 이 패널에 타이핑한다. 쓰기 차례는 서버의 `writer` 프레임이 정한다
 * (스펙 §5-2 결정 2 — 마지막 attach 가 writer). 화면 쪽이 지켜야 하는 것 세 가지:
 *   1. writer 통지를 받은 창의 타이핑만 소켓으로 나간다.
 *   2. 통지가 **한 번도 안 오면**(구 서버) 아무것도 보내지 않는다 — 4방향 호환의 절반.
 *   3. 강등(writer:false)이 오면 그 순간부터 다시 보내지 않고, 왜인지가 화면에 있다.
 */
describe('#315 writer 인 창만 친다 — 차례는 서버가 정한다', () => {
  const mountPanel = async () => {
    let opts: { onInput?: (data: string) => void } | undefined;
    setTerminalSinkFactory((_el, o) => {
      opts = o;
      return { write: () => { /* 이 describe 는 출력이 아니라 입력을 본다 */ }, dispose: () => {} };
    });
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => [session()]),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_x', session: session() })),
    };
    setController({ api } as unknown as Controller);
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    render(<TerminalPanel />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    return { sinkOpts: () => opts };
  };

  it('writer 통지를 받은 창의 타이핑이 input 프레임으로 나간다', async () => {
    const { sinkOpts } = await mountPanel();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: true, resize: true, reason: null }); });

    // xterm 이 키를 넘기는 것을 흉내낸다. 제어 시퀀스를 섞는다 — 글자만 보내면
    // 인코딩이 깨져도 통과한다.
    await act(async () => { sinkOpts()!.onInput!('\x1b[Ayes\r'); });

    expect(FakeSocket.last!.sent).toHaveLength(1);
    const frame = JSON.parse(FakeSocket.last!.sent[0]!) as { type: string; data: string };
    expect(frame.type).toBe('input');
    expect(Buffer.from(frame.data, 'base64').toString('utf8')).toBe('\x1b[Ayes\r');
    // 차례가 있다는 사실도 화면에 있다 — 두 창을 쓰는 사람이 어느 쪽이 살아 있는지
    // 여기서 읽는다.
    expect(screen.getByTestId('writer-note').textContent).toContain('입력 가능');
  });

  it('writer 프레임이 한 번도 안 오면(구 서버) 아무것도 보내지 않는다', async () => {
    const { sinkOpts } = await mountPanel();
    // 통지 없이 바로 친다 — 구 서버는 writer 프레임을 모르고, 그때 보낸 input 은 서버가
    // 해석하지 못한다. 보내지 않는 것이 "자연스러운 읽기 전용 저하"다(스펙 §5-2 결정 2).
    await act(async () => { sinkOpts()!.onInput!('hello\r'); });
    expect(FakeSocket.last!.sent).toEqual([]);
  });

  it('강등(writer:false)이 오면 그 뒤의 타이핑은 나가지 않고 이유가 화면에 있다', async () => {
    const { sinkOpts } = await mountPanel();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: true, resize: true, reason: null }); });
    await act(async () => { sinkOpts()!.onInput!('a'); });
    expect(FakeSocket.last!.sent).toHaveLength(1);

    // 다른 창이 attach 해 서버가 이 창을 강등시켰다.
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' }); });
    await act(async () => { sinkOpts()!.onInput!('b'); });

    // 강등 뒤에 친 것은 나가지 않는다 — state 가 아니라 ref 가 가드해야 이 순간이 잡힌다.
    expect(FakeSocket.last!.sent).toHaveLength(1);
    // 이유가 보인다. 비활성만 하고 이유를 안 적으면 사람은 고장으로 읽는다.
    expect(screen.getByTestId('writer-note').textContent).toContain('읽기 전용');
    expect(screen.getByTestId('writer-note').textContent).toContain('다른 창');
  });
});

/**
 * #335 — 패널 크기가 PTY 크기가 된다. 화면 쪽 절반이다:
 *   1(클라이언트 절반). writer 패널의 크기가 attach 소켓으로 나간다.
 *   3. **writer 가 아닌 패널의 크기는 아무것도 안 바꾼다** — 화면이 그 값을 버린다.
 *
 * #346(writer 규칙) 이후 판정 주체가 canInput(attach 시점 고정)에서 writer 통지(차례)로
 * 옮겨졌다 — "읽기 전용은 아무것도 바꾸지 않는다"는 원 근거는 그대로다. 이것만으로 3 을
 * 단언했다고 하면 안 된다(`#315` 에서 실측된 함정). 브라우저가 소켓에 직접 프레임을
 * 보내는 경로는 이 테스트가 못 지나고, 그 절반은 서버 쪽 `agentResize.test.ts` 의
 * `#335-2` 가 실제 소켓으로 잰다.
 */
describe('#335 writer 의 폭이 PTY 폭이 되고, 읽기 전용 창의 폭은 아무것도 안 바꾼다', () => {
  const mountPanel = async () => {
    let opts: TerminalSinkOptions | undefined;
    const refit = vi.fn();
    setTerminalSinkFactory((_el, o) => {
      opts = o;
      return { write: () => { /* 이 describe 는 출력이 아니라 크기를 본다 */ }, refit, dispose: () => {} };
    });
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => [session()]),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_x', session: session() })),
    };
    setController({ api } as unknown as Controller);
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      // #339 이후 대상은 3필드다 — `session()` 기본값(a1/c1/m1)과 일치해야 패널이 붙는다.
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    render(<TerminalPanel />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    return { sinkOpts: () => opts, refit };
  };

  it('writer 패널의 크기가 attach 소켓에 resize 프레임으로 나간다', async () => {
    const { sinkOpts } = await mountPanel();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: true, resize: true, reason: null }); });

    // 터미널이 컨테이너에 맞춘 결과를 알려 오는 것을 흉내낸다.
    await act(async () => { sinkOpts()!.onResize!(100, 30); });

    expect(FakeSocket.last!.sent).toHaveLength(1);
    const frame = JSON.parse(FakeSocket.last!.sent[0]!) as { type: string; cols: number; rows: number };
    expect(frame).toEqual({ type: 'resize', cols: 100, rows: 30 });
  });

  it('writer 통지가 없으면(구 서버 포함) 크기를 아무 데도 보내지 않는다', async () => {
    const { sinkOpts } = await mountPanel();

    // **가드가 값을 버린다.** writer 규칙에서는 배선 자체는 항상 있고(차례가 언제든
    // 올 수 있다) 가드가 최신 차례를 읽는다 — 읽기 전용은 아무것도 바꾸지 않는다.
    await act(async () => { sinkOpts()!.onResize!(40, 10); });
    // 소켓으로 아무것도 나가지 않았다.
    expect(FakeSocket.last!.sent).toEqual([]);
  });

  it('승격 직후 refit 으로 자기 크기를 한 번 보고한다 — 승격 전의 보고는 버려졌다', async () => {
    const { refit } = await mountPanel();
    expect(refit).not.toHaveBeenCalled();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: true, resize: true, reason: null }); });
    // 스펙 §5 "attach 시 writer 의 크기로 resize" — 이 재보고가 없으면 PTY 가 이전
    // writer(또는 spawn 기본값)의 크기로 남는다.
    expect(refit).toHaveBeenCalledTimes(1);
    // 강등은 재보고할 것이 없다.
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' }); });
    expect(refit).toHaveBeenCalledTimes(1);
  });
});

describe('터미널 T2 — 폭을 못 정하는 창은 서버가 알려 준 PTY 크기로 그린다', () => {
  const mountPanel = async () => {
    let opts: TerminalSinkOptions | undefined;
    const follow = vi.fn();
    setTerminalSinkFactory((_el, o) => {
      opts = o;
      return { write: () => {}, refit: () => {}, follow, dispose: () => {} };
    });
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      // 두 번째 세션은 갈아타기 시험(security n1)용이다.
      agentSessions: vi.fn(async () => [session(), session({ sessionId: 'sess-2', threadRootId: 'm2' })]),
      attachAgentSession: vi.fn(async (id: string) => ({
        ticket: `murt_${id}`, session: id === 'sess-2' ? session({ sessionId: 'sess-2', threadRootId: 'm2' }) : session(),
      })),
    };
    setController({ api } as unknown as Controller);
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    render(<TerminalPanel />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    return { sinkOpts: () => opts, follow };
  };

  it('읽기 전용 창은 받은 크기로 따라가고, 폭의 주인이 되면 자기 크기로 돌아온다', async () => {
    const { follow } = await mountPanel();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' }); });
    await act(async () => { FakeSocket.last!.deliver({ type: 'size', cols: 180, rows: 50 }); });
    expect(follow).toHaveBeenLastCalledWith({ cols: 180, rows: 50 });
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: true, resize: true, reason: null }); });
    expect(follow).toHaveBeenLastCalledWith(null);
    // 주인은 크기 통지를 받아도(자기가 정한 값이다) 따라가지 않는다.
    follow.mockClear();
    await act(async () => { FakeSocket.last!.deliver({ type: 'size', cols: 90, rows: 30 }); });
    expect(follow).not.toHaveBeenCalled();
  });

  it('강등되면 그때까지 받은 크기로 곧장 따라간다', async () => {
    const { follow } = await mountPanel();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: true, resize: true, reason: null }); });
    await act(async () => { FakeSocket.last!.deliver({ type: 'size', cols: 150, rows: 40 }); });
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' }); });
    expect(follow).toHaveBeenLastCalledWith({ cols: 150, rows: 40 });
  });

  it('범위 밖 크기(0·1001·소수)는 버린다 — 서버를 믿더라도 xterm 버퍼 상한', async () => {
    const { follow } = await mountPanel();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' }); });
    follow.mockClear();
    for (const [cols, rows] of [[0, 40], [1001, 40], [120.5, 40], [120, 5000]]) {
      await act(async () => { FakeSocket.last!.deliver({ type: 'size', cols, rows }); });
    }
    expect(follow).not.toHaveBeenCalled();
  });

  it('다른 세션으로 다시 붙으면 앞 세션의 크기로 그리지 않는다(security n1)', async () => {
    const { follow } = await mountPanel();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' }); });
    await act(async () => { FakeSocket.last!.deliver({ type: 'size', cols: 180, rows: 50 }); });
    expect(follow).toHaveBeenLastCalledWith({ cols: 180, rows: 50 });
    const first = FakeSocket.last;
    // 같은 패널이 다른 스레드의 세션으로 갈아탄다 — 새 세션의 writer 가 size 보다 먼저 온다.
    await act(async () => {
      useAppStore.getState().set({ terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm2' } });
    });
    for (let k = 0; k < 5; k += 1) await act(async () => { await Promise.resolve(); });
    expect(FakeSocket.last).not.toBe(first);
    follow.mockClear();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' }); });
    expect(follow).toHaveBeenLastCalledWith(null);
  });

  it('남의 크기로 그릴 때만 배지에 그 크기를 덧붙인다', async () => {
    const { sinkOpts } = await mountPanel();
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: false, reason: 'other-writer' }); });
    expect(screen.queryByTestId('terminal-follow-note')).toBeNull();
    await act(async () => { sinkOpts()!.onFollow!({ cols: 120, rows: 40, fontSize: 13, scroll: false, differs: false }); });
    expect(screen.queryByTestId('terminal-follow-note')).toBeNull();
    await act(async () => { sinkOpts()!.onFollow!({ cols: 120, rows: 40, fontSize: 10, scroll: false, differs: true }); });
    expect(screen.getByTestId('terminal-follow-note').textContent).toContain('120×40');
  });
});

/**
 * #369 — 진행 중인 멘션 턴은 관찰 전용이고, 화면이 **왜**인지 말한다.
 *
 * 이 결함의 본체는 "입력이 안 간다"가 아니라 **화면이 거짓말을 했다**는 것이다: 사람이
 * 입력 가능 상태를 보고 타이핑하는데 바이트가 조용히 사라졌다. 그래서 여기서 지키는 것은
 * 세 가지다 — 못 친다는 것, 커서가 깜빡이지 않는다는 것(입력창 비활성), 그리고 **왜**가
 * 글로 있다는 것. 셋 중 마지막이 빠지면 "눌러도 아무 일이 없는 버튼"이 그대로 남는다.
 *
 * 그리고 **폭은 계속 나간다**(#335 회귀 금지). 관찰 전용 창도 폭의 주인이다 — 여기서
 * 폭까지 막으면 진행 중인 턴을 보는 화면이 러너의 spawn 기본값(120x40)에 갇혀 접힌다.
 */
describe('#369 관찰 전용 세션 — 못 치는 이유가 화면에 있다', () => {
  const mountPanel = async () => {
    let opts: { onInput?: (data: string) => void; onResize?: (c: number, r: number) => void } | undefined;
    const readOnly: boolean[] = [];
    setTerminalSinkFactory((_el, o) => {
      opts = o;
      return {
        write: () => { /* 이 describe 는 출력이 아니라 개입 가능 여부를 본다 */ },
        setReadOnly: (v: boolean) => { readOnly.push(v); },
        dispose: () => {},
      };
    });
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      // 진행 중인 멘션 턴이다 — 러너가 "이 세션은 입력을 받을 수 없다"로 announce 한 것.
      agentSessions: vi.fn(async () => [session({ acceptsInput: false, mode: 'mention' })]),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_x', session: session({ acceptsInput: false }) })),
    };
    setController({ api } as unknown as Controller);
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    render(<TerminalPanel />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    return { sinkOpts: () => opts, readOnly };
  };

  it('입력창이 비활성이고, 왜 못 치는지가 화면에 적혀 있다', async () => {
    const { sinkOpts, readOnly } = await mountPanel();
    // **첫 writer 프레임이 오기 전부터 접혀 있다**(#369). 서버의 통지는 소켓이 붙은 뒤에
    // 오므로, 그 전까지 커서가 깜빡이면 화면이 그 동안 "칠 수 있다"고 말한다.
    expect(readOnly[0]).toBe(true);
    await act(async () => {
      FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: true, reason: 'observe-only' });
    });

    // 쳐도 나가지 않는다.
    await act(async () => { sinkOpts()!.onInput!('yes\r'); });
    expect(FakeSocket.last!.sent).toEqual([]);

    // 입력창 자체가 비활성이다 — 가드가 바이트를 버리는 것만으로는 커서가 계속 깜빡여
    // "칠 수 있다"로 보인다.
    expect(readOnly.at(-1)).toBe(true);

    // **이유가 있다.** "관찰 전용"만 적으면 임의의 제약으로 읽혀 "왜 안 되냐"가 다시
    // 결함으로 올라온다 — 프롬프트를 파일로 받는다는 사실이 이 제약의 전부다.
    const note = screen.getByTestId('writer-note');
    expect(note.getAttribute('data-writer-reason')).toBe('observe-only');
    expect(note.textContent).toContain('관찰 전용');
    expect(note.textContent).toContain('프롬프트를 파일로');
    // 다른 창 탓으로 돌리지 않는다 — 아무도 안 붙었는데 없는 사람을 만들어 내면 안 된다.
    expect(note.textContent).not.toContain('다른 창');
  });

  it('관찰 전용이어도 폭은 나간다 — resize 는 stdin 과 무관하다 (#335 회귀 금지)', async () => {
    const { sinkOpts } = await mountPanel();
    await act(async () => {
      FakeSocket.last!.deliver({ type: 'writer', writer: false, resize: true, reason: 'observe-only' });
    });

    await act(async () => { sinkOpts()!.onResize!(100, 30); });

    expect(FakeSocket.last!.sent).toHaveLength(1);
    expect(JSON.parse(FakeSocket.last!.sent[0]!)).toEqual({ type: 'resize', cols: 100, rows: 30 });
  });
});

/**
 * #141 배선 — 진입점과 패널이 **앱에서 실제로 닿는가**.
 *
 * 위의 두 describe 는 `TerminalChip`·`TerminalPanel` 을 손으로 props 를 넘겨 띄운다.
 * 그것만으로는 두 컴포넌트가 앱 트리에 **연결돼 있지 않아도** 전부 초록이다 — 실측했다:
 * `MessageItem` 의 `<TerminalChip>` 한 줄과 `Workspace` 의 `<TerminalPanel>` 한 줄을
 * 각각 지워도 데스크탑 테스트 879건이 모두 통과했다. 그러면 이 기능은 코드로는 존재하고
 * 앱에서는 없는 상태가 되고, 회귀선은 그것을 한마디도 말하지 않는다.
 *
 * 그래서 여기서는 `Workspace` 를 통째로 띄워, 메시지 행의 칩을 눌러 패널이 열리는
 * **한 경로**를 끝까지 지난다.
 */
describe('#141 배선 — Workspace 에서 칩을 눌러 패널이 열린다', () => {
  const mountApp = (extra: Record<string, unknown> = {}, api = fakeApi()) => {
    setController({
      api,
      openChannel: vi.fn().mockResolvedValue(undefined),
      openThread: vi.fn(), closeThread: vi.fn(), startDm: vi.fn(), logout: vi.fn(),
      notifyTyping: vi.fn(), refreshAccounts: vi.fn().mockResolvedValue(undefined),
      send: vi.fn(), loadOlder: vi.fn(),
      goBack: vi.fn().mockResolvedValue(false), goForward: vi.fn().mockResolvedValue(false),
    } as unknown as Controller);
    setTerminalSinkFactory(() => ({ write: () => { /* 배선만 본다 */ }, dispose: () => { /* 같음 */ } }));
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { u1: acc('u1', 'owner'), a1: agent('a1', 'forge', 'u1'), a2: agent('a2', 'other', 'u9') },
      channels: [chan('c1', 'general')],
      connected: true,
      activeChannelId: 'c1',
      ...extra,
    });
    return render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
  };

  it('내가 소유한 에이전트의 메시지 행에 칩이 있고, 누르면 터미널 패널이 열린다', async () => {
    const api = fakeApi({ agentSessions: vi.fn(async () => [session({ agentAccountId: 'a1' })]) });
    mountApp({ messages: { c1: [msg('m1', 'c1', 1, '다 됐다', 'a1')] } }, api);

    // 패널은 아직 없다 — 칩을 누르기 전에 열려 있으면 이 테스트가 아무것도 지키지 않는다.
    expect(screen.queryByLabelText('에이전트 터미널')).toBeNull();

    await act(async () => { screen.getByText('터미널 보기').click(); });

    // 패널이 실제로 트리에 붙었다 — `Workspace` 가 `TerminalPanel` 을 렌더한다는 뜻이다.
    expect(screen.getByLabelText('에이전트 터미널')).toBeTruthy();
    // 그리고 그 패널이 세션을 물어 소켓까지 열었다 — 칩 → 스토어 → 패널 → attach 가
    // 한 경로로 이어져 있다는 뜻이고, 그것이 이 배선 테스트가 지키려는 전부다.
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(api.agentSessions).toHaveBeenCalled();
    expect(FakeSocket.last).not.toBeNull();
  });

  it('남이 소유한 에이전트의 메시지 행에는 앱 어디에도 칩이 없다', () => {
    mountApp({ messages: { c1: [msg('m1', 'c1', 1, '다 됐다', 'a2')] } });
    expect(screen.queryByText('터미널 보기')).toBeNull();
  });

  it('사람이 쓴 메시지 행에는 칩이 없다', () => {
    mountApp({ messages: { c1: [msg('m1', 'c1', 1, '안녕', 'u1')] } });
    expect(screen.queryByText('터미널 보기')).toBeNull();
  });
});

/**
 * #339 — 칩·패널은 스레드에 스코프된다.
 *
 * 세션은 (에이전트, 스레드)당 하나라(스펙 §5), 같은 에이전트가 스레드 여럿에서 동시에
 * 턴을 돌 수 있다. 예전 상태(`terminalAgentId` 하나)에서는 패널이 에이전트 일치만 보고
 * **임의의 첫 세션**에 붙었다 — A 스레드에서 눌렀는데 B 스레드의 PTY 가 열렸다. 여기서
 * 지키는 것은 두 문장이다: 칩은 눌린 메시지의 스레드 세션을 고르고, 다른 스레드의
 * 세션에는 붙지 않는다.
 */
describe('#339 칩·패널은 스레드에 스코프된다 — 같은 에이전트 다중 세션', () => {
  const mountApp = (extra: Record<string, unknown> = {}, api = fakeApi()) => {
    setController({
      api,
      openChannel: vi.fn().mockResolvedValue(undefined),
      openThread: vi.fn(), closeThread: vi.fn(), startDm: vi.fn(), logout: vi.fn(),
      notifyTyping: vi.fn(), refreshAccounts: vi.fn().mockResolvedValue(undefined),
      send: vi.fn(), loadOlder: vi.fn(),
      goBack: vi.fn().mockResolvedValue(false), goForward: vi.fn().mockResolvedValue(false),
    } as unknown as Controller);
    setTerminalSinkFactory(() => ({ write: () => { /* 스코프만 본다 */ }, dispose: () => { /* 같음 */ } }));
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { u1: acc('u1', 'owner'), a1: agent('a1', 'forge', 'u1') },
      channels: [chan('c1', 'general')],
      connected: true,
      activeChannelId: 'c1',
      ...extra,
    });
    return render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
  };

  it('칩은 눌린 메시지의 스레드 세션을 고른다 — 같은 에이전트의 다른 스레드 세션이 앞에 있어도', async () => {
    // 같은 에이전트 a1 의 세션 셋: 첫 스레드(m1) · 다른 채널의 같은 스레드 id(c9/m2) ·
    // 눌릴 스레드(m2). 목록 순서가 함정이다 — 에이전트 일치만 보면 sess-A 에 붙고,
    // 채널을 안 보면 sess-X 에 붙는다. 정답은 sess-B 하나뿐이다.
    const sessions = [
      session({ sessionId: 'sess-A', threadRootId: 'm1' }),
      session({ sessionId: 'sess-X', channelId: 'c9', threadRootId: 'm2' }),
      session({ sessionId: 'sess-B', threadRootId: 'm2' }),
    ];
    const api = fakeApi({ agentSessions: vi.fn(async () => sessions) });
    // 채널 최상위 멘션 둘 = 스레드 둘. 앵커는 각 메시지 자신이다(#98).
    mountApp({ messages: { c1: [msg('m1', 'c1', 1, '첫 스레드', 'a1'), msg('m2', 'c1', 2, '둘째 스레드', 'a1')] } }, api);

    // 두 번째 행(m2)의 칩을 누른다 — 행은 seq 순이므로 인덱스 1 이 m2 다.
    await act(async () => { screen.getAllByText('터미널 보기')[1]!.click(); });
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    // 칩이 앵커식으로 target 을 채웠고(최상위라 자기 자신이 루트),
    expect(useAppStore.getState().terminalTarget).toEqual({ agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm2' });
    // 패널이 세 필드 일치로 **그 스레드의** 세션에 붙었다.
    expect(api.attachAgentSession).toHaveBeenCalledTimes(1);
    expect(api.attachAgentSession).toHaveBeenCalledWith('sess-B');
  });

  it('스레드 안 메시지의 칩은 자기 id 가 아니라 스레드 루트를 앵커로 채운다', async () => {
    useAppStore.getState().set({ me: acc('u1', 'owner') });
    render(<TerminalChip
      account={agent('a1', 'forge', 'u1')}
      message={msg('m7', 'c1', 7, '진행 중', 'a1', { threadRootId: 't1' })}
    />);
    await act(async () => { screen.getByText('터미널 보기').click(); });
    // m7 을 앵커로 쓰면 러너의 세션 키(스레드 루트)와 어긋나 패널이 세션을 못 찾는다.
    expect(useAppStore.getState().terminalTarget).toEqual({ agentAccountId: 'a1', channelId: 'c1', threadRootId: 't1' });
  });

  it('다른 스레드의 세션이나 스레드 미상(null) 세션에는 붙지 않는다', async () => {
    // target 은 m1 스레드인데 목록에는 m2 세션과 threadRootId 미상 세션뿐이다.
    // 예전처럼 에이전트 일치만 보면 여기서 sess-B 에 붙는다 — 그것이 이 이슈의 결함이다.
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => [
        session({ sessionId: 'sess-B', threadRootId: 'm2' }),
        session({ sessionId: 'sess-N', threadRootId: null }),
      ]),
      attachAgentSession: vi.fn(),
      // 일치하는 세션이 없으니 패널은 **자기 스레드의** 터미널을 새로 연다(2026-09-09).
      openInteractiveSession: vi.fn(async () => ({ ticket: 'murt_m1', session: session() })),
    };
    setController({ api } as unknown as Controller);
    setTerminalSinkFactory(() => ({ write: () => { /* 붙지 않아야 한다 */ }, dispose: () => { /* 같음 */ } }));
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    render(<TerminalPanel />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    // attach 자체가 없어야 한다 — 엉뚱한 세션의 티켓을 받는 순간 이미 결함이다.
    expect(api.attachAgentSession).not.toHaveBeenCalled();
    // 그리고 새로 여는 것도 **m1 스레드의** 터미널이다. 여기에 m2 나 null 이 실리면
    // 스코프가 조회에서만 지켜지고 열기에서 새는 셈이다.
    expect(api.openInteractiveSession).toHaveBeenCalledWith('a1', 'c1', 'm1');
  });

  it('헤더가 어느 채널·스레드의 터미널인지 적는다', async () => {
    const api = fakeApi({ agentSessions: vi.fn(async () => [session()]) });
    setController({ api } as unknown as Controller);
    setTerminalSinkFactory(() => ({ write: () => { /* 헤더만 본다 */ }, dispose: () => { /* 같음 */ } }));
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      channels: [chan('c1', 'general')],
      messages: { c1: [msg('m1', 'c1', 1, '배포 준비', 'a1')] },
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    render(<TerminalPanel />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    // 채널 이름과 스레드 루트 본문이 함께 보인다 — 같은 에이전트의 터미널이 여럿일 수
    // 있으니, 지금 보는 화면이 어느 스레드의 것인지 헤더가 말해야 한다.
    expect(screen.getByTestId('terminal-scope').textContent).toBe('#general · 배포 준비');
  });
});

/**
 * 2026-10-09 — **터미널 창에서 턴을 끝낸다.** 예전에는 이 창에 손잡이가 없어 사람이 TUI 에
 * Ctrl-C 를 두 번 쳐야 했다. 관제탑의 `조종 끝내기`·`멈추기` 와 같은 문(`cancelAgentTurns`)을
 * 연다 — 다른 길을 새로 내면 같은 일에 손잡이가 둘이 된다.
 */
describe('터미널 창의 턴 끝내기', () => {
  const mount = async (attached: AgentSessionView, cancelAgentTurns = vi.fn(async () => true)) => {
    const written: string[] = [];
    setTerminalSinkFactory(() => ({
      write: (bytes) => written.push(Buffer.from(bytes).toString('utf8')),
      dispose: () => {},
    }));
    const api = {
      baseUrl: 'http://localhost:8080', accessUrl: 'http://localhost:8080',
      agentSessions: vi.fn(async () => [attached]),
      attachAgentSession: vi.fn(async () => ({ ticket: 'murt_x', session: attached })),
      openInteractiveSession: vi.fn(),
    };
    setController({ api, cancelAgentTurns } as unknown as Controller);
    useAppStore.getState().set({
      me: acc('u1', 'owner'),
      accounts: { a1: agent('a1', 'forge', 'u1') },
      terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: 'm1' },
    });
    render(<TerminalPanel />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    return { written, cancelAgentTurns };
  };

  it('조종 중인 턴은 「조종 끝내기」 → 확인 → 그 세션 id 로 cancelAgentTurns', async () => {
    const { cancelAgentTurns } = await mount(session({ mode: 'interactive' }));
    // 돌고 있다는 프레임이 오기 전에는 버튼이 없다 — 끝난 턴에 선 버튼은 눌러도 아무 일이 없다.
    expect(screen.queryByTestId('terminal-end-turn')).toBeNull();
    await act(async () => { FakeSocket.last!.deliver({ type: 'status', state: 'running' }); });
    const button = screen.getByTestId('terminal-end-turn');
    expect(button.textContent).toBe('조종 끝내기');
    // 확인 없이는 보내지 않는다 — 바로 옆이 `닫기` 라 헷갈려 누른 한 번이 하네스를 죽인다.
    await act(async () => { button.click(); });
    expect(cancelAgentTurns).not.toHaveBeenCalled();
    await act(async () => { within(screen.getByRole('dialog')).getByRole('button', { name: '조종 끝내기' }).click(); });
    expect(cancelAgentTurns).toHaveBeenCalledWith(['sess-1']);
    expect(screen.getByTestId('terminal-end-turn').textContent).toBe('끝내는 중…');
    expect((screen.getByTestId('terminal-end-turn') as HTMLButtonElement).disabled).toBe(true);
  });

  it('멘션 턴(모드 모름 포함)은 관제탑처럼 「멈추기」', async () => {
    await mount(session());
    await act(async () => { FakeSocket.last!.deliver({ type: 'status', state: 'running' }); });
    expect(screen.getByTestId('terminal-end-turn').textContent).toBe('멈추기');
  });

  it('보내기가 실패하면 버튼이 다시 풀린다', async () => {
    await mount(session({ mode: 'interactive' }), vi.fn(async () => false));
    await act(async () => { FakeSocket.last!.deliver({ type: 'status', state: 'running' }); });
    await act(async () => { screen.getByTestId('terminal-end-turn').click(); });
    await act(async () => { within(screen.getByRole('dialog')).getByRole('button', { name: '조종 끝내기' }).click(); });
    await act(async () => { await Promise.resolve(); });
    expect((screen.getByTestId('terminal-end-turn') as HTMLButtonElement).disabled).toBe(false);
  });

  it('턴이 끝나면 버튼이 사라지고 xterm 의 마우스 추적을 내린다', async () => {
    const { written } = await mount(session({ mode: 'interactive' }));
    // 차례를 먼저 받는다 — 그래야 「입력 가능」 줄이 서 있다가 내려가는지를 잰다.
    await act(async () => { FakeSocket.last!.deliver({ type: 'writer', writer: true, resize: true, reason: null }); });
    expect(screen.getByTestId('writer-note').textContent).toBe('입력 가능 — 마지막으로 연 창이 입력을 가진다.');
    await act(async () => { FakeSocket.last!.deliver({ type: 'status', state: 'running' }); });
    await act(async () => { FakeSocket.last!.deliver({ type: 'status', state: 'ended' }); });
    expect(screen.queryByTestId('terminal-end-turn')).toBeNull();
    // TUI 가 끄지 못하고 죽으면 xterm 이 마우스 보고(`ESC[<35;…M`)를 계속 입력으로 낸다(실측).
    const off = written.join('');
    for (const mode of ['1000', '1002', '1003', '1006']) expect(off).toContain(`\x1b[?${mode}l`);
     // 입력을 닫았으니 「입력 가능」 줄이 남으면 거짓말이다(designer #1260 d1).
    const note = screen.getByTestId('writer-note');
    expect(note.getAttribute('data-writer-reason')).toBe('ended');
    expect(note.textContent).toBe('턴이 끝나 입력이 닫혔다.');
    expect(screen.queryByText('입력 가능 — 마지막으로 연 창이 입력을 가진다.')).toBeNull();
  });

  it('조종 확인창은 이 창의 말을 쓴다 — 관제탑의 "터미널이 닫히고"가 아니다', async () => {
    await mount(session({ mode: 'interactive' }));
    await act(async () => { FakeSocket.last!.deliver({ type: 'status', state: 'running' }); });
    await act(async () => { screen.getByTestId('terminal-end-turn').click(); });
    const dialog = screen.getByRole('dialog');
    expect(dialog.textContent).toContain('이 창은 「턴 종료」로 남는다');
    expect(dialog.textContent).not.toContain('터미널이 닫히고');
  });

  it('확인창이 열린 채 턴이 끝나면 겹창이 내려간다 — 남은 확인이 다음 턴을 멈추지 않는다', async () => {
    const { cancelAgentTurns } = await mount(session({ mode: 'interactive' }));
    await act(async () => { FakeSocket.last!.deliver({ type: 'status', state: 'running' }); });
    await act(async () => { screen.getByTestId('terminal-end-turn').click(); });
    expect(screen.getByRole('dialog')).toBeTruthy();
    await act(async () => { FakeSocket.last!.deliver({ type: 'status', state: 'ended' }); });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(cancelAgentTurns).not.toHaveBeenCalled();
  });
});

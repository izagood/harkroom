import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import type { AccountView, AgentView } from '@harkroom/shared';
import { AgentsSettings } from './AgentsSettings';
import { getController, setController, type Controller } from '../../state/controller';
import { resetCommunityRegistry, useActiveStore } from '../../state/communities';
import { usePrefsStore } from '../../state/prefsStore';

/**
 * **언어를 한국어로 고정한다.** 이 파일의 축들은 이 화면의 한국어 문구로 쓰여 있고, 그
 * 문구가 지키는 것은 언어가 아니라 **그 언어로 표현된 규율**이다 — 세 상태(요청 전 ·
 * 미수령 · 수령)를 접지 않는 것, 생사를 단정하지 않는 것. 영어가 원본이 되면서 기본값이
 * 영어가 됐으므로, 한국어를 재려면 한국어라고 말해야 한다.
 *
 * 이 파일은 `describe` 마다 제 훅이 있어 **맨 위에 한 쌍을 더 둔다** — 각 `describe` 의
 * 훅에 끼워 넣으면 새 `describe` 가 그것을 빠뜨린 채 추가된다.
 * 두 언어로 다 뜨는지는 `test/i18n.test.tsx` 가 잰다.
 */
beforeEach(() => { usePrefsStore.getState().setLocale('ko'); });
afterEach(() => { usePrefsStore.getState().setLocale('system'); });

/**
 * #428: 종료 요청 수령(`stopAckedAt`)이 화면에 반영되는지를 잰다.
 *
 * `requestStop` 이 받는 응답에는 `stopAckedAt` 이 없다 — 러너가 요청을 읽어 가는 것은
 * 그 뒤이기 때문이다(실측 4초). 이 테스트가 **응답 하나만 보면** 이 결함을 못 잡는다는
 * 것이 이슈의 지적이었다 — 그래서 여기서는 "요청 직후"와 "그 뒤 갱신"을 **따로** 잰다:
 * 1) 요청 직후 화면은 아직 '아직 읽어 가지 않았다'(두 번째 상태)를 보여야 하고,
 * 2) 그 뒤 목록 재조회가 `stopAckedAt` 을 채운 값을 돌려주면 화면이 '읽어 갔다'
 *    (세 번째 상태)로 바뀌어야 한다.
 */

const AGENT_ID = 'agent-alpha';
const ME_ID = 'admin-1';

function makeAgent(overrides: Partial<AgentView> = {}): AgentView {
  return {
    id: AGENT_ID,
    handle: 'alpha',
    displayName: 'alpha',
    kind: 'agent',
    isAdmin: false,
    ownerAccountId: null,
    disabled: false, deleted: false,
    instructions: '',
    harness: 'claude-code',
    model: null,
    effort: null,
    workingDir: null,
    mentionPermission: 'auto',
    runnerVersion: null,
    stopRequestedAt: null,
    stopAckedAt: null,
    lastTurnAt: null,
    ...overrides,
  } as AgentView;
}

const ME: AccountView = {
  id: ME_ID,
  handle: 'admin',
  displayName: 'admin',
  kind: 'human',
  isAdmin: true, role: 'admin',
  ownerAccountId: null,
  disabled: false, deleted: false,
  status: 'available',
  statusText: null,
  avatarAttachmentId: null,
};

describe('AgentsSettings — 종료 요청 수령 반영(#428)', () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    resetCommunityRegistry();
    useActiveStore.setState({ me: ME, accounts: { [ME_ID]: ME }, connected: true });
  });

  afterEach(() => {
    useActiveStore.setState({ connected: false });
    cleanup();
    vi.useRealTimers();
    setController(null);
  });

  it('요청 직후에는 stopAckedAt 이 없고, 이후 갱신에서 값이 생기면 세 번째 상태로 바뀐다', async () => {
    const requested = makeAgent({
      stopRequestedAt: '2026-09-05T04:01:11.003Z',
      stopAckedAt: null,
    });
    const acked = { ...requested, stopAckedAt: '2026-09-05T04:01:15.245Z' };
    // #493: 마운트 시점은 **중지 전**이어야 한다 — 버튼이 한 자리로 접히면서 이 자리에
    // 어느 버튼이 서는지가 `stopRequestedAt` 으로 갈리기 때문이다. 이 테스트가 누르려는
    // 것은 '중지'이므로 첫 조회는 요청이 없는 값을 돌려줘야 한다(앞 판본은 이미 중지된
    // 값을 돌려주면서 중지 버튼을 눌렀다 — 그때는 버튼이 항상 둘 다 서 있어 드러나지 않았다).
    const fresh = makeAgent();

    let listCall = 0;
    const listAgents = vi.fn(async () => {
      listCall += 1;
      // 첫 조회(마운트)는 중지 전. 그 뒤(폴링)부터는 수령된 값을 돌려준다.
      return [listCall === 1 ? fresh : acked];
    });
    const requestAgentStop = vi.fn(async () => requested);
    const listPats = vi.fn(async () => []);
    const agentMemory = vi.fn(async () => []);
    const agentDefaults = vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null }));

    setController({
      listAgents,
      requestAgentStop,
      listPats,
      agentMemory,
      agentDefaults,
    } as unknown as Controller);

    render(<AgentsSettings />);

    await waitFor(() => expect(listAgents).toHaveBeenCalledTimes(1));

    const pickButton = await screen.findByRole('button', { name: /alpha/ });
    pickButton.click();

    await waitFor(() => expect(screen.getByRole('button', { name: '쉬게 하기' })).toBeTruthy());

    const stopButton = screen.getByRole('button', { name: '쉬게 하기' });
    stopButton.click();

    // 요청 직후: 응답에는 stopAckedAt 이 없다 — 화면은 두 번째 상태(아직 못 읽어감)여야 한다.
    await waitFor(() => expect(requestAgentStop).toHaveBeenCalledTimes(1));
    await waitFor(() => {
      expect(screen.getByText(/쉬라는 말을 아직 받지 못했다/)).toBeTruthy();
    });
    expect(screen.queryByText('쉬는 중')).toBeNull();

    // 그 뒤 갱신(폴링)에서 stopAckedAt 이 채워진 목록이 온다.
    await vi.advanceTimersByTimeAsync(5_000);

    await waitFor(() => {
      expect(screen.getByText('쉬는 중')).toBeTruthy();
    });
    expect(screen.queryByText(/쉬라는 말을 아직 받지 못했다/)).toBeNull();
  });
});

/**
 * #427 → #493: 켜는 길과 끄는 길이 **한 자리**에 있는지.
 *
 * `#427` 의 증상은 "되돌릴 수 없다"가 아니라 "되돌리는 길을 찾을 수 없다"였다 — 사람이
 * "설정에서 껐으니 설정에서 켜겠지"로 읽고 그 자리를 봤는데 없었고, 그래서 DB 를 고치러
 * 갔다. `#485` 는 그 길을 요청 버튼 **옆에** 뒀지만, 이름이 `요청 되돌리기` 라는 서버 API
 * 의 어휘였다. 사람은 "내가 보낸 요청을 취소한다"고 생각하지 않고 "이 에이전트를 다시
 * 켠다"고 생각한다 — 그래서 `#493` 이 버튼 자리를 하나로 접고 이름을 실행/중지로 바꿨다.
 *
 * 단언을 지우지 않고 **이름만 갈아끼운다** — 지우면 이 자리가 통째로 사라져도 초록이 된다.
 * 그래서 재는 것도 그대로 넷이다: 없을 때 보이는 것 / 있을 때 보이는 것 / 수령 뒤에도 있는
 * 것 / 실패를 삼키지 않는 것.
 */
describe('AgentsSettings — 러너 실행·중지 토글(#427, #493)', () => {
  beforeEach(() => {
    resetCommunityRegistry();
    useActiveStore.setState({ me: ME, accounts: { [ME_ID]: ME }, connected: true });
  });

  afterEach(() => {
    useActiveStore.setState({ connected: false });
    cleanup();
    setController(null);
  });

  /**
   * 버튼 자리가 하나라 마운트 뒤에 어느 이름이 서 있는지가 **상태에 따라 다르다.**
   * 그래서 기다릴 이름을 넘겨받는다 — 늘 `쉬게 하기` 를 기다리면 중지가 걸린 에이전트에서
   * 영영 못 찾고, 늘 `러너 실행` 을 기다리면 그 반대가 된다.
   */
  const mount = async (agent: AgentView, extra: Partial<Controller> = {}) => {
    const undoAgentStopRequest = vi.fn(async () => ({ ...agent, stopRequestedAt: null, stopAckedAt: null }));
    const requestAgentStop = vi.fn(async () => agent);
    setController({
      listAgents: vi.fn(async () => [agent]),
      requestAgentStop,
      undoAgentStopRequest,
      listPats: vi.fn(async () => []),
      agentMemory: vi.fn(async () => []),
      agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
      ...extra,
    } as unknown as Controller);

    render(<AgentsSettings />);
    const pickButton = await screen.findByRole('button', { name: /alpha/ });
    pickButton.click();
    const expected = agent.stopRequestedAt ? '다시 일하게 하기' : '쉬게 하기';
    await waitFor(() => expect(screen.getByRole('button', { name: expected })).toBeTruthy());
    return { undoAgentStopRequest, requestAgentStop };
  };

  /**
   * **대조군.** 이것이 없으면 아래 "중지가 걸리면 실행이 보인다"가 "언제나 실행만 보인다"
   * 로도 통과한다 — 한 자리 토글에서 그 실패는 눈에 띄지 않는다.
   */
  it('중지가 걸려 있지 않으면 그 자리에 중지 버튼이 선다 — 실행은 없다', async () => {
    await mount(makeAgent());
    expect(screen.getByRole('button', { name: '쉬게 하기' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: '다시 일하게 하기' })).toBeNull();
  });

  it('중지를 누르면 requestAgentStop 을 부른다 — undo 가 아니다', async () => {
    const { requestAgentStop, undoAgentStopRequest } = await mount(makeAgent());

    screen.getByRole('button', { name: '쉬게 하기' }).click();

    await waitFor(() => expect(requestAgentStop).toHaveBeenCalledWith(AGENT_ID));
    expect(undoAgentStopRequest).not.toHaveBeenCalled();
  });

  it('중지가 걸려 있으면 같은 자리가 실행 버튼이 되고, 누르면 undoAgentStopRequest 를 부른다', async () => {
    const requested = makeAgent({ stopRequestedAt: '2026-09-05T04:01:11.003Z', stopAckedAt: null });
    const { undoAgentStopRequest, requestAgentStop } = await mount(requested);

    // 중지가 걸린 동안에는 중지 버튼이 남아 있으면 안 된다 — 이미 성립한 상태를 다시
    // 시키는 버튼이고, 사람이 "껐는데 왜 또 끄라고 하지"로 읽는다.
    expect(screen.queryByRole('button', { name: '쉬게 하기' })).toBeNull();

    screen.getByRole('button', { name: '다시 일하게 하기' }).click();

    await waitFor(() => expect(undoAgentStopRequest).toHaveBeenCalledWith(AGENT_ID));
    // 실행이 stop 을 부르면 눌렀는데 더 확실히 꺼지는 셈이다 — 방향이 뒤집힌 것을 잡는다.
    expect(requestAgentStop).not.toHaveBeenCalled();

    // 응답으로 온 정의를 그대로 갈아끼우므로 화면이 곧바로 첫 상태로 돌아간다 —
    // 누른 사람이 자기 조작의 결과를 목록 재조회 없이 봐야 한다.
    await waitFor(() => expect(screen.queryByTestId('agent-halt-band')).toBeNull());
    await waitFor(() => expect(screen.getByRole('button', { name: '쉬게 하기' })).toBeTruthy());
    expect(screen.queryByRole('button', { name: '다시 일하게 하기' })).toBeNull();
  });

  it('러너가 읽어 간 뒤에도 실행으로 다시 켤 수 있다 — 그 뒤가 오히려 다시 켤 일이 생기는 자리다', async () => {
    // 수령까지 끝난 상태로 두면 자동 기동이 이 에이전트를 영영 건너뛴다.
    await mount(makeAgent({
      stopRequestedAt: '2026-09-05T04:01:11.003Z', stopAckedAt: '2026-09-05T04:01:15.245Z',
    }));
    expect(screen.getByRole('button', { name: '다시 일하게 하기' })).toBeTruthy();
  });

  /**
   * #493: 버튼은 둘로 접혔지만 **상태 표시는 셋을 가른다.** `stopAckedAt` 이 없는 동안은
   * 요청이 아직 러너에게 닿지 않았다는 뜻이고, 그건 사람이 알아야 할 사실이다 — 접어
   * 버리면 "눌렀는데 왜 안 멈추지"를 알 길이 없다. 두 상태가 같게 보이면 RED 다.
   */
  it('수령 전과 수령 뒤가 화면에서 다르게 보인다 — 버튼이 같아도 상태 표시는 셋을 가른다', async () => {
    const notAcked = makeAgent({ stopRequestedAt: '2026-09-05T04:01:11.003Z', stopAckedAt: null });
    await mount(notAcked);
    expect(screen.getByText(/쉬라는 말을 아직 받지 못했다/)).toBeTruthy();
    expect(screen.queryByText('쉬는 중')).toBeNull();
    cleanup();
    setController(null);

    const acked = makeAgent({
      stopRequestedAt: '2026-09-05T04:01:11.003Z', stopAckedAt: '2026-09-05T04:01:15.245Z',
    });
    await mount(acked);
    expect(screen.getByText('쉬는 중')).toBeTruthy();
    expect(screen.queryByText(/쉬라는 말을 아직 받지 못했다/)).toBeNull();
  });

  it('되돌리지 못하면 사유를 말한다 — 실패를 삼키고 켜진 척하지 않는다', async () => {
    const requested = makeAgent({ stopRequestedAt: '2026-09-05T04:01:11.003Z', stopAckedAt: null });
    await mount(requested, {
      undoAgentStopRequest: vi.fn(async () => { throw new Error('boom'); }),
    } as unknown as Partial<Controller>);

    screen.getByRole('button', { name: '다시 일하게 하기' }).click();

    await waitFor(() => expect(screen.getByText(/다시 일하게 하지 못했다/)).toBeTruthy());
    // 실패했으므로 중지는 그대로 걸려 있어야 한다 — 화면이 켜진 척하면 사람은 다시 눌러 볼
    // 생각을 못 한다.
    expect(screen.getByRole('button', { name: '다시 일하게 하기' })).toBeTruthy();
  });
});

/**
 * 에이전트별 계정 풀 지정.
 *
 * **이 값은 서버로 가지 않는다.** 풀은 이 기기에만 존재하는 자원이므로(디렉터리와 그 안의
 * 자격증명) 서버에 두면 없는 풀을 가리키는 설정이 다른 기기로 전파된다 — 저장소에 같은
 * 판례가 있다("설정값은 기기 로컬이 의미론적으로 맞다"). 그래서 `AgentConfig` 의 다른
 * 필드들과 **저장 경로가 다르고**, 그 사실이 화면에 적혀 있어야 한다: 안 적으면 사용자는
 * 다른 기기에서 안 보이는 것을 버그로 읽는다.
 */
describe('AgentsSettings — 에이전트별 계정 풀', () => {
  const AGENT = makeAgent();
  /** 풀이 없는 하네스. 같은 목록에 함께 둬야 `agentPool` 상태가 동일한 조건에서 비교된다. */
  const CODEX_AGENT = makeAgent({ id: '22222222-2222-4222-8222-222222222222', handle: 'bravo', displayName: 'bravo', harness: 'codex' });
  let invoked: { cmd: string; args?: Record<string, unknown> }[] = [];

  beforeEach(() => {
    resetCommunityRegistry();
    useActiveStore.setState({ me: ME, accounts: { [ME_ID]: ME } });
    invoked = [];
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
        invoked.push({ cmd, args });
        if (cmd === 'claude_accounts_list') {
          return {
            root: '/r', mode: 'pools', defaultPool: 'work',
            agents: {}, strays: [],
            pools: [
              { name: 'work', accounts: [] },
              { name: 'personal', accounts: [] },
            ],
          };
        }
        return {};
      }),
    });
    setController({
      listAgents: vi.fn(async () => [AGENT, CODEX_AGENT]),
      listPats: vi.fn(async () => []),
      agentMemory: vi.fn(async () => ({ profile: null, entries: [] })),
      agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
    } as unknown as Controller);
  });

  afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

  async function openDetail(): Promise<void> {
    render(<AgentsSettings />);
    (await screen.findByRole('button', { name: /alpha/ })).click();
    // 계정 풀은 실행 탭에 있다(A2).
    (await screen.findByTestId('agent-tab-run')).click();
  }

  /**
   * **화면이 거짓말하던 자리**(2026-09-11). 앞 판본은 하네스를 보지 않고 풀 선택을 그렸다 —
   * codex 에이전트에도 claude 풀이 떴고, 사람이 고른 값을 러너는 그대로 버렸다
   * (`mentionTurn` 이 claude 턴에만 계정을 싣는다).
   *
   * **조건을 형제 테스트와 똑같이 둔다.** 같은 `beforeEach` 의 컨트롤러·같은 풀 스냅샷을
   * 쓰고 **클릭하는 에이전트만** 다르다 — 그래서 "선택이 없다"가 풀 조회 실패 때문일
   * 가능성이 구조적으로 배제된다(위 테스트들이 alpha 에서 선택이 보이는 것을 이미 지킨다).
   *
   * 앞 판본은 테스트 안에서 `setController` 로 컨트롤러를 갈아 끼웠는데, 그러면
   * `agentPool.available` 이 거짓이 되어 **선택도 이유 줄도 둘 다 사라졌다** — 그 상태로는
   * 아무것도 증명하지 못한다. 그 함정 때문에 이 테스트가 한 번 빠졌다.
   */
  it('풀이 없는 하네스에는 선택을 그리지 않는다 — 조건은 형제 테스트와 같다', async () => {
    render(<AgentsSettings />);
    (await screen.findByRole('button', { name: /bravo/ })).click();
    // bravo(codex)의 상세가 섰을 때 본다 — 안 하면 "선택이 없다"가 엉뚱한 화면을 본 결과일 수 있다.
    expect(await screen.findByTestId('agent-run-columns')).toBeTruthy();
    expect(screen.getByTestId('agent-header-actions').parentElement!.textContent).toContain('bravo');
    expect(screen.queryByTestId('agent-pool-chain')).toBeNull();
  });


  /** 「＋ 연결 추가」 select. 목록 칸이 그려졌다는 손잡이이기도 하다. */
  const addSelect = () => screen.findByLabelText('＋ 연결 추가') as Promise<HTMLSelectElement>;

  it('실행 묶음에 풀 목록이 있고 비었으면 기본 풀을 쓴다고 말한다', async () => {
    await openDetail();
    await addSelect();
    // 목록이 비면 기본 풀(D5). 그 상태가 말로 서지 않으면 사람은 어느 풀로 도는지 모른다.
    expect(screen.getByTestId('agent-pool-chain-status').textContent).toMatch(/기본 연결 work/);
  });

  it('추가할 풀을 계정 스냅샷에서 읽는다 — 지어내지 않는다', async () => {
    await openDetail();
    const options = [...(await addSelect()).options].map((o) => o.value);
    expect(options).toEqual(['', 'work', 'personal']);
  });

  it('이 기기에만 저장되고, 다음 새 스레드부터 적용된다고 적는다 — 러너 재시작 문구는 없다', async () => {
    // 러너는 5초마다 pools.json 을 다시 읽는다(`createLiveAccountLane`) — "재시작해야 적용"은 틀린 말이다.
    await openDetail();
    await addSelect();
    expect(screen.getByText(/이 기기에만/)).toBeTruthy();
    expect(screen.getByText(/다음 새 스레드부터/)).toBeTruthy();
    expect(screen.queryByText(/다시 시작해야/)).toBeNull();
  });

  it('추가하면 계정 설정 경로로 쓴다 — 에이전트 저장 버튼을 거치지 않는다', async () => {
    await openDetail();
    const { fireEvent } = await import('@testing-library/react');
    fireEvent.change(await addSelect(), { target: { value: 'personal' } });
    await waitFor(() => {
      const call = invoked.find((c) => c.cmd === 'claude_accounts_configure');
      const config = call?.args?.config as { agents?: Record<string, string[]> } | undefined;
      expect(config?.agents).toEqual({ [AGENT.id]: ['personal'] });
    });
  });

  it('↑↓ 로 순서를 바꾸고, 줄이 하나면 ↑↓ 를 그리지 않는다', async () => {
    await openDetail();
    const { fireEvent } = await import('@testing-library/react');
    fireEvent.change(await addSelect(), { target: { value: 'work' } });
    await screen.findByTestId('agent-pool-chain-row-work');
    expect(screen.queryByLabelText('work 을 위로')).toBeNull();
    expect(screen.queryByLabelText('work 을 아래로')).toBeNull();
    fireEvent.change(await addSelect(), { target: { value: 'personal' } });
    await screen.findByTestId('agent-pool-chain-row-personal');
    invoked = [];
    fireEvent.click(screen.getByLabelText('personal 을 위로'));
    await waitFor(() => {
      const call = invoked.find((c) => c.cmd === 'claude_accounts_configure');
      const config = call?.args?.config as { agents?: Record<string, string[]> } | undefined;
      expect(config?.agents).toEqual({ [AGENT.id]: ['personal', 'work'] });
    });
  });

  it('마지막 풀을 빼면 배정 키를 지운다 — 빈 목록을 보내지 않는다', async () => {
    await openDetail();
    const { fireEvent } = await import('@testing-library/react');
    fireEvent.change(await addSelect(), { target: { value: 'personal' } });
    await waitFor(() => expect(invoked.some((c) => c.cmd === 'claude_accounts_configure')).toBe(true));
    invoked = [];
    fireEvent.click(await screen.findByLabelText('personal 을 목록에서 빼기'));
    await waitFor(() => {
      const call = invoked.find((c) => c.cmd === 'claude_accounts_configure');
      const config = call?.args?.config as { agents?: Record<string, string[]> } | undefined;
      expect(config?.agents).toEqual({});
    });
  });

  it('목록 조회가 실패해도 칸을 감추지 않고 왜 못 골랐는지 적는다', async () => {
    // 실패를 "기능 없음"으로 그리면 사람은 이 앱에 그런 기능이 아예 없다고 읽는다.
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      invoke: vi.fn(async (cmd: string) => {
        if (cmd === 'claude_accounts_list') throw new Error('데몬이 죽었다');
        return {};
      }),
    });
    await openDetail();
    expect(await screen.findByTestId('agent-pool-chain')).toBeTruthy();
    await waitFor(() => expect(screen.getByText(/데몬이 죽었다/)).toBeTruthy());
  });

  it('Tauri 표면이 없으면 풀 선택을 그리지 않는다', async () => {
    // 그려 두면 고를 수 있는데 아무 일도 안 난다.
    vi.unstubAllGlobals();
    await openDetail();
    await screen.findByTestId('agent-run-columns');
    expect(screen.queryByTestId('agent-pool-chain')).toBeNull();
  });

  /**
   * **화면이 거짓말하던 자리**(2026-09-11). 앞 판본은 하네스를 보지 않고 풀 선택을 그렸다 —
   * codex 에이전트에도 claude 풀이 떴고, 사람이 고른 값을 러너는 그대로 버렸다
   * (`mentionTurn` 이 claude 턴에만 계정을 싣는다). 배정했다고 믿는 사람과 아무 일도 안
   * 하는 러너 사이에 아무 신호가 없었다.
   *
   * 감추기만 하면 사람이 원인을 지어내므로 **이유를 한 줄 그린다** — 조회 실패를 감추지
   * 않는 위 테스트와 같은 규율이다.
   */
});

/**
 * 만들기 화면의 계정 풀 선택.
 *
 * **왜 상세와 따로 재나:** 두 화면은 쓸 대상이 다르다 — 상세에는 에이전트 id 가 있어
 * 고르는 즉시 데몬에 쓰지만, 만들기에는 id 가 없어 쓸 곳이 없다. 앞 판본은 그 차이를
 * `available` 에 `agentId !== null` 로 접어 넣어 **만들기 화면에서는 칸이 아예 사라졌다** —
 * 사람은 에이전트를 만든 뒤 상세로 다시 들어가야 풀을 고를 수 있었고, 그 사이 러너는
 * 이미 기본 풀로 떠 있었다.
 */
describe('AgentsSettings — 만들 때 계정 풀을 고른다', () => {
  let createAgent: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    resetCommunityRegistry();
    useActiveStore.setState({ me: ME, accounts: { [ME_ID]: ME } });
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      invoke: vi.fn(async (cmd: string) => {
        if (cmd === 'claude_accounts_list') {
          return {
            root: '/r', mode: 'pools', defaultPool: 'work',
            agents: {}, strays: [],
            pools: [{ name: 'work', accounts: [] }, { name: 'personal', accounts: [] }],
          };
        }
        // 이 맥 오퍼레이터가 이 커뮤니티에 등록돼 있다 — 없으면 「이 기기에서 돌린다」가 서지 않고, 이 맥에서 돌지
        // 않을 에이전트의 풀 칸은 감춘다(풀 ↔ 이 맥 배정).
        if (cmd === 'operator_agents_list') {
          return { communities: [{ baseUrl: 'https://c.test', registered: true, operatorId: 'op-mac', agents: {} }] };
        }
        return {};
      }),
    });
    createAgent = vi.fn(async () => ({
      agent: makeAgent({ id: 'agent-new', handle: 'beta' }), poolError: null,
    }));
    setController({
      api: { baseUrl: 'https://c.test' },
      listAgents: vi.fn(async () => []),
      listPats: vi.fn(async () => []),
      agentMemory: vi.fn(async () => ({ profile: null, entries: [] })),
      agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
      createAgent,
    } as unknown as Controller);
  });

  afterEach(() => { cleanup(); vi.unstubAllGlobals(); setController(null); });

  async function openCreate(): Promise<void> {
    render(<AgentsSettings />);
    (await screen.findByTestId('agent-create')).click();
    /*
      **기본값이 온 뒤에야 폼이 있다.** 그 전까지 오른쪽 칸은 「기본값을 불러오는 중…」
      상자 하나가 전부다(`AgentsSettings.tsx`). 그래서 곧바로 필드를 찾아 나서면
      `findBy*` 의 기본 1초 창 안에 `agentDefaults` 프로미스가 안 풀린 CI 에서 빨개진다 —
      실측(2026-09-10, PR #748): 로컬 4회·전체 2767개 초록인데 CI 에서 한 번 죽었고
      코드를 고치지 않은 재실행은 초록이었다. 창을 늘리는 대신 **기다릴 것을 기다린다.**
    */
    await waitFor(() => expect(screen.queryByTestId('agent-defaults-box')).toBeNull());
  }

  it('만들기 화면에도 풀 목록이 있다 — 만든 뒤 상세로 다시 들어가게 만들지 않는다', async () => {
    await openCreate();
    const add = await screen.findByLabelText('＋ 연결 추가') as HTMLSelectElement;
    expect([...add.options].map((o) => o.value)).toEqual(['', 'work', 'personal']);
  });

  it('고른 순서를 생성 호출에 실어 보낸다 — 러너가 뜨기 전에 쓰여야 첫 러너가 그 풀로 돈다', async () => {
    await openCreate();
    const { fireEvent } = await import('@testing-library/react');
    fireEvent.change(await screen.findByLabelText('＋ 연결 추가'), { target: { value: 'personal' } });
    await screen.findByTestId('agent-pool-chain-row-personal');
    fireEvent.change(screen.getByLabelText('＋ 연결 추가'), { target: { value: 'work' } });
    await screen.findByTestId('agent-pool-chain-row-work');
    fireEvent.change(screen.getByLabelText('에이전트 이름'), { target: { value: 'beta' } });
    screen.getByRole('button', { name: '에이전트 만들기' }).click();

    await waitFor(() => expect(createAgent).toHaveBeenCalled());
    expect(createAgent.mock.calls[0]![1]).toEqual({
      claudePools: ['personal', 'work'], localOperator: { baseUrl: 'https://c.test', operatorId: 'op-mac' },
    });
  });

  it('기본 풀 사용이면 아무것도 실어 보내지 않는다', async () => {
    await openCreate();
    const { fireEvent } = await import('@testing-library/react');
    fireEvent.change(screen.getByLabelText('에이전트 이름'), { target: { value: 'beta' } });
    screen.getByRole('button', { name: '에이전트 만들기' }).click();

    await waitFor(() => expect(createAgent).toHaveBeenCalled());
    expect(createAgent.mock.calls[0]![1]).toEqual({ localOperator: { baseUrl: 'https://c.test', operatorId: 'op-mac' } });
  });

  /** 기본값 화면에 하네스 칸이 없어도(설정 10판) 함께 저장된 짝이 새 에이전트에 그대로 실린다. */
  it('기본값의 모델과 그 서비스가 새 에이전트에 짝으로 실린다', async () => {
    setController({
      api: { baseUrl: 'https://c.test' },
      listAgents: vi.fn(async () => []), listPats: vi.fn(async () => []),
      agentMemory: vi.fn(async () => ({ profile: null, entries: [] })),
      agentDefaults: vi.fn(async () => ({ harness: 'codex', model: 'gpt-x', effort: 'high' })),
      createAgent,
    } as unknown as Controller);
    await openCreate();
    const { fireEvent } = await import('@testing-library/react');
    fireEvent.change(await screen.findByLabelText('에이전트 이름'), { target: { value: 'beta' } });
    screen.getByRole('button', { name: '에이전트 만들기' }).click();
    await waitFor(() => expect(createAgent).toHaveBeenCalled());
    expect(createAgent.mock.calls[0]![0]).toMatchObject({ handle: 'beta', harness: 'codex', model: 'gpt-x', effort: 'high' });
  });

  it('풀 배정만 실패하면 생성 실패라고 말하지 않는다', async () => {
    // 만들어진 것은 만들어진 것이다 — "만들지 못했다"로 적으면 사람은 다시 만들고, 같은
    // 핸들이 둘이 된다. (앞 판본은 여기서 PAT 상자도 봤다 — 생성이 PAT 를 찍던 시절이고,
    // 이제 PAT 는 배정된 오퍼레이터가 받아 간다.)
    createAgent = vi.fn(async () => ({
      agent: makeAgent({ id: 'agent-new', handle: 'beta' }),
      poolError: '데몬이 죽었다',
    }));
    setController({
      api: { baseUrl: 'https://c.test' },
      listAgents: vi.fn(async () => []),
      listPats: vi.fn(async () => []),
      agentMemory: vi.fn(async () => ({ profile: null, entries: [] })),
      agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
      createAgent,
    } as unknown as Controller);

    await openCreate();
    const { fireEvent } = await import('@testing-library/react');
    fireEvent.change(await screen.findByLabelText('에이전트 이름'), { target: { value: 'beta' } });
    screen.getByRole('button', { name: '에이전트 만들기' }).click();

    await waitFor(() => expect(screen.getByText(/에이전트는 만들어졌지만/)).toBeTruthy());
    expect(screen.queryByText(/만들지 못했다/)).toBeNull();
  });
});


/**
 * 계정 풀 ↔ 이 맥 배정(2026-10-15, 시안 pool_gate v2, alice E1~E4 전부 A).
 *
 * 풀 순서는 이 맥 오퍼레이터가 띄운 러너만 읽는다. 서버 배정이 이 맥이 아니거나 이 맥 설정에 없으면 고친 순서가
 * 아무 데도 쓰이지 않으므로 **잠그고 이유를 띠로** 보인다. 띠의 버튼을 누르면 새로고침 없이 잠금이 풀리는지까지
 * 잰다 — 안 풀리면 사람은 눌러도 안 된다고 읽는다.
 */
describe('AgentsSettings — 계정 풀 ↔ 이 맥 배정', () => {
  const BASE = 'https://c.test';
  const ASSIGNED_HERE = { agentId: AGENT_ID, operatorId: 'op-mac', assignedBy: ME_ID, assignedAt: '2026-10-15T00:00:00Z' };
  const ASSIGNED_VM = { ...ASSIGNED_HERE, operatorId: 'op-vm' };
  let present: boolean;
  let listFails: boolean;
  let invoked: { cmd: string; args?: Record<string, unknown> }[];
  let assignAgentHere: ReturnType<typeof vi.fn>;

  function stub(): void {
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: () => 1,
      invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
        invoked.push({ cmd, args });
        if (cmd === 'claude_accounts_list') {
          return {
            root: '/r', mode: 'pools', defaultPool: 'work', strays: [],
            agents: { [AGENT_ID]: ['work', 'personal'] },
            // 「＋ 연결 추가」가 서려면 순서에 없는 풀이 하나 있어야 한다 — 그 select 가 「고칠 수 있다」의 손잡이다.
            pools: [{ name: 'work', accounts: [] }, { name: 'personal', accounts: [] }, { name: 'spare', accounts: [] }],
          };
        }
        if (cmd === 'operator_agents_list') {
          if (listFails) throw new Error('daemon down');
          return { communities: [{ baseUrl: BASE, registered: true, operatorId: 'op-mac', agents: present ? { [AGENT_ID]: {} } : {} }] };
        }
        if (cmd === 'operator_agent_set') { present = true; return {}; }
        return {};
      }),
    });
  }

  function controller(agent: AgentView): void {
    setController({
      api: {
        baseUrl: BASE,
        agentSessions: vi.fn(async () => [{
          id: 's1', agentAccountId: AGENT_ID, startedAt: '2026-10-15T05:00:00Z',
          claudePoolRank: 2, claudeAccountRank: 1,
        }]),
      },
      listAgents: vi.fn(async () => [agent]),
      listPats: vi.fn(async () => []),
      agentMemory: vi.fn(async () => ({ profile: null, entries: [] })),
      agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
      operators: vi.fn(async () => [
        { id: 'op-mac', ownerAccountId: ME_ID, name: 'alice-mbp', label: null, createdAt: '', lastSeenAt: null, revokedAt: null, online: true, version: null },
        { id: 'op-vm', ownerAccountId: ME_ID, name: 'homelab-vm', label: null, createdAt: '', lastSeenAt: null, revokedAt: null, online: true, version: null },
      ]),
      assignAgentHere,
    } as unknown as Controller);
  }

  beforeEach(() => {
    resetCommunityRegistry();
    useActiveStore.setState({ me: ME, accounts: { [ME_ID]: ME } });
    present = false;
    listFails = false;
    invoked = [];
    assignAgentHere = vi.fn(async () => {
      // 진짜 컨트롤러처럼 이 맥 설정에 넣고(신호가 난다) 배정을 돌려준다.
      const { setLocalAgent } = await import('../../lib/operatorLocal');
      await setLocalAgent(BASE, AGENT_ID, {});
      return ASSIGNED_HERE;
    });
    stub();
  });

  afterEach(() => { cleanup(); vi.unstubAllGlobals(); setController(null); });

  async function open(agent: AgentView): Promise<void> {
    controller(agent);
    render(<AgentsSettings />);
    (await screen.findByRole('button', { name: /alpha/ })).click();
    (await screen.findByTestId('agent-tab-run')).click();
    await screen.findByTestId('agent-pool-chain-row-work');
  }
  const gate = () => screen.findByTestId('agent-pool-gate');

  it('① 이 맥에서 돌면 띠가 없고 순서를 고칠 수 있다 — 「이 기기에만」 문구가 남는다', async () => {
    present = true;
    await open(makeAgent({ assignment: ASSIGNED_HERE } as Partial<AgentView>));
    await screen.findByLabelText('＋ 연결 추가');
    await waitFor(() => expect(invoked.some((c) => c.cmd === 'operator_agents_list')).toBe(true));
    expect(screen.queryByTestId('agent-pool-gate')).toBeNull();
    // 「모델 연결 · 이 기기에만」 머리(API 키 연결)와 겹치지 않게 풀 칸의 문구로 찾는다.
    expect(screen.getByText(/이 기기에만 해당한다/)).toBeTruthy();
  });

  it('② 배정이 없으면 잠그고, [이 맥에서 돌리기] 로 배정하면 새로고침 없이 풀린다', async () => {
    await open(makeAgent());
    expect((await gate()).dataset.gate).toBe('unassigned');
    expect(screen.getByTestId('agent-pool-chain-chip-work').textContent).toBe('쓰이지 않음');
    expect(screen.queryByLabelText('＋ 연결 추가')).toBeNull();
    expect(screen.queryByText(/이 기기에만/)).toBeNull();

    screen.getByTestId('agent-pool-gate-run-here').click();
    await waitFor(() => expect(assignAgentHere).toHaveBeenCalledWith(AGENT_ID, { baseUrl: BASE, operatorId: 'op-mac' }));
    await waitFor(() => expect(screen.queryByTestId('agent-pool-gate')).toBeNull());
    expect(await screen.findByLabelText('＋ 연결 추가')).toBeTruthy();
  });

  it('③ 다른 머신이면 그 머신 이름과 최근 턴의 순번을 말하고(이름 없이 순번만 온 턴에서도 보인다), 옮기지 않고 배정 칸으로 데려간다', async () => {
    await open(makeAgent({ assignment: ASSIGNED_VM } as Partial<AgentView>));
    const el = await gate();
    expect(el.dataset.gate).toBe('elsewhere');
    expect(el.textContent).toMatch(/homelab-vm 에서 돈다/);
    expect((await screen.findByTestId('agent-pool-gate-recent')).textContent).toBe('그 기기에서 최근에 쓴 연결: ↓ 연결 2 · 계정 1');
    expect(screen.queryByTestId('agent-pool-gate-run-here')).toBeNull();

    screen.getByTestId('agent-pool-gate-goto').click();
    await waitFor(() => expect(screen.getByTestId('agent-assignment-section').dataset.flash).toBe('true'));
    expect(assignAgentHere).not.toHaveBeenCalled();
  });

  it('③ 기기 목록이 보이면 접힌 배정 칸 대신 그 목록으로 데려가고, 「이 기기」 안내도 목록을 가리킨다', async () => {
    controller(makeAgent({ assignment: ASSIGNED_VM } as Partial<AgentView>));
    const cred = { execCredentials: async () => [], agentExecCredentials: async () => ({ configured: true, credentials: [] }), agentExecLines: async () => null };
    Object.assign(getController(), { ...cred, listAllowedOperators: async () => ({ mode: 'on', allowed: [] }) });
    Object.assign(getController().api, cred, { operators: () => getController().operators() });
    render(<AgentsSettings />);
    (await screen.findByRole('button', { name: /alpha/ })).click();
    (await screen.findByTestId('agent-tab-run')).click();
    const list = await screen.findByTestId('agent-extra-devices');
    (await screen.findByTestId('agent-pool-gate-goto')).click();
    await waitFor(() => expect(list.dataset.flash).toBe('true'));
    expect(screen.getByTestId('agent-assignment-section').dataset.flash).toBeUndefined();
    expect(screen.getByTestId('agent-local-operator').textContent).not.toContain('돌릴 기기」');
  });

  it('④ 배정은 이 맥인데 설정에 없으면 반쪽 — [이 맥 오퍼레이터에서 켜기] 로 체크 하나만 켠다', async () => {
    await open(makeAgent({ assignment: ASSIGNED_HERE } as Partial<AgentView>));
    expect((await gate()).dataset.gate).toBe('half');
    screen.getByTestId('agent-pool-gate-enable').click();
    await waitFor(() => expect(invoked.some((c) => c.cmd === 'operator_agent_set' && c.args?.agentId === AGENT_ID)).toBe(true));
    await waitFor(() => expect(screen.queryByTestId('agent-pool-gate')).toBeNull());
    expect(assignAgentHere).not.toHaveBeenCalled();
  });

  it('⑤ 이 맥 설정을 못 읽으면 잠그지 않고 회색 한 줄만', async () => {
    listFails = true;
    await open(makeAgent());
    expect((await gate()).dataset.gate).toBe('unknown');
    expect(await screen.findByLabelText('＋ 연결 추가')).toBeTruthy();
    expect(screen.queryByTestId('agent-pool-gate-clear')).toBeNull();
  });

  it('[이 순서 지우기] 는 그 에이전트의 순서만 지운다', async () => {
    await open(makeAgent());
    (await screen.findByTestId('agent-pool-gate-clear')).click();
    await waitFor(() => {
      const call = invoked.find((c) => c.cmd === 'claude_accounts_configure');
      const config = call?.args?.config as { agents?: Record<string, string[]> } | undefined;
      expect(config?.agents).toEqual({});
    });
  });

  it('만들기 화면: 「이 맥에서 돌리기」를 끄면 풀 칸을 감춘다', async () => {
    setController({
      api: { baseUrl: BASE },
      listAgents: vi.fn(async () => []),
      listPats: vi.fn(async () => []),
      agentMemory: vi.fn(async () => ({ profile: null, entries: [] })),
      agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
    } as unknown as Controller);
    render(<AgentsSettings />);
    (await screen.findByTestId('agent-create')).click();
    await waitFor(() => expect(screen.queryByTestId('agent-defaults-box')).toBeNull());
    expect(await screen.findByLabelText('＋ 연결 추가')).toBeTruthy();
    const runHere = await screen.findByLabelText('이 기기에서 돌린다') as HTMLInputElement;
    await waitFor(() => expect(runHere.disabled).toBe(false));
    runHere.click();
    await waitFor(() => expect(screen.queryByTestId('agent-pool-chain')).toBeNull());
    runHere.click();
    expect(await screen.findByTestId('agent-pool-chain')).toBeTruthy();
  });
});

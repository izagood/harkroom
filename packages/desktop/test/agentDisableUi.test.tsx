import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import type { AgentDefaults, AgentView, PatView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { AgentsSettings } from '../src/components/settings/AgentsSettings';
import { DISABLE_STOPS_SINCE } from '../src/lib/agentStates';
import { Composer } from '../src/components/Composer';
import { AccountRow } from '../src/components/AccountRow';
import { ApiError, type ApiClient } from '../src/lib/api';
import { acc, fakeApi } from './helpers/fakeApi';

/**
 * #251 비활성화·재활성화 UI. 요청 본문과 타입 경계는 `agentDisabled.test.ts` 와
 * `agentDisabled.typeCheck.ts` 가 지키고, 이 파일은 **화면**을 지킨다: 누가 컨트롤을
 * 보는가, 확인 단계 전에 요청이 나가는가, 끈 결과가 스토어를 거쳐 다른 화면에 닿는가.
 */

const agent = (handle: string, extra: Partial<AgentView> = {}): AgentView => ({
  id: `id-${handle}`, handle, displayName: handle, kind: 'agent', isAdmin: false, role: 'member', assignment: null, invokeScope: 'community', credentialScope: 'none', invokers: [], delegates: [], mcpServers: [],
  instructions: '', harness: 'claude-code', model: null, effort: null, workingDir: null,
  mentionPermission: 'auto', ownerAccountId: null, disabled: false, deleted: false, runnerVersion: null,
  stopRequestedAt: null, stopAckedAt: null, lastTurnAt: null,
  status: 'available', statusText: null, avatarAttachmentId: null, ...extra,
});

const fakeController = (agents: AgentView[], pats: PatView[] = []) => {
  const c = {
    listAgents: vi.fn(async (): Promise<AgentView[]> => agents),
    listPats: vi.fn(async (): Promise<PatView[]> => pats),
    // 「할 수 있는 일」 절(스레드 3deac356)이 상세를 열며 부른다 — 빈 목록이면 절은 '없음'만 그린다.
    listGrants: vi.fn(async () => []),
    revokePat: vi.fn(async (): Promise<{ revoked: number }> => ({ revoked: 1 })),
    agentDefaults: vi.fn(async (): Promise<AgentDefaults> => (
      { harness: 'claude-code', model: null, effort: null }
    )),
    agentMemory: vi.fn(async (): Promise<{ slug: string; value: string; updatedAt: string }[]> => []),
    agentRole: vi.fn(async () => { throw new ApiError(404, 'not_found', ''); }),
    // 스토어 갱신은 **컨트롤러의 책임**이다(controller.ts::setAgentDisabled). 여기서는
    // 그 책임을 흉내 내지 않고, 배선을 보는 테스트만 진짜 컨트롤러를 쓴다.
    setAgentDisabled: vi.fn(async (id: string, disabled: boolean): Promise<AgentView> => (
      agent('rusalka', { id, disabled })
    )),
    refreshAccounts: vi.fn(async (): Promise<void> => undefined),
  };
  setController(c as unknown as Controller);
  return c;
};

// **언어를 한국어로 고정한다.** 이 파일의 축들은 이 화면의 한국어 문구로 쓰여 있고,
// 그 문구가 지키는 것은 언어가 아니라 **그 언어로 표현된 규율**이다(`#619`·사이드바 PR 이
// 세운 방식과 같다). 영어가 원본이 되면서 기본값이 영어가 됐으므로, 한국어를 재려면
// 한국어라고 말해야 한다. 두 언어로 다 뜨는지는 `i18n.test.tsx` 가 잰다.
const onServer = (version: string | null) => useAppStore.getState().set({ serverVersion: { version, commit: null, startedAt: '' } });

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
  onServer(DISABLE_STOPS_SINCE);
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

/** 상세 머리의 ⋯ 메뉴에서 「사용 중지…」를 눌러 묻는 창을 연다. */
const askDisable = (q: Pick<typeof screen, 'getByTestId' | 'getByRole'> = screen) => {
  fireEvent.click(q.getByTestId('agent-more'));
  fireEvent.click(q.getByRole('menuitem', { name: '사용 중지…' }));
};

describe('#251 비활성화 컨트롤은 admin 에게만 보인다', () => {
  // 회귀선 3. `disabled` 는 `requireAdmin` 이라(#253) 소유자에게도 열지 않는다.
  // **비활성 버튼이 아니라 부재**여야 한다 — 눌러도 403 인 버튼은 거짓 신호다
  // (docs/design.md 4절). 그래서 `toBeDisabled` 가 아니라 `queryBy…` 가 null 임을 본다.
  it('admin 이 아니면 컨트롤이 아예 렌더되지 않는다', async () => {
    useAppStore.getState().set({ me: acc('u1', 'someone', 'human', false) });
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);

    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect(screen.queryByTestId('agent-more')).toBeNull();
    expect(screen.queryByTestId('agent-rest-toggle')).toBeNull();
  });

  it('admin 이면 컨트롤이 보인다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);

    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    fireEvent.click(screen.getByTestId('agent-more'));
    expect(screen.getByRole('menuitem', { name: '사용 중지…' })).toBeTruthy();
  });
});

describe('사용 중지한 에이전트', () => {
  it('쓰는 중이면 안내 줄이 없다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    expect(screen.queryByTestId('agent-reenable-card')).toBeNull();
  });

  it('안내 줄에서 다시 쓰고, 메뉴는 사용 중지·다시 시작을 다시 권하지 않는다', async () => {
    fakeController([agent('rusalka', { disabled: true })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect(within(screen.getByTestId('agent-reenable-card')).getByRole('button', { name: '다시 쓰기' })).toBeTruthy();
    // 사용 중지가 하던 일까지 멈추므로 쉬게 하기를 함께 권하지 않는다.
    expect(screen.queryByTestId('agent-rest-toggle')).toBeNull();
    fireEvent.click(screen.getByTestId('agent-more'));
    expect(screen.getAllByRole('menuitem').map((x) => x.textContent)).toEqual(['사진 바꾸기', '삭제…']);
  });

  it('하던 일을 멈추지 않는 옛 서버에서는 사용 중지 뒤에도 쉬게 할 수 있고, 이미 쉬게 했으면 다시 일하게 하기를 권하지 않는다', async () => {
    onServer('0.5.599');
    const off = agent('rusalka', { disabled: true });
    const requestAgentStop = vi.fn(async () => ({ ...off, stopRequestedAt: '2026-12-25T00:00:00Z' }));
    setController({ ...fakeController([off]), requestAgentStop } as unknown as Controller);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(screen.getByTestId('agent-rest-toggle'));
    await waitFor(() => expect(requestAgentStop).toHaveBeenCalledWith('id-rusalka'));
    await waitFor(() => expect(screen.queryByTestId('agent-rest-toggle')).toBeNull());
  });

  it('실패하면 창을 닫지 않고 까닭을 창 안에 보인다', async () => {
    const c = fakeController([agent('rusalka')]);
    c.setAgentDisabled.mockImplementation(async () => { throw new Error('끊겼다'); });
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    askDisable();
    fireEvent.click(screen.getByRole('button', { name: '사용 중지' }));
    expect((await screen.findByTestId('confirm-error')).textContent).toContain('사용 중지하지 못했다');
  });
});

describe('#251 끄기는 확인 단계를 거친다', () => {
  // 회귀선 4. 확인 문구는 **세 사실**을 다 말해야 한다: PAT 가 전부 폐기된다, 하던 일이 기다리지 않고 멈춘다, 다시 켤 때
  // PAT 는 필요 없다(옛 문구의 「새로 발급해야 한다」는 발급이 닫혀 틀린 지시다 — c4f4dab4).
  // 그리고 확인 **전에는 요청이 나가지 않는다** — 나가면 확인 단계가 장식이다.
  it.each(['0.5.599', null])('옛 서버이거나 판을 모르면(%s) 멈춘다고 말하지 않는다', async (version) => {
    onServer(version);
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    askDisable();
    const text = screen.getByRole('dialog').textContent;
    expect(text).toContain('멈추려면 「쉬게 하기」도 누른다');
    expect(text).not.toContain('기다리지 않고 멈춘다');
  });

  it('첫 클릭은 요청을 보내지 않고 확인 문구를 띄운다', async () => {
    const c = fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    askDisable();

    expect(c.setAgentDisabled).not.toHaveBeenCalled();

    const box = screen.getByRole('dialog');
    expect(box.textContent).toContain('접속 토큰이 모두 지워진다');
    expect(box.textContent).toContain('끝나기를 기다리지 않고 멈춘다');
    expect(box.textContent).toContain('새 토큰을 만들 필요는 없다');
  });

  it('확인을 누르면 그때 비활성화 요청이 나간다', async () => {
    const c = fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    askDisable();
    fireEvent.click(screen.getByRole('button', { name: '사용 중지' }));

    await waitFor(() => expect(c.setAgentDisabled).toHaveBeenCalledWith('id-rusalka', true));
  });

  it('취소하면 요청이 나가지 않고 확인 단계가 닫힌다', async () => {
    const c = fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    askDisable();
    fireEvent.click(screen.getByRole('button', { name: '취소' }));

    expect(c.setAgentDisabled).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: '사용 중지' })).toBeNull();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  // 켜기는 되돌릴 수 있는 방향이라 확인 단계가 없다. 그것이 결정이라는 것을 적어 둔다 —
  // 없는 것을 실수로 보고 붙이는 사람이 없게.
  it('다시 켜기는 확인 없이 바로 요청한다', async () => {
    const c = fakeController([agent('rusalka', { disabled: true })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    fireEvent.click(screen.getByRole('button', { name: '다시 쓰기' }));

    await waitFor(() => expect(c.setAgentDisabled).toHaveBeenCalledWith('id-rusalka', false));
  });
});

describe('#251 다시 켠 직후 PAT 0개는 할 일이 아니다', () => {
  // 회귀선 6 의 뒤집힘(결정 harkroom 스레드 c4f4dab4). 러너는 오퍼레이터 토큰으로 서므로 켠 직후
  // PAT 0개는 정상이다. 옛 화면은 여기서 「새로 발급해야 한다」고 시켜 쓸모없는 토큰을 찍게 했다
  // (security 조건 b) — 그 안내도, 칸 자체도 없어야 한다.
  it('켠 뒤 PAT 목록이 비어 있어도 재발급을 권하지 않는다', async () => {
    const c = fakeController([agent('rusalka', { disabled: true })], []);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    await waitFor(() => expect(c.listPats).toHaveBeenCalled());

    fireEvent.click(screen.getByRole('button', { name: '다시 쓰기' }));
    await waitFor(() => expect(c.setAgentDisabled).toHaveBeenCalled());
    await waitFor(() => expect(c.listPats.mock.calls.length).toBeGreaterThan(1));

    expect(screen.queryByText(/새로 발급해야 한다/)).toBeNull();
    expect(screen.queryByText('PAT 가 없다')).toBeNull();
    expect(screen.queryByTestId('legacy-pats')).toBeNull();
  });

  // 실패를 0개로 그리면 살아 있는 PAT 를 없다고 하고, 그 위에서 필요 없는 재발급까지
  // 권한다 — '없다' 와 '못 읽었다' 가 한 화면이 되는 그 결함이다(docs/design.md 4절).
  it('PAT 조회 실패는 "없다"가 아니라 오류로 보인다', async () => {
    const c = fakeController([agent('rusalka')]);
    c.listPats.mockImplementation(async () => { throw new Error('끊겼다'); });
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-permissions'));

    expect((await screen.findByRole('alert')).textContent).toContain('옛 접속 토큰 목록을 읽지 못했다');
    expect(screen.queryByText(/새로 발급해야 한다/)).toBeNull();
    expect(screen.queryByText('PAT 가 없다')).toBeNull();
  });
});

/** 스토어의 rusalka 를 계정 줄로 그린다 — 끈 결과가 스토어를 거쳐 이 줄에 닿는지 본다. */
function RusalkaRow() {
  const a = useAppStore((s) => s.accounts['id-rusalka']);
  return a ? <ul><AccountRow account={a} /></ul> : null;
}

describe('#251 끈 결과가 스토어를 거쳐 다른 화면에 닿는다', () => {
  /**
   * 회귀선 5. 이것이 이 기능의 **배선** 테스트다. 설정 화면의 지역 상태(`selected`,
   * `agents`)만 고치면 이 파일의 다른 테스트는 전부 초록인데도, 끈 직후 그 에이전트가
   * 여전히 멘션 자동완성에 뜨고 디렉터리에 `비활성` 배지가 없다 — 부른 사람은 답이 올
   * 것이라 믿는다. 그 사실을 읽는 곳은 스토어의 `accounts` 다.
   *
   * 그래서 여기서는 컨트롤러를 흉내 내지 않고 **진짜 `Controller`** 를 쓰고, 설정 화면과
   * 소비자 화면(`Composer`·계정 줄)을 한 트리에 함께 띄운다. 계정 줄은 디렉터리 겹창의 것이었고
   * 겹창을 지운 뒤(2026-11-23) 설정 › 멤버와 초대가 쓴다 — 스토어를 읽어 그리는 자리는 같다.
   */
  it('설정에서 끄면 멘션 후보에서 빠지고 계정 줄에 비활성 배지가 붙는다', async () => {
    const rusalka = agent('rusalka');
    const admin = acc('u1', 'admin', 'human', true);
    useAppStore.getState().set({
      me: admin,
      accounts: { u1: admin, 'id-rusalka': rusalka },
    });
    // 흉내 낸 컨트롤러가 아니라 **진짜 Controller** 를 쓴다 — 스토어를 갱신하는 한 줄이
    // 컨트롤러에 있는지가 이 테스트의 대상이므로, 그 자리를 가짜로 덮으면 무엇도 지키지
    // 못한다. 화면이 필요한 나머지 표면은 fakeApi 로 채운다.
    const setAgentDisabled = vi.fn(
      async (id: string, disabled: boolean) => agent('rusalka', { id, disabled }),
    );
    const real = new Controller(fakeApi({
      // 계정 표를 서버에서 다시 받는 화면이 있으면 fakeApi 의 기본 목록이 위에서 심은
      // 스토어를 덮어써 rusalka 가 사라진다. 서버가 아는 것과 스토어가 아는 것을 같게 맞춘다.
      accounts: vi.fn(async () => [admin, rusalka]),
      listAgents: vi.fn(async () => [rusalka]),
      listPats: vi.fn(async () => []),
      // 「할 수 있는 일」 절(스레드 3deac356)이 상세를 열며 부른다 — 빈 목록이면 절은 '없음'만 그린다.
      listGrants: vi.fn(async () => []),
      setAgentDisabled,
    } as unknown as Partial<ApiClient>));
    setController(real);

    render(
      <>
        <div data-testid="settings-host"><AgentsSettings /></div>
        <div data-testid="composer-host"><Composer onSend={vi.fn()} /></div>
        <RusalkaRow />
      </>,
    );

    // 세 화면을 한 트리에 띄우면 같은 이름이 여러 곳에 뜬다 — 각 화면의 자리로 좁혀 집는다.
    const settings = within(screen.getByTestId('settings-host'));
    const composer = within(screen.getByTestId('composer-host'));
    const box = composer.getByRole('textbox');

    // 끄기 전: 후보에 있고 배지가 없다.
    fireEvent.change(box, { target: { value: '@rus', selectionStart: 4 } });
    expect(composer.queryAllByRole('option').map((o) => o.getAttribute('data-handle')))
      .toContain('rusalka');
    expect(screen.queryByTestId('directory-disabled-id-rusalka')).toBeNull();

    fireEvent.change(box, { target: { value: '', selectionStart: 0 } });
    fireEvent.click(await settings.findByTestId('agent-card-rusalka'));
    askDisable(settings);
    fireEvent.click(screen.getByRole('button', { name: '사용 중지' }));

    await waitFor(() => expect(setAgentDisabled).toHaveBeenCalledWith('id-rusalka', true));
    await waitFor(() =>
      expect(useAppStore.getState().accounts['id-rusalka']!.disabled).toBe(true));

    // 끈 뒤: 후보에서 빠지고 배지가 붙는다. 계정 줄에서 **사라지지는 않는다** —
    // 같은 표가 과거 메시지의 작성자 이름을 푼다(shared 의 AccountView.disabled 주석).
    fireEvent.change(box, { target: { value: '@rus', selectionStart: 4 } });
    expect(composer.queryAllByRole('option').map((o) => o.getAttribute('data-handle')))
      .not.toContain('rusalka');
    expect(await screen.findByTestId('directory-disabled-id-rusalka')).toBeTruthy();
    expect(screen.getByTestId('directory-row-id-rusalka')).toBeTruthy();
  });
});

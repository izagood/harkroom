import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, act } from '@testing-library/react';
import { RUNNABLE_HARNESSES, type AgentConfig, type AgentDefaults, type AgentView, type PatView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { translator } from '../src/i18n';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { AgentsSettings } from '../src/components/settings/AgentsSettings';
import { acc } from './helpers/fakeApi';
import { ApiError } from '../src/lib/api';
import { pickAndSave } from './helpers/avatarCrop';

// 캔버스가 없는 jsdom — 잘라 내기만 목으로 바꾼다(셈은 진짜를 쓴다).
vi.mock('../src/lib/avatarCrop', async (orig) => ({
  ...(await orig<typeof import('../src/lib/avatarCrop')>()),
  renderCrop: vi.fn(async () => new Blob(['cropped'], { type: 'image/webp' })),
}));
import { guardedLeave } from '../src/components/settings/pendingEdits';

/** 문구가 아니라 **사실**을 잰다 — 어투가 바뀌어도(`~습니다` → `~다`) 이 축은 산다. */
const ko = translator('ko');

const agent = (handle: string, extra: Partial<AgentView> = {}): AgentView => ({
  id: `id-${handle}`, handle, displayName: handle, kind: 'agent', isAdmin: false, role: 'member', assignment: null, invokeScope: 'community', credentialScope: 'none', invokers: [], delegates: [], mcpServers: [],
  instructions: '', harness: 'claude-code', model: null, effort: null, workingDir: null,
  mentionPermission: 'auto', ownerAccountId: null, disabled: false, deleted: false, runnerVersion: null,
  // #129: 종료 요청은 읽기 전용 사실이다 — 기본은 '요청 없음'이고, 필요한 테스트가 덮는다.
  stopRequestedAt: null, stopAckedAt: null,
  // #176: 기본은 '아직 한 번도 턴을 돌린 적 없음'이다 — 화면은 그것을 '활동 없음'으로만 그린다.
  lastTurnAt: null,
  // #186: 에이전트는 상태를 고를 수 없지만 AccountView 의 필수 필드다.
  status: 'available', statusText: null, avatarAttachmentId: null, ...extra,
});

type CreateInput = { handle: string; displayName: string } & Partial<AgentConfig>;
type PatchInput = Partial<AgentConfig> & { displayName?: string };

const fakeController = (agents: AgentView[] = []) => {
  const c = {
    listAgents: vi.fn(async (): Promise<AgentView[]> => agents),
    createAgent: vi.fn(async (_input: CreateInput) => ({ agent: agent('fizz'), pat: 'murp_secret' })),
    updateAgent: vi.fn(async (_id: string, _patch: PatchInput) => agent('fizz')),
    listPats: vi.fn(async (): Promise<PatView[]> => []),
    // 「할 수 있는 일」 절(스레드 3deac356)이 상세를 열며 부른다 — 빈 목록이면 절은 '없음'만 그린다.
    listGrants: vi.fn(async () => []),
    revokePat: vi.fn(async (): Promise<{ revoked: number }> => ({ revoked: 1 })),
    // #171: 기본은 "읽었다". 실패가 필요한 테스트가 갈아끼운다.
    agentDefaults: vi.fn(async (): Promise<AgentDefaults> => (
      { harness: 'claude-code', model: null, effort: null }
    )),
    updateAgentDefaults: vi.fn(async (patch: Partial<AgentDefaults>): Promise<AgentDefaults> => (
      { harness: 'claude-code', model: null, effort: null, ...patch }
    )),
    // #129: 기본은 "요청이 갔다". 응답으로 온 정의가 화면의 상태를 정한다.
    requestAgentStop: vi.fn(async (id: string): Promise<AgentView> => (
      agent('rusalka', { id, stopRequestedAt: '2026-09-03T10:00:00.000Z', stopAckedAt: null })
    )),
    // #139: 기본은 "읽었고 비어 있다". 실패나 목록이 필요한 테스트가 갈아끼운다.
    agentMemoryCleanup: vi.fn(async () => ({ enabled: true })),
    agentBackground: vi.fn(async () => ({ enabled: false, paused: [], serverEnabled: true, runs: [] })),
    agentMemory: vi.fn(async (): Promise<{ slug: string; value: string; updatedAt: string }[]> => []),
    deleteAgentMemory: vi.fn(async (): Promise<void> => undefined),
    // 사진을 건 에이전트를 그리면 `Identity` 가 바이트를 받으러 온다 — 없으면 화면이
    // 아니라 스텁이 터진다. 이 화면은 사진을 건 에이전트를 정상적으로 그린다.
    fetchAvatar: vi.fn(async (): Promise<Blob> => new Blob(['png-bytes'])),
  };
  setController(c as unknown as Controller);
  return c;
};

// **언어를 한국어로 고정한다.** 이 파일의 축들은 이 화면의 한국어 문구로 쓰여 있고,
// 그 문구가 지키는 것은 언어가 아니라 **그 언어로 표현된 규율**이다(`#619`·사이드바 PR 이
// 세운 방식과 같다). 영어가 원본이 되면서 기본값이 영어가 됐으므로, 한국어를 재려면
// 한국어라고 말해야 한다. 두 언어로 다 뜨는지는 `i18n.test.tsx` 가 잰다.
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  // 에이전트 설정은 admin 화면이다 — 생성도 기본값 조회도 서버가 admin 만 받는다.
  // 기본값이 admin 이 아니면 이 파일의 생성 테스트들이 실제로는 서버가 거절할 흐름을
  // 검증하게 된다. admin 이 아닌 경우는 그것을 확인하는 테스트가 따로 덮어쓴다.
  useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('AgentsSettings', () => {
  it('creates an agent from the name and instructions the operator typed', async () => {
    const c = fakeController();
    render(<AgentsSettings />);
    // Task 15: 그리드가 먼저 뜬다 — 새 에이전트 폼은 `+` 를 눌러야 열린다.
    fireEvent.click(await screen.findByTestId('agent-create'));

    fireEvent.change(await screen.findByLabelText('에이전트 이름'), { target: { value: 'fizz' } });
    fireEvent.change(screen.getByLabelText('에이전트 지시문'), {
      target: { value: '느린 쿼리를 찾아 원인을 설명한다.' },
    });
    fireEvent.click(screen.getByRole('button', { name: '에이전트 만들기' }));

    await waitFor(() => expect(c.createAgent).toHaveBeenCalled());
    expect(c.createAgent.mock.calls[0]![0]).toMatchObject({
      handle: 'fizz', instructions: '느린 쿼리를 찾아 원인을 설명한다.', harness: 'claude-code',
    });
  });

  it('refuses to submit without a name', async () => {
    const c = fakeController();
    render(<AgentsSettings />);
    // Task 15: 그리드가 먼저 뜬다 — 새 에이전트 폼은 `+` 를 눌러야 열린다.
    fireEvent.click(await screen.findByTestId('agent-create'));

    fireEvent.click(await screen.findByRole('button', { name: '에이전트 만들기' }));

    expect(c.createAgent).not.toHaveBeenCalled();
  });

  // 고를 수 없는 harness 는 흐리게도 보이지 않는다(소유자 결정 2026-12-24).
  it('offers only the harness harkroom can actually run', async () => {
    fakeController();
    render(<AgentsSettings />);
    // Task 15: 그리드가 먼저 뜬다 — 폼은 `+` 를 눌러야 열린다.
    fireEvent.click(await screen.findByTestId('agent-create'));

    const options = [...(await screen.findByLabelText('기본 AI 도구')).querySelectorAll('option')];
    expect(options.map((o) => o.value)).toEqual(['claude-code', 'codex']);
    expect(options.map((o) => o.disabled)).toEqual([false, false]);
    expect(options[1]!.textContent).toBe('codex (기본)');
  });

  it('서버가 스위치를 켜면 꺼 두었던 하네스가 선택지에 돌아온다', async () => {
    fakeController();
    useAppStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses: true } });
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-create'));

    const options = [...(await screen.findByLabelText('기본 AI 도구')).querySelectorAll('option')];
    expect(options.map((o) => o.value)).toEqual([...RUNNABLE_HARNESSES]);
    expect(options.some((o) => o.disabled)).toBe(false);
  });

  // 숨긴 하네스로 저장된 에이전트: 값이 「꺼짐」으로 보이고, 다른 칸만 고쳐 저장해도 하네스가 바뀌지 않는다.
  it.each(['opencode', 'kilo', 'pi', 'omp', 'gemini'] as const)('숨긴 하네스(%s) 에이전트는 다른 칸만 저장해도 하네스가 그대로다', async (harness) => {
    const c = fakeController([agent('rusalka', { harness, instructions: '기존 지시문' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    // 만든 에이전트의 화면에는 하네스를 적지 않는다.
    expect(screen.queryByLabelText('기본 AI 도구')).toBeNull();

    fireEvent.change(screen.getByLabelText('에이전트 지시문'), { target: { value: '고친 지시문' } });
    fireEvent.click(await screen.findByRole('button', { name: '저장' }));
    await waitFor(() => expect(c.updateAgent).toHaveBeenCalled());
    expect(c.updateAgent.mock.calls[0]![1]).toMatchObject({ instructions: '고친 지시문', harness });
  });

  it('lists the agents that already exist', async () => {
    fakeController([agent('rusalka', { instructions: '기존 지시문' })]);
    render(<AgentsSettings />);

    expect(await screen.findByTestId('agent-card-rusalka')).toBeTruthy();
  });

  it('loads an existing agent into the form for editing', async () => {
    fakeController([agent('rusalka', { instructions: '기존 지시문' })]);
    render(<AgentsSettings />);

    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect((screen.getByLabelText('에이전트 지시문') as HTMLTextAreaElement).value).toBe('기존 지시문');
  });

  // 저장은 폼 전체를 보낸다 — 바뀐 필드만 보내면 'harness 기본값으로 되돌리기'를 표현할 수 없다.
  it('saves the whole definition when an edit is submitted', async () => {
    const c = fakeController([agent('rusalka', { instructions: '기존 지시문' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    fireEvent.change(screen.getByLabelText('에이전트 지시문'), { target: { value: '고친 지시문' } });
    fireEvent.click(screen.getByRole('button', { name: '저장' }));

    await waitFor(() => expect(c.updateAgent).toHaveBeenCalled());
    const [id, patch] = c.updateAgent.mock.calls[0]!;
    expect(id).toBe('id-rusalka');
    expect(patch).toMatchObject({ instructions: '고친 지시문', harness: 'claude-code' });
  });

  // '기본값' 으로 되돌리는 조작은 model/effort 를 null 로 비우는 것이다 —
  // 필드를 그냥 안 보내면 서버가 기존 값을 유지해 되돌리기가 되지 않는다.
  it('clears model and effort when the operator returns to harness defaults', async () => {
    const c = fakeController([agent('rusalka', { model: 'claude-opus-5', effort: 'high' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-run'));

    fireEvent.click(screen.getByRole('button', { name: '기본값' }));
    fireEvent.click(screen.getByRole('button', { name: '저장' }));

    await waitFor(() => expect(c.updateAgent).toHaveBeenCalled());
    expect(c.updateAgent.mock.calls[0]![1]).toMatchObject({ model: null, effort: null });
  });

  // mentionPermission 은 화면 앞에 사람이 없는 턴의 권한이다. 기본값은 auto — 설정을
  // 건드린 적 없는 에이전트도 도구를 쓸 수 있어야 한다.
  it('renders mention permission as auto by default and sends readonly when chosen', async () => {
    const c = fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect((screen.getByLabelText('도구 쓰기') as HTMLSelectElement).value).toBe('auto');

    fireEvent.change(screen.getByLabelText('도구 쓰기'), { target: { value: 'readonly' } });
    fireEvent.click(screen.getByRole('button', { name: '저장' }));

    await waitFor(() => expect(c.updateAgent).toHaveBeenCalled());
    expect(c.updateAgent.mock.calls[0]![1]).toMatchObject({ mentionPermission: 'readonly' });
  });

  // fromView 매핑에서 빠지기 쉬운 지점 — 이미 readonly 로 저장된 에이전트를 다시 열었을 때
  // select 가 저장된 값을 보여줘야지 auto 로 되돌아가면 안 된다.
  it('shows readonly when reopening an agent already set to readonly', async () => {
    fakeController([agent('rusalka', { mentionPermission: 'readonly' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect((screen.getByLabelText('도구 쓰기') as HTMLSelectElement).value).toBe('readonly');
  });

  describe('PAT management — 옛 러너 토큰 정리 자리(발급은 닫혔다)', () => {
    const pats: PatView[] = [
      { label: 'runner', createdAt: '2024-01-01T00:00:00Z', revokedAt: null },
      { label: 'desktop:d43faaed', createdAt: '2024-01-04T00:00:00Z', revokedAt: null },
      { label: 'backup', createdAt: '2024-01-02T00:00:00Z', revokedAt: '2024-01-03T00:00:00Z' },
    ];

    const openPermissions = async () => {
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
      fireEvent.click(await screen.findByTestId('agent-tab-permissions'));
    };

    it('살아 있는 토큰이 있으면 칸이 서고, 살아 있는 것만 보인다', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka')]);
      (c.listPats as ReturnType<typeof vi.fn>).mockResolvedValue(pats);
      render(<AgentsSettings />);
      await openPermissions();

      expect(await screen.findByTestId('legacy-pats')).toBeTruthy();
      expect(await screen.findByText('runner')).toBeTruthy();
      expect(await screen.findByText('desktop:d43faaed')).toBeTruthy();
      // 폐기된 줄은 할 일이 없는 줄이다 — 그리지 않는다.
      expect(screen.queryByText('backup')).toBeNull();
    });

    it('발급 손잡이가 없다(입력·[+ New PAT])', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka')]);
      (c.listPats as ReturnType<typeof vi.fn>).mockResolvedValue(pats);
      render(<AgentsSettings />);
      await openPermissions();
      await screen.findByTestId('legacy-pats');

      expect(screen.queryByRole('button', { name: '+ New PAT' })).toBeNull();
      expect(screen.queryByLabelText('New PAT label')).toBeNull();
    });

    it('살아 있는 토큰이 0개면 칸 자체가 없고 「발급하라」 안내도 없다', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka')]);
      (c.listPats as ReturnType<typeof vi.fn>).mockResolvedValue([pats[2]]);
      render(<AgentsSettings />);
      await openPermissions();
      await waitFor(() => expect(c.listPats).toHaveBeenCalled());
      await act(async () => {});

      expect(screen.queryByTestId('legacy-pats')).toBeNull();
      expect(screen.queryByText(/PAT 가 없다|No PAT/)).toBeNull();
      expect(screen.queryByText(/새로 발급해야 한다|mint one/)).toBeNull();
    });

    it('목록을 못 읽으면 숨기지 않고 그 사실을 말한다', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka')]);
      (c.listPats as ReturnType<typeof vi.fn>).mockRejectedValue(new Error('boom'));
      render(<AgentsSettings />);
      await openPermissions();

      const box = await screen.findByTestId('legacy-pats');
      expect(box.querySelector('[role="alert"]')).toBeTruthy();
    });

    it('does not show PAT section when user is not admin', async () => {
      useAppStore.getState().set({ me: acc('u1', 'user', 'human', false) });
      const c = fakeController([agent('rusalka')]);
      (c.listPats as ReturnType<typeof vi.fn>).mockResolvedValue(pats);
      render(<AgentsSettings />);
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

      expect(screen.queryByTestId('legacy-pats')).toBeNull();
    });

    it('calls revokePat when confirming revoke', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka')]);
      (c.listPats as ReturnType<typeof vi.fn>).mockResolvedValue(pats);
      (c.revokePat as ReturnType<typeof vi.fn>).mockResolvedValue({ revoked: 1 });
      render(<AgentsSettings />);
      await openPermissions();

      fireEvent.click((await screen.findAllByText('폐기'))[0]!);
      fireEvent.click(await screen.findByText('정말 폐기'));

      await waitFor(() => expect(c.revokePat).toHaveBeenCalledWith('id-rusalka', 'runner'));
      expect(c.revokePat).toHaveBeenCalledTimes(1);
    });

    it('[모두 폐기]는 확인창을 거치고, 살아 있는 라벨마다 한 번씩 DELETE 한다', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka')]);
      (c.listPats as ReturnType<typeof vi.fn>).mockResolvedValue(pats);
      (c.revokePat as ReturnType<typeof vi.fn>).mockResolvedValue({ revoked: 1 });
      render(<AgentsSettings />);
      await openPermissions();

      fireEvent.click(await screen.findByTestId('pat-revoke-all'));
      // 확인창 전에는 아무것도 지우지 않는다(security 조건 a).
      expect(c.revokePat).not.toHaveBeenCalled();
      const dialog = await screen.findByRole('dialog');
      const confirm = Array.from(dialog.querySelectorAll('button')).find((b) => /모두 폐기|Revoke all/.test(b.textContent ?? ''));
      fireEvent.click(confirm!);

      await waitFor(() => expect(c.revokePat).toHaveBeenCalledTimes(2));
      expect(c.revokePat).toHaveBeenCalledWith('id-rusalka', 'runner');
      expect(c.revokePat).toHaveBeenCalledWith('id-rusalka', 'desktop:d43faaed');
      expect(c.revokePat).not.toHaveBeenCalledWith('id-rusalka', 'backup');
      // 다 지운 뒤 목록을 다시 읽는다 — 남은 것이 무엇인지는 서버가 말한다.
      await waitFor(() => expect((c.listPats as ReturnType<typeof vi.fn>).mock.calls.length).toBeGreaterThan(1));
    });

    it('[모두 폐기] 확인창에서 취소하면 아무것도 지우지 않는다', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka')]);
      (c.listPats as ReturnType<typeof vi.fn>).mockResolvedValue(pats);
      render(<AgentsSettings />);
      await openPermissions();

      fireEvent.click(await screen.findByTestId('pat-revoke-all'));
      const dialog = await screen.findByRole('dialog');
      const cancel = Array.from(dialog.querySelectorAll('button')).find((b) => b.textContent === '취소');
      fireEvent.click(cancel!);

      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
      expect(c.revokePat).not.toHaveBeenCalled();
    });
  });

  describe('owner management', () => {
    const accounts = {
      u1: acc('u1', 'admin', 'human', true),
      u2: acc('u2', 'alice', 'human', false),
      u3: acc('u3', 'botty', 'agent', false),
    };

    beforeEach(() => {
      useAppStore.getState().set({ accounts });
    });

    it('shows owner as handle, not id', async () => {
      fakeController([agent('rusalka', { ownerAccountId: 'u2' })]);
      render(<AgentsSettings />);

      // Task 15-2: 소유자는 카드가 아니라 **상세**가 말한다 — 먼저 고른다.
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
      // 소유자는 **핸들**로 그린다 — id 가 새면 사람이 읽을 수 없는 값이 화면에 남는다.
      expect((await screen.findAllByText('alice')).length).toBeGreaterThan(0);
      expect(screen.queryByText('u2')).toBeNull();
    });

    it('소유자가 없으면 빈 값으로 고른 채 선다', async () => {
      fakeController([agent('rusalka', { ownerAccountId: null })]);
      render(<AgentsSettings />);

      // Task 15-2: 소유자는 카드가 아니라 **상세**가 말한다 — 먼저 고른다.
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
      expect((await screen.findByLabelText('책임자') as HTMLSelectElement).value).toBe('');
    });

    // 소유자 id 는 있는데 디렉터리에 그 계정이 없으면 "모른다" 다. 빈 칸으로 그리면
    // "없다"와 구분되지 않는다 — 워커 초안이 그 경우에 아무것도 렌더하지 않았다.
    it('소유자 id 가 디렉터리에 없으면 빈 칸이 아니라 명시적으로 표시한다', async () => {
      fakeController([agent('rusalka', { ownerAccountId: 'ghost-account' })]);
      render(<AgentsSettings />);

      // Task 15-2: 소유자는 카드가 아니라 **상세**가 말한다 — 먼저 고른다.
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
      const owner = await screen.findByLabelText('책임자') as HTMLSelectElement;
      expect(owner.value).toBe('ghost-account');
      expect(owner.selectedOptions[0]!.textContent).toBe('알 수 없는 계정');
    });

    it('does not show owner control for non-admin', async () => {
      useAppStore.getState().set({ me: acc('u2', 'alice', 'human', false) });
      fakeController([agent('rusalka', { ownerAccountId: 'u2' })]);
      render(<AgentsSettings />);
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

      expect(screen.queryByLabelText('책임자')).toBeNull();
      expect(await screen.findByText(/책임자: @alice/)).toBeTruthy();
    });

    it('shows owner control for admin', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      fakeController([agent('rusalka', { ownerAccountId: 'u2' })]);
      render(<AgentsSettings />);
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

      expect(await screen.findByLabelText('책임자')).toBeTruthy();
    });

    it('sends ownerAccountId when admin selects an owner', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka', { ownerAccountId: null })]);
      render(<AgentsSettings />);
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

      fireEvent.change(screen.getByLabelText('책임자'), { target: { value: 'u2' } });
      fireEvent.click(screen.getByRole('button', { name: '저장' }));

      await waitFor(() => expect(c.updateAgent).toHaveBeenCalled());
      expect(c.updateAgent.mock.calls[0]![1].ownerAccountId).toBe('u2');
    });

    it('sends ownerAccountId: null when admin clears the owner (not undefined)', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      const c = fakeController([agent('rusalka', { ownerAccountId: 'u2' })]);
      render(<AgentsSettings />);
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

      fireEvent.change(screen.getByLabelText('책임자'), { target: { value: '' } });
      fireEvent.click(screen.getByRole('button', { name: '저장' }));

      await waitFor(() => expect(c.updateAgent).toHaveBeenCalled());
      expect(c.updateAgent.mock.calls[0]![1].ownerAccountId).toBeNull();
    });

    it('filters candidate list to exclude agent accounts', async () => {
      useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
      fakeController([agent('rusalka', { ownerAccountId: null })]);
      render(<AgentsSettings />);
      fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

      const ownerSelect = await screen.findByLabelText('책임자');
      const options = ownerSelect.querySelectorAll('option');
      const optionTexts = [...options].map((o) => o.textContent);

      expect(optionTexts.some((t) => t.includes('botty'))).toBe(false);
      expect(optionTexts.some((t) => t.includes('alice'))).toBe(true);
    });
  });
});

describe('에이전트 기억 (#139 3단계)', () => {
  const mem = (slug: string, value: string) => ({ slug, value, updatedAt: '2026-09-03T00:00:00.000Z' });

  it('기억 목록이 slug 와 값으로 그려진다', async () => {
    useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
    const c = fakeController([agent('rusalka')]);
    c.agentMemory.mockResolvedValue([mem('core', '앨리스는 러너를 담당한다')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect(await screen.findByText('늘 읽는 기억')).toBeTruthy();
    expect(screen.getByText('앨리스는 러너를 담당한다')).toBeTruthy();
  });

  // 빈 목록을 그대로 두면 "기억이 없다" 와 "못 읽었다" 가 구분되지 않는다.
  it('기억이 없으면 "없다" 가 보인다', async () => {
    useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
    const c = fakeController([agent('rusalka')]);
    c.agentMemory.mockResolvedValue([]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect(await screen.findByText(/아직 기억이 없다/)).toBeTruthy();
  });

  // 실패를 빈 배열로 삼키면 위 "없다" 와 같은 화면이 된다 — 이게 이 절의 핵심 구분이다.
  it('조회가 실패하면 오류가 보인다 — "없다" 가 아니다', async () => {
    useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
    const c = fakeController([agent('rusalka')]);
    c.agentMemory.mockRejectedValue(new Error('boom'));
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-memory'));

    expect(await screen.findByRole('alert')).toBeTruthy();
    expect(screen.queryByText(/아직 기억이 없다/)).toBeNull();
  });

  it('삭제에 확인이 한 번 더 있고 확인해야 실제로 지운다', async () => {
    useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
    const c = fakeController([agent('rusalka')]);
    c.agentMemory.mockResolvedValue([mem('mem/deploy', '배포는 redeploy.sh')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-memory'));

    // 지우기는 펼친 안쪽에 있다(Memory 탭 결정 2 — 줄의 기본 버튼은 보관).
    fireEvent.click(await screen.findByRole('button', { name: 'mem/deploy 펼치기' }));
    fireEvent.click(await screen.findByRole('button', { name: 'mem/deploy 기억 지우기' }));
    expect(c.deleteAgentMemory).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText('정말 지운다'));
    await waitFor(() => expect(c.deleteAgentMemory).toHaveBeenCalledWith('id-rusalka', 'mem/deploy'));
  });

  // 편집을 넣지 않은 것이 결정이다 — 사람이 고쳐도 에이전트가 다음 턴에 덮어쓰면
  // 사람은 자기 수정이 왜 사라졌는지 알 수 없다.
  it('기억을 편집하는 입력이 없다', async () => {
    useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
    const c = fakeController([agent('rusalka')]);
    c.agentMemory.mockResolvedValue([mem('core', '값')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-memory'));
    await screen.findByText('늘 읽는 기억');

    expect(screen.queryByLabelText(/기억.*편집|edit.*memory/i)).toBeNull();
    // 접힌 줄이 기본이므로(#139 4단계) 펼쳐야 값이 선다. **펼친 뒤에도 입력이 아니다** —
    // 그것이 이 단정이 지키는 것이고, 접기가 그 자리를 가리지 않는지도 함께 잰다.
    fireEvent.click(screen.getByRole('button', { name: '늘 읽는 기억 펼치기' }));
    // 접힌 줄에도 첫 줄 요약이 서므로 `값` 은 둘이다 — 펼쳐서 나온 쪽이 `pre` 인지를 잰다.
    expect(screen.getByText('값', { selector: 'pre' })).toBeTruthy();
    expect(screen.queryByRole('textbox', { name: /기억 본문/ })).toBeNull();
  });
});

// #171: 새 에이전트의 기본값.
describe('새 에이전트 기본값', () => {
  it('새 에이전트 초안을 서버가 준 기본값으로 채운다 — 컴포넌트가 지어내지 않는다', async () => {
    const c = fakeController();
    c.agentDefaults.mockResolvedValue({ harness: 'claude-code', model: 'sonnet-x', effort: 'high' });
    render(<AgentsSettings />);
    // Task 15: 그리드가 먼저 뜬다 — 새 에이전트 폼은 `+` 를 눌러야 열린다.
    fireEvent.click(await screen.findByTestId('agent-create'));

    fireEvent.change(await screen.findByLabelText('에이전트 이름'), { target: { value: 'fizz' } });
    fireEvent.click(screen.getByRole('button', { name: '에이전트 만들기' }));

    await waitFor(() => expect(c.createAgent).toHaveBeenCalled());
    expect(c.createAgent.mock.calls[0]![0]).toMatchObject({
      harness: 'claude-code', model: 'sonnet-x', effort: 'high',
    });
  });

  /**
   * 조회 실패를 조용한 기본값으로 삼키면, 화면에 보이는 harness 가 운영자가 정한 것인지
   * 컴포넌트가 지어낸 것인지 사람이 구분할 수 없다. 같은 파일의 PAT 로더가
   * `.catch(() => setPats([]))` 로 그렇게 하고 있는데, 그것을 따라 하지 않는다.
   */
  it('기본값 조회가 실패하면 오류가 보이고, 초안을 지어내지 않는다', async () => {
    const c = fakeController();
    c.agentDefaults.mockRejectedValue(new Error('boom'));
    render(<AgentsSettings />);
    // Task 15: 그리드가 먼저 뜬다 — 새 에이전트 폼은 `+` 를 눌러야 열린다.
    fireEvent.click(await screen.findByTestId('agent-create'));

    expect((await screen.findByRole('alert')).textContent).toContain('기본값을 불러오지 못했다');
    // 조용한 기본값이 아니다 — 초안 자체가 없으므로 harness 를 고르는 자리도 없다.
    expect(screen.queryByLabelText('기본 AI 도구')).toBeNull();
    expect((screen.getByRole('button', { name: '에이전트 만들기' }) as HTMLButtonElement).disabled).toBe(true);
  });


  // 복사본이므로 만들어진 뒤에는 '물려받았다'가 더 이상 참이 아니다 — 표시하면 거짓말이 된다.
  it('목록에도 상세에도 하네스를 적지 않는다', async () => {
    fakeController([agent('rusalka', { harness: 'claude-code' })]);
    render(<AgentsSettings />);
    const card = await screen.findByTestId('agent-card-rusalka');
    expect(card.textContent).not.toMatch(/claude-code|하네스/);
    fireEvent.click(card);
    await screen.findByTestId('agent-run-columns');
    expect(screen.queryByLabelText('기본 AI 도구')).toBeNull();
  });
});

/**
 * 쉬게 하기(#129 → #493 → 시안 v7). 누른 뒤에도 아직 전해지지 않은 것과 전해진 것이 다르게 보여야 한다.
 * 상태 글의 값마다의 시험은 `agentStates.test.tsx` 에 있다.
 */
describe('쉬게 하기', () => {
  beforeEach(() => {
    useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
  });

  it('누르기 전에 무엇을 기다리는지 말하고, 누르면 아직 못 받았다고 보인다', async () => {
    const c = fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    const button = screen.getByRole('button', { name: '쉬게 하기' });
    expect(button.title).toContain('10분까지 기다리고');
    expect(screen.queryByTestId('agent-halt-band')).toBeNull();
    fireEvent.click(button);
    await waitFor(() => expect(c.requestAgentStop).toHaveBeenCalledWith('id-rusalka'));
    expect((await screen.findByTestId('agent-halt-band')).textContent).toContain('쉬라는 말을 아직 받지 못했다');
    expect(screen.getByRole('button', { name: '다시 일하게 하기' })).toBeTruthy();
  });
});

/**
 * Task 15-3(identity 문서) — 상세는 세 묶음, 저장은 한 쌍.
 *
 * 전에는 아홉 필드가 한 줄로 흘러 무엇이 무엇과 묶이는지 알 수 없었고, 저장 버튼이 카드 안
 * 회색 하나와 화면 아래 파란 하나로 갈려 있었다.
 */
describe('상세는 세 묶음, 저장은 한 쌍 (Task 15-3)', () => {
  it('프로필 · 실행 · 권한 세 묶음으로 선다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    // 세 묶음은 이제 각자의 탭이다(A2) — 탭을 눌러야 그 묶음 제목이 보인다.
    for (const [tab, title] of [['profile', '프로필'], ['run', '모델'], ['permissions', '혼자 할 수 있는 일']] as const) {
      fireEvent.click(screen.getByTestId(`agent-tab-${tab}`));
      expect(await screen.findByRole('heading', { name: title })).toBeTruthy();
    }
  });

  it('상세는 프로필 탭으로 열리고, 사용 중지·삭제는 ⋯ 메뉴 안에만 있다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect(screen.getAllByRole('tab').map((x) => x.id)).toEqual(
      ['profile', 'run', 'permissions', 'memory'].map((id) => `agent-tab-${id}`));
    expect(screen.getByTestId('agent-tabpanel-profile').hidden).toBe(false);
    for (const id of ['run', 'permissions', 'memory']) {
      expect(screen.getByTestId(`agent-tabpanel-${id}`).hidden, id).toBe(true);
    }
    expect(screen.queryByText('삭제…')).toBeNull();
    fireEvent.click(screen.getByTestId('agent-more'));
    expect(screen.getAllByRole('menuitem').map((x) => x.textContent))
      .toEqual(['다시 시작', '사진 바꾸기', '사용 중지…', '삭제…']);
  });

  it('[쉬게 하기]와 ⋯ 는 상세 머리에 있고, 어느 탭에서든 보인다 (alice "멈춤은 머리")', async () => {
    const c = fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    const actions = screen.getByTestId('agent-header-actions');
    expect(actions.closest('header')).toBeTruthy();
    expect(actions.contains(screen.getByTestId('agent-more'))).toBe(true);
    // 탭 칸 밖이라 다른 탭으로 옮겨도 숨지 않는다.
    expect(screen.getByTestId('agent-tabpanel-profile').contains(actions)).toBe(false);
    fireEvent.click(screen.getByTestId('agent-tab-memory'));
    fireEvent.click(screen.getByRole('button', { name: '쉬게 하기' }));
    await waitFor(() => expect(c.requestAgentStop).toHaveBeenCalledWith('id-rusalka'));
  });

  it('targetId 의 #탭 으로 그 탭을 바로 연다 (A2)', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings targetId="id-rusalka#memory" />);
    await waitFor(() => expect(screen.getByTestId('agent-tab-memory').getAttribute('aria-selected')).toBe('true'));
    expect(screen.getByTestId('agent-tabpanel-memory').hidden).toBe(false);
  });

  it('모르는 탭 이름과 없앤 개요 탭은 프로필로 연다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings targetId="id-rusalka#overview" />);
    await waitFor(() => expect(screen.getByTestId('agent-tab-profile').getAttribute('aria-selected')).toBe('true'));
  });

  it('탭을 옮겨도 고치던 초안이 남는다 — 칸이 언마운트되지 않는다 (A2)', async () => {
    fakeController([agent('rusalka', { workingDir: '/repo' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(screen.getByTestId('agent-tab-run'));
    fireEvent.change(await screen.findByLabelText('작업 폴더'), { target: { value: '/other' } });

    fireEvent.click(screen.getByTestId('agent-tab-memory'));
    fireEvent.click(screen.getByTestId('agent-tab-run'));
    expect((screen.getByLabelText('작업 폴더') as HTMLInputElement).value).toBe('/other');
  });

  it('새 에이전트 만들기에는 탭이 없다 (A2)', async () => {
    fakeController([]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-create'));
    await screen.findByRole('button', { name: '에이전트 만들기' });
    expect(screen.queryByRole('tablist', { name: '에이전트 상세 묶음' })).toBeNull();
  });

  it('고치기 전에는 되돌리기가 없다 — 누를 것이 없는 버튼을 그리지 않는다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    await screen.findByTestId('agent-tab-profile');
    // 저장 바도 없다(A3) — 바뀐 것이 없으면 저장할 것도 없다.
    expect(screen.queryByTestId('agent-save-bar')).toBeNull();
    expect(screen.queryByRole('button', { name: '저장' })).toBeNull();
    expect(screen.queryByRole('button', { name: '되돌리기' })).toBeNull();
  });

  it('고치면 되돌리기가 서고, 누르면 서버 값으로 돌아간다', async () => {
    fakeController([agent('rusalka', { workingDir: '/repo' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    const dir = await screen.findByLabelText('작업 폴더');
    fireEvent.change(dir, { target: { value: '/other' } });
    expect((dir as HTMLInputElement).value).toBe('/other');

    fireEvent.click(await screen.findByRole('button', { name: '되돌리기' }));
    expect((screen.getByLabelText('작업 폴더') as HTMLInputElement).value).toBe('/repo');
    // 되돌린 뒤에는 다시 사라진다 — 고친 것이 없으므로.
    expect(screen.queryByRole('button', { name: '되돌리기' })).toBeNull();
  });

  it('새 에이전트 화면에는 되돌리기가 없다 — 돌아갈 서버 값이 없다', async () => {
    fakeController([]);
    render(<AgentsSettings />);
    // Task 15: 그리드가 먼저 뜬다 — 새 에이전트 폼은 `+` 를 눌러야 열린다.
    fireEvent.click(await screen.findByTestId('agent-create'));
    await screen.findByRole('button', { name: '에이전트 만들기' });
    expect(screen.queryByRole('button', { name: '되돌리기' })).toBeNull();
  });
});

/**
 * Task 15-4(identity 문서) — 에이전트 사진.
 *
 * **에이전트는 자기 사진을 올릴 손이 없다** — 소유자가 대신 올려 주지 않으면 영원히 색
 * 하나로 남는다. 문서가 이 화면의 성패를 여기에 걸었다.
 */
describe('에이전트 사진 (Task 15-4)', () => {
  it('고른 에이전트에만 사진 자리가 있다 — 새 에이전트는 걸 대상이 없다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);

    // 처음 화면은 '새 에이전트'다 — 아직 계정이 없다.
    expect(screen.queryByTestId('agent-avatar-file')).toBeNull();

    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    expect(await screen.findByTestId('agent-avatar-file')).toBeTruthy();
  });

  it('파일을 고르면 그 에이전트에 건다', async () => {
    const c = fakeController([agent('rusalka')]);
    (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar =
      vi.fn(async () => undefined);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    // 맞추기 창은 사진이 선 탭 안에서 뜬다 — 다른 탭이 보이는 동안 숨은 칸에서 열리지 않게 탭을 연다.
    fireEvent.click(await screen.findByTestId('agent-tab-profile'));

    const file = new File([new Uint8Array([1, 2, 3])], 'bot.png', { type: 'image/png' });
    await pickAndSave('agent-avatar-file', file);

    await waitFor(() => expect(
      (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar,
    ).toHaveBeenCalledWith('id-rusalka', expect.objectContaining({ source: { kind: 'file', file: file }, cropped: expect.any(Blob) }), expect.any(Function)));
  });

  it('올린 직후 설정 화면의 사진이 바로 바뀐다 — 다른 화면에 다녀오지 않아도', async () => {
    // 이 화면은 고른 에이전트를 자기 상태로 들고 있어서, 스토어만 고치면 여기 사진은 옛 것에 머물렀다(10-14 신고).
    const c = fakeController([agent('rusalka')]);
    const fetchAvatar = vi.fn(async () => new Blob(['png'], { type: 'image/png' }));
    Object.assign(c as object, {
      setAgentAvatar: vi.fn(async () => 'att-new'),
      fetchAvatar,
    });
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-profile'));
    expect(screen.queryByTestId('identity-avatar')).toBeNull();

    const file = new File([new Uint8Array([1])], 'bot.png', { type: 'image/png' });
    await pickAndSave('agent-avatar-file', file);

    // 상세 머리와 프로필 칸 둘 다 새 사진이다.
    await waitFor(() => expect(screen.getAllByTestId('identity-avatar')).toHaveLength(2));
    expect(fetchAvatar).toHaveBeenCalledWith('id-rusalka');
  });

  it('사진이 없으면 지우기가 없다 — 지울 것이 없는 버튼을 그리지 않는다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    await screen.findByTestId('agent-avatar-file');
    expect(screen.queryByRole('button', { name: '지우기' })).toBeNull();
  });

  it('사진이 있으면 지울 수 있다 — 확인을 거친다', async () => {
    const c = fakeController([agent('rusalka', { avatarAttachmentId: 'att-1' })]);
    (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar =
      vi.fn(async () => undefined);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-profile'));

    fireEvent.click(await screen.findByRole('button', { name: '지우기' }));
    // 첫 클릭은 묻기만 한다 — 되돌릴 수 없는 조작이 스친 클릭 하나로 일어나지 않는다.
    expect(
      (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar,
    ).not.toHaveBeenCalled();

    fireEvent.click(await screen.findByRole('button', { name: '정말 지우기' }));
    await waitFor(() => expect(
      (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar,
    ).toHaveBeenCalledWith('id-rusalka', null, undefined));
    // 지운 것을 말한다. 아무 말이 없으면 눌린 것인지조차 알 수 없다 — 그것이 원래 문제였다.
    expect((await screen.findByTestId('avatar-done')).textContent).toBe(ko('avatarEdit.result.removed'));
  });

  /** 확인을 취소하면 아무 일도 없어야 하고, 확인 버튼도 남아 있지 않아야 한다. */
  it('지우기를 취소하면 사진이 그대로다', async () => {
    const c = fakeController([agent('rusalka', { avatarAttachmentId: 'att-1' })]);
    (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar =
      vi.fn(async () => undefined);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-profile'));

    fireEvent.click(await screen.findByRole('button', { name: '지우기' }));
    fireEvent.click(await screen.findByRole('button', { name: '취소' }));

    expect(screen.queryByRole('button', { name: '정말 지우기' })).toBeNull();
    expect(
      (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar,
    ).not.toHaveBeenCalled();
  });

  it('거절되면 조용히 실패하지 않는다 — 무엇을 고를 수 있는지까지 말한다', async () => {
    const c = fakeController([agent('rusalka')]);
    (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar =
      vi.fn(async () => { throw new ApiError(400, 'not_an_image', 'nope'); });
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-profile'));

    const file = new File([new Uint8Array([1])], 'evil.png', { type: 'image/png' });
    await pickAndSave('agent-avatar-file', file);

    // 목록을 함께 낸다 — "안 된다"만 말하면 사람은 다음에 무엇을 고를지 모른다.
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('PNG');
    expect(alert.textContent).toContain('SVG');
  });

  it('SVG 도 고를 수 있다 — 화면이 서버보다 좁으면 오류조차 못 낸다', async () => {
    const c = fakeController([agent('rusalka')]);
    (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar =
      vi.fn(async () => undefined);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-profile'));

    const input = await screen.findByTestId('agent-avatar-file');
    expect(input.getAttribute('accept')).toContain('image/svg+xml');

    const file = new File(['<svg/>'], 'face.svg', { type: 'image/svg+xml' });
    await pickAndSave('agent-avatar-file', file);
    await waitFor(() => expect(
      (c as unknown as { setAgentAvatar: ReturnType<typeof vi.fn> }).setAgentAvatar,
    ).toHaveBeenCalledWith('id-rusalka', expect.objectContaining({ source: { kind: 'file', file: file }, cropped: expect.any(Blob) }), expect.any(Function)));
  });
});

/**
 * **한 번에 한 화면이다**(identity 문서). 문서의 목업이 그리드에는 곁창을 그리지 않았고,
 * 상세에는 `← 에이전트` 로 돌아가는 길을 그렸다 — 나란히 두면 상세의 폭이 좁아져 문서가
 * 세운 세 묶음이 다시 한 줄로 흐른다.
 */
describe('그리드와 상세는 한 번에 하나만 (Task 15)', () => {
  it('처음에는 그리드만 보인다 — 곁창이 없다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);

    expect(await screen.findByTestId('agent-list')).toBeTruthy();
    // 아무도 안 골랐으므로 상세가 없다.
    expect(screen.queryByLabelText('에이전트 지시문')).toBeNull();
    expect(screen.queryByTestId('agent-back')).toBeNull();
  });

  it('카드를 누르면 상세로 가고 그리드는 덮인다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    expect(await screen.findByLabelText('에이전트 지시문')).toBeTruthy();
    expect(screen.queryByTestId('agent-list')).toBeNull();
  });

  it('← 에이전트 로 돌아온다 — 없으면 나올 방법이 없다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));

    fireEvent.click(await screen.findByTestId('agent-back'));
    expect(await screen.findByTestId('agent-list')).toBeTruthy();
    expect(screen.queryByLabelText('에이전트 지시문')).toBeNull();
  });

  it('+ 도 상세(새 에이전트)로 간다', async () => {
    fakeController([]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-create'));

    expect(await screen.findByRole('button', { name: '에이전트 만들기' })).toBeTruthy();
    expect(screen.queryByTestId('agent-list')).toBeNull();
  });
});

describe('저장 바 (A3)', () => {
  it('바뀐 것이 있을 때만 서고 그 수를 말한다 — [저장]은 바뀐 것을 한 번에 보낸다', async () => {
    const c = fakeController([agent('rusalka', { workingDir: '/repo' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    expect(screen.queryByTestId('agent-save-bar')).toBeNull();

    fireEvent.change(await screen.findByLabelText('작업 폴더'), { target: { value: '/other' } });
    expect(screen.getByTestId('agent-save-count').textContent).toBe('1개 바뀜');
    fireEvent.change(screen.getByLabelText('에이전트 지시문'), { target: { value: '고친 지시문' } });
    expect(screen.getByTestId('agent-save-count').textContent).toBe('2개 바뀜');

    fireEvent.click(screen.getByRole('button', { name: '저장' }));
    await waitFor(() => expect(c.updateAgent).toHaveBeenCalledTimes(1));
    expect(c.updateAgent.mock.calls[0]![1]).toMatchObject({ workingDir: '/other', instructions: '고친 지시문' });
  });

  it('[되돌리기]는 서버 값으로 돌리고 바를 거둔다', async () => {
    fakeController([agent('rusalka', { workingDir: '/repo' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.change(await screen.findByLabelText('작업 폴더'), { target: { value: '/other' } });

    fireEvent.click(screen.getByRole('button', { name: '되돌리기' }));
    expect((screen.getByLabelText('작업 폴더') as HTMLInputElement).value).toBe('/repo');
    expect(screen.queryByTestId('agent-save-bar')).toBeNull();
  });

  it('저장 안 한 채 ← 에이전트로 떠나면 묻는다 — [계속 고치기]는 남고 [버리고 나가기]는 떠난다', async () => {
    fakeController([agent('rusalka', { workingDir: '/repo' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.change(await screen.findByLabelText('작업 폴더'), { target: { value: '/other' } });

    fireEvent.click(screen.getByTestId('agent-back'));
    fireEvent.click(await screen.findByRole('button', { name: '계속 고치기' }));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect((screen.getByLabelText('작업 폴더') as HTMLInputElement).value).toBe('/other');

    fireEvent.click(screen.getByTestId('agent-back'));
    fireEvent.click(await screen.findByRole('button', { name: '버리고 나가기' }));
    expect(await screen.findByTestId('agent-card-rusalka')).toBeTruthy();
  });

  it('고친 것이 없으면 묻지 않고 바로 떠난다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-back'));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(await screen.findByTestId('agent-card-rusalka')).toBeTruthy();
  });

  it('설정 목차로 떠나는 길(guardedLeave)도 저장 안 한 것이 있는 동안만 묻는다', async () => {
    fakeController([agent('rusalka', { workingDir: '/repo' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    const go = vi.fn();
    guardedLeave(go);
    expect(go).toHaveBeenCalledTimes(1);

    fireEvent.change(await screen.findByLabelText('작업 폴더'), { target: { value: '/other' } });
    const go2 = vi.fn();
    act(() => guardedLeave(go2));
    expect(go2).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('button', { name: '버리고 나가기' }));
    expect(go2).toHaveBeenCalledTimes(1);
  });

  it('저장 실패가 안 보이는 탭의 칸이면 바가 그 탭을 가리킨다 (designer 수정 b)', async () => {
    const c = fakeController([agent('rusalka', { workingDir: '/repo' })]);
    c.updateAgent.mockImplementation(async () => { throw new Error('끊겼다'); });
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(screen.getByTestId('agent-tab-permissions'));
    fireEvent.change(await screen.findByLabelText('작업 폴더'), { target: { value: '/other' } });

    fireEvent.click(screen.getByTestId('agent-tab-profile'));
    fireEvent.click(screen.getByRole('button', { name: '저장' }));
    const failed = await screen.findByTestId('agent-save-failed');
    expect(failed.textContent).toContain('1개 저장 못 함');
    fireEvent.click(screen.getByRole('button', { name: '권한 탭에서 보기' }));
    expect(screen.getByTestId('agent-tab-permissions').getAttribute('aria-selected')).toBe('true');
    // 그 탭에 와 있으면 가리킬 필요가 없다 — 문구만 남는다.
    expect(screen.queryByTestId('agent-save-failed-goto')).toBeNull();
    // 되돌리면 실패 표시도 걷힌다.
    fireEvent.click(screen.getByRole('button', { name: '되돌리기' }));
    expect(screen.queryByTestId('agent-save-failed')).toBeNull();
  });

  it('바뀐 것이 있는 탭 이름 옆에만 점이 선다 (designer n1)', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    expect(screen.queryByTestId('agent-tab-dot-profile')).toBeNull();

    fireEvent.change(await screen.findByLabelText('에이전트 지시문'), { target: { value: '고친 지시문' } });
    expect(screen.getByTestId('agent-tab-dot-profile')).toBeTruthy();
    for (const id of ['run', 'permissions', 'memory']) {
      expect(screen.queryByTestId(`agent-tab-dot-${id}`), id).toBeNull();
    }
  });

  it('[저장하고 나가기]는 저장한 뒤 떠나고, 저장이 실패하면 떠나지 않는다 (designer n2)', async () => {
    const c = fakeController([agent('rusalka', { workingDir: '/repo' })]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.change(await screen.findByLabelText('작업 폴더'), { target: { value: '/other' } });

    c.updateAgent.mockImplementationOnce(async () => { throw new Error('끊겼다'); });
    fireEvent.click(screen.getByTestId('agent-back'));
    fireEvent.click(await screen.findByRole('button', { name: '저장하고 나가기' }));
    expect(await screen.findByTestId('agent-save-failed')).toBeTruthy();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.getByTestId('agent-tab-profile')).toBeTruthy();

    fireEvent.click(screen.getByTestId('agent-back'));
    fireEvent.click(await screen.findByRole('button', { name: '저장하고 나가기' }));
    expect(await screen.findByTestId('agent-card-rusalka')).toBeTruthy();
    expect(c.updateAgent).toHaveBeenCalledTimes(2);
    expect(c.updateAgent.mock.calls[1]![1]).toMatchObject({ workingDir: '/other' });
  });

  it('다른 화면이 targetId 로 다른 에이전트를 열어도 저장 안 한 초안을 묻는다 (security n2)', async () => {
    fakeController([agent('rusalka', { workingDir: '/repo' }), agent('fizz')]);
    const { rerender } = render(<AgentsSettings targetId="id-rusalka" />);
    fireEvent.change(await screen.findByLabelText('작업 폴더'), { target: { value: '/other' } });

    rerender(<AgentsSettings targetId="id-fizz" />);
    fireEvent.click(await screen.findByRole('button', { name: '계속 고치기' }));
    expect(screen.getByRole('heading', { name: /@rusalka/ })).toBeTruthy();
    expect((screen.getByLabelText('작업 폴더') as HTMLInputElement).value).toBe('/other');
  });

  it('바로 걸리는 칸에는 「바로 적용」 표지가 선다', async () => {
    fakeController([agent('rusalka')]);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    // PAT 는 권한 탭.
    await waitFor(() => expect(
      screen.getByTestId('agent-tabpanel-permissions').querySelectorAll('[data-testid="immediate-badge"]').length,
    ).toBeGreaterThan(0));
  });
});

describe('상세 머리의 상태와 마지막 활동', () => {
  const working = { agentId: 'id-rusalka', state: 'working', reason: null, since: null, liveTurns: 1, attention: [] };
  const never = () => new Promise<never>(() => {});
  const open = (extra: object, a = agent('rusalka')) => {
    setController({ ...fakeController([a]), ...extra } as unknown as Controller);
    useAppStore.getState().set({ connected: true, online: ['id-rusalka'], serverVersion: { version: '0.5.600', commit: null, startedAt: '' } });
    render(<AgentsSettings />);
  };
  const head = () => screen.getByTestId('agent-presence-id-rusalka').textContent;

  it('답이 오기 전에는 목록에서 본 상태를 그대로 보인다', async () => {
    open({ listAgentStates: async () => ({ agents: [working] }), getAgentActivity: never });
    await waitFor(() => expect(screen.getByTestId('agent-card-rusalka').getAttribute('data-state')).toBe('working'));
    fireEvent.click(screen.getByTestId('agent-card-rusalka'));
    expect(head()).toContain('일하는 중');
  });

  it('본 적이 없으면 답이 올 때까지 「부를 수 있음」이라고 짐작하지 않고, 못 읽으면 확인 안 됨이라고 한다', async () => {
    let fail: (e: Error) => void = () => {};
    open({ listAgentStates: never, getAgentActivity: () => new Promise((_, no) => { fail = no; }) });
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    expect(head()).toBe('');
    await act(async () => { fail(new Error('io')); });
    expect(head()).toContain('확인 안 됨');
  });

  it('상태를 읽는 길이 없는 옛 서버에서는 접속으로 말한다', async () => {
    const missing = async () => { throw new ApiError(404, 'not_found', 'Route GET:/x not found'); };
    open({ listAgentStates: missing, getAgentActivity: missing });
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    await waitFor(() => expect(head()).toContain('부를 수 있음'));
  });

  it('마지막 활동이 최근 일한 스레드보다 옛날이 아니다', async () => {
    const thread = { channelId: 'c', channelName: 'x', channelKind: 'standard', rootId: 'r', title: '일', excerpt: null };
    open({
      listAgentStates: never,
      getAgentActivity: async () => ({ ...working, working: [], connectionsChecked: true, recentThreads: [{ lastAt: new Date(Date.now() - 60_000).toISOString(), thread }] }),
    }, agent('rusalka', { lastTurnAt: new Date(Date.now() - 7_200_000).toISOString() }));
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    await waitFor(() => expect(screen.getByTestId('agent-last-turn-id-rusalka').textContent).toContain('1분'));
  });

  it('쉬게 한 뒤 사용 중지했으면 머리와 띠가 멈추는 중이라고 말한다', async () => {
    const a = agent('rusalka', { disabled: true, stopRequestedAt: '2026-12-25T00:00:00Z', stopAckedAt: '2026-12-25T00:00:01Z' });
    open({ listAgentStates: never, getAgentActivity: async () => ({ ...working, state: 'stopping', working: [], recentThreads: [], connectionsChecked: true }) }, a);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    await waitFor(() => expect(head()).toContain('하던 일을 멈추는 중'));
    expect(screen.getByTestId('agent-halt-band').textContent).toContain(ko('agents.halt.disabled'));
  });

  it('목록 탭에 에이전트와 팀의 수를 적는다', async () => {
    useAppStore.getState().set({ teams: [] });
    open({ listAgentStates: never });
    await screen.findByTestId('agent-card-rusalka');
    expect(screen.getByTestId('agent-group-agents').textContent).toBe('에이전트1');
  });
});

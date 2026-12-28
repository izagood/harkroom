// Task 14(identity 문서) — 프로필.
//
// **알아야 할 때 여는 자리.** Task 12 가 흐름에서 🤖 와 소유자를 뺀 뒤로 그 정보가 어디에도
// 없었다 — 문서가 "흐름에서 표시를 빼면 그 정보가 어디에도 없게 된다"고 경계한 자리다.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import type { AgentView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { Profile } from '../src/components/Profile';
import { acc } from './helpers/fakeApi';

const ME = 'u-me';
const MINE = 'a-mine';
const THEIRS = 'a-theirs';

const agentView = (id: string, handle: string, over: Partial<AgentView> = {}): AgentView => ({
  id, handle, displayName: handle, kind: 'agent', isAdmin: false, role: 'member', assignment: null, invokeScope: 'community', credentialScope: 'none', invokers: [], delegates: [], mcpServers: [],
  instructions: '', harness: 'claude-code', model: null, effort: null, workingDir: null,
  mentionPermission: 'auto', ownerAccountId: ME, disabled: false, deleted: false, runnerVersion: null,
  stopRequestedAt: null, stopAckedAt: null, lastTurnAt: null,
  status: 'available', statusText: null, avatarAttachmentId: null, ...over,
});

/** 이 러너를 띄운 오퍼레이터 — 러너 버전의 비교 기준이다(`runnerVersions.ts`). */
const OP = 'op-mac';
const ranOn = (runnerVersion: string, operatorId = OP): Partial<AgentView> => ({
  runnerVersion, runnerDevices: [{ operatorId, version: runnerVersion }],
});

const fakeController = (agents: AgentView[] = [], operatorVersion: string | null = '0.1.15') => {
  const c = {
    listAgents: vi.fn(async () => agents),
    operators: vi.fn(async () => [{
      id: OP, name: '맥북', ownerAccountId: ME, createdAt: '2026-09-21T00:00:00Z', lastSeenAt: null, revokedAt: null,
      online: true, version: operatorVersion,
    }]),
    startDm: vi.fn(async () => undefined),
  };
  setController(c as unknown as Controller);
  return c;
};

const setup = (isAdmin = false) => {
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc(ME, 'alice', 'human', isAdmin),
    connected: true,
    online: [MINE],
    // 보는 앱의 버전. **판정 기준이 아니다** — 기준은 오퍼레이터다. 일부러 러너보다 낡은 값을
    // 둔다: 이 값이 판정에 새어 들면 아래 "앱보다 새 러너" 시험이 빨개진다.
    appVersion: '0.1.0',
    accounts: {
      [ME]: acc(ME, 'alice', 'human', isAdmin),
      [MINE]: acc(MINE, 'mine', 'agent', false, { ownerAccountId: ME }),
      [THEIRS]: acc(THEIRS, 'theirs', 'agent', false, { ownerAccountId: 'someone-else' }),
    },
  });
};

// **언어를 한국어로 고정한다.** 이 파일의 축들은 이 화면의 한국어 문구로 쓰여 있고,
// 그 문구가 지키는 것은 언어가 아니라 **그 언어로 표현된 규율**이다(`#619`·사이드바 PR 이
// 세운 방식과 같다). 영어가 원본이라 기본값이 영어이므로, 한국어를 재려면 한국어라고
// 말해야 한다. 두 언어로 다 뜨는지는 `i18n.test.tsx` 가 잰다.
beforeEach(() => { usePrefsStore.getState().setLocale('ko'); setup(); });
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('Profile — 사람과 에이전트가 같은 틀', () => {
  it('사람은 사람이라고 말한다', () => {
    fakeController();
    render(<Profile accountId={ME} onClose={vi.fn()} />);
    const dialog = screen.getByRole('dialog', { name: 'alice 프로필' });
    expect(dialog.textContent).toContain('사람');
    // 사람에게는 연결·하네스 행이 없다 — 없는 것에 자리를 주지 않는다.
    expect(dialog.textContent).not.toContain('하네스');
  });

  it('에이전트는 종류와 연결을 말한다 — 흐름에서 뺀 것이 여기 있다', () => {
    fakeController();
    render(<Profile accountId={MINE} onClose={vi.fn()} />);
    const dialog = screen.getByRole('dialog', { name: 'mine 프로필' });
    expect(dialog.textContent).toContain('에이전트');
    expect(dialog.textContent).toContain('온라인');
    expect(dialog.textContent).toContain('@alice'); // 소유자
  });

  it('생존을 모르면 모른다고 말한다 — 소켓이 끊긴 것과 죽은 것은 다르다', () => {
    useAppStore.getState().set({ connected: false });
    fakeController();
    render(<Profile accountId={MINE} onClose={vi.fn()} />);
    expect(screen.getByRole('dialog').textContent).toContain('알 수 없음');
  });
});

/**
 * **볼 수 있는 것만 보여 준다.** 설정은 서버가 admin·소유자에게만 준다
 * (`GET /accounts/agents` 가 비admin 에게 자기 것만 준다).
 */
describe('Profile — 권한', () => {
  it('내 에이전트면 작업 폴더까지 보이고, 하네스 이름은 보이지 않는다', async () => {
    fakeController([agentView(MINE, 'mine', { harness: 'codex', workingDir: '/repo' })]);
    // `onOpenSettings` 를 넘겨야 설정 진입점이 선다 — 갈 곳이 없으면 문을 그리지 않는다.
    render(<Profile accountId={MINE} onClose={vi.fn()} onOpenSettings={vi.fn()} />);

    await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('/repo'));
    expect(screen.getByRole('dialog').textContent).not.toContain('codex');
    expect(screen.getByTestId('profile-settings')).toBeTruthy();
  });

  it('남의 에이전트면 그 행이 아예 없다 — 빈 행은 "값이 없다"로 읽힌다', async () => {
    const c = fakeController([]);
    // 문을 넘겨 주어도 **권한이 없어서** 안 그려지는 것을 본다.
    render(<Profile accountId={THEIRS} onClose={vi.fn()} onOpenSettings={vi.fn()} />);

    expect(screen.getByRole('dialog').textContent).not.toContain('하네스');
    expect(screen.queryByTestId('profile-settings')).toBeNull();
    // 볼 수 없다는 것을 알면서 부르지 않는다.
    expect(c.listAgents).not.toHaveBeenCalled();
  });

  it('admin 은 남의 에이전트도 본다 — 서버 판정과 같다', async () => {
    setup(true);
    fakeController([agentView(THEIRS, 'theirs', { ownerAccountId: 'someone-else' })]);
    render(<Profile accountId={THEIRS} onClose={vi.fn()} onOpenSettings={vi.fn()} />);

    await waitFor(() => expect(screen.getByTestId('profile-settings')).toBeTruthy());
  });
});

describe('Profile — 나가는 문', () => {
  it('DM 을 열면 프로필이 닫힌다 — 겹쳐 두면 무엇을 보는지 흐려진다', () => {
    const c = fakeController();
    const onClose = vi.fn();
    render(<Profile accountId={MINE} onClose={onClose} />);

    fireEvent.click(screen.getByTestId('profile-dm'));
    expect(c.startDm).toHaveBeenCalledWith(MINE);
    expect(onClose).toHaveBeenCalled();
  });

  it('내 프로필에는 DM 버튼이 없다 — 자기에게 DM 하지 않는다', () => {
    fakeController();
    render(<Profile accountId={ME} onClose={vi.fn()} />);
    expect(screen.queryByTestId('profile-dm')).toBeNull();
  });

  it('Esc 로 닫힌다 — 오버레이 규칙을 함께 쓴다', () => {
    fakeController();
    const onClose = vi.fn();
    render(<Profile accountId={MINE} onClose={onClose} />);
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(onClose).toHaveBeenCalled();
  });
});

// ── 새 번들로 재기동 ──────────────────────────────────────────────────────────
//
// 러너는 daemon 이 소유하고 앱의 수명을 넘어 산다(`#431`). 앱을 새로 설치해도 이미 도는
// 러너는 옛 번들 그대로이고, `doStartOne` 은 장부에 살아 있는 러너를 새로 띄우지 않는다.
// 그래서 **사람이 갈아 줘야** 하고, 그러려면 화면이 "이 러너가 뒤처졌다"를 먼저 말해야
// 한다 — 근거 없이 버튼만 두면 사람은 누를 이유를 알 수 없다.
describe('Profile — 러너 버전', () => {
  const live = (agentId: string, status = 'running') => {
    useAppStore.getState().set({
      runnerStates: { [agentId]: { agentId, status, exitCode: null, message: null } } as never,
    });
  };

  // 재기동 버튼은 사라졌다(스펙 2026-09-20 §2): 러너를 갈아 띄우는 것은 그 러너를 돌리는
  // 오퍼레이터의 일이다. 남는 것은 **사실** — 뒤처졌는지는 사람이 여전히 알아야 한다.
  it('러너가 자기 오퍼레이터보다 뒤처졌으면 그렇게 말한다 — 버튼은 없다', async () => {
    fakeController([agentView(MINE, 'mine', ranOn('0.1.6'))]);
    live(MINE);
    render(<Profile accountId={MINE} onClose={vi.fn()} />);

    const dialog = await screen.findByRole('dialog', { name: 'mine 프로필' });
    await waitFor(() => expect(dialog.textContent).toContain('0.1.6 (기기 0.1.15)'));
    expect(dialog.textContent).toContain('기기보다 낮은 버전');
    expect(screen.queryByRole('button', { name: /재기동/ })).toBeNull();
  });

  /** **이번 버그의 회귀선**(2026-09-29) — 보는 앱(0.1.0)보다 새 러너가 뒤처짐으로 뜨던 것. */
  it('러너가 보는 앱보다 새것이어도 오퍼레이터와 같으면 뒤처졌다고 하지 않는다', async () => {
    fakeController([agentView(MINE, 'mine', ranOn('0.1.15'))]);
    live(MINE);
    render(<Profile accountId={MINE} onClose={vi.fn()} />);

    const dialog = await screen.findByRole('dialog', { name: 'mine 프로필' });
    await waitFor(() => expect(dialog.textContent).toContain('0.1.15 (기기 0.1.15)'));
    expect(dialog.textContent).not.toContain('기기보다 낮은 버전');
  });

  it('오퍼레이터 버전을 모르면(띄운 기기 모름·버전 없음) 뒤처졌다고 하지 않는다 — 앱 버전으로 물러서지 않는다', async () => {
    for (const [agent, operatorVersion] of [
      // 옛 서버 — 띄운 기기를 모른다. 배정된 기기로 물러서지 않는다.
      [agentView(MINE, 'mine', {
        runnerVersion: '0.1.6',
        assignment: { agentId: MINE, operatorId: OP, assignedBy: ME, assignedAt: '2026-09-21T00:00:00Z' },
      }), '0.1.15'],
      [agentView(MINE, 'mine', ranOn('0.1.6')), null],
    ] as const) {
      fakeController([agent], operatorVersion);
      live(MINE);
      render(<Profile accountId={MINE} onClose={vi.fn()} />);
      const dialog = await screen.findByRole('dialog', { name: 'mine 프로필' });
      await waitFor(() => expect(dialog.textContent).toContain('0.1.6'));
      expect(dialog.textContent).not.toContain('기기 0.1');
      expect(dialog.textContent).not.toContain('기기보다 낮은 버전');
      cleanup();
    }
  });

  it('버전을 모르면 뒤처졌다고 하지 않는다 — 모르는 것을 단정하지 않는다', async () => {
    fakeController([agentView(MINE, 'mine', ranOn('unknown'))]);
    live(MINE);
    render(<Profile accountId={MINE} onClose={vi.fn()} />);

    const dialog = await screen.findByRole('dialog', { name: 'mine 프로필' });
    await waitFor(() => expect(dialog.textContent).toContain('버전을 모른다'));
    expect(dialog.textContent).not.toContain('기기보다 낮은 버전');
  });
});

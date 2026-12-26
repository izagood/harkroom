/**
 * **대기**(깨움 예약) 구획 — Agents 관제 4단계.
 *
 * 이 파일이 지키는 판단 셋:
 *
 * 1. **`도는 턴 0개` 와 `기다리는 것 2개` 는 같은 화면에 함께 선다.** 그 둘이 갈려 있어야
 *    사람이 "죽었나 기다리나"를 한 자리에서 판단한다 — 예약이 스레드마다 흩어져 있던
 *    동안 관제 화면은 아무 일도 없는 것처럼 보였다.
 * 2. **신뢰도가 다르다.** 세션은 릴레이가 끊기면 알 수 없지만 깨움은 테이블에 있어 언제나
 *    알 수 있다 — 세션이 `모른다` 인 순간에도 예약은 숫자를 낸다.
 * 3. 없으면 **아무것도 그리지 않는다**. `대기 없음` 줄을 세우면 화면 절반이 부재를 설명한다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import type { AgentWakeView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { translator } from '../src/i18n';
import { AgentWaits, wakeWhen } from '../src/components/AgentWaits';
import { Workspace } from '../src/components/Workspace';
import { acc, chan, fakeApi, msg } from './helpers/fakeApi';

const AGENT = '11111111-1111-4111-8111-111111111111';
const NOW = Date.parse('2026-09-10T00:00:00.000Z');

const wake = (over: Partial<AgentWakeView> & { id: string }): AgentWakeView => ({
  agentAccountId: AGENT,
  channelId: 'c1',
  threadRootId: 't1',
  messageId: 'm-wake',
  wakeAt: '2026-09-10T00:04:00.000Z',
  reason: 'PR #741 CI 결과 확인',
  ...over,
});

const 대기 = (wakes: AgentWakeView[], over: { title?: string | null; place?: string | null } = {}) => {
  const onOpenThread = vi.fn();
  render(
    <AgentWaits
      snapshot={{ kind: 'known', wakes }}
      accounts={{ [AGENT]: acc(AGENT, 'murmur', 'agent') }}
      titleOf={() => (over.title === undefined ? 'CI 확인' : over.title)}
      placeOf={() => (over.place === undefined ? '#murmur' : over.place)}
      onOpenThread={onOpenThread}
      now={NOW}
    />,
  );
  return onOpenThread;
};

const 판 = () => ({
  me: { ...acc('me', 'alice'), isAdmin: true },
  accounts: { me: { ...acc('me', 'alice'), isAdmin: true }, [AGENT]: acc(AGENT, 'murmur', 'agent') },
  channels: [chan('c1', 'murmur')],
  dms: [],
  online: [] as string[],
  connected: true,
  activeChannelId: 'c1',
  runnerStates: {},
});

const 앱 = (over: Partial<Parameters<typeof fakeApi>[0]> = {}) => {
  const api = fakeApi({
    visibleTurns: vi.fn(async () => []),
    agentWakes: vi.fn(async () => [wake({ id: 'w1' })]),
    message: vi.fn(async () => msg('t1', 'c1', 1, '스레드')),
    ...over,
  });
  setController({
    api,
    openChannel: vi.fn().mockResolvedValue(undefined),
    openMessage: vi.fn().mockResolvedValue(undefined),
    refreshAccounts: vi.fn().mockResolvedValue(undefined),
    cancelAgentTurns: vi.fn().mockResolvedValue(undefined),
    goBack: vi.fn().mockResolvedValue(false),
    goForward: vi.fn().mockResolvedValue(false),
    openThread: vi.fn(), closeThread: vi.fn(), startDm: vi.fn(), logout: vi.fn(),
    notifyTyping: vi.fn(), send: vi.fn(), loadOlder: vi.fn(),
  } as unknown as Controller);
  useAppStore.getState().set(판());
  render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
  return api;
};

beforeEach(() => { usePrefsStore.getState().setLocale('ko'); useAppStore.getState().reset(); });
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('줄 하나가 말하는 것 — 누가 · 어느 스레드 · 언제', () => {
  it('에이전트 · 스레드 제목 · 남은 시간이 한 줄에 서고, 누르면 그 스레드로 간다', () => {
    const open = 대기([wake({ id: 'w1' })]);
    expect(screen.getByTestId('agent-waits').textContent).toContain('기다리는 예약 1');
    const row = screen.getByTestId('agent-wait-w1');
    expect(row.textContent).toContain('murmur');
    expect(row.textContent).toContain('스레드: CI 확인');
    expect(screen.getByTestId('agent-wait-when-w1').textContent).toBe('4분 뒤에 다시 본다');
    fireEvent.click(screen.getByTestId('agent-wait-open-w1'));
    expect(open).toHaveBeenCalledWith('t1');
  });

  it('제목이 없으면 채널을 말한다', () => {
    대기([wake({ id: 'w1' })], { title: null });
    expect(screen.getByTestId('agent-wait-w1').textContent).toContain('#murmur의 스레드');
  });

  it('볼 수 없는 채널이면 id 를 적지 않고 누를 수도 없다', () => {
    대기([wake({ id: 'w1', channelId: 'c-secret' })], { title: null, place: null });
    const row = screen.getByTestId('agent-wait-w1');
    expect(row.textContent).toContain('볼 수 없는 채널의 스레드');
    expect(row.textContent).not.toContain('c-secret');
    expect(within(row).queryByRole('button')).toBeNull();
  });

  it('한 시간 넘게 남았으면 시각을, 오늘이 아니면 날짜도 적는다', () => {
    const at = (ms: number) => wakeWhen(new Date(NOW + ms).toISOString(), NOW, 'ko', translator('ko'));
    expect(at(30_000)).toBe('곧 다시 본다');
    expect(at(-5_000)).toBe('곧 다시 본다');
    expect(at(2 * 3_600_000)).toMatch(/^\D*\d+:\d{2}에 다시 본다$/);
    expect(at(72 * 3_600_000)).toMatch(/월 \d+일 \D*\d+:\d{2}에 다시 본다$/);
  });

  it('예약이 없으면 아무것도 그리지 않는다', () => {
    대기([]);
    expect(screen.queryByTestId('agent-waits')).toBeNull();
  });

  it('못 받았을 때는 없다고 말하지 않는다', () => {
    render(<AgentWaits snapshot={{ kind: 'unknown', reason: 'boom' }} accounts={{}} titleOf={() => null} placeOf={() => null} onOpenThread={vi.fn()} now={NOW} />);
    expect(screen.getByTestId('agent-waits-unknown').textContent).toContain('예약을 불러오지 못했다');
  });
});

/**
 * **이 파일의 중심 회귀선이다.** 되돌려 RED: 대기 구획을 `AgentTurns` 안으로 옮기면 도는
 * 턴이 없을 때 그 컴포넌트가 일찍 돌아가 대기까지 사라져 빨개진다.
 */
describe('배선 — 도는 턴이 없어도, 몰라도 대기는 보인다', () => {
  it('도는 턴 0개인 관제탑에도 대기 줄이 선다', async () => {
    앱();
    fireEvent.click(screen.getByTestId('rail-agents'));
    const tower = await screen.findByTestId('agent-tower');
    expect(await within(tower).findByTestId('agent-wait-w1')).toBeTruthy();
    // 두 사실이 **한 화면에** 함께 선다 — 그 조합이 "죽었나 기다리나"에 답한다.
    expect(within(tower).getByTestId('agent-turns-none')).toBeTruthy();
    // 칸은 대기를 세우지 않는다(UX ⑨a) — 수조차 관제탑과 같은 사실을 두 번 말하는 것이었다.
    expect(screen.queryByTestId('agent-waits-count')).toBeNull();
  });

  it('세션 목록이 실패해도 대기는 그대로 온다 — 테이블에서 오는 사실이다', async () => {
    앱({ visibleTurns: vi.fn(async () => { throw new Error('relay down'); }) });
    fireEvent.click(screen.getByTestId('rail-agents'));
    const tower = await screen.findByTestId('agent-tower');
    await within(tower).findByTestId('agent-turns-unknown');
    expect(await within(tower).findByTestId('agent-wait-w1')).toBeTruthy();
  });

  it('서버가 준 제목을 쓰고, 볼 수 없는 채널의 예약은 그렇다고 적는다', async () => {
    앱({
      agentWakes: vi.fn(async () => [
        wake({ id: 'w1', threadTitle: { agent: '서버가 준 제목', manual: null } }),
        wake({ id: 'w2', channelId: 'c-secret', threadRootId: 't-secret', threadTitle: null }),
      ]),
      message: vi.fn(async () => { throw new Error('forbidden'); }),
    });
    fireEvent.click(screen.getByTestId('rail-agents'));
    expect((await screen.findByTestId('agent-wait-w1')).textContent).toContain('서버가 준 제목');
    expect(screen.getByTestId('agent-wait-w2').textContent).toContain('볼 수 없는 채널의 스레드');
  });

  it('제목 칸을 모르는 옛 서버면 첫 글로 이름을 만든다', async () => {
    앱({ message: vi.fn(async () => msg('t-old', 'c1', 1, '백업 시각 정하기')), agentWakes: vi.fn(async () => [wake({ id: 'w1', threadRootId: 't-old' })]) });
    fireEvent.click(screen.getByTestId('rail-agents'));
    await waitFor(() => expect(screen.getByTestId('agent-wait-w1').textContent).toContain('백업 시각 정하기'));
  });

  it('예약도 세션처럼 한 번만 묻는다 — 칸과 관제탑이 같은 폴러를 쓴다', async () => {
    const api = 앱();
    fireEvent.click(screen.getByTestId('rail-agents'));
    await screen.findByTestId('agent-tower');
    await waitFor(() => expect(api.agentWakes).toHaveBeenCalled());
    expect(api.agentWakes).toHaveBeenCalledTimes(1);
  });
});

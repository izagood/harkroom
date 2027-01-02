import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { ChannelPane } from '../src/components/ChannelPane';
import { MentionSuggestList, mentionMatches } from '../src/components/MentionSuggest';
import { Profile } from '../src/components/Profile';
import { acc, chan, msg, scheduledApiStub } from './helpers/fakeApi';
import { translator } from '../src/i18n';
import { externalCallText } from '../src/lib/externalCall';

/** 외부 봇 표지 — 이름 옆·멘션 목록·프로필·채널 머리. 옛 서버(칸 없음)에서는 아무것도 달라지지 않는다. */
const members = [{ accountId: 'u1', handle: 'admin' }, { accountId: 'x1', handle: 'outbot' }];
const controller = (load = vi.fn(async () => members)) => {
  setController({
    loadChannelMembers: load, loadChannelDoc: vi.fn(async () => null), loadOlder: vi.fn(async () => undefined),
    listAgents: vi.fn(async () => []), operators: vi.fn(async () => []), api: scheduledApiStub(),
  } as unknown as Controller);
  return load;
};
const seed = (external: boolean | undefined) => {
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: {
      u1: acc('u1', 'admin'), u2: acc('u2', 'helper', 'agent'),
      x1: acc('x1', 'outbot', 'agent', false, external === undefined ? {} : { external }),
    },
    channels: [chan('c1', 'general')],
    activeChannelId: 'c1',
    messages: { c1: [msg('m1', 'c1', 1, 'from person', 'u1'), msg('m2', 'c1', 2, 'from outside', 'x1')] },
  });
};
beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('외부 봇 표지', () => {
  it('외부 봇 글의 이름 옆에만 「외부」가 서고 채널 머리에 전송 가능을 적는다', async () => {
    seed(true); controller();
    useAppStore.getState().set({ channelMembers: { c1: members as never } });
    render(<ChannelPane />);
    const tags = screen.getAllByTestId('external-tag');
    expect(tags).toHaveLength(1);
    expect(tags[0]!.textContent).toBe('외부');
    expect(tags[0]!.parentElement?.textContent).toContain('outbot');
    expect(screen.queryByText('터미널 보기')).toBeNull();
    expect(screen.getByTestId('external-channel-notice').textContent).toContain('외부 봇으로 전송 가능');
  });

  it('멤버를 아직 모르면 받아 오고, 알기 전에는 머리 표지를 그리지 않는다', async () => {
    seed(true); const load = controller();
    render(<ChannelPane />);
    expect(screen.queryByTestId('external-channel-notice')).toBeNull();
    await waitFor(() => expect(load).toHaveBeenCalledWith('c1'));
  });

  it('외부 봇이 멤버가 아닌 채널에는 머리 표지가 없다', () => {
    seed(true); controller();
    useAppStore.getState().set({ channelMembers: { c1: [members[0]] as never } });
    render(<ChannelPane />);
    expect(screen.queryByTestId('external-channel-notice')).toBeNull();
  });

  it('옛 서버 응답(external 칸 없음)이면 표지도 추가 조회도 없다', () => {
    seed(undefined); const load = controller();
    render(<ChannelPane />);
    expect(screen.queryByTestId('external-tag')).toBeNull();
    expect(screen.queryByTestId('external-channel-notice')).toBeNull();
    expect(load).not.toHaveBeenCalled();
  });

  it('멘션 목록에서 고르기 전에 보인다', () => {
    seed(true); controller();
    const options = mentionMatches({ start: 0, query: '' } as never, {
      accounts: useAppStore.getState().accounts, groups: [], teams: [], myId: 'u1', channelHandles: [],
    });
    render(<MentionSuggestList id="l" label="l" options={options} active={0} onActive={() => undefined} onChoose={() => undefined} placement="below" />);
    expect(screen.getAllByRole('option').map((o) => [o.getAttribute('data-handle'), o.textContent?.includes('외부')]))
      .toEqual([['helper', false], ['outbot', true]]);
  });

  it('프로필은 「외부」를 적고 접속 줄을 그리지 않는다', () => {
    seed(true); controller();
    render(<Profile accountId="x1" onClose={() => undefined} />);
    expect(screen.getByTestId('external-tag')).toBeTruthy();
    expect(screen.queryByText('접속')).toBeNull();
    cleanup();
    render(<Profile accountId="u2" onClose={() => undefined} />);
    expect(screen.queryByTestId('external-tag')).toBeNull();
  });
});

describe('외부 봇을 부른 줄', () => {
  const t = translator('ko');
  const accounts = { x1: { handle: 'outbot', displayName: 'Out Bot' } };
  const line = (call: Record<string, unknown>) =>
    externalCallText({ kind: 'system', meta: { externalCall: { agentId: 'x1', reason: '', seconds: 0, ...call } } } as never, accounts, t);
  it('상태마다 다른 글이고 모르는 까닭은 코드로, 모르는 상태는 서버 본문으로 둔다', () => {
    expect(line({ state: 'waiting' })).toContain('기다리는 중');
    expect(line({ state: 'answered', seconds: 8 })).toContain('8초');
    expect(line({ state: 'noAnswer' })).toContain('오지 않음');
    expect(line({ state: 'canceled', reason: 'too_old' })).toContain('10분');
    expect(line({ state: 'failed', reason: 'brand_new' })).toContain('brand_new');
    expect(line({ state: 'later' })).toBeNull();
    expect(line({ state: 'waiting', agentId: 'nobody' })).toBeNull();
  });
});

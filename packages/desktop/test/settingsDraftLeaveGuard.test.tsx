/**
 * 쓰던 자동화·새 에이전트가 있으면 설정을 떠나는 길(알림 클릭·목차·← 뒤로)이 먼저 묻는다. 모두 `guardedLeave` 를 지난다.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AccountView, AutomationView } from '@harkroom/shared';
import { AgentsSettings } from '../src/components/settings/AgentsSettings';
import { AutomationsSettings } from '../src/components/settings/AutomationsSettings';
import { guardedLeave } from '../src/components/settings/pendingEdits';
import { setController, type Controller } from '../src/state/controller';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { translator } from '../src/i18n';
import { acc } from './helpers/fakeApi';

const t = translator('ko');
const me = { ...acc('u1', 'alice'), isAdmin: true, role: 'owner', capabilities: ['agent.create'] } as AccountView;
const automation = {
  id: 'a1', ownerId: 'u1', channelId: 'c1', name: '주간 보고', body: '정리해 줘', enabled: true, approvedAt: '2026-01-01T00:00:00Z',
  trigger: { kind: 'schedule', freq: 'daily', time: '09:00', tz: 'UTC' }, createdAt: '2026-01-01T00:00:00Z',
} as unknown as AutomationView;

/** 알림을 눌러 떠나려 한다 — 떠났는지를 돌려준다. */
function leave() {
  const go = vi.fn();
  act(() => guardedLeave(go));
  return go;
}
const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const value = (label: string) => (screen.getByLabelText(label) as HTMLInputElement).value;
const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }));
const STAY = t('agents.detail.leaveStay');
const DISCARD = t('agents.detail.leaveDiscard');

/** 쓴 것이 없으면 그냥 떠나고, 있으면 묻는다. 머물면 내용이 남고, 버리면 떠난다. */
function asksOnlyWhenTyped(label: string) {
  expect(leave()).toHaveBeenCalledTimes(1);
  type(label, 'draft-name');
  const go = leave();
  expect(go).not.toHaveBeenCalled();
  expect(screen.getByText(t('settings.leaveDraftTitle'))).toBeTruthy();
  press(STAY);
  expect(go).not.toHaveBeenCalled();
  expect(screen.queryByText(t('settings.leaveDraftTitle'))).toBeNull();
  expect(value(label)).toBe('draft-name');
  const again = leave();
  press(DISCARD);
  expect(again).toHaveBeenCalledTimes(1);
}

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().reset();
  useActiveStore.getState().set({
    me, accounts: { u1: me },
    channels: [{ id: 'c1', name: 'general', kind: 'standard', archivedAt: null }] as never,
  });
});
afterEach(() => {
  cleanup();
  setController(null);
  usePrefsStore.getState().setLocale('system');
});

describe('자동화 폼', () => {
  const NAME = t('automations.form.name');
  beforeEach(() => {
    setController({
      api: {
        baseUrl: 'https://c.test', listAutomations: vi.fn(async () => [automation]),
        createAutomation: vi.fn(async () => automation),
      },
    } as unknown as Controller);
  });
  const openNew = async () => {
    render(<AutomationsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: `+ ${t('automations.list.new')}` }));
  };

  it('새로 쓰던 것이 있을 때만 묻고, 머물면 내용이 남는다', async () => {
    await openNew();
    asksOnlyWhenTyped(NAME);
  });

  it('고치던 것도 같다', async () => {
    render(<AutomationsSettings />);
    fireEvent.click(await screen.findByTestId('automation-more'));
    fireEvent.click(screen.getByRole('menuitem', { name: t('automations.row.edit') }));
    asksOnlyWhenTyped(NAME);
  });

  it('취소로 폼을 닫으면 더 묻지 않는다', async () => {
    await openNew();
    type(NAME, 'x');
    press(t('automations.form.cancel'));
    expect(leave()).toHaveBeenCalledTimes(1);
  });

  it('저장하면 더 묻지 않는다', async () => {
    await openNew();
    type(NAME, 'x');
    type(t('automations.form.body'), 'hello');
    press(t('automations.form.create'));
    await waitFor(() => expect(screen.queryByLabelText(NAME)).toBeNull());
    // 떠나기 확인은 폼이 닫힌 뒤의 effect 정리에서 풀린다 — 풀릴 때까지 다시 떠나 본다. `waitFor` 는 쓰지 않는다:
    // 아직 안 풀렸으면 `leave` 가 확인창을 띄우고, 그 화면 변화에 곧바로 다시 불려 정리가 돌 틈이 없다.
    await vi.waitFor(() => expect(leave()).toHaveBeenCalledTimes(1));
  });
});

describe('새 에이전트 폼', () => {
  const NAME = t('agents.profile.name');
  beforeEach(() => {
    setController({
      api: { baseUrl: 'https://c.test' },
      listAgents: vi.fn(async () => []), listPats: vi.fn(async () => []),
      agentMemory: vi.fn(async () => ({ profile: null, entries: [] })),
      agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
    } as unknown as Controller);
  });

  it('쓰던 것이 있을 때만 묻고, 머물면 내용이 남는다', async () => {
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-create'));
    await screen.findByLabelText(NAME);
    asksOnlyWhenTyped(NAME);
  });
});

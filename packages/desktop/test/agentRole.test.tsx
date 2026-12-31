/**
 * 에이전트의 역할(`RoleSection`·`RoleForm`). 무엇을 고칠 수 있는지는 서버가 정한다 — 여기서 재는 것은 고르지 않은 칸을 골라 둔 것처럼
 * 보내지 않는가, 못 읽은 것을 「없다」로 그리지 않는가, 길이 없는 서버에서 절이 서지 않는가다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { cleanup, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import type { AgentView, ChannelRow, RoleAnswer, RoleView } from '@harkroom/shared';
import { RoleSection } from '../src/components/settings/RoleSection';
import { isRepoName, roleFailureOf, useAgentRole, type RoleState } from '../src/lib/agentRole';
import { ApiError } from '../src/lib/api';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const OWNER = 'owner-1';
const agent = acc('agent-1', 'writer', 'agent', false, { ownerAccountId: OWNER }) as unknown as AgentView;
const role = (over: Partial<RoleView> = {}): RoleView => ({
  version: 3, grantedBy: OWNER, grantedAt: '2026-01-05T00:00:00Z', kind: 'team', groupId: 'grp-1', duty: 'Keep the build green', channelIds: ['c-1'], hiddenChannels: 0, hiddenConnectors: 0,
  repos: ['acme/app'], connectorIds: ['k-1'], starts: ['schedule'], acceptFrom: 'team_members', acceptAgentIds: [], accepts: 'team_members', instructionsChanged: false, stopped: null, ...over,
});
const answer = (over: Partial<RoleAnswer> = {}): RoleAnswer => ({
  role: null, last: null, usedForDecisions: false, canEdit: true, canRevoke: true, connectors: [{ id: 'k-1', name: 'Logs' }, { id: 'k-2', name: 'Notes' }], hiddenConnectors: 0,
  draft: { duty: 'From instructions', channelIds: ['c-1'], hiddenChannels: 1, repos: ['acme/app'] }, ...over,
});
const put = vi.fn(async (_id: string, _body: unknown) => answer({ role: role(), draft: null }));
const revoke = vi.fn(async () => answer());
const onAnswer = vi.fn();
const onDirty = vi.fn();
const reload = vi.fn(async () => {});
const show = (state: RoleState) => render(<RoleSection agent={agent} state={state} reload={reload} onAnswer={onAnswer} onDirty={onDirty} />);
const ready = (over: Partial<RoleAnswer> = {}) => show({ kind: 'ready', answer: answer(over) });
const open = () => fireEvent.click(screen.getByTestId('role-open'));
const save = () => screen.getByTestId('role-form-save') as HTMLButtonElement;
const sent = () => put.mock.calls[0]![1] as Record<string, unknown>;
const picked = () => screen.queryAllByRole('radio', { checked: true }).length + screen.queryAllByRole('checkbox', { checked: true }).length;

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  for (const f of [put, revoke, onAnswer, onDirty, reload]) f.mockClear();
  setController({ putAgentRole: put, revokeAgentRole: revoke } as unknown as Controller);
  useActiveStore.getState().reset();
  useActiveStore.getState().set({
    me: acc(OWNER, 'alice'),
    accounts: { [OWNER]: acc(OWNER, 'alice'), 'agent-1': acc('agent-1', 'writer', 'agent'), 'agent-2': acc('agent-2', 'tester', 'agent') },
    groups: [{ id: 'grp-1', handle: 'platform', memberCount: 6 }],
    channels: [{ id: 'c-1', name: 'release', kind: 'standard', archivedAt: null }, { id: 'c-2', name: 'ops', kind: 'standard', archivedAt: null }] as unknown as ChannelRow[],
  } as never);
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); cleanup(); });

describe('읽기', () => {
  const read = (err: unknown) => { setController({ agentRole: vi.fn(async () => { throw err; }) } as unknown as Controller); return renderHook(() => useAgentRole('agent-1', '')); };
  it('길이 없는 서버(404)에서는 절이 없고, 그 밖의 실패는 「없다」가 아니다', async () => {
    const off = read(new ApiError(404, 'not_found', ''));
    await waitFor(() => expect(off.result.current.state.kind).toBe('off'));
    expect(show(off.result.current.state).container.innerHTML).toBe('');
    const bad = read(new ApiError(500, 'internal', ''));
    await waitFor(() => expect(bad.result.current.state.kind).toBe('error'));
    show(bad.result.current.state);
    expect(screen.getByTestId('role-error').textContent).toContain('역할이 없다는 뜻은 아니다');
    expect(screen.queryByTestId('role-none')).toBeNull();
    expect(screen.queryByTestId('role-open')).toBeNull();
  });
  it('적어 두기만 한다는 것이 상태마다 보인다', () => {
    for (const over of [{}, { role: role() }, { role: role({ stopped: 'granter_guest' as const }) }]) {
      ready(over);
      expect(screen.getByTestId('role-record-only')).toBeTruthy();
      expect(screen.getByTestId('agent-role').textContent).toContain('권한을 묻는 방식은 바뀌지 않는다');
      cleanup();
    }
  });
  it('고르지 않음과 직접 고른 「받지 않는다」를 가른다', () => {
    ready({ role: role({ acceptFrom: null, accepts: 'none' }) });
    expect(screen.getByTestId('role-row-accept').textContent).toContain('아직 고르지 않음');
    cleanup();
    ready({ role: role({ acceptFrom: 'none', accepts: 'none' }) });
    expect(screen.getByTestId('role-row-accept').textContent).toContain('✗ 받지 않는다');
  });
  it('빈 칸은 「없음」, 볼 수 없는 채널은 수로만', () => {
    ready({ role: role({ channelIds: [], hiddenChannels: 2, repos: [], connectorIds: [] }) });
    expect(screen.getByTestId('role-row-channels').textContent).toContain('볼 수 없는 채널 2곳');
    expect(screen.getByTestId('role-row-repos').textContent).toContain('✗ 없음');
    expect(screen.getByTestId('role-row-connectors').textContent).toContain('✗ 없음');
  });
  it('멈춤, 지시문 바뀜, 거둔 기록', () => {
    ready({ role: role({ stopped: 'granter_guest' }) });
    expect(screen.getByTestId('role-stopped').textContent).toMatch(/@alice ?가 게스트가 됐다/);
    expect(screen.getByTestId('role-open').textContent).toBe('다시 맡기기');
    cleanup();
    ready({ role: role({ instructionsChanged: true }) });
    expect(screen.getByTestId('role-instructions-changed').textContent).toContain('그대로 맞으면 [고치기]를 열어 저장한다.');
    cleanup();
    ready({ role: role({ instructionsChanged: true }), canEdit: false });
    expect(screen.getByTestId('role-instructions-changed').textContent).not.toContain('[고치기]');
    cleanup();
    ready({ canEdit: false });
    expect(screen.getByTestId('role-none').textContent).toContain('맡기는 것은 책임자만 한다.');
    cleanup();
    ready({ last: { closedBy: OWNER, closedAt: '2026-01-06T00:00:00Z', reason: 'revoked' } });
    expect(screen.getByTestId('role-last').textContent).toContain('@alice');
  });
  it('버튼은 서버가 준 값으로 선다', () => {
    ready({ role: role(), canEdit: false });
    expect(screen.queryByTestId('role-open')).toBeNull();
    expect(screen.getByTestId('role-revoke')).toBeTruthy();
    cleanup();
    ready({ role: role(), canRevoke: false });
    expect(screen.queryByTestId('role-revoke')).toBeNull();
  });
});

describe('맡기기', () => {
  it('아무것도 골라 두지 않고 열며, 추천은 글자뿐이다', () => {
    ready();
    open();
    expect(picked()).toBe(0);
    expect(screen.queryByText('추천')).toBeNull();
    fireEvent.click(screen.getByRole('radio', { name: '팀 동료' }));
    expect(within(screen.getByTestId('role-accept-team_members')).getByText('추천')).toBeTruthy();
    expect(picked()).toBe(1);
    fireEvent.click(screen.getByRole('radio', { name: '개인 비서' }));
    expect(within(screen.getByTestId('role-accept-same_owner')).getByText('추천')).toBeTruthy();
    expect(screen.queryByTestId('role-accept-team_members')).toBeNull();
    expect(picked()).toBe(1);
  });
  it('고르지 않은 채 맡기면 고르지 않은 것으로 보낸다', async () => {
    ready();
    open();
    expect(save().disabled).toBe(true);
    fireEvent.click(screen.getByRole('radio', { name: '개인 비서' }));
    expect(screen.getByTestId('role-form-sum').textContent).toContain('넘긴 일을 고르지 않았다');
    fireEvent.click(save());
    await waitFor(() => expect(onAnswer).toHaveBeenCalled());
    expect(sent()).toEqual({
      seen: null, duty: 'From instructions', kind: 'personal', groupId: null, channelIds: ['c-1'], repos: ['acme/app'], connectorIds: [], starts: [], acceptFrom: null, acceptAgentIds: [],
    });
  });
  it('팀이면 그룹을 골라야 하고, 비서로 바꾸면 팀원 선택이 지워진다', async () => {
    ready();
    open();
    fireEvent.click(screen.getByRole('radio', { name: '팀 동료' }));
    expect(save().disabled).toBe(true);
    fireEvent.change(screen.getByLabelText('그룹 고르기'), { target: { value: 'grp-1' } });
    fireEvent.click(screen.getByTestId('role-accept-team_members'));
    expect(save().disabled).toBe(false);
    fireEvent.click(screen.getByRole('radio', { name: '개인 비서' }));
    fireEvent.click(save());
    await waitFor(() => expect(put).toHaveBeenCalled());
    expect(sent()).toMatchObject({ kind: 'personal', groupId: null, acceptFrom: null });
  });
  it('볼 수 없는 채널은 수만, 등록된 접속할 곳이 없으면 한 줄만', () => {
    ready({ connectors: [] });
    open();
    expect(screen.getByTestId('role-hidden').textContent).toContain('1곳');
    expect(screen.getByTestId('role-form').textContent).toContain('아직 등록된 곳이 없다');
    cleanup();
    ready({ connectors: [], hiddenConnectors: 2 });
    open();
    expect(screen.getByTestId('role-hidden-connectors').textContent).toContain('2곳');
    expect(screen.getByTestId('role-form').textContent).not.toContain('아직 등록된 곳이 없다');
  });
  it('적던 저장소와 고르지 않은 에이전트는 저장을 막는다', () => {
    ready();
    open();
    fireEvent.click(screen.getByRole('radio', { name: '개인 비서' }));
    const repo = screen.getByRole('textbox', { name: '저장소' });
    fireEvent.change(repo, { target: { value: 'acme/new' } });
    expect(save().disabled).toBe(true);
    fireEvent.keyDown(repo, { key: 'Enter' });
    expect(save().disabled).toBe(false);
    fireEvent.click(screen.getByTestId('role-accept-listed'));
    expect(save().disabled).toBe(true);
    fireEvent.change(screen.getByLabelText('+ 에이전트'), { target: { value: 'agent-2' } });
    expect(save().disabled).toBe(false);
  });
  it('쓰던 것이 있을 때만 떠나기를 묻게 하고, 닫으면 푼다', () => {
    ready();
    open();
    expect(onDirty).toHaveBeenLastCalledWith(false);
    fireEvent.click(screen.getByRole('radio', { name: '개인 비서' }));
    expect(onDirty).toHaveBeenLastCalledWith(true);
    fireEvent.click(screen.getByRole('button', { name: '취소' }));
    expect(onDirty).toHaveBeenLastCalledWith(false);
  });
  it('그사이 바뀌었으면 저장하지 않았다고 말하고 쓰던 것을 둔다', async () => {
    put.mockRejectedValueOnce(new ApiError(409, 'role_changed', ''));
    ready({ role: role(), draft: null });
    open();
    fireEvent.change(screen.getByLabelText('맡은 일'), { target: { value: 'New job' } });
    fireEvent.click(save());
    await waitFor(() => expect(screen.getByTestId('role-form-failed').textContent).toContain('그사이 역할이 바뀌었다'));
    expect((screen.getByLabelText('맡은 일') as HTMLTextAreaElement).value).toBe('New job');
    expect(onAnswer).not.toHaveBeenCalled();
  });
});

describe('고치기와 다시 맡기기', () => {
  it('고치기는 저장된 값으로 연다', async () => {
    ready({ role: role(), draft: null });
    open();
    expect((screen.getByLabelText('맡은 일') as HTMLTextAreaElement).value).toBe('Keep the build green');
    fireEvent.click(save());
    await waitFor(() => expect(put).toHaveBeenCalled());
    expect(sent()).toMatchObject({ seen: 3, groupId: 'grp-1', connectorIds: ['k-1'], starts: ['schedule'], acceptFrom: 'team_members' });
  });
  it('저장하면 빠지는 연결과 지워진 에이전트를 수로 말한다', async () => {
    ready({ role: role({ connectorIds: ['k-1', 'k-gone'], hiddenConnectors: 2, acceptFrom: 'listed', acceptAgentIds: ['agent-2', 'agent-gone'] }), draft: null, hiddenConnectors: 2 });
    open();
    expect(screen.getByTestId('role-dropped-connectors').textContent).toBe('지금 쓸 수 없거나 볼 수 없는 연결 3곳은 저장하면 빠진다.');
    expect(screen.getByTestId('role-dropped-agents').textContent).toBe('지워진 에이전트 1개는 저장하면 빠진다.');
    fireEvent.click(save());
    await waitFor(() => expect(put).toHaveBeenCalled());
    expect(sent()).toMatchObject({ connectorIds: ['k-1'], acceptAgentIds: ['agent-2'] });
    cleanup();
    ready({ role: role(), draft: null, hiddenConnectors: 1 });
    open();
    expect(screen.queryByTestId('role-dropped-connectors')).toBeNull();
    expect(screen.queryByTestId('role-dropped-agents')).toBeNull();
  });
  it('폼을 연 채 다시 읽기가 실패해도 폼과 쓰던 글이 남는다', async () => {
    const view = ready({ role: role(), draft: null });
    const again = (state: RoleState) => view.rerender(<RoleSection agent={agent} state={state} reload={reload} onAnswer={onAnswer} onDirty={onDirty} />);
    open();
    fireEvent.change(screen.getByLabelText('맡은 일'), { target: { value: 'New job' } });
    again({ kind: 'error' });
    expect((screen.getByLabelText('맡은 일') as HTMLTextAreaElement).value).toBe('New job');
    again({ kind: 'ready', answer: answer({ role: role({ version: 4 }), draft: null }) });
    expect((screen.getByLabelText('맡은 일') as HTMLTextAreaElement).value).toBe('New job');
    fireEvent.click(save());
    await waitFor(() => expect(put).toHaveBeenCalled());
    expect(sent()).toMatchObject({ seen: 3, duty: 'New job' });
    cleanup();
    show({ kind: 'error' });
    expect(screen.getByTestId('role-error')).toBeTruthy();
  });
  it('다시 맡길 때 접속할 곳과 넘긴 일은 참고로만 보이고 새로 고르게 한다', async () => {
    ready({ role: role({ stopped: 'granter_guest' }), draft: null });
    open();
    expect(screen.getByTestId('role-old-connectors').textContent).toContain('Logs');
    expect(screen.getByTestId('role-old-accept').textContent).toContain('팀원이 역할을 맡긴 에이전트에게서');
    fireEvent.click(save());
    await waitFor(() => expect(put).toHaveBeenCalled());
    expect(sent()).toMatchObject({ seen: 3, connectorIds: [], acceptFrom: null });
  });
  it('거두기는 한 번 묻는다', async () => {
    ready({ role: role(), draft: null });
    fireEvent.click(screen.getByTestId('role-revoke'));
    expect(revoke).not.toHaveBeenCalled();
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '거두기' }));
    await waitFor(() => expect(onAnswer).toHaveBeenCalled());
  });
});

it('실패와 저장소 이름', () => {
  expect(roleFailureOf(new ApiError(400, 'not_available', ''))).toBe('gone');
  expect(roleFailureOf(new ApiError(502, 'bad_gateway', ''))).toBe('unsure');
  expect(['acme/app', 'a/b.c'].every(isRepoName)).toBe(true);
  expect(['acme', 'acme/*', 'acme/..', 'a/b/c'].some(isRepoName)).toBe(false);
});

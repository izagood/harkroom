/**
 * 스킬 「확인 필요」 — 재는 것: 관리자에게만 선다 · 접힌 채로는 확인되지 않고, 보낸 본문은 화면에 보인 그 본문이다 · 이전 판은 전부를 보인 뒤에만 돌린다 ·
 * 읽는 사이 바뀌면 멈추고 다시 읽게 한다 · 맡은 에이전트를 못 읽으면 수를 지어내지 않는다 · 목차의 숫자와 묶음의 수가 같다.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { WorkspaceSkillView } from '@harkroom/shared';
import { SettingsScreen } from '../src/screens/SettingsScreen';
import { SkillsSettings } from '../src/components/settings/SkillsSettings';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { ApiError } from '../src/lib/api';
import { acc } from './helpers/fakeApi';

const skill = (slug: string, over: Partial<WorkspaceSkillView> = {}): WorkspaceSkillView => ({
  slug, body: 'one\ntwo\nthree', proposedBy: 'helper', proposedAt: '2026-12-29T00:00:00.000Z',
  approvedBy: 'me', approvedAt: '2026-12-01T00:00:00.000Z', disabledAt: null, unconfirmedAt: null, confirmedBody: null, ...over,
});
const AT = '2026-12-29T00:00:00.000Z';
const EDITED = skill('edited', { unconfirmedAt: AT, confirmedBody: 'one\nold line' });
const FRESH = skill('fresh', { unconfirmedAt: AT });
const DONE = skill('done');
const OFF = skill('off', { unconfirmedAt: AT, disabledAt: AT });

function setup(over: Record<string, unknown> = {}, isAdmin = true) {
  const c = {
    listSkills: vi.fn(async () => [EDITED, FRESH, DONE, OFF]),
    settingDelegates: vi.fn(async () => ({ enabled: true, delegates: [{ agentId: 'helper', grantedBy: 'me', grantedAt: AT, live: true }] })),
    settingChanges: vi.fn(async () => ({ changes: [] })),
    confirmSkill: vi.fn(async (_slug: string, _body: string) => DONE), restoreSkill: vi.fn(async () => ({ slug: 'edited' })), disableSkill: vi.fn(async () => OFF),
    ...over,
  };
  setController(c as unknown as Controller);
  useActiveStore.getState().set({
    me: { ...acc('me', 'jo'), isAdmin },
    accounts: { me: acc('me', 'jo'), helper: { ...acc('helper', 'helper', 'agent'), displayName: '도우미' }, a: acc('a', 'a', 'agent'), b: acc('b', 'b', 'agent') },
  });
  return c;
}
const id = (x: string) => screen.getByTestId(x);
const press = (x: string) => fireEvent.click(id(x));

beforeEach(() => { usePrefsStore.getState().setLocale('ko'); resetCommunityRegistry(); useActiveStore.getState().reset(); });
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); setController(null as unknown as Controller); });

describe('확인 필요', () => {
  it('쓰는 중에서 갈라 맨 위에 세우고, 끈 것은 넣지 않는다', async () => {
    setup(); render(<SkillsSettings />);
    expect((await screen.findByTestId('skills-group-confirm')).textContent).toContain('확인 필요 2');
    expect(id('skills-group-approved').textContent).toContain('쓰는 중 1');
    expect(id('skills-group-disabled').textContent).toContain('off');
    await waitFor(() => expect(id('skill-who-edited').textContent).toContain('다른 에이전트 2명'));
    expect(id('skill-who-edited').textContent).toContain('도우미확인 전이라 이전 내용을 쓴다');
    expect(id('skill-who-fresh').textContent).toContain('확인 전이라 이 스킬이 없다');
    // 확인된 적 없는 스킬에는 돌아갈 판이 없다.
    expect(screen.queryByTestId('skill-restore-fresh')).toBeNull();
  });
  it('관리자가 아니면 묶음도 버튼도 없다', async () => {
    const c = setup({}, false); render(<SkillsSettings />);
    expect((await screen.findByTestId('skills-group-approved')).textContent).toContain('쓰는 중 3');
    expect(screen.queryByTestId('skills-group-confirm')).toBeNull();
    expect(screen.queryByTestId('skill-confirm-edited')).toBeNull();
    expect(c.settingDelegates).not.toHaveBeenCalled();
  });
  it('기능이 꺼졌고 확인할 것이 없으면 거르기 칸도 없다', async () => {
    const c = setup({ listSkills: vi.fn(async () => [DONE]), settingDelegates: vi.fn(async () => ({ enabled: false, delegates: [] })) });
    render(<SkillsSettings />);
    await screen.findByTestId('skill-row-done');
    await waitFor(() => expect(c.settingDelegates).toHaveBeenCalled());
    expect(screen.queryByTestId('skill-filter-confirm')).toBeNull();
  });
  it('맡은 에이전트를 못 읽으면 수와 이름을 적지 않는다', async () => {
    const c = setup({ settingDelegates: vi.fn(async () => { throw new Error('x'); }) }); render(<SkillsSettings />);
    await screen.findByTestId('skill-who-edited');
    await waitFor(() => expect(c.settingDelegates).toHaveBeenCalled());
    expect(id('skill-who-edited').textContent).toBe('✓ 다른 에이전트새 내용을 쓰는 중▲ 설정을 맡은 에이전트확인 전이라 이전 내용을 쓴다');
  });
  it('접힌 채 누르면 펼치기만 하고, 다시 누르면 보인 본문을 보낸다', async () => {
    const c = setup(); render(<SkillsSettings />);
    await screen.findByTestId('skill-confirm-edited');
    press('skill-confirm-edited');
    expect(c.confirmSkill).not.toHaveBeenCalled();
    expect(id('skill-read-first-edited')).toBeTruthy();
    const lines = id('skill-lines-edited').textContent!;
    for (const x of ['old line', 'two', 'three', '2줄 추가, 1줄 삭제']) expect(lines).toContain(x);
    press('skill-confirm-edited');
    await waitFor(() => expect(c.confirmSkill).toHaveBeenCalledWith('edited', EDITED.body));
  });
  it('더블클릭으로는 확인되지 않는다', async () => {
    const c = setup(); render(<SkillsSettings />);
    const button = await screen.findByTestId('skill-confirm-edited');
    fireEvent.click(button, { detail: 1 }); fireEvent.click(button, { detail: 2 });
    expect(c.confirmSkill).not.toHaveBeenCalled();
    expect(id('skill-read-first-edited')).toBeTruthy();
  });
  it('바뀐 줄이 칸을 넘치면 아래에 더 있다고 말한다', async () => {
    const tall = vi.spyOn(Element.prototype, 'scrollHeight', 'get').mockReturnValue(1229);
    try {
      setup(); render(<SkillsSettings />);
      fireEvent.click(await screen.findByTestId('skill-confirm-edited'));
      expect(id('skill-lines-edited').textContent).toContain('아래에 내용이 더 있다');
    } finally { tall.mockRestore(); }
  });
  it('맡은 에이전트가 없으면 모든 에이전트라고 적는다', async () => {
    setup({ settingDelegates: vi.fn(async () => ({ enabled: true, delegates: [] })) }); render(<SkillsSettings />);
    await waitFor(() => expect(id('skill-who-edited').textContent).toContain('모든 에이전트 3명'));
    expect(id('skills-group-confirm').textContent).not.toContain('설정을 맡은 에이전트도');
  });
  it('새 스킬은 본문 전부를 보인다', async () => {
    setup(); render(<SkillsSettings />);
    await screen.findByTestId('skill-confirm-fresh');
    press('skill-confirm-fresh');
    expect(id('skill-body-fresh').textContent).toBe(FRESH.body);
  });
  it('이전 판은 전부를 보인 뒤에 돌린다', async () => {
    const c = setup(); render(<SkillsSettings />);
    await screen.findByTestId('skill-restore-edited');
    press('skill-restore-edited');
    expect(c.restoreSkill).not.toHaveBeenCalled();
    expect(id('skill-body-edited-previous').textContent).toBe(EDITED.confirmedBody);
    // 돌릴지 묻는 동안에는 확인할 수 없다 — 보이는 것이 새 내용이 아니다.
    expect(screen.queryByTestId('skill-confirm-edited')).toBeNull();
    press('skill-restore-start-edited');
    await waitFor(() => expect(c.restoreSkill).toHaveBeenCalledWith('edited', EDITED.body, EDITED.confirmedBody));
  });
  it('돌리지 못한 까닭을 그 줄에 적는다', async () => {
    setup({ restoreSkill: vi.fn(async () => { throw new ApiError(409, 'secret_in_value', 'nothing was changed'); }) }); render(<SkillsSettings />);
    await screen.findByTestId('skill-restore-edited');
    press('skill-restore-edited'); press('skill-restore-start-edited');
    expect((await screen.findByTestId('skill-error-edited')).textContent).toContain('저장된 비밀');
  });
  it('읽는 사이 바뀌었으면 확인하지 않고 새 내용을 보인다', async () => {
    const next = { ...EDITED, body: 'one\nsneaky' };
    const listSkills = vi.fn(async () => [EDITED]);
    const c = setup({ listSkills, confirmSkill: vi.fn(async () => { listSkills.mockResolvedValue([next]); throw new ApiError(409, 'skill_changed', 'x'); }) });
    render(<SkillsSettings />);
    await screen.findByTestId('skill-confirm-edited');
    press('skill-confirm-edited'); press('skill-confirm-edited');
    expect((await screen.findByTestId('skill-changed-edited')).textContent).toContain('또 바뀌었다');
    await waitFor(() => expect(id('skill-lines-edited').textContent).toContain('sneaky'));
    expect(c.confirmSkill).toHaveBeenCalledTimes(1);
    // 바뀐 새 내용은 한 번 누른 것으로 확인되지 않는다.
    await waitFor(() => expect((id('skill-confirm-edited') as HTMLButtonElement).disabled).toBe(false));
    press('skill-confirm-edited');
    expect(c.confirmSkill).toHaveBeenCalledTimes(1);
    expect(id('skill-read-first-edited')).toBeTruthy();
    press('skill-confirm-edited');
    await waitFor(() => expect(c.confirmSkill).toHaveBeenLastCalledWith('edited', next.body));
  });
  it('고친 스킬도 확인하지 않고 끌 수 있다', async () => {
    const c = setup(); render(<SkillsSettings />);
    const row = within(await screen.findByTestId('skill-row-edited'));
    fireEvent.click(row.getByRole('button', { name: '끄기…' }));
    fireEvent.click(row.getAllByRole('button', { name: /끄기|끈다/ }).at(-1)!);
    await waitFor(() => expect(c.disableSkill).toHaveBeenCalledWith('edited'));
    expect(c.confirmSkill).not.toHaveBeenCalled();
  });
  it('돌릴지 묻는 사이 바뀌면 그 물음을 닫는다', async () => {
    const listSkills = vi.fn(async () => [EDITED]);
    setup({ listSkills }); render(<SkillsSettings />);
    await screen.findByTestId('skill-restore-edited');
    press('skill-restore-edited');
    listSkills.mockResolvedValue([{ ...EDITED, body: 'one\nsneaky' }]);
    useActiveStore.getState().set({ skillsRevision: 1 });
    await screen.findByTestId('skill-changed-edited');
    expect(screen.queryByTestId('skill-restore-start-edited')).toBeNull();
  });
  it('다른 관리자가 먼저 확인했으면 오류로 말하지 않는다', async () => {
    const listSkills = vi.fn(async () => [EDITED]);
    setup({ listSkills, confirmSkill: vi.fn(async () => { listSkills.mockResolvedValue([DONE]); throw new ApiError(409, 'already_confirmed', 'nothing to confirm'); }) });
    render(<SkillsSettings />);
    await screen.findByTestId('skill-confirm-edited');
    press('skill-confirm-edited'); press('skill-confirm-edited');
    await screen.findByTestId('skill-row-done');
    expect(screen.queryByRole('alert')).toBeNull();
  });
});

describe('목차의 숫자', () => {
  const open = () => render(<SettingsScreen initialSection="skills" onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
  it('묶음과 같은 수이고, 확인하면 함께 줄어든다', async () => {
    const listSkills = vi.fn(async () => [EDITED, FRESH]);
    setup({ listSkills, confirmSkill: vi.fn(async () => { listSkills.mockResolvedValue([FRESH]); return DONE; }) }); open();
    expect((await screen.findByTestId('settings-nav-skills-warn')).textContent).toBe('! 2확인할 스킬 2개');
    expect(id('settings-menu-warn').textContent).toBe('! 2확인할 스킬 2개');
    await screen.findByTestId('skill-confirm-edited');
    press('skill-confirm-edited'); press('skill-confirm-edited');
    await waitFor(() => expect(id('settings-nav-skills-warn').textContent).toBe('! 1확인할 스킬 1개'));
    expect(id('skills-group-confirm').textContent).toContain('확인 필요 1');
  });
  it('관리자가 아니면 없다', async () => {
    setup({}, false); open();
    await screen.findByTestId('skill-row-edited');
    expect(screen.queryByTestId('settings-nav-skills-warn')).toBeNull();
  });
});

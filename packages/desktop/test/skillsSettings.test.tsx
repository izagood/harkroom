import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import type { WorkspaceSkillView } from '@harkroom/shared';
import { skillGroupOf } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController, type Controller as ControllerType } from '../src/state/controller';
import {
  SkillsSettings, approveConfirmText, rejectConfirmText, disableConfirmText,
} from '../src/components/settings/SkillsSettings';
import { translator } from '../src/i18n';
import { ApiError } from '../src/lib/api';
import { Workspace } from '../src/components/Workspace';
import { acc, chan, fakeApi, fakeWsFactory, msg } from './helpers/fakeApi';

/**
 * 워크스페이스 스킬 승인 화면(#311).
 *
 * 무엇을 지키는가: 승인은 그 본문이 **모든 에이전트의 스킬 디렉터리에 `SKILL.md` 로
 * 깔리는** 일이다(러너의 `syncSkills`).
 * 그래서 이 회귀선이 지키는 것은 배치가 아니라 세 가지다 — (1) 승인 권한이 없는 사람에게는
 * 컨트롤이 **아예 없고**, (2) 확인을 거치기 전에는 요청이 **나가지 않으며**, (3) 본문은
 * 해석되지 않고 **실제 바이트 그대로** 보인다. 셋 중 하나라도 새면 승인 게이트가 있는
 * 것과 없는 것이 같아진다.
 */

const skill = (slug: string, extra: Partial<WorkspaceSkillView> = {}): WorkspaceSkillView => ({
  slug,
  body: `${slug} 본문`,
  proposedBy: 'a1',
  proposedAt: '2026-09-01T00:00:00.000Z',
  approvedBy: null,
  approvedAt: null,
  disabledAt: null,
  ...extra,
});

const PENDING = skill('pending-one');
const APPROVED = skill('approved-one', { approvedBy: 'u1', approvedAt: '2026-09-02T00:00:00.000Z' });
const DISABLED = skill('disabled-one', { disabledAt: '2026-09-03T00:00:00.000Z' });

const fakeController = (overrides: Record<string, unknown> = {}) => {
  const c = {
    listSkills: vi.fn(async (): Promise<WorkspaceSkillView[]> => [PENDING, APPROVED, DISABLED]),
    approveSkill: vi.fn(async (slug: string) => skill(slug, { approvedAt: 'now' })),
    disableSkill: vi.fn(async (slug: string) => skill(slug, { disabledAt: 'now' })),
    ...overrides,
  };
  setController(c as unknown as ControllerType);
  return c;
};

/** admin 인가 아닌가만 다르다 — 그 한 가지가 컨트롤의 유무를 정한다. */
const signIn = (isAdmin: boolean) => {
  useAppStore.getState().set({
    me: acc('u1', 'me', 'human', isAdmin),
    accounts: { u1: acc('u1', 'me', 'human', isAdmin), a1: acc('a1', 'fizz', 'agent') },
  });
};

/**
 * **언어를 고정한다.** 이 파일이 재는 것은 승인 게이트지 문구의 언어가 아니고, 아래
 * 축 하나가 *"거부에는 파일 이야기가 없고 비활성화에는 있다"* 를 **한국어 낱말로**
 * 잰다 — 그 대비가 이 화면의 요점이라(#325) 낱말을 지우면 축이 무의미해진다.
 * 언어를 재는 자리는 `i18n.test.tsx` 하나다.
 */
const ko = translator('ko');
// 문구의 **사실성**을 두 사전에서 함께 지킨다 — 한쪽만 고치면 다른 쪽이 옛말을 남긴다.
const en = translator('en');

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  localStorage.clear();
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
});
// **언어를 고정한다**(이 묶음의 문구가 사전을 지나면서 기본이 영어가 됐다). 이 파일이
// 재는 것은 언어가 아니라 **그 언어로 표현된 규율**이다 — 언어를 재는 자리는
// `i18n.test.tsx` 하나이고, 두 곳에서 재면 문구를 고칠 때 한쪽만 고쳐진다
// (`gallery.test.tsx`·`agentGrid.test.tsx` 와 같은 규약).
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
  setController(null as unknown as ControllerType);
});

describe('1. 세 묶음으로 나뉜다', () => {
  it('승인 대기·쓰는 중·끈 것이 각각 자기 항목을 갖는다', async () => {
    signIn(true);
    fakeController();
    render(<SkillsSettings />);

    await screen.findByText('pending-one');
    // 제목에 개수가 붙는다 — 셋이 한 묶음에 몰려 있으면 여기서 갈린다.
    expect(screen.getByTestId('skills-group-pending').textContent).toContain('승인 대기 1');
    expect(screen.getByTestId('skills-group-approved').textContent).toContain('쓰는 중 1');
    expect(screen.getByTestId('skills-group-disabled').textContent).toContain('끈 것 1');
    // 거르면 그 묶음만 남는다.
    fireEvent.click(screen.getByTestId('skill-filter-approved'));
    expect(screen.queryByText('pending-one')).toBeNull();
    fireEvent.click(screen.getByTestId('skill-filter-all'));
    expect(screen.getByText('approved-one')).toBeTruthy();
    expect(screen.getByText('disabled-one')).toBeTruthy();
  });

  it('판정은 한 함수다 — 비활성이 승인을 이긴다', () => {
    // 승인됐다가 비활성된 스킬은 **비활성 하나**다. 화면이 자리마다 조건식을 다시 쓰면
    // 이 스킬이 승인됨과 비활성 두 묶음에 동시에 뜬다.
    expect(skillGroupOf(PENDING)).toBe('pending');
    expect(skillGroupOf(APPROVED)).toBe('approved');
    expect(skillGroupOf(DISABLED)).toBe('disabled');
    expect(skillGroupOf(skill('x', { approvedAt: 'a', disabledAt: 'd' }))).toBe('disabled');
  });
});

describe('2. 비-admin 에게 컨트롤이 렌더되지 않는다', () => {
  it('목록은 보이지만 승인·거부·비활성 버튼이 **없다**(비활성이 아니라 부재)', async () => {
    signIn(false);
    fakeController();
    render(<SkillsSettings />);

    // 목록 자체는 로그인한 사람 누구나 본다 — `GET /skills` 가 requireAccount 다.
    await screen.findByText('pending-one');
    expect(screen.getByText('approved-one')).toBeTruthy();

    // 눌러도 403 이 나는 버튼을 보여 주면, 사람은 자기가 뭘 잘못했다고 생각한다.
    for (const label of ['승인', '거부', '끄기…']) {
      expect(screen.queryByRole('button', { name: label })).toBeNull();
    }
    // 비활성 상태로도 존재하지 않는다.
    expect(screen.queryByText('승인')).toBeNull();
  });

  it('admin 에게는 그 컨트롤이 있다 — 위 단언이 "아무것도 없어서" 통과한 것이 아니다', async () => {
    signIn(true);
    fakeController();
    render(<SkillsSettings />);

    await screen.findByText('pending-one');
    expect(screen.getByRole('button', { name: '승인' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '거부' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '끄기…' })).toBeTruthy();
  });
});

describe('3. 승인은 확인을 거친다 — `window.confirm` 이 아니다', () => {
  it('확인 전에는 요청이 나가지 않고, 문구에 "모든 에이전트"가 있다', async () => {
    signIn(true);
    const c = fakeController();
    // 브라우저 확인창을 쓰면 이 목이 불린다. 이 저장소가 명시적으로 거절한 수단이다.
    const nativeConfirm = vi.fn(() => true);
    vi.stubGlobal('confirm', nativeConfirm);

    render(<SkillsSettings />);
    await screen.findByText('pending-one');

    fireEvent.click(screen.getByRole('button', { name: '승인' }));

    // 첫 클릭은 확인을 띄울 뿐이다 — 여기서 요청이 나가면 확인 단계가 장식이다.
    expect(c.approveSkill).not.toHaveBeenCalled();
    expect(nativeConfirm).not.toHaveBeenCalled();
    const confirmText = screen.getByText(approveConfirmText(ko));
    expect(confirmText.textContent).toContain('모든 에이전트');

    fireEvent.click(screen.getByRole('button', { name: '승인 확인' }));
    await waitFor(() => expect(c.approveSkill).toHaveBeenCalledWith('pending-one', 'pending-one 본문'));

    vi.unstubAllGlobals();
  });

  /**
   * **확인 문구는 실제로 일어나는 일을 말해야 한다.** 옛 문구는 "모든 에이전트가 이 스킬을 시스템 프롬프트로
   * 읽는다"였는데, 실제로는 러너가 본문을 파일로 깔고 에이전트가 **필요할 때** 읽는다. 본문 전체가 언제나
   * 모두에게 들어간다고 읽히면 승인 판단이 실제보다 무거워진다. 도구 이름은 적지 않는다(소유자 결정 2026-12-25).
   */
  it('승인 문구는 「필요할 때 읽고 따른다」고 말한다 — 시스템 프롬프트라고도, 도구 이름으로도 말하지 않는다', () => {
    expect(approveConfirmText(ko)).toContain('필요할 때');
    expect(approveConfirmText(en)).toContain('when needed');
    for (const t of [ko, en]) {
      for (const text of [approveConfirmText(t), rejectConfirmText(t), disableConfirmText(t), t('skills.group.subtitle'), t('skills.usage.staleHint')]) {
        expect(text).not.toMatch(/시스템 프롬프트|system prompt|하네스|harness|claude|codex|opencode/i);
      }
    }
    // 승인이 **모두에게** 미치는 일이라는 사실은 그대로 남는다 — 그것이 게이트의 이유다.
    expect(approveConfirmText(ko)).toContain('모든 에이전트');
    expect(approveConfirmText(en)).toContain('every agent');
  });

  it('취소하면 확인이 닫히고 요청은 끝내 나가지 않는다', async () => {
    signIn(true);
    const c = fakeController();
    render(<SkillsSettings />);
    await screen.findByText('pending-one');

    fireEvent.click(screen.getByRole('button', { name: '승인' }));
    fireEvent.click(screen.getByRole('button', { name: '취소' }));

    expect(screen.queryByText(approveConfirmText(ko))).toBeNull();
    expect(c.approveSkill).not.toHaveBeenCalled();
  });
});

describe('3-b. 거부·비활성도 확인을 거친다(#325)', () => {
  // 승인에만 확인이 있고 거부·비활성에는 없던 것이 #325 의 "함께 볼 것"이다.
  // 비활성은 되돌리기 번거롭다 — 러너가 다음 턴에 이미 깔린 파일과 링크를 지우고,
  // 되돌리는 라우트가 없어 에이전트가 다시 제안하는 수밖에 없다. 그래서 승인과 같은
  // 인라인 확인을 요구한다. **첫 클릭에 요청이 나가면 확인 단계가 장식이다.**

  it('거부는 첫 클릭에 나가지 않고, 확인을 누른 뒤에만 나간다', async () => {
    signIn(true);
    const c = fakeController();
    const nativeConfirm = vi.fn(() => true);
    vi.stubGlobal('confirm', nativeConfirm);

    render(<SkillsSettings />);
    await screen.findByText('pending-one');

    fireEvent.click(screen.getByRole('button', { name: '거부' }));
    expect(c.disableSkill).not.toHaveBeenCalled();
    // 브라우저 확인창으로 대신하면 Tauri 웹뷰에서 막힐 수 있다 — 이 저장소가 거절한 수단이다.
    expect(nativeConfirm).not.toHaveBeenCalled();
    expect(screen.getByText(rejectConfirmText(ko))).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: '거부 확인' }));
    await waitFor(() => expect(c.disableSkill).toHaveBeenCalledWith('pending-one'));

    vi.unstubAllGlobals();
  });

  it('비활성화도 첫 클릭에 나가지 않고, 확인을 누른 뒤에만 나간다', async () => {
    signIn(true);
    const c = fakeController();
    render(<SkillsSettings />);
    await screen.findByText('approved-one');

    fireEvent.click(screen.getByRole('button', { name: '끄기…' }));
    expect(c.disableSkill).not.toHaveBeenCalled();
    expect(screen.getByText(disableConfirmText(ko))).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: '끄기 확인' }));
    await waitFor(() => expect(c.disableSkill).toHaveBeenCalledWith('approved-one'));
  });

  it('취소하면 확인이 닫히고 요청은 끝내 나가지 않는다', async () => {
    signIn(true);
    const c = fakeController();
    render(<SkillsSettings />);
    await screen.findByText('pending-one');

    fireEvent.click(screen.getByRole('button', { name: '거부' }));
    fireEvent.click(screen.getByRole('button', { name: '취소' }));

    expect(screen.queryByText(rejectConfirmText(ko))).toBeNull();
    expect(c.disableSkill).not.toHaveBeenCalled();
  });

  it('거부와 비활성의 문구가 다르다 — 미승인에는 지울 것이 없다', async () => {
    // 한 문구를 둘에 돌려 쓰면, 승인된 적 없는 스킬을 거부하는 사람에게 "파일을
    // 삭제한다"고 경고하게 된다. 일어나지 않는 일이다.
    signIn(true);
    fakeController();
    render(<SkillsSettings />);
    await screen.findByText('pending-one');

    fireEvent.click(screen.getByRole('button', { name: '거부' }));
    expect(screen.queryByText(disableConfirmText(ko))).toBeNull();
    expect(screen.getByText(rejectConfirmText(ko)).textContent).not.toContain('지워진다');

    fireEvent.click(screen.getByRole('button', { name: '끄기…' }));
    expect(screen.getByText(disableConfirmText(ko)).textContent).toContain('지워진다');
  });

  it('승인 확인을 열면 거부 확인이 닫힌다 — 취소 버튼이 둘씩 뜨지 않는다', async () => {
    signIn(true);
    fakeController();
    render(<SkillsSettings />);
    await screen.findByText('pending-one');

    fireEvent.click(screen.getByRole('button', { name: '거부' }));
    fireEvent.click(screen.getByRole('button', { name: '승인' }));

    // 둘 다 열려 있으면 getByRole 이 "여럿 찾음"으로 던진다 — 사람도 어느 쪽을
    // 취소하는지 알 수 없다.
    expect(screen.getByRole('button', { name: '취소' })).toBeTruthy();
    expect(screen.queryByText(rejectConfirmText(ko))).toBeNull();
    expect(screen.getByText(approveConfirmText(ko))).toBeTruthy();
  });
});

describe('4. 승인하면 그 항목이 승인됨으로 옮겨간다', () => {
  it('라우트를 부르고 **목록을 다시 읽는다** — 화면의 사본을 손으로 고치지 않는다', async () => {
    signIn(true);
    let approved = false;
    const c = fakeController({
      listSkills: vi.fn(async () => [
        approved ? skill('pending-one', { approvedBy: 'u1', approvedAt: 'now' }) : PENDING,
      ]),
      approveSkill: vi.fn(async (slug: string) => { approved = true; return skill(slug); }),
    });

    render(<SkillsSettings />);
    await screen.findByText('pending-one');
    expect(screen.getByTestId('skills-group-pending').textContent).toContain('승인 대기 1');

    fireEvent.click(screen.getByRole('button', { name: '승인' }));
    fireEvent.click(screen.getByRole('button', { name: '승인 확인' }));

    // 서버가 정본이다. 화면이 자기 배열만 옮기면, 승인이 실패했는데도 옮겨간 것처럼 보인다.
    await waitFor(() => expect(screen.getByTestId('skills-group-approved').textContent).toContain('쓰는 중 1'));
    expect(screen.queryByTestId('skills-group-pending')).toBeNull();
    expect(c.listSkills).toHaveBeenCalledTimes(2);
  });

  it('실패하면 사유가 화면에 남고 목록은 그대로다 — 조용히 삼키지 않는다', async () => {
    signIn(true);
    fakeController({
      approveSkill: vi.fn(async () => { throw new Error('이미 승인되었다'); }),
    });

    render(<SkillsSettings />);
    await screen.findByText('pending-one');
    fireEvent.click(screen.getByRole('button', { name: '승인' }));
    fireEvent.click(screen.getByRole('button', { name: '승인 확인' }));

    // 서버가 말해 준 사유를 그대로 보인다 — 우리가 지어낸 한 줄로 덮으면 사유가 사라진다.
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('이미 승인되었다');
    // 누른 줄 안에 선다 — 목록 맨 위면 긴 목록에서 화면 밖이다.
    expect(screen.getByTestId('skill-row-pending-one').contains(alert)).toBe(true);
  });
});

describe('4-b. 읽는 사이 내용이 바뀌면 승인되지 않는다', () => {
  const V1 = skill('pending-one', { body: '첫 내용' });
  const V2 = skill('pending-one', { body: '바뀐 내용', proposedAt: '2026-09-01T00:05:00.000Z' });
  const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

  it('승인을 누르면 본문이 펼쳐지고, 그 본문이 요청에 실린다', async () => {
    signIn(true);
    const c = fakeController({ listSkills: vi.fn(async () => [V1]) });
    render(<SkillsSettings />);
    await screen.findByText('pending-one');
    expect(screen.queryByTestId('skill-body-pending-one')).toBeNull();
    click('승인');
    expect(screen.getByTestId('skill-body-pending-one').textContent).toBe('첫 내용');
    click('승인 확인');
    await waitFor(() => expect(c.approveSkill).toHaveBeenCalledWith('pending-one', '첫 내용'));
    expect(screen.queryByTestId('skill-changed-pending-one')).toBeNull();
  });

  it('서버가 `skill_changed` 로 거절하면 새 내용을 보이고, 다시 눌러야 승인된다', async () => {
    signIn(true);
    let list = [V1];
    const c = fakeController({
      listSkills: vi.fn(async () => list),
      approveSkill: vi.fn(async (_slug: string, body: string) => {
        if (body === V1.body) { list = [V2]; throw new ApiError(409, 'skill_changed', 'changed'); }
        return V2;
      }),
    });
    render(<SkillsSettings />);
    await screen.findByText('pending-one');
    click('승인');
    click('승인 확인');

    expect((await screen.findByTestId('skill-changed-pending-one')).textContent).toContain(ko('skills.changed'));
    expect(screen.getByTestId('skill-body-pending-one').textContent).toBe('바뀐 내용');
    // 확인은 닫혔다 — 같은 자리를 한 번 더 눌러 승인되지 않는다.
    expect(screen.queryByRole('button', { name: '승인 확인' })).toBeNull();
    expect(c.approveSkill).toHaveBeenCalledTimes(1);

    click('승인');
    click('승인 확인');
    await waitFor(() => expect(c.approveSkill).toHaveBeenLastCalledWith('pending-one', '바뀐 내용'));
    await waitFor(() => expect(screen.queryByTestId('skill-changed-pending-one')).toBeNull());
  });

  it('확인을 연 사이 새 제안 이벤트가 오면 확인이 닫히고 바뀌었다고 말한다', async () => {
    signIn(true);
    let list = [V1];
    const c = fakeController({ listSkills: vi.fn(async () => list) });
    render(<SkillsSettings />);
    await screen.findByText('pending-one');
    click('승인');
    list = [V2];
    act(() => useAppStore.getState().set({ skillsRevision: 1 }));

    await screen.findByTestId('skill-changed-pending-one');
    expect(screen.getByTestId('skill-body-pending-one').textContent).toBe('바뀐 내용');
    expect(screen.queryByRole('button', { name: '승인 확인' })).toBeNull();
    expect(c.approveSkill).not.toHaveBeenCalled();
  });

  it('읽고 접어 둔 뒤 바뀌어도 말하고, 읽은 적 없거나 그대로면 말하지 않는다', async () => {
    signIn(true);
    const other = skill('other-one');
    let list = [V1, other];
    fakeController({ listSkills: vi.fn(async () => list) });
    render(<SkillsSettings targetId="pending-one" />);
    await screen.findByTestId('skill-body-pending-one');
    click('본문 접기');
    act(() => useAppStore.getState().set({ skillsRevision: 1 }));
    await screen.findByText('pending-one');
    expect(screen.queryByTestId('skill-changed-pending-one')).toBeNull();

    list = [V2, { ...other, body: '다른 내용' }];
    act(() => useAppStore.getState().set({ skillsRevision: 2 }));
    await screen.findByTestId('skill-changed-pending-one');
    expect(screen.queryByTestId('skill-changed-other-one')).toBeNull();
  });

  it('새로 들어온 줄만 짚고, 본문의 글자는 승인될 것과 같다', async () => {
    signIn(true);
    const old = skill('pending-one', { body: 'a\nb\nc' });
    const next = skill('pending-one', { body: 'a\nc\nd' });
    let list = [old];
    fakeController({ listSkills: vi.fn(async () => list) });
    render(<SkillsSettings targetId="pending-one" />);
    await screen.findByTestId('skill-body-pending-one');
    list = [next];
    act(() => useAppStore.getState().set({ skillsRevision: 1 }));
    expect((await screen.findByTestId('skill-diff-pending-one')).textContent).toContain('새 줄 1개, 빠진 줄 1개');
    const body = screen.getByTestId('skill-body-pending-one');
    expect(body.textContent).toBe('a\nc\nd');
    expect([...body.querySelectorAll('[data-added]')].map((e) => e.textContent)).toEqual(['d']);
  });

  it('읽은 뒤 연달아 바뀌면 처음 읽은 본문과 견주고, 접으면 거기서부터 다시 견준다', async () => {
    signIn(true);
    let list = [skill('pending-one', { body: 'a\nb' })];
    fakeController({ listSkills: vi.fn(async () => list) });
    render(<SkillsSettings targetId="pending-one" />);
    await screen.findByTestId('skill-body-pending-one');
    const change = async (revision: number, body: string) => {
      list = [skill('pending-one', { body })];
      await act(async () => { useAppStore.getState().set({ skillsRevision: revision }); });
      expect(screen.getByTestId('skill-body-pending-one').textContent).toBe(body);
    };
    const added = () => [...screen.getByTestId('skill-body-pending-one').querySelectorAll('[data-added]')].map((e) => e.textContent);
    await change(1, 'a\nSECOND\nb');
    expect(added()).toEqual(['SECOND\n']);
    await change(2, 'a\nSECOND\nb\nthird');
    expect(added()).toEqual(['SECOND\n', 'third']);
    expect(screen.getByTestId('skill-diff-pending-one').textContent).toContain('새 줄 2개');

    click('본문 접기');
    await change(3, 'a\nSECOND\nb\nthird\nfourth');
    expect(added()).toEqual(['fourth']);
  });

  it('다시 읽는 동안에는 승인하지 못하고, 늦게 온 앞 답은 버린다', async () => {
    signIn(true);
    const answers: ((list: WorkspaceSkillView[]) => void)[] = [];
    const listSkills = vi.fn<() => Promise<WorkspaceSkillView[]>>(async () => [V1]);
    const c = fakeController({ listSkills });
    render(<SkillsSettings targetId="pending-one" />);
    await screen.findByTestId('skill-body-pending-one');
    click('승인');
    const confirm = () => screen.getByRole<HTMLButtonElement>('button', { name: '승인 확인' });
    expect(confirm().disabled).toBe(false);
    listSkills.mockImplementation(() => new Promise((r) => { answers.push(r); }));
    act(() => useAppStore.getState().set({ skillsRevision: 1 }));
    act(() => useAppStore.getState().set({ skillsRevision: 2 }));
    expect(confirm().disabled).toBe(true);
    fireEvent.click(confirm());
    expect(c.approveSkill).not.toHaveBeenCalled();

    await act(async () => answers[1]!([V2]));
    await act(async () => answers[0]!([V1]));
    expect(screen.getByTestId('skill-body-pending-one').textContent).toBe('바뀐 내용');
    expect(screen.getByRole<HTMLButtonElement>('button', { name: '승인' }).disabled).toBe(false);
  });

  it('바뀐 것을 안 때 한 번만 그 줄로 옮기고, 다른 스킬 소식에는 움직이지 않는다', async () => {
    signIn(true);
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    try {
      let list = [V1];
      fakeController({ listSkills: vi.fn(async () => list) });
      render(<SkillsSettings targetId="pending-one" />);
      await screen.findByTestId('skill-body-pending-one');
      const news = async (revision: number, next: WorkspaceSkillView[]) => {
        list = next;
        await act(async () => { useAppStore.getState().set({ skillsRevision: revision }); });
      };
      await news(1, [V2]);
      expect(scroll).toHaveBeenCalledTimes(1);
      expect(scroll.mock.contexts[0]).toBe(screen.getByTestId('skill-row-pending-one'));
      await news(2, [V2, skill('other-one')]);
      expect(screen.getByText('other-one')).toBeTruthy();
      expect(scroll).toHaveBeenCalledTimes(1);
    } finally { Reflect.deleteProperty(Element.prototype, 'scrollIntoView'); }
  });

  it('다시 읽는 동안 목록을 비우지 않고, 바뀐 스킬이 있으면 거르기를 전체로 되돌린다', async () => {
    signIn(true);
    const using = skill('pending-one', { body: '첫 내용', approvedAt: '2026-09-01T00:00:00.000Z', approvedBy: 'u1' });
    let answer: (list: WorkspaceSkillView[]) => void = () => {};
    const listSkills = vi.fn<() => Promise<WorkspaceSkillView[]>>(async () => [using]);
    fakeController({ listSkills });
    render(<SkillsSettings targetId="pending-one" />);
    fireEvent.click(await screen.findByTestId('skill-filter-approved'));
    listSkills.mockImplementationOnce(() => new Promise((r) => { answer = r; }));
    act(() => useAppStore.getState().set({ skillsRevision: 1 }));
    expect(screen.getByTestId('skill-body-pending-one').textContent).toBe('첫 내용');
    await act(async () => answer([V2]));
    expect(screen.getByTestId('skill-filter-all').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('skill-changed-pending-one')).toBeTruthy();
  });

  it('관리자가 아니면 승인하라고 말하지 않는다', async () => {
    signIn(false);
    let list = [V1];
    fakeController({ listSkills: vi.fn(async () => list) });
    render(<SkillsSettings targetId="pending-one" />);
    await screen.findByTestId('skill-body-pending-one');
    list = [V2];
    act(() => useAppStore.getState().set({ skillsRevision: 1 }));
    expect((await screen.findByTestId('skill-changed-pending-one')).textContent).not.toContain('승인');
  });

  it('본문이 칸보다 길면 아래에 더 있다고 말하고, 끝까지 내리면 거둔다', async () => {
    signIn(true);
    const size = (name: 'scrollHeight' | 'clientHeight', value: number) =>
      vi.spyOn(Element.prototype, name, 'get').mockReturnValue(value);
    const spies = [size('scrollHeight', 900), size('clientHeight', 384)];
    try {
      fakeController({ listSkills: vi.fn(async () => [V1]) });
      render(<SkillsSettings targetId="pending-one" />);
      const body = await screen.findByTestId('skill-body-pending-one');
      expect(screen.getByTestId('skill-more-pending-one').textContent).toContain('아래에 내용이 더 있다');
      body.scrollTop = 516;
      fireEvent.scroll(body);
      expect(screen.queryByTestId('skill-more-pending-one')).toBeNull();
    } finally { spies.forEach((s) => s.mockRestore()); }
  });
});

describe('5. 본문은 해석되지 않는다', () => {
  const RAW = '<script>alert(1)</script> **굵게** [링크](https://example.com)';

  it('마크다운 문법과 태그가 **글자 그대로** 보이고, 요소로 만들어지지 않는다', async () => {
    signIn(true);
    fakeController({ listSkills: vi.fn(async () => [skill('inject', { body: RAW })]) });

    render(<SkillsSettings />);
    await screen.findByText('inject');
    fireEvent.click(screen.getByRole('button', { name: '본문 보기' }));

    const pre = await screen.findByTestId('skill-body-inject');
    // 승인하는 사람이 보는 글자가 곧 에이전트가 읽을 바이트여야 한다.
    expect(pre.tagName).toBe('PRE');
    expect(pre.textContent).toBe(RAW);
    // 마크다운으로 그리면 `**굵게**` 는 <strong> 이 되고 `[링크](...)` 는 <a> 가 된다.
    expect(pre.querySelector('strong')).toBeNull();
    expect(pre.querySelector('a')).toBeNull();
    // HTML 로 그리면 `<script>` 는 요소가 되어 글자에서 사라진다.
    expect(pre.querySelector('script')).toBeNull();
    expect(pre.childElementCount).toBe(0);
    expect(pre.textContent).toContain('<script>');
    expect(pre.textContent).toContain('**굵게**');
  });
});

describe('6. 제안 알림의 진입점이 설정을 스킬 절로 연다', () => {
  /** Workspace 를 통째로 띄운다 — 조각 테스트는 그 사이 배선을 보지 않는다. */
  const bootWorkspace = (onOpenSettings: () => void) => {
    setController({
      api: fakeApi(),
      openChannel: vi.fn().mockResolvedValue(undefined),
      openThread: vi.fn(), closeThread: vi.fn(), startDm: vi.fn(), logout: vi.fn(),
      createChannel: vi.fn(), updateChannel: vi.fn(), setChannelNotifyLevel: vi.fn(),
      toggleChannelStar: vi.fn(), notifyTyping: vi.fn(), refreshAccounts: vi.fn(),
      send: vi.fn(), loadOlder: vi.fn(),
      goBack: vi.fn().mockResolvedValue(false), goForward: vi.fn().mockResolvedValue(false),
    } as unknown as ControllerType);
    useAppStore.getState().set({
      me: acc('u1', 'admin', 'human', true),
      accounts: { u1: acc('u1', 'admin', 'human', true), a1: acc('a1', 'fizz', 'agent') },
      channels: [chan('c1', 'general')],
      connected: true,
      activeChannelId: 'c1',
      messages: {
        c1: [msg('m1', 'c1', 1, '스킬이 제안되었습니다: **note-taking** — 승인을 기다리고 있습니다.', 'a1', {
          kind: 'system',
          // 서버(`proposeSkill`)가 남기는 표시. 본문 글자가 아니라 이 값이 진입점을 만든다.
          meta: { skillSlug: 'note-taking' },
        })],
      },
    });
    render(<Workspace onLogout={vi.fn()} onOpenSettings={onOpenSettings} />);
  };

  it('알림의 버튼을 누르면 `onOpenSettings("skills", slug)` 가 불린다', async () => {
    const onOpenSettings = vi.fn();
    bootWorkspace(onOpenSettings);

    const enter = await screen.findByRole('button', { name: '스킬 승인 화면 열기' });
    fireEvent.click(enter);

    // `#279` 의 신호를 재사용한다 — 새 신호를 만들지 않는다. 대상까지 넘겨야
    // 설정이 그 스킬을 펼친 채로 열린다.
    expect(onOpenSettings).toHaveBeenCalledWith('skills', 'note-taking');
  });

  it('표시가 없는 시스템 메시지에는 그 버튼이 없다', async () => {
    const onOpenSettings = vi.fn();
    setController({
      api: fakeApi(),
      openChannel: vi.fn().mockResolvedValue(undefined),
      openThread: vi.fn(), closeThread: vi.fn(), startDm: vi.fn(), logout: vi.fn(),
      createChannel: vi.fn(), updateChannel: vi.fn(), setChannelNotifyLevel: vi.fn(),
      toggleChannelStar: vi.fn(), notifyTyping: vi.fn(), refreshAccounts: vi.fn(),
      send: vi.fn(), loadOlder: vi.fn(),
      goBack: vi.fn().mockResolvedValue(false), goForward: vi.fn().mockResolvedValue(false),
    } as unknown as ControllerType);
    useAppStore.getState().set({
      me: acc('u1', 'admin', 'human', true),
      accounts: { u1: acc('u1', 'admin', 'human', true), a1: acc('a1', 'fizz', 'agent') },
      channels: [chan('c1', 'general')],
      connected: true,
      activeChannelId: 'c1',
      messages: { c1: [msg('m1', 'c1', 1, '스킬이 제안되었습니다: **note-taking**', 'a1', { kind: 'system' })] },
    });
    render(<Workspace onLogout={vi.fn()} onOpenSettings={onOpenSettings} />);

    await screen.findByText(/스킬이 제안되었습니다/);
    expect(screen.queryByRole('button', { name: '스킬 승인 화면 열기' })).toBeNull();
  });

  it('설정이 대상과 함께 열리면 그 스킬의 본문이 펼쳐진 채로 온다', async () => {
    signIn(true);
    fakeController();
    render(<SkillsSettings targetId="approved-one" />);

    // 승인하러 온 사람이 본문을 보려고 한 번 더 눌러야 하면, 그 클릭이 곧 안 보고
    // 승인하는 길이 된다.
    const pre = await screen.findByTestId('skill-body-approved-one');
    expect(pre.textContent).toBe('approved-one 본문');
    expect(screen.queryByTestId('skill-body-pending-one')).toBeNull();
  });
});

describe('7. `skill.*` 이벤트를 받으면 목록이 갱신된다', () => {
  it('제안 이벤트가 오면 다시 읽는다 — 화면을 닫았다 열 필요가 없다', async () => {
    signIn(true);
    let rows = [PENDING];
    const c = fakeController({ listSkills: vi.fn(async () => rows) });

    render(<SkillsSettings />);
    await screen.findByText('pending-one');
    expect(c.listSkills).toHaveBeenCalledTimes(1);

    // 컨트롤러가 `skill.*` 을 받고 올리는 그 신호다(appStore.skillsRevision).
    rows = [PENDING, skill('brand-new')];
    useAppStore.getState().set({ skillsRevision: useAppStore.getState().skillsRevision + 1 });

    await screen.findByText('brand-new');
    expect(c.listSkills).toHaveBeenCalledTimes(2);
  });

  it('컨트롤러가 `skill.*` 세 종류 모두에서 그 신호를 올린다', async () => {
    // 화면 테스트는 신호를 손으로 올린다 — 서버 이벤트가 실제로 그 신호가 되는지는
    // 여기서만 지킨다. 셋 중 하나만 빠져도 그 사건에서 목록이 굳는다.
    const { makeWs, callbacks } = fakeWsFactory();
    const c = new Controller(fakeApi(), makeWs);
    await c.start();
    const row = { ...PENDING };

    const before = useAppStore.getState().skillsRevision;
    callbacks.current!.onEvent({ type: 'skill.proposed', skill: row, channelId: 'c1' });
    callbacks.current!.onEvent({ type: 'skill.approved', skill: row });
    callbacks.current!.onEvent({ type: 'skill.disabled', skill: row });

    expect(useAppStore.getState().skillsRevision).toBe(before + 3);
  });

  it('같은 신호가 두 번 오면 두 번 다시 읽는다 — 한 번 놓치면 목록이 굳는다', async () => {
    signIn(true);
    const c = fakeController();
    render(<SkillsSettings />);
    await screen.findByText('pending-one');

    for (let i = 0; i < 2; i += 1) {
      useAppStore.getState().set({ skillsRevision: useAppStore.getState().skillsRevision + 1 });
      await waitFor(() => expect(c.listSkills).toHaveBeenCalledTimes(i + 2));
    }
  });
});

/** 사용 기록(서버 081, D3)과 쓰기 검사 표시(080). 자동으로 끄는 것은 없다 — 화면은 보이기만 한다. */
describe('스킬 사용 기록·검사 표시', () => {
  beforeEach(() => { usePrefsStore.getState().setLocale('ko'); signIn(true); });

  it('승인된 스킬에 사용 횟수와 안 쓰는 후보 표시가 선다, 기록 없는 옛 서버면 아무것도 없다', async () => {
    fakeController({
      listSkills: vi.fn(async () => [
        { ...APPROVED, useCount: 3, lastUsedAt: '2026-09-20T00:00:00.000Z', staleCandidate: false },
        { ...skill('idle-one', { approvedBy: 'u1', approvedAt: '2026-08-01T00:00:00.000Z' }), useCount: 0, lastUsedAt: null, staleCandidate: true },
        skill('old-server', { approvedBy: 'u1', approvedAt: '2026-08-01T00:00:00.000Z' }),
      ]),
    });
    render(<SkillsSettings />);
    expect((await screen.findByTestId('skill-usage-approved-one')).textContent).toContain('3번 쓰임');
    expect(screen.queryByTestId('skill-stale-approved-one')).toBeNull();
    expect(screen.getByTestId('skill-usage-idle-one').textContent).toContain('아직 쓴 기록이 없다');
    expect(screen.getByTestId('skill-stale-idle-one').textContent).toBe('30일 동안 안 쓰임');
    expect(screen.getByTestId('skill-stale-idle-one').getAttribute('title')).toContain('실제보다 적게 보일 수 있다');
    expect(screen.queryByTestId('skill-usage-old-server')).toBeNull();
  });

  it('검사에 걸린 제안에 이유가 붙는다', async () => {
    fakeController({
      listSkills: vi.fn(async () => [skill('bad-one', { flaggedAt: '2026-09-20T00:00:00.000Z', flagReason: '비밀 토큰 값' })]),
    });
    render(<SkillsSettings />);
    expect((await screen.findByTestId('skill-flagged-bad-one')).textContent).toContain('비밀 토큰 값');
  });

  it('두 사전에 같은 키가 있다', () => {
    for (const k of ['skills.usage.count', 'skills.usage.never', 'skills.usage.stale', 'skills.usage.staleHint', 'skills.flagged'] as const) {
      expect(ko(k)).not.toBe(k);
      expect(en(k)).not.toBe(k);
    }
  });
});


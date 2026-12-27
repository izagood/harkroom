import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { HandleGroupsPanel } from '../src/components/settings/HandleGroupsSettings';
import { Composer } from '../src/components/Composer';
import { acc, grp, fakeApi, fakeWsFactory } from './helpers/fakeApi';

/**
 * 그룹 탭(#285).
 *
 * 목록은 **스토어**에서 온다 — `GET /handle-groups` 는 admin 전용이라 비-admin 이
 * 읽기 전용 목록을 보려면 그 길밖에 없다(`HandleGroupsPanel` 의 주석). 그래서 이
 * 파일의 준비는 `set({ groups })` 이고, 화면이 목록 조회를 부르지 않는 것도 단언한다.
 */
const seed = (isAdmin: boolean) => {
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'me', 'human', isAdmin),
    accounts: {
      u1: acc('u1', 'me', 'human', isAdmin),
      u2: acc('u2', 'alice', 'human'),
      a1: acc('a1', 'bot', 'agent'),
    },
    groups: [grp('g1', 'oncall', 'On-call', 1)],
  });
};

// **언어를 고정한다.** 이 파일이 재는 것은 화면이 무엇을 보내고 무엇을 막는가이지
// 문구의 언어가 아니다 — 언어를 재는 자리는 `i18n.test.tsx` 하나이고, 두 곳에서 재면
// 문구를 고칠 때 한쪽만 고쳐진다.
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  seed(true);
});
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
  setController(null as unknown as Controller);
});

function mount(overrides: Partial<Parameters<typeof fakeApi>[0]> = {}) {
  const api = fakeApi({
    getHandleGroup: vi.fn(async (id: string) => ({ group: grp(id, 'oncall', 'On-call', 1), members: ['u2'] })),
    ...overrides,
  });
  setController(new Controller(api, fakeWsFactory().makeWs));
  render(<HandleGroupsPanel />);
  return api as ReturnType<typeof fakeApi> & Record<string, ReturnType<typeof vi.fn>>;
}

const openGroup = async () => {
  fireEvent.click(screen.getByTestId('group-toggle-oncall'));
  await screen.findByTestId('group-members');
};
const openMenu = () => fireEvent.click(screen.getByTestId('group-more-oncall'));

describe('그룹 탭 (#285)', () => {
  it('1. 만들기가 생성 라우트를 부르고 목록(스토어)에 반영된다', async () => {
    const api = mount();

    fireEvent.click(screen.getByRole('button', { name: '+ 새 그룹' }));
    fireEvent.change(screen.getByLabelText('부르는 이름'), { target: { value: 'release' } });
    fireEvent.change(screen.getByLabelText('표시 이름'), { target: { value: 'Release' } });
    fireEvent.click(screen.getByText('만들기'));

    await waitFor(() => expect(api.createHandleGroup).toHaveBeenCalledWith({
      handle: 'release', displayName: 'Release',
    }));
    // 스토어까지 가야 작성창 후보가 함께 바뀐다 — 지역 상태만 고치면 두 목록이 갈라진다.
    await waitFor(() => expect(useAppStore.getState().groups.map((g) => g.handle)).toContain('release'));
  });

  it('1b. 구성원 추가·제거가 라우트를 부르고 구성원 수가 스토어에서 갱신된다', async () => {
    const api = mount({
      addHandleGroupMembers: vi.fn(async () => ({ members: ['u2', 'u1'] })),
      removeHandleGroupMembers: vi.fn(async () => ({ members: [] })),
    });
    await openGroup();

    fireEvent.change(screen.getByLabelText('구성원 추가'), { target: { value: 'u1' } });
    // 고르는 것만으로는 더하지 않는다.
    expect(api.addHandleGroupMembers).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '추가' }));
    await waitFor(() => expect(api.addHandleGroupMembers).toHaveBeenCalledWith('g1', ['u1']));
    // 수는 추측(±1)이 아니라 라우트가 준 명단의 길이다.
    await waitFor(() => expect(useAppStore.getState().groups[0]!.memberCount).toBe(2));

    // 추가가 끝난 것과 '제거' 가 다시 눌리는 것은 다른 사실이다. 제거 버튼은 `saving`
    // 동안 disabled 이고, 라우트 호출·스토어 갱신을 확인한 시점에도 `saving=false` 로
    // 되돌리는 렌더가 아직 안 붙었을 수 있다 — disabled 인 버튼을 누르면 아무 일도
    // 일어나지 않고 아래 대기가 `Number of calls: 0` 으로 터진다(#367). 그래서 시간이
    // 아니라 **버튼이 실제로 눌릴 수 있는 상태**를 기다린 뒤에 누른다.
    const removeAlice = (): HTMLButtonElement =>
      screen.getByLabelText('구성원 제거: alice') as HTMLButtonElement;
    await waitFor(() => expect(removeAlice().disabled).toBe(false));

    fireEvent.click(removeAlice());
    await waitFor(() => expect(api.removeHandleGroupMembers).toHaveBeenCalledWith('g1', ['u2']));
    await waitFor(() => expect(useAppStore.getState().groups[0]!.memberCount).toBe(0));
  });

  it('1c. 삭제는 한 번 더 물은 뒤에 라우트를 부르고 목록에서 사라진다', async () => {
    const api = mount();
    openMenu();
    fireEvent.click(screen.getByText('그룹 지우기…'));
    // 첫 누름은 확인 단계일 뿐이다 — 여기서 라우트가 가면 확인이 확인이 아니다.
    expect(api.deleteHandleGroup).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: '그룹 지우기' }));
    await waitFor(() => expect(api.deleteHandleGroup).toHaveBeenCalledWith('g1'));
    await waitFor(() => expect(useAppStore.getState().groups).toHaveLength(0));
  });

  it('2. 비-admin 에게는 편집 컨트롤이 렌더되지 않는다 (비활성 버튼이 아니라 부재)', async () => {
    seed(false);
    const api = mount();

    // 목록은 보인다 — 읽기 전용이라는 것이 "아무것도 안 보인다"는 뜻은 아니다.
    expect(screen.getByTestId('group-row-oncall')).toBeTruthy();
    expect(screen.getByText('On-call')).toBeTruthy();

    // 편집 수단은 **없다.** 비활성 버튼으로 두면 눌러 보고 나서야 알게 된다.
    expect(screen.queryByLabelText('부르는 이름')).toBeNull();
    expect(screen.queryByRole('button')).toBeNull();
    expect(screen.getByText(/구성원 명단은 관리자만 본다/)).toBeTruthy();
    expect(screen.queryByLabelText('구성원 추가')).toBeNull();

    // 구성원 명단 라우트도 admin 전용이다 — 부르면 403 이 사유로 화면에 뜬다.
    fireEvent.click(screen.getByTestId('group-row-oncall'));
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
    expect(api.getHandleGroup).not.toHaveBeenCalled();
  });

  it('6. 설정에서 이름을 바꾸면 작성창 후보의 이름도 바뀐다 (스토어 갱신)', async () => {
    const api = mount({
      updateHandleGroup: vi.fn(async (_id: string, patch: { displayName: string }) =>
        grp('g1', 'oncall', patch.displayName, 1)),
    });
    openMenu();
    fireEvent.click(screen.getByText('이름 바꾸기'));
    fireEvent.change(screen.getByLabelText('새 표시 이름'), { target: { value: 'Pager duty' } });
    fireEvent.click(screen.getByText('저장'));

    await waitFor(() => expect(api.updateHandleGroup).toHaveBeenCalledWith('g1', { displayName: 'Pager duty' }));

    // 설정 화면을 걷어내고 작성창만 새로 그린다 — 두 화면이 이어지는 경로가 스토어
    // 하나임을 이렇게만 증명할 수 있다(같은 트리에 두면 리렌더가 우연히 맞을 수 있다).
    cleanup();
    render(<Composer onSend={vi.fn()} scopeKey="c1" />);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: '@onc' } });

    const option = screen.getAllByRole('option').find((o) => o.getAttribute('data-handle') === 'oncall');
    expect(option!.textContent).toContain('Pager duty');
    expect(option!.textContent).not.toContain('On-call');
  });

  it('지우기가 실패하면 확인 띠를 열어 둔 채 까닭이 그 줄 안에 선다', async () => {
    useAppStore.getState().set({ groups: [grp('g0', 'aaa', 'Aaa', 1), grp('g1', 'oncall', 'On-call', 1)] });
    mount({ deleteHandleGroup: vi.fn(async () => { throw new Error('nope'); }) });
    openMenu();
    fireEvent.click(screen.getByText('그룹 지우기…'));
    fireEvent.click(screen.getByRole('button', { name: '그룹 지우기' }));
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('nope');
    expect(screen.getByTestId('group-row-oncall').contains(alert)).toBe(true);
    expect(screen.getByTestId('group-delete-confirm')).toBeTruthy();
  });

  it('만들기가 실패하면 까닭이 만들기 칸 안에 선다', async () => {
    mount({ createHandleGroup: vi.fn(async () => { throw new Error('taken'); }) });
    fireEvent.click(screen.getByRole('button', { name: '+ 새 그룹' }));
    fireEvent.change(screen.getByLabelText('부르는 이름'), { target: { value: 'release' } });
    fireEvent.change(screen.getByLabelText('표시 이름'), { target: { value: 'Release' } });
    fireEvent.click(screen.getByText('만들기'));
    const alert = await screen.findByRole('alert');
    expect(screen.getByLabelText('부르는 이름').closest('form')!.contains(alert)).toBe(true);
  });

  it('명단을 못 받으면 사유가 보이고 상세는 열리지 않는다 — "없다"와 "못 읽었다"는 다르다', async () => {
    mount({ getHandleGroup: vi.fn(async () => { throw new Error('nope'); }) });

    fireEvent.click(screen.getByTestId('group-toggle-oncall'));

    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('nope'));
    // 구성원 0 명으로 열리면 "명단이 비었다"로 읽힌다.
    expect(screen.queryByTestId('group-members')).toBeNull();
  });
});

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, act, within } from '@testing-library/react';
import { useActiveStore as useAppStore, useCommunityRegistry, resetCommunityRegistry } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { SettingsScreen } from '../src/screens/SettingsScreen';
import { SETTINGS_GROUPS, navKey } from '../src/components/settings/sections';
import { setLeaveGuard } from '../src/components/settings/pendingEdits';
import { en } from '../src/i18n/en';
import { acc } from './helpers/fakeApi';
import { usePrefsStore } from '../src/state/prefsStore';

beforeEach(() => {
  localStorage.clear();
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'admin') });
  setController({ listAgents: vi.fn(async () => []) } as unknown as Controller);
});
afterEach(() => cleanup());

/** 무엇을 물어도 답이 오지 않는 컨트롤러 — 어느 섹션이든 「읽는 중」으로 선다. */
function silentController(answers: object = {}): Controller {
  const never = () => new Promise(() => undefined);
  const deaf = (extra: object = {}) => new Proxy(extra, { get: (t, k) => (k in t ? (t as Record<PropertyKey, unknown>)[k] : k === 'then' ? undefined : never) });
  return deaf({ ...answers, api: deaf({ onAccessChange: () => () => undefined }) }) as unknown as Controller;
}

describe('SettingsScreen', () => {
  it('opens on Profile and switches sections from the nav', () => {
    render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    expect(screen.getByRole('heading', { name: 'Profile' })).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Notifications' }));
    expect(screen.getByRole('heading', { name: 'Notifications' })).toBeTruthy();
    expect(screen.queryByRole('heading', { name: 'Profile' })).toBeNull();
  });

  // 사이드바의 '에이전트 관리'가 설정을 열 때, 사용자는 이미 어디로 가고 싶은지 말한 것이다.
  it('can open straight into a requested section', () => {
    render(<SettingsScreen initialSection="updates" onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    expect(screen.getByRole('heading', { name: 'Updates' })).toBeTruthy();
  });

  /**
   * **빈 화면은 답이 아니다.** 목차에 없는 값이 `initialSection` 으로 들어오면 지금 구조는
   * 모든 분기가 거짓이 되어 본문이 통째로 빈다(#488 A3-a 의 띠가 실제로 그랬다: 이벤트
   * 객체를 섹션 자리에 흘렸다). 부르는 쪽 하나를 고치는 것으로는 다음 배선 실수를 막지
   * 못하므로, 이 화면 자신이 **모르는 섹션을 기본 섹션으로 되돌린다**.
   */
  it('목차에 없는 섹션을 받아도 빈 화면이 되지 않는다', () => {
    render(<SettingsScreen initialSection={{ type: 'click' } as never} onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    expect(screen.getByRole('heading', { name: 'Profile' })).toBeTruthy();
  });

  /**
   * **누른 이름이 열린 이름이다**(UX ④ H5). 한국어에서 목차는 "Appearance" 였고 열린 페이지는
   * "모양" 이었다 — 사람은 제대로 왔는지 한 번 더 읽어야 했다. 이제 둘이 같은 키라 갈라질 수
   * 없지만, 그 약속이 두 언어에서 다 지켜지는지 **본래 결함이 난 자리**로 잰다.
   */
  it.each([['ko', '화면과 메시지'], ['en', 'Appearance & messages']] as const)(
    '목차 이름과 페이지 제목이 같다 (%s)', (locale, name) => {
      usePrefsStore.getState().setLocale(locale);
      try {
        render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
        fireEvent.click(screen.getByRole('button', { name }));
        expect(screen.getByRole('heading', { name })).toBeTruthy();
      } finally {
        usePrefsStore.getState().setLocale('system');
      }
    },
  );

  /**
   * **관리자가 아니면 워크스페이스 묶음은 읽기 전용이라고 머리에서 말한다**(UX ⑥b). 페이지마다 막혀
   * 있어도 들어가 보기 전에는 몰랐다. 관리자에게는 붙지 않는다 — 고칠 수 있는 사람에게 "읽기
   * 전용" 이라고 하면 거짓이다.
   */
  /*
   * 멤버라도 워크스페이스 묶음의 쓰기 능력을 하나 받았으면(초대·집합·MCP) 읽기 전용이 아니다 —
   * 서버가 그 능력으로 허락하기 때문이다(`workspaceEditable`).
   */
  it.each([
    ['관리자', { isAdmin: true }, false],
    ['능력 없는 멤버', { isAdmin: false, capabilities: [] }, true],
    ['초대 능력을 받은 멤버', { isAdmin: false, capabilities: ['member.invite'] }, false],
    ['집합 능력을 받은 멤버', { isAdmin: false, capabilities: ['channel.manage'] }, false],
  ] as const)('%s → 읽기 전용 표시 %s', (_who, over, shown) => {
    useAppStore.getState().set({ me: { ...acc('u1', 'me'), ...over } as never });
    usePrefsStore.getState().setLocale('ko');
    try {
      render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
      const mark = screen.queryByTestId('settings-group-readonly');
      expect(mark !== null).toBe(shown);
      if (shown) expect(mark!.textContent).toContain('읽기 전용');
    } finally {
      usePrefsStore.getState().setLocale('system');
    }
  });

  /** 내 계정을 아직 모르면(불러오는 중) 붙이지 않는다 — 관리자에게 잠깐 떴다 사라지는 깜빡임. */
  it('me 를 아직 모르면 읽기 전용 표시를 붙이지 않는다', () => {
    useAppStore.getState().set({ me: null });
    render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    expect(screen.queryByTestId('settings-group-readonly')).toBeNull();
  });

  /**
   * **목차의 모든 줄이 제 화면을 연다**(설정 10판에서 묶음을 다시 짰다). 줄은 남았는데 렌더 분기가 빠지면
   * 본문이 빈다 — 누른 줄마다 같은 이름의 제목이 정확히 하나 서는지 본다.
   */
  it('목차의 모든 줄이 같은 이름의 화면을 연다', async () => {
    setController(silentController({ settingDelegates: async () => ({ enabled: true, delegates: [] }) }));
    render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    await screen.findByTestId('settings-nav-setting-changes');
    for (const id of SETTINGS_GROUPS.flatMap((g) => g.items.map((i) => i.id))) {
      const nav = screen.getByTestId(`settings-nav-${id}`);
      fireEvent.click(nav);
      expect(nav.getAttribute('aria-current'), id).toBe('page');
      const main = document.querySelector('main')!;
      expect(main.textContent!.length, id).toBeGreaterThan(0);
      if (id !== 'agents') expect(within(main).getAllByRole('heading', { name: en[navKey(id)] as string }), id).toHaveLength(1);
    }
  });

  /**
   * 좁은 창의 목차 패널. jsdom 은 CSS 를 계산하지 않으므로 여기서는 여닫는 상태·초점·`inert` 를 본다 —
   * 768px 에서 실제로 접히는지는 캡처로 확인한다.
   */
  describe('좁은 창의 목차 패널', () => {
    const open = () => {
      const toggle = screen.getByTestId('settings-menu-toggle');
      fireEvent.click(toggle);
      return toggle;
    };
    const state = () => ({
      expanded: screen.getByTestId('settings-menu-toggle').getAttribute('aria-expanded'),
      hidden: document.getElementById('settings-menu')!.classList.contains('max-md:hidden'),
      scrim: screen.queryByTestId('settings-menu-scrim') !== null,
      mainInert: document.querySelector('main')!.hasAttribute('inert'),
    });
    const CLOSED = { expanded: 'false', hidden: true, scrim: false, mainInert: false };
    const OPEN = { expanded: 'true', hidden: false, scrim: true, mainInert: true };

    it('☰ 로 열면 지금 메뉴에 초점이 가고, 고르면 닫히며 그 화면이 열린다', () => {
      setController(silentController());
      render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
      const main = document.querySelector('main');
      expect(state()).toEqual(CLOSED);
      const toggle = open();
      expect(state()).toEqual(OPEN);
      expect(document.activeElement).toBe(screen.getByTestId('settings-nav-profile'));

      fireEvent.click(screen.getByTestId('settings-nav-notifications'));
      expect(state()).toEqual(CLOSED);
      expect(document.activeElement).toBe(toggle);
      expect(screen.getByRole('heading', { name: 'Notifications' })).toBeTruthy();
      expect(document.querySelector('main')).toBe(main);
    });

    it.each([
      ['Esc', () => fireEvent.keyDown(document.body, { key: 'Escape' })],
      ['바깥 누르기', () => fireEvent.click(screen.getByTestId('settings-menu-scrim'))],
    ])('%s 는 패널만 닫고 화면은 그대로 둔다', (_, close) => {
      const onBack = vi.fn();
      render(<SettingsScreen onBack={onBack} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
      const toggle = open();
      close();
      expect(state()).toEqual(CLOSED);
      expect(document.activeElement).toBe(toggle);
      expect(onBack).not.toHaveBeenCalled();
      expect(screen.getByRole('heading', { name: 'Profile' })).toBeTruthy();
    });

    it('저장 안 한 변경이 있으면 패널을 먼저 닫고 묻는다 — 취소하면 화면이 그대로다', () => {
      let asked: { inert: boolean; focus: Element | null } | null = null;
      const off = setLeaveGuard(() => { asked = { inert: state().mainInert, focus: document.activeElement }; });
      try {
        render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
        const toggle = open();
        fireEvent.click(screen.getByTestId('settings-nav-notifications'));
        expect(asked).toEqual({ inert: false, focus: toggle });
        expect(state()).toEqual(CLOSED);
        expect(screen.getByRole('heading', { name: 'Profile' })).toBeTruthy();
      } finally { off(); }
    });

    it('창을 넓히면 닫힌다', () => {
      const real = window.matchMedia;
      let change = () => {};
      const mql = { matches: false, addEventListener: (_: string, f: () => void) => { change = f; }, removeEventListener: vi.fn() };
      window.matchMedia = ((q: string) => (q === '(min-width: 48rem)' ? mql : real(q))) as typeof window.matchMedia;
      try {
        render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
        open();
        mql.matches = true;
        act(() => change());
        expect(state()).toEqual(CLOSED);
      } finally { window.matchMedia = real; }
    });
  });

  /** 앱의 다른 자리(카드·배너·메뉴·딥링크)가 부르는 섹션 id 전부. 하나라도 목차에서 빠지면 프로필이 대신 열린다. */
  it.each(['agents', 'secrets', 'claude-accounts', 'operators', 'communities', 'integrations', 'skills', 'setting-changes', 'shared-instructions', 'profile'] as const)(
    '다른 곳에서 %s 로 바로 열 수 있다', (id) => {
      setController(silentController());
      render(<SettingsScreen initialSection={id} onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
      expect(screen.getByTestId(`settings-nav-${id}`).getAttribute('aria-current')).toBe('page');
      expect(document.querySelector('main')!.textContent!.length).toBeGreaterThan(0);
    },
  );

  /** 합쳐진 화면의 옛 자리 — 저장된 값이나 옛 배선이 들고 와도 「실행 기기」의 맞는 탭이 열린다. */
  it.each([['this-operator', 'Devices'], ['workspace-cleanup', 'Folder cleanup']])('옛 자리 %s 는 실행 기기의 %s 탭으로 열린다', (old, tab) => {
    setController(silentController());
    render(<SettingsScreen initialSection={old as never} onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    expect(screen.getByTestId('settings-nav-operators').getAttribute('aria-current')).toBe('page');
    expect(screen.getByRole('radio', { checked: true }).textContent).toContain(tab);
  });

  it('옛 자리 agent-defaults 는 기본값 화면을 열고, 목차는 「에이전트」가 켜지며 목록으로 돌아간다', async () => {
    useAppStore.getState().set({ me: acc('u1', 'me', 'human', true) });
    setController(silentController());
    render(<SettingsScreen initialSection="agent-defaults" onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    expect(screen.queryByTestId('settings-nav-agent-defaults')).toBeNull();
    expect(screen.getByTestId('settings-nav-agents').getAttribute('aria-current')).toBe('page');
    expect(screen.getByRole('heading', { name: en[navKey('agent-defaults')] as string })).toBeTruthy();
    fireEvent.click(screen.getByTestId('agent-defaults-back'));
    expect(screen.queryByTestId('agent-defaults-back')).toBeNull();
    // 목록 안의 단추로 다시 연다.
    fireEvent.click(await screen.findByTestId('agent-defaults-open'));
    expect(screen.getByTestId('agent-defaults-back')).toBeTruthy();
  });

  it('returns to the app', () => {
    const onBack = vi.fn();
    render(<SettingsScreen onBack={onBack} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'Back to app' }));
    expect(onBack).toHaveBeenCalled();
  });

  it('passes sign-out through from a section', () => {
    const onSignOut = vi.fn();
    render(<SettingsScreen onBack={vi.fn()} onSignOut={onSignOut} onCommunitiesEmpty={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'Sign out' }));
    expect(onSignOut).toHaveBeenCalled();
  });
});

/**
 * **설정이 열린 채 커뮤니티가 바뀌면 본문을 새로 띄운다**(2026-10-02 에이전트 사진 신고).
 * (알림 클릭은 이제 설정을 닫지만, 다른 길로 전환될 때를 위해 남긴다.) 다시 띄우지 않으면 에이전트 목록은 옛
 * 커뮤니티 것으로 남고, 사진 저장은 `getController()`(새 활성)로 가서 남의 서버에 떨어진다.
 */
describe('SettingsScreen — 커뮤니티 전환', () => {
  afterEach(() => { cleanup(); resetCommunityRegistry(); });

  it('전환하면 섹션이 새 커뮤니티의 컨트롤러로 다시 읽는다', async () => {
    const listA = vi.fn(async () => []);
    const listB = vi.fn(async () => []);
    setController({ listAgents: listA, operators: vi.fn(async () => []) } as unknown as Controller);
    const b = useCommunityRegistry.getState().register({
      baseUrl: 'https://b.example.com',
      controller: { listAgents: listB, operators: vi.fn(async () => []) } as unknown as Controller,
    });
    useCommunityRegistry.getState().entries.find((e) => e.id === b.id)!.store.getState().set({ me: acc('u2', 'admin') });

    render(<SettingsScreen initialSection="agents" onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    await waitFor(() => expect(listA).toHaveBeenCalled());
    expect(listB).not.toHaveBeenCalled();

    act(() => { useCommunityRegistry.getState().setActive(b.id); });
    await waitFor(() => expect(listB).toHaveBeenCalled());
  });

  // 설정은 커뮤니티마다 다른 서버의 값이다 — 아래 줄이 지금 어느 커뮤니티인지 말한다(designer 후속).
  it('아래 줄에 활성 커뮤니티 이름이 있고, 전환하면 따라 바뀐다', () => {
    setController({ listAgents: vi.fn(async () => []) } as unknown as Controller);
    const a = useCommunityRegistry.getState().register({
      baseUrl: 'https://a.example.com', label: 'Alpha',
      controller: { listAgents: vi.fn(async () => []) } as unknown as Controller,
    });
    const b = useCommunityRegistry.getState().register({
      baseUrl: 'https://b.example.com',
      controller: { listAgents: vi.fn(async () => []) } as unknown as Controller,
    });
    act(() => { useCommunityRegistry.getState().setActive(a.id); });
    useCommunityRegistry.getState().entries.find((e) => e.id === a.id)!.store.getState().set({ me: acc('u1', 'admin') });
    useCommunityRegistry.getState().entries.find((e) => e.id === b.id)!.store.getState().set({ me: acc('u2', 'bee') });

    render(<SettingsScreen onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    expect(screen.getByTestId('settings-footer').textContent).toMatch(/^Alpha · @admin · v/);

    act(() => { useCommunityRegistry.getState().setActive(b.id); });
    // 이름이 없으면 호스트로 떨어진다(communityLabel).
    expect(screen.getByTestId('settings-footer').textContent).toMatch(/^b\.example\.com · @bee · v/);
  });
});

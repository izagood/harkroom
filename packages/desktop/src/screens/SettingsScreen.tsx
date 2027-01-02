import { useEffect, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import { AgentsSettings } from '../components/settings/AgentsSettings';
import { ProviderAccountsSettings } from '../components/settings/ProviderAccountsSettings';
import { SharedInstructionsSettings } from '../components/settings/SharedInstructionsSettings';
import { AgentDefaultsSettings } from '../components/settings/AgentDefaultsSettings';
import { WorkspaceSettings } from '../components/settings/WorkspaceSettings';
import { GallerySettings } from '../components/settings/GallerySettings';
import { AppearanceSettings } from '../components/settings/AppearanceSettings';
import { CommunitySettings } from '../components/settings/CommunitySettings';
import { InviteSettings } from '../components/settings/InviteSettings';
import { DevicesSettings } from '../components/settings/DevicesSettings';
import { IntegrationsSettings } from '../components/settings/IntegrationsSettings';
import { NotificationSettings } from '../components/settings/NotificationSettings';
import { ProfileSettings } from '../components/settings/ProfileSettings';
import { SkillsSettings } from '../components/settings/SkillsSettings';
import { useSkillsToConfirm } from '../components/settings/SkillConfirm';
import { AutomationsSettings } from '../components/settings/AutomationsSettings';
import { SettingChangesSettings, useSettingChangesShown } from '../components/settings/SettingChangesSettings';
import { SecretsSettings } from '../components/settings/SecretsSettings';
import { UpdatesSettings } from '../components/settings/UpdatesSettings';
import { SharedMcpLogins, useMcpLogins } from '../components/settings/McpServerLogin';
import { unrevokedCount } from '../lib/mcpServerLogin';
import { useCleanupWarnCount } from '../components/settings/WorkspaceCleanupSettings';
import { getController } from '../state/controller';
import { DEFAULT_SECTION, SETTINGS_GROUPS, navKey, navSectionOf, sectionFrom, workspaceEditable, type SectionId } from '../components/settings/sections';
import { communityLabel, useActiveStore, useCommunityRegistry } from '../state/communities';
import { WindowDragStrip } from '../components/WindowDragStrip';
import { MenuGlyph } from '../components/ui/glyphs';
import { guardedLeave } from '../components/settings/pendingEdits';
import { useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';

/** 목차의 「! n」. 여럿이면 더한 수를 보이고, 읽는 이름은 하나씩 적는다. 0 이면 없다. */
function MenuWarn({ counts, end = false, testId }: { counts: [number, MessageKey][]; end?: boolean; testId: string }) {
  const t = useT();
  const some = counts.filter(([n]) => n > 0);
  if (some.length === 0) return null;
  return (
    <span data-testid={testId} className={`text-meta font-medium text-accent-text ${end ? 'ml-auto' : ''}`}>
      <span aria-hidden="true">! {some.reduce((sum, [n]) => sum + n, 0)}</span>
      <span className="sr-only">{some.map(([n, key]) => t(key, { n })).join(', ')}</span>
    </span>
  );
}

export function SettingsScreen({ initialSection = DEFAULT_SECTION, targetId, onBack, onSignOut, onCommunitiesEmpty }: {
  initialSection?: SectionId;
  targetId?: string;
  onBack(): void;
  onSignOut(): void;
  /**
   * 마지막 커뮤니티를 뺐다(#165) — `App` 이 `phase` 를 `connect` 로 돌린다. **옵셔널이
   * 아니다**: 기본값을 여기서 공급하면 배선을 잊은 화면에서 그 버튼이 눌러도 아무 일이
   * 없는 항목이 된다(docs/design.md §4).
   */
  onCommunitiesEmpty(): void;
}) {
  const t = useT();
  const cleanupWarn = useCleanupWarnCount();
  const logins = useMcpLogins();
  const unrevoked = unrevokedCount(logins.view);
  const deviceWarns: [number, MessageKey][] = [[cleanupWarn, 'devices.tab.stuck'], [unrevoked, 'devices.removed.warn']];
  const settingChangesShown = useSettingChangesShown();
  const [skillsToConfirm, setSkillsToConfirm] = useSkillsToConfirm();
  /**
   * **빈 화면은 답이 아니다.** 목차에 없는 값이 들어오면 아래 분기가 전부 거짓이 되어
   * 본문이 통째로 빈다 — 사용자는 "설정이 안 열린다" 로 겪는다(실측 2026-09-07: 투영
   * 띠가 섹션 자리에 `MouseEvent` 를 흘렸다). 부르는 쪽을 고치는 것으로는 **다음** 배선
   * 실수를 막지 못하므로, 이 화면이 모르는 섹션을 기본 섹션으로 되돌린다.
   */
  const [start] = useState(() => sectionFrom(initialSection));
  const [section, setSection] = useState<SectionId>(start.section);
  /** 다른 섹션에서 에이전트 하나를 가리켜 연 경우(Provider accounts 의 「계정 풀을 쓰지 않는 에이전트」 줄). */
  const [agentTarget, setAgentTarget] = useState<string | undefined>(undefined);
  const openAgent = (id: string) => { setAgentTarget(id); setSection('agents'); };
  // 그 대상은 한 번 쓰고 잊는다(designer n1) — 섹션을 떠나거나 밖에서 새 대상(targetId)이 오면 지운다. 남겨 두면
  // 설정이 열린 채 다른 화면에서 다른 에이전트를 가리켜도 `agentTarget ?? targetId` 가 옛 값을 고른다.
  useEffect(() => { if (section !== 'agents') setAgentTarget(undefined); }, [section]);
  useEffect(() => { setAgentTarget(undefined); }, [targetId]);
  /**
   * 좁은 창(768px 미만, `max-md:`)에서 목차 패널을 열었는가. 넓은 창에서는 목차가 늘 서 있어 언제나 `false` 다.
   * 접히는 것은 CSS 만 가른다 — 폭마다 따로 그리면 창을 줄이는 순간 본문이 새로 떠 고치던 초안이 사라진다.
   */
  const [menuOpen, setMenuOpen] = useState(false);
  const menuPanel = useRef<HTMLElement>(null);
  const menuToggle = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!menuOpen) return;
    const panel = menuPanel.current;
    // 초점을 주면 브라우저가 그 줄이 보이게 스크롤도 한다 — 낮은 창에서 지금 메뉴가 아래에 잘려 있지 않게.
    panel?.querySelector<HTMLElement>('[aria-current="page"]')?.focus();
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') setMenuOpen(false); };
    // 창을 넓히면 닫는다 — 열린 채 남으면 넓은 창에서 본문이 `inert` 로 굳는다. 48rem = Tailwind `md`.
    const wide = window.matchMedia('(min-width: 48rem)');
    const onWide = () => { if (wide.matches) setMenuOpen(false); };
    document.addEventListener('keydown', onKey);
    wide.addEventListener('change', onWide);
    return () => {
      document.removeEventListener('keydown', onKey);
      wide.removeEventListener('change', onWide);
      // 감춰진 패널에 남은 초점만 ☰ 로 돌린다. 이미 다른 곳이 초점을 가져갔으면 뺏지 않는다.
      const at = document.activeElement;
      if (!at || at === document.body || panel?.contains(at)) menuToggle.current?.focus();
    };
  }, [menuOpen]);
  /**
   * 목차에서 떠나는 길. 패널을 **먼저 다** 닫는다(`flushSync`) — 떠나도 되는지 묻는 창은 본문 안에 서는데 열린 동안
   * 본문은 `inert` 고, 그 창은 뜰 때 초점이 있던 자리로 돌아가므로 초점이 이미 ☰ 에 가 있어야 한다.
   */
  const leaveFromMenu = (go: () => void) => { flushSync(() => setMenuOpen(false)); guardedLeave(go); };
  const me = useActiveStore((s) => s.me);
  /**
   * 설정이 열린 채 커뮤니티가 바뀌면(알림 클릭은 이제 설정을 닫지만, 다른 길로 전환될 때를 위해 남긴다) 본문을 **새로 띄운다.**
   * 섹션들은 목록을 마운트 때 한 번 읽고 쓰기는 `getController()`(= 그 순간의 활성 커뮤니티)로
   * 한다 — 다시 띄우지 않으면 화면은 옛 커뮤니티의 에이전트를 보이면서 저장은 새 커뮤니티 서버로
   * 보낸다. 에이전트 사진이 그렇게 남의 서버로 가서 "사진을 바꿨습니다"만 남았다(2026-10-02).
   */
  const communityId = useCommunityRegistry((r) => r.activeId);
  /**
   * 아래 줄에 **지금 어느 커뮤니티인지** 적는다. 설정은 커뮤니티마다 다른 서버의 값인데 화면 어디에도
   * 그것이 없어서, 커뮤니티가 바뀐 줄 모르고 남의 서버에 저장하는 일이 생겼다(2026-10-02, designer 후속).
   */
  const communityName = useCommunityRegistry((r) => {
    const entry = r.entries.find((e) => e.id === r.activeId);
    return entry ? communityLabel(entry) : null;
  });

  return (
    /* #342: 설정도 `Workspace` 를 **대체해서** 그려진다(겹창이 아니다) — 그래서 여기 있는
       동안에도 창 손잡이가 필요하다. 안쪽 `← Back to app` 은 버튼이라 띠와 겹치지 않는다. */
    /* 글자 크기는 `Workspace` 와 **같은 본문단 13px** 이다(그 파일에 근거를 적어 뒀다).
       설정은 `Workspace` 를 대체해서 그려지므로 이 한 줄이 설정 화면 전체의 기본값이고,
       아래 섹션들이 본문 자리에 크기를 다시 적지 않아도 되는 근거다. */
    <div className="flex h-full flex-col bg-surface-sunken text-body">
      <WindowDragStrip />
      {/* 패널과 덮개는 이 칸 안에서만 겹친다 — 위의 창 손잡이(와 macOS 창 단추)는 열려 있어도 쓸 수 있다. */}
      <div className="relative flex min-h-0 flex-1 max-md:flex-col">
        <div inert={menuOpen} className="flex shrink-0 items-center gap-2 border-b border-border px-2 py-2.5 md:hidden">
          <button
            ref={menuToggle}
            data-testid="settings-menu-toggle"
            className="flex items-center gap-2 rounded-card px-2 py-1.5 font-medium text-fg hover:bg-surface-hover"
            aria-label={t('settings.menu.open')}
            aria-expanded={menuOpen}
            aria-controls="settings-menu"
            onClick={() => setMenuOpen(true)}
          >
            <MenuGlyph size={18} /> {t('settings.menu.title')}
          </button>
          <MenuWarn testId="settings-menu-warn" counts={[[skillsToConfirm, 'settings.menu.skillsToConfirm'], ...deviceWarns]} />
        </div>
        {menuOpen && <div data-testid="settings-menu-scrim" className="absolute inset-0 z-20 bg-black/30 md:hidden" onClick={() => setMenuOpen(false)} />}
        <aside
          ref={menuPanel}
          id="settings-menu"
          className={`flex w-64 shrink-0 flex-col border-r border-border bg-surface-sunken max-md:absolute max-md:inset-y-0 max-md:left-0 max-md:z-30 max-md:max-w-[85%] max-md:shadow-float
            ${menuOpen ? '' : 'max-md:hidden'}`}
        >
          <button
            data-testid="settings-back"
            className="flex items-center gap-2 px-4 py-4 text-left font-medium text-fg-muted hover:text-fg"
            onClick={() => leaveFromMenu(onBack)}
          >
            <span aria-hidden>←</span> {t('settings.back')}
          </button>

          <nav className="flex-1 overflow-y-auto px-2 pb-4">
            {SETTINGS_GROUPS.map((g) => (
              <div key={g.id} className="mb-4">
                <div className="px-2 pb-1 text-meta tracking-wide text-fg-subtle">
                  {t(g.titleKey)}
                  {/* 워크스페이스 묶음에서 **아무것도 고칠 수 없으면** 읽기 전용이라고 머리에서 먼저 말한다
                      (UX ⑥b, designer). 페이지마다 이미 막고 있지만 들어가 보기 전에는 몰랐다.
                      판정은 `isAdmin` 하나가 아니라 **서버가 실제로 보는 능력**이다
                      (`workspaceEditable`) — 멤버도 초대·그룹·외부 도구 능력을 따로 받을 수 있어, `isAdmin`
                      으로만 가르면 고칠 수 있는 사람에게 "읽기 전용" 이라고 거짓말한다.
                      화면 표시일 뿐이다 — 권한 경계는 서버의 requireAdmin·requireCap 이다.
                      **`me` 를 아직 모르면 붙이지 않는다**(designer) — 모를 때 붙이면 관리자에게도
                      설정을 열 때마다 "읽기 전용" 이 잠깐 떴다가 사라진다. */}
                  {g.id === 'workspace' && me && !workspaceEditable(me) && (
                    <span data-testid="settings-group-readonly" className="ml-1 tracking-normal">· {t('settings.group.readOnly')}</span>
                  )}
                </div>
                {g.items.filter((item) => item.id !== 'setting-changes' || settingChangesShown || section === 'setting-changes').map((item) => (
                  <button
                    key={item.id}
                    data-testid={`settings-nav-${item.id}`}
                    className={`flex w-full items-center rounded-card px-2 py-1.5 text-left
                      ${navSectionOf(section) === item.id ? 'bg-surface-raised font-semibold text-fg' : 'text-fg-muted hover:bg-surface-hover'}`}
                    aria-current={navSectionOf(section) === item.id ? 'page' : undefined}
                    onClick={() => leaveFromMenu(() => setSection(item.id))}
                  >
                    {t(navKey(item.id))}
                    {/* ⚠ 가 있을 때만 붙인다 — 늘 숫자를 달면 소음이 된다(시안 v3). */}
                    {item.id === 'operators' && <MenuWarn end testId="settings-nav-cleanup-warn" counts={deviceWarns} />}
                    {item.id === 'skills' && <MenuWarn end testId="settings-nav-skills-warn" counts={[[skillsToConfirm, 'settings.menu.skillsToConfirm']]} />}
                  </button>
                ))}
              </div>
            ))}
          </nav>

          <div className="border-t border-border px-4 py-3 text-meta text-fg-subtle" data-testid="settings-footer">
            {communityName ? `${communityName} · ` : ''}{me ? `@${me.handle} · ` : ''}v{__APP_VERSION__}
          </div>
        </aside>

        <SharedMcpLogins value={logins}>
        <main key={communityId} inert={menuOpen} className="min-h-0 min-w-0 flex-1 overflow-y-auto bg-surface">
          {section === 'profile' && <ProfileSettings onSignOut={onSignOut} />}
          {section === 'notifications' && <NotificationSettings />}
          {section === 'appearance' && <AppearanceSettings />}
          {section === 'communities' && <CommunitySettings onCommunitiesEmpty={onCommunitiesEmpty} onLeave={onBack} />}
          {/* AgentsSettings 는 자체 2단 레이아웃이라 SettingsPage 여백을 쓰지 않는다. */}
          {section === 'agents' && <AgentsSettings targetId={agentTarget ?? targetId} onOpenSection={setSection} />}
          {section === 'claude-accounts' && <ProviderAccountsSettings onOpenAgent={openAgent} onOpenDevices={() => setSection('operators')} />}
          {section === 'shared-instructions' && <SharedInstructionsSettings />}
          {section === 'agent-defaults' && <AgentDefaultsSettings onBack={() => setSection('agents')} />}
          {section === 'workspace' && <WorkspaceSettings />}
          {section === 'operators' && (
            <DevicesSettings
              onOpenSection={setSection}
              initialTab={start.section === 'operators' ? start.tab : undefined}
              onGoToThread={(channelId, rootId) => { onBack(); void getController().openThread(rootId, { channelId }); }}
            />
          )}
          {section === 'integrations' && <IntegrationsSettings onOpenSection={setSection} />}
          {section === 'invite' && <InviteSettings initialTab={start.section === 'invite' ? start.tab : undefined} />}
          {section === 'updates' && <UpdatesSettings />}
          {section === 'skills' && <SkillsSettings targetId={targetId} onToConfirm={setSkillsToConfirm} />}
          {section === 'automations' && <AutomationsSettings onOpenMessage={(messageId) => { onBack(); void getController().openMessage(messageId); }} />}
          {section === 'setting-changes' && (
            <SettingChangesSettings
              batchId={targetId}
              onOpenSection={setSection}
              onOpenAgent={openAgent}
              onOpenThread={(channelId, rootId) => { onBack(); void getController().openThread(rootId, { channelId }); }}
            />
          )}
          {section === 'secrets' && <SecretsSettings targetId={targetId} onOpenAgent={openAgent} onOpenSection={setSection} />}
          {section === 'gallery' && <GallerySettings />}
        </main>
        </SharedMcpLogins>
      </div>
    </div>
  );
}

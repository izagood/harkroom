import { useEffect, useState } from 'react';
import { AgentsSettings } from '../components/settings/AgentsSettings';
import { ProviderAccountsSettings } from '../components/settings/ProviderAccountsSettings';
import { SharedInstructionsSettings } from '../components/settings/SharedInstructionsSettings';
import { AgentDefaultsSettings } from '../components/settings/AgentDefaultsSettings';
import { WorkspaceSettings } from '../components/settings/WorkspaceSettings';
import { GallerySettings } from '../components/settings/GallerySettings';
import { AppearanceSettings } from '../components/settings/AppearanceSettings';
import { CommunitySettings } from '../components/settings/CommunitySettings';
import { HandleGroupsSettings } from '../components/settings/HandleGroupsSettings';
import { InviteSettings } from '../components/settings/InviteSettings';
import { OperatorsSettings } from '../components/settings/OperatorsSettings';
import { IntegrationsSettings } from '../components/settings/IntegrationsSettings';
import { NotificationSettings } from '../components/settings/NotificationSettings';
import { MessageSettings } from '../components/settings/MessageSettings';
import { ProfileSettings } from '../components/settings/ProfileSettings';
import { SkillsSettings } from '../components/settings/SkillsSettings';
import { AutomationsSettings } from '../components/settings/AutomationsSettings';
import { SecretsSettings } from '../components/settings/SecretsSettings';
import { UpdatesSettings } from '../components/settings/UpdatesSettings';
import { ThisOperatorSettings } from '../components/settings/ThisOperatorSettings';
import { WorkspaceCleanupSettings, useCleanupWarnCount } from '../components/settings/WorkspaceCleanupSettings';
import { getController } from '../state/controller';
import { DEFAULT_SECTION, SETTINGS_GROUPS, isSectionId, navKey, workspaceEditable, type SectionId } from '../components/settings/sections';
import { communityLabel, useActiveStore, useCommunityRegistry } from '../state/communities';
import { WindowDragStrip } from '../components/WindowDragStrip';
import { guardedLeave } from '../components/settings/pendingEdits';
import { useT } from '../i18n/useT';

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
  /**
   * **빈 화면은 답이 아니다.** 목차에 없는 값이 들어오면 아래 분기가 전부 거짓이 되어
   * 본문이 통째로 빈다 — 사용자는 "설정이 안 열린다" 로 겪는다(실측 2026-09-07: 투영
   * 띠가 섹션 자리에 `MouseEvent` 를 흘렸다). 부르는 쪽을 고치는 것으로는 **다음** 배선
   * 실수를 막지 못하므로, 이 화면이 모르는 섹션을 기본 섹션으로 되돌린다.
   */
  const [section, setSection] = useState<SectionId>(
    isSectionId(initialSection) ? initialSection : DEFAULT_SECTION,
  );
  /** 다른 섹션에서 에이전트 하나를 가리켜 연 경우(Provider accounts 의 「계정 풀을 쓰지 않는 에이전트」 줄). */
  const [agentTarget, setAgentTarget] = useState<string | undefined>(undefined);
  const openAgent = (id: string) => { setAgentTarget(id); setSection('agents'); };
  // 그 대상은 한 번 쓰고 잊는다(designer n1) — 섹션을 떠나거나 밖에서 새 대상(targetId)이 오면 지운다. 남겨 두면
  // 설정이 열린 채 다른 화면에서 다른 에이전트를 가리켜도 `agentTarget ?? targetId` 가 옛 값을 고른다.
  useEffect(() => { if (section !== 'agents') setAgentTarget(undefined); }, [section]);
  useEffect(() => { setAgentTarget(undefined); }, [targetId]);
  const me = useActiveStore((s) => s.me);
  /**
   * 설정이 열린 채 커뮤니티가 바뀌면(알림 클릭은 설정을 닫지 않고 전환한다) 본문을 **새로 띄운다.**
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
      <div className="flex min-h-0 flex-1">
        <aside className="flex w-64 shrink-0 flex-col border-r border-border bg-surface">
          <button
            data-testid="settings-back"
            className="flex items-center gap-2 px-4 py-4 text-left font-medium text-fg-muted hover:text-fg"
            onClick={() => guardedLeave(onBack)}
          >
            <span aria-hidden>←</span> {t('settings.back')}
          </button>

          <nav className="flex-1 overflow-y-auto px-2 pb-4">
            {SETTINGS_GROUPS.map((g) => (
              <div key={g.id} className="mb-4">
                <div className="px-2 pb-1 text-meta uppercase tracking-wide text-fg-subtle">
                  {t(g.titleKey)}
                  {/* 워크스페이스 묶음에서 **아무것도 고칠 수 없으면** 읽기 전용이라고 머리에서 먼저 말한다
                      (UX ⑥b, designer). 페이지마다 이미 막고 있지만 들어가 보기 전에는 몰랐다.
                      판정은 `isAdmin` 하나가 아니라 **서버가 실제로 보는 능력**이다
                      (`workspaceEditable`) — 멤버도 초대·집합·MCP 능력을 따로 받을 수 있어, `isAdmin`
                      으로만 가르면 고칠 수 있는 사람에게 "읽기 전용" 이라고 거짓말한다.
                      화면 표시일 뿐이다 — 권한 경계는 서버의 requireAdmin·requireCap 이다.
                      **`me` 를 아직 모르면 붙이지 않는다**(designer) — 모를 때 붙이면 관리자에게도
                      설정을 열 때마다 "읽기 전용" 이 잠깐 떴다가 사라진다. */}
                  {g.id === 'workspace' && me && !workspaceEditable(me) && (
                    <span data-testid="settings-group-readonly" className="ml-1 normal-case tracking-normal">· {t('settings.group.readOnly')}</span>
                  )}
                </div>
                {g.items.map((item) => (
                  <button
                    key={item.id}
                    data-testid={`settings-nav-${item.id}`}
                    className={`flex w-full items-center rounded-card px-2 py-1.5 text-left
                      ${section === item.id ? 'bg-surface-hover font-medium text-fg' : 'text-fg-muted hover:bg-surface-sunken'}`}
                    aria-current={section === item.id ? 'page' : undefined}
                    onClick={() => guardedLeave(() => setSection(item.id))}
                  >
                    {t(navKey(item.id))}
                    {/* ⚠ 가 있을 때만 붙인다 — 늘 숫자를 달면 소음이 된다(시안 v3). */}
                    {item.id === 'workspace-cleanup' && cleanupWarn > 0 && (
                      <span className="ml-auto text-meta text-warning" data-testid="settings-nav-cleanup-warn">⚠ {cleanupWarn}</span>
                    )}
                  </button>
                ))}
              </div>
            ))}
          </nav>

          <div className="border-t border-border px-4 py-3 text-meta text-fg-subtle" data-testid="settings-footer">
            {communityName ? `${communityName} · ` : ''}{me ? `@${me.handle} · ` : ''}v{__APP_VERSION__}
          </div>
        </aside>

        <main key={communityId} className="min-w-0 flex-1 overflow-y-auto">
          {section === 'profile' && <ProfileSettings onSignOut={onSignOut} />}
          {section === 'notifications' && <NotificationSettings />}
          {section === 'messages' && <MessageSettings />}
          {section === 'appearance' && <AppearanceSettings />}
          {section === 'communities' && <CommunitySettings onCommunitiesEmpty={onCommunitiesEmpty} />}
          {/* AgentsSettings 는 자체 2단 레이아웃이라 SettingsPage 여백을 쓰지 않는다. */}
          {section === 'agents' && <AgentsSettings targetId={agentTarget ?? targetId} onOpenSection={setSection} />}
          {section === 'claude-accounts' && <ProviderAccountsSettings onOpenAgent={openAgent} />}
          {section === 'shared-instructions' && <SharedInstructionsSettings />}
          {section === 'agent-defaults' && <AgentDefaultsSettings />}
          {section === 'workspace' && <WorkspaceSettings />}
          {section === 'operators' && <OperatorsSettings onOpenSection={setSection} />}
          {section === 'integrations' && <IntegrationsSettings />}
          {section === 'handle-groups' && <HandleGroupsSettings />}
          {section === 'invite' && <InviteSettings />}
          {section === 'updates' && <UpdatesSettings />}
          {section === 'this-operator' && <ThisOperatorSettings onOpenSection={setSection} />}
          {section === 'workspace-cleanup' && (
            <WorkspaceCleanupSettings onGoToThread={(channelId, rootId) => { onBack(); void getController().openThread(rootId, { channelId }); }} />
          )}
          {section === 'skills' && <SkillsSettings targetId={targetId} />}
          {section === 'automations' && <AutomationsSettings onOpenMessage={(messageId) => { onBack(); void getController().openMessage(messageId); }} />}
          {section === 'secrets' && <SecretsSettings targetId={targetId} onOpenAgent={openAgent} />}
          {section === 'gallery' && <GallerySettings />}
        </main>
      </div>
    </div>
  );
}

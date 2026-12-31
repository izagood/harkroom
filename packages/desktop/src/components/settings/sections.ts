import type { AccountView, MeView } from '@harkroom/shared';
import type { MessageKey } from '../../i18n';
import { hasCapability } from '../../lib/capabilities';
/** 설정 화면의 목차. 새 섹션은 여기에 한 줄 더하고 SettingsScreen 의 렌더 분기에 한 줄 더하면 붙는다.
 *  타입이 화면(SettingsScreen)이 아니라 여기 사는 이유는, Sidebar·App 이 섹션을 지목하면서
 *  화면 컴포넌트를 import 하게 되면 의존 방향이 거꾸로 서기 때문이다. */
/**
 * **`teams` 가 이 유니온에서 사라졌다** (`docs/desktop-agent-cards.html` 4단계).
 *
 * 팀은 `Agents` 화면 안의 묶음이 됐다(`AgentsSettings` 의 `group` 상태). 근거는 문서의
 * 첫 문장이다: *"팀은 에이전트를 묶는 일이다. 묶을 대상이 옆 화면에 있으면 사람은 이름을
 * 외워서 옮겨 적는다."*
 *
 * **값을 유니온에서 지우는 것이 요점이다.** 목차에서만 빼고 `SectionId` 에 남겨 두면
 * 저장된 설정이나 딴 화면의 배선이 `'teams'` 를 들고 올 때 `isSectionId` 가 그것을
 * 통과시키고(그 함수는 목차를 진실로 삼으므로 실제로는 막는다) 타입은 아무 말도 안 한다 —
 * 즉 컴파일러가 낡은 배선을 잡아 주지 못한다. 지우면 `SettingsScreen` 의 렌더 분기와
 * 남은 호출부가 **컴파일에서** 막힌다.
 *
 * 사람 묶음(「그룹」)은 `invite`(멤버와 그룹)의 탭이다(설정 10판). 옛 자리 `handle-groups` 는 `sectionFrom` 이 그
 * 탭으로 연다. 팀과는 여전히 갈라 둔다 — 팀은 에이전트를, 그룹은 사람을 묶는다(`agent_not_allowed` 대
 * `not_an_agent`). 이름 자리는 둘이 함께 쓰므로 두 화면이 서로를 가리킨다: `TeamDetail` 의 `team-mention-note` 와
 * 그룹 탭 머리의 한 줄.
 */
export type SectionId = 'workspace' | 'profile' | 'notifications' | 'appearance' | 'communities' | 'agents' | 'shared-instructions' | 'agent-defaults' | 'operators' | 'integrations' | 'claude-accounts' | 'invite' | 'updates' | 'skills' | 'automations' | 'setting-changes' | 'gallery' | 'secrets';

/** 「실행 기기」 안의 탭. */
export type DevicesTab = 'devices' | 'cleanup';
/** 「멤버와 그룹」 안의 탭. */
export type MembersTab = 'people' | 'invites' | 'groups';

/**
 * 목차 한 줄의 **이름은 사전 키 하나다**(UX ④ H5). 전에는 목차가 영어 문자열(`Appearance`)을,
 * 페이지 제목이 사전(`모양`)을 따로 들고 있어 누른 이름과 열린 이름이 달랐다. 이제 목차와
 * `SettingsPage section=…` 이 **같은 키**를 읽으므로 둘이 갈라질 수 없다(`navKey`).
 */
export const navKey = (id: SectionId): MessageKey => `settings.nav.${id}` as MessageKey;

/**
 * 목차 다섯 묶음(설정 10판, 2026-12-25). 앞의 네 묶음(나 · 이 기기 · 커뮤니티 · 에이전트)에서 바뀐 것:
 *
 * - 나 — 내 계정에 걸린다.
 * - 이 앱 — 이 기기에 깔린 앱에만 걸린다. 알림과 화면은 기기에 저장되는 값이라 「나」에서 왔다.
 * - 에이전트 — 에이전트가 무엇을 받고 어떻게 일하나.
 * - 실행 환경 — 에이전트가 **어디서, 무엇으로** 도나(기기·작업 폴더·AI 연결).
 * - 커뮤니티 — 모든 멤버에게 걸린다(관리자가 고친다).
 *
 * `messages` 는 없어졌다 — 그 한 줄(보내기 취소)이 `appearance`(화면과 메시지)로 들어갔다. 유니온에서
 * 지웠으므로 옛 id 를 부르는 배선은 컴파일에서 막힌다. `this-operator`·`workspace-cleanup`·`handle-groups` 도
 * 같은 까닭으로 유니온에서 지웠다 — 밖에서 옛 값이 오면 `sectionFrom` 이 합쳐진 화면의 맞는 탭으로 연다.
 */
export const SETTINGS_GROUPS: { id: 'me' | 'app' | 'agents' | 'runtime' | 'workspace'; titleKey: MessageKey; items: { id: SectionId }[] }[] = [
  {
    id: 'me',
    titleKey: 'settings.group.me',
    // 비밀은 서버에서 개인 소유라 「나」 묶음이다(외부 API 권한 C안 D1).
    items: [{ id: 'profile' }, { id: 'secrets' }],
  },
  {
    id: 'app',
    titleKey: 'settings.group.app',
    items: [{ id: 'notifications' }, { id: 'appearance' }, { id: 'communities' }, { id: 'updates' }],
  },
  {
    id: 'agents',
    titleKey: 'settings.group.agents',
    items: [
      { id: 'agents' },
      // 여러 에이전트가 함께 받는 글. 이미 있는 에이전트에도 걸리므로 별도 줄이다.
      { id: 'shared-instructions' },
      { id: 'skills' },
      { id: 'automations' },
      // 기능이 켜졌거나 이미 맡긴 에이전트가 있는 서버에서만 줄이 보인다(`SettingsScreen`).
      { id: 'setting-changes' },
      /**
       * 컴포넌트 갤러리(Task 11). **개발 빌드에서만** 목차에 선다(UX ⑥a, designer L1). 화면 자체는 지우지
       * 않는다: 숨긴 화면은 곧 깨지고 깨진 것을 아무도 모른다 — 그래서 `gallery.test.tsx` 가 계속 그린다.
       */
      ...(import.meta.env.DEV ? [{ id: 'gallery' as const }] : []),
    ],
  },
  {
    id: 'runtime',
    titleKey: 'settings.group.runtime',
    items: [
      // 실행 기기 — 등록된 기기, 이 기기, 폴더 정리가 한 장이다. id 는 바깥 배선 때문에 `operators` 그대로다.
      { id: 'operators' },
      { id: 'claude-accounts' },
    ],
  },
  {
    id: 'workspace',
    titleKey: 'settings.group.workspace',
    items: [
      { id: 'workspace' },
      // 멤버와 그룹 — 사람 목록 · 초대 · 사람 묶음이 한 장이다. id 는 바깥 배선 때문에 `invite` 그대로다.
      { id: 'invite' },
      { id: 'integrations' },
    ],
  },
];

/**
 * 목차에 줄이 없고 **다른 줄 안에서 여는** 화면 → 그 줄(설정 10판). 새 에이전트 기본값은 에이전트 목록에서 연다.
 * id 는 유니온에 남긴다 — 이 자리로 바로 오던 배선이 그대로 열려야 한다.
 */
export const SUBPAGES: Partial<Record<SectionId, SectionId>> = { 'agent-defaults': 'agents' };

/** 이 화면이 열렸을 때 목차에서 켜질 줄. */
export const navSectionOf = (id: SectionId): SectionId => SUBPAGES[id] ?? id;

/**
 * 문자열이 **정말 목차의 항목인가**(또는 그 안에서 여는 화면인가). 밖에서 온 값(딴 화면의 배선, 저장된 설정)을
 * 섹션 자리에 앉히기 전에 이것을 통과해야 한다 — 통과 못 한 값이 그대로 앉으면
 * `SettingsScreen` 의 모든 분기가 거짓이 되어 본문이 통째로 빈다(실측 2026-09-07:
 * 투영 띠가 `MouseEvent` 를 흘려 설정 화면에 아무것도 안 나왔다).
 *
 * 목차(`SETTINGS_GROUPS`)를 진실로 삼는다 — 유니온을 손으로 한 벌 더 적으면 항목을
 * 더할 때 한쪽만 고쳐진다.
 */
export function isSectionId(value: unknown): value is SectionId {
  return typeof value === 'string' && (Object.hasOwn(SUBPAGES, value)
    || SETTINGS_GROUPS.some((g) => g.items.some((i) => i.id === value)));
}

/** 설정 안의 한 자리 — 화면과, 그 화면에 탭이 있으면 어느 탭인지. */
export type SettingsPlace =
  | { section: 'operators'; tab?: DevicesTab }
  | { section: 'invite'; tab?: MembersTab }
  | { section: Exclude<SectionId, 'operators' | 'invite'>; tab?: undefined };

/** 합쳐져 없어진 화면의 옛 id → 새 화면의 자리. */
const MERGED: Record<string, SettingsPlace> = {
  'this-operator': { section: 'operators', tab: 'devices' },
  'workspace-cleanup': { section: 'operators', tab: 'cleanup' },
  'handle-groups': { section: 'invite', tab: 'groups' },
};

/** 밖에서 온 값이 가리키는 자리. 옛 id 는 합쳐진 화면으로, 모르는 값은 기본 자리로. */
export function sectionFrom(value: unknown): SettingsPlace {
  if (typeof value === 'string' && Object.hasOwn(MERGED, value)) return MERGED[value]!;
  return { section: isSectionId(value) ? value : DEFAULT_SECTION };
}

/** 아무 말도 없을 때 서는 자리. `SettingsScreen` 의 기본값과 **같은 한 벌**이다. */
export const DEFAULT_SECTION: SectionId = 'profile';

/**
 * 워크스페이스 묶음에서 **하나라도 고칠 수 있는가**(UX ⑥b 의 읽기 전용 표시). 서버가 그 묶음의
 * 쓰기를 막는 조건과 같아야 한다 — 일반(아이콘)은 `requireAdmin`, 초대는 `member.invite`, 그룹은
 * `channel.manage`, MCP 서버는 `agent.privileged`(각 라우트의 preHandler). 묶음에 줄을
 * 더하면 여기에도 그 줄의 쓰기 조건을 더한다.
 */
export function workspaceEditable(me: AccountView | MeView | null | undefined): boolean {
  if (!me) return false;
  return me.isAdmin
    || hasCapability(me, 'member.invite')
    || hasCapability(me, 'channel.manage')
    || hasCapability(me, 'agent.privileged');
}

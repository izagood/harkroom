import { Fragment, useCallback, useEffect, useRef, useState } from 'react';
import {
  HANDLE_PATTERN,
  type AgentConfig, type AgentDefaults, type AgentTeamMemberRow, type AgentTeamRow,
  type AgentView, type MentionPermission, type OperatorView, type OperatorCapabilities, type PatView, harnessHasAccountPool,
  MAX_CORE_MEMORY_LENGTH, MAX_JOURNAL_MEMORIES_PER_ACCOUNT, MAX_MEMORY_ITEMS_PER_ACCOUNT } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { copyText } from '../../lib/clipboard';
import { ApiError } from '../../lib/api';
import { useActiveStore } from '../../state/communities';
import { harnessChoices, useExtraHarnesses } from '../../lib/extraHarnesses';
import { staleRunners, type OperatorVersions } from '../../lib/runnerVersions';
import { useOperatorVersions } from '../../lib/useOperatorVersions';
// #443: daemon 이 직접 확인한 사실을 사람이 읽는 행으로 바꾸는 판정. 화면이 그것을 제 손으로
// 적지 않는 이유는 그 파일 머리말에 있다 — 규율 셋을 회귀선이 직접 재야 한다.
import { daemonFactRows } from '../../lib/daemonFacts';
import type { ObservedRunner } from '../../lib/runnerLauncher';
// 경과 계산은 `lib/` 한 벌이다 — 카드도 같은 값을 쓰는데 그쪽은 이 파일을 import 할 수
// 없다(순환). `lastTurnLabel` 은 그 위에 접두만 붙인다(아래 그 함수 주석).
import { lastTurnAgo } from '../../lib/lastTurn';
import { agoLabel } from '../../lib/time';
// 기억 목록의 판정(접기·검색·묶기)은 `lib/` 한 벌이다 — 그 파일 머리말에 화면에서 떼어
// 낸 이유가 있다. 회귀선은 `test/memoryList.test.ts`.
import {
  CLEANUP_SCOPES, MAX_ARCHIVED_MEMORIES, MAX_ROW_REASONS, cleanupRequestBody, cleanupScopeSlugs, memoryGroupKey, archivedLinks, candidateReasons, memorySections, resolveWikiLink, archiveOverflow, chipCount, chipsFor, cleanupChips, filterMemories, memoryRows, memorySummary,
  splitArchived, splitCore, usageOf, usedWithin,
  type CleanupChip, type CleanupScope, type MemoryAudit, type MemoryBatchResult, type MemoryEntry, type MemorySort,
} from '../../lib/memoryList';
// 화면은 `useT`, 화면 밖에서 쓰이는 순수 함수(`lastTurnLabel`)는 `Translate` 를 인자로
// 받는다 — 그 갈림의 근거는 `i18n/index.ts::Translate` 머리말에 있다.
import { useT, useLocale } from '../../i18n/useT';
import { dateText, dateTimeText } from '../../lib/localeText';
import type { Translate } from '../../i18n';
// `runnerStatusLabel` 을 **설명 문구에도** 쓴다 — 상태 이름을 이 파일이 제 손으로 적으면
// `RunnerStatus.tsx` 가 바뀔 때 여기만 낡는다. `external` → `adopted`(`#482`) 가 정확히
// 그렇게 어긋났다.
import { RunnerStatusLine, runnerStatusLabel } from '../RunnerStatus';
import { AgentGrid } from './AgentGrid';
import { LocalOperatorRow } from './LocalOperatorRow';
import { ModelPicker } from './ModelPicker';
import { AgentExecCredentials, execHeadKind, execLaneUse, type ExecLaneUse } from './AgentExecCredentials';
import { ExecLaneMoveBand } from './ExecLaneMoveBand';
import { hasOperatorLocalSurface, listLocalAgents, listLocalMcpServers, setLocalAgent } from '../../lib/operatorLocal';
import type { SectionId } from './sections';
import { poolGateEditable, poolGateOf, poolOrderUnused } from '../../lib/poolGate';
import { useAgentTurns } from '../../lib/agentTurns';
import { isAccountRank, isPoolRank } from '@harkroom/shared';
import { AgentScopeSection } from './AgentScopeSection';
import { AgentGrantsSection, liveMergeCount, type MergeCount } from './AgentGrantsSection';
import { AgentPickableSection } from './AgentPickableSection';
import { AgentHarnessModelSection } from './AgentHarnessModelSection';
import { kindLabel, MemoryDetail } from './MemoryDetail';
import { MemoryBody } from './MemoryBody';
import { AgentMemoryCleanup } from './AgentMemoryCleanup';
import { openWindow } from '../../lib/windowActions';
import { canSeeAgentConfig } from '../../lib/agentConfigGate';
// 팀 묶음(`docs/desktop-agent-cards.html` 4단계). 카드가 `AgentGrid` 를 재사용하지 않은
// 근거는 `TeamGrid` 머리 주석에 있다 — 요지는 `AgentGridPlace` 가 못 박은 것이다:
// *"그 이상으로 늘릴 축이 아니다 — 늘어나기 시작하면 카드가 다시 두 벌이 된다."*
import { TeamGrid } from './TeamGrid';
import { TeamDetail } from './TeamDetail';
// 띄울 권한 판정은 `lib/` 하나가 낸다 — 레일의 에이전트 칸이 같은 판정을 쓴다
// (`docs/desktop-rail.html` 3단계). 사본을 두면 두 화면이 같은 사람에게 다르게 답한다.
import { AVATAR_ACCEPT, AVATAR_FORMATS } from '../../lib/avatar';
import { Identity } from '../Identity';
import { Button, DangerZone, SettingsColumns, SettingsWrap } from './primitives';
import { AvatarAdjustTrigger, AvatarCropHost, AvatarStatus, useAvatarEdit, type AvatarEditInput } from './avatarEdit';
import { useAgentPool } from './useAgentPool';
import { AgentPoolChain, PoolOrderFold } from './AgentPoolChain';
import { AgentLineSecrets } from './AgentLineSecrets';
import { PoolGateBand, PoolGateKept, type RecentPoolTurn } from './PoolGateBand';
import { useLocalAgentPresence } from './useLocalAgentPresence';
import { navKey } from './sections';
import { AGENT_DETAIL_TABS, parseAgentTarget, type AgentDetailTab } from './agentDetailTabs';
import { ConfirmDialog } from '../ConfirmDialog';
import { operatorNameOf, operatorPickerLabels } from '../../lib/operatorName';
import { ImmediateBadge, PendingEditsContext, setLeaveGuard, type PendingHandlers, type RegisterPending } from './pendingEdits';
import { SharedReceiveBox, useSharedReceive } from './SharedReceiveBox';
import { conflictOf } from '../../lib/sharedInstructions';
import { errorText } from '../../lib/errorText';
import { useProviderLane } from '../../lib/useProviderLane';
import { CreateLaneFailure, CreateModelConnectionField, createLaneFailed, createLaneSelection, LANE_HARNESSES, LANE_ONLY_HARNESSES, laneModelRaw, ModelConnectionStatus, type CreateLaneDraft, type CreateLaneSecret } from './ModelConnectionField';
import type { CreateLaneResult } from '../../state/controller';
import { hasCapability } from '../../lib/capabilities';

/** 오퍼레이터의 거절 사유 코드 → 사람 말. 모르는 코드는 그대로 보인다 — 지어내지 않는다. */
function refusalText(reason: string, t: Translate): string {
  if (reason === 'personal_on_foreign_operator') return t('agents.assignment.refusedPersonal');
  if (reason.startsWith('mcp_server_missing:')) return t('agents.assignment.refusedMcp', { names: reason.slice('mcp_server_missing:'.length) });
  return t('agents.assignment.refusedOther', { reason });
}

const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'] as const;

/**
 * 문장 안의 몇 마디를 **굵게** 그린다. 이 화면의 긴 안내문들이 그렇게 쓰여 있었고
 * (`중지`·`진행 중인 턴을 마친 뒤 스스로 종료`·`모든 PAT 가 폐기`), 그 굵기는 꾸밈이
 * 아니라 **읽는 사람이 문단에서 건져야 할 사실**을 가리킨다 — 없애면 문단이 그냥 길어진다.
 *
 * ## 사전에 `<strong>` 을 넣지 않는다
 *
 * 후보가 셋이었다.
 *
 * - **사전 값에 태그를 적고 `dangerouslySetInnerHTML`** — 이 저장소가 이미 거절한 길이다
 *   (`lib/markdown.ts` 머리말: *"그래서 `dangerouslySetInnerHTML` 이 들어올 자리가 애초에
 *   없다"*). 번역문은 사람이 고치는 파일이라 그 자리에 태그가 있으면 언젠가 태그가 깨진다
 * - **문장을 조각으로 쪼개 사전에 넣기**(`'중지'`, `'는 러너를 지금 끊지 않는다 — '`, …) —
 *   `waitChain.link` 머리말이 금지한 그것이다: 어순이 언어마다 달라 조각이 갈 자리가 없다
 * - **문장은 통째로 두고, 굵을 마디를 `{strongX}` 로 받아 여기서 갈라 감싼다** ← 이것
 *
 * 셋째면 **사전은 평문이고 문장은 통째다.** 번역하는 사람은 `{strongStop}` 을 자기 언어의
 * 어순에 맞는 자리에 놓기만 하면 되고, 굵기가 어디에 걸리는지는 그 자리가 결정한다 —
 * 한국어가 `{strongStop}는 …` 이고 영어가 `{strongStop} does not …` 인 것이 그것이다.
 *
 * 갈라내는 방법이 **자리표시자를 채우기 전의 원문**을 보는 것이라는 점이 요점이다:
 * 채운 뒤 값으로 찾으면 그 값과 같은 글자가 문장 다른 곳에 있을 때 엉뚱한 자리가 굵어진다
 * (`{strongStart}` 의 값 `실행` 은 같은 문장의 `러너 실행` 에도 있다 — 실측으로 잡았다).
 */
/*
  **내보낸다** — `Profile` 이 같은 모양의 안내문 둘을 그린다(뒤처짐 · 재기동 예약).
  그 화면이 이미 이 파일에서 `lastTurnLabel` 을 가져오고 있으므로 새 의존이 아니고,
  사본을 두면 *"굵을 마디를 자리표시자 채우기 **전에** 찾는다"* 는 위 문단의 판단이
  두 곳에 있게 된다 — 그 판단은 실측으로 잡은 것이라 한 곳에 있어야 한다.
*/
/**
 * E — 목록의 한 줄을 PATCH·멈추기 답으로 갈아 끼울 때 하네스 집합(`harnesses`)을 잃지 않게 한다. 그 칸은 목록
 * (`GET /accounts/agents`)에만 실리고 한 줄 답에는 없다 — 그대로 갈면 카드 칩이 다음 목록 받기까지 한 칸으로 줄어든다.
 * 기본 하네스가 바뀌었으면 집합도 바뀌었으니(244 트리거) 옛 집합을 들고 가지 않는다.
 */
export function withHarnessSet(prev: AgentView, updated: AgentView): AgentView {
  if (updated.harnesses !== undefined || prev.harnesses === undefined || prev.harness !== updated.harness) return updated;
  return { ...updated, harnesses: prev.harnesses };
}

export function emphasize(template: string, strong: Record<string, string>): React.ReactNode[] {
  // `{이름}` 을 경계로 자른다. `split` 에 캡처 그룹이 있으면 구분자도 결과에 섞여 나오므로
  // 홀수 칸이 곧 자리표시자 이름이다.
  const parts = template.split(/\{(\w+)\}/g);
  return parts.map((part, i) => {
    if (i % 2 === 0) return <Fragment key={i}>{part}</Fragment>;
    const value = strong[part];
    // 굵게 할 마디로 안 준 자리표시자는 **평문으로 그대로 둔다** — 지우면 문장이 말이
    // 되는 것처럼 보여서 빠진 인자를 아무도 못 찾는다(`format.ts::interpolate` 와 같은 규율).
    return value === undefined
      ? <Fragment key={i}>{`{${part}}`}</Fragment>
      : <strong key={i}>{value}</strong>;
  });
}

/**
 * "마지막 활동: N분 전"(`#176`). **접두만 붙이는 껍데기다** — 계산과 규율(`null` 을
 * '없음'으로 말하는 것, 미래 시각을 '방금'으로 뭉개는 것)은 `lib/lastTurn.ts` 에 있다.
 *
 * 왜 나눴나: `docs/desktop-agent-cards.pdf` 2쪽이 이 값을 **카드에도** 올렸는데, 카드는
 * `활동` 라벨을 왼쪽 칸에 이미 세워 두므로 접두가 붙으면 `활동  마지막 활동: 11분 전` 이
 * 된다. 그리고 `AgentGrid` 는 이 파일에서 함수를 가져올 수 없다 — 이 파일이 그것을
 * import 하므로 순환이 된다. 그 두 이유가 `lib/lastTurn.ts` 주석에 적혀 있다.
 *
 * **이름과 반환값은 그대로 남긴다.** 읽는 곳이 셋이고(상세 · `Profile` · 회귀선
 * `agentActivity.test.tsx`) 그 문구는 `#176` 이 정한 것이다 — 계산을 옮기면서 문구까지
 * 바꾸면 이 변경이 만지지 않아야 할 두 화면을 함께 건드린다.
 *
 * ## 번역기와 locale 을 둘 다 받는다 — 접두는 사전이, 경과는 `Intl` 이
 *
 * `t` 가 **필수 인자**다. 기본값(영어 번역기)을 주면 `Profile` 이 그것을 안 넘겨도 컴파일이
 * 통과하고, 그 화면은 언어를 바꿔도 영원히 영어로 굳는다 — 그 조용한 굳음이 정확히
 * `i18n.test.tsx` 머리말이 렌더까지 재는 이유다. 안 넘기면 **컴파일이 막힌다.**
 *
 * `locale` 은 `#619` 의 `(b)` 주입이다 — 안쪽 경과 문구가 언어를 따르므로(`lib/time.ts`)
 * 그 언어를 어디선가 받아야 하고, 전역을 읽으면 회귀선들이 서로의 언어를 밟는다
 * (vitest 는 파일 병렬이다).
 *
 * 둘의 자리는 **맨 뒤**다. `now` 를 앞에 두면 시각을 고정해 재는 회귀선이 이미 그 자리를
 * 쓰고 있어서 순서를 바꿀 수 없고, 새 인자를 앞에 끼우면 그 축들이 전부 자리를 옮긴다.
 *
 * **이 줄이 이제 통째로 그 언어로 뜬다.** 접두(`Last activity:`)는 사전이 내고 경과
 * (`11 minutes ago`)는 `Intl` 이 낸다 — 두 PR 이 각자 반쪽을 옮겼고 여기서 만났다.
 */
export function lastTurnLabel(
  iso: string | null,
  now: number,
  locale: string,
  t: Translate,
): string {
  const ago = lastTurnAgo(iso, now, locale, t);
  return iso === null ? t('agents.detail.noActivity') : t('agents.detail.lastTurn', { ago });
}

interface Draft {
  handle: string;
  instructions: string;
  harness: AgentConfig['harness'];
  model: string;
  effort: string;
  workingDir: string;
  mentionPermission: MentionPermission;
  ownerAccountId: string | null;
  /** 공통 지시문 받기. 지시문과 같은 초안이라 한 요청으로 저장된다. null 은 「아직 안 정함」. */
  sharedInstructions: boolean | null;
}

/**
 * 새 에이전트의 초안. harness·model·effort 는 **서버가 준 기본값**에서 온다(#171).
 * 여기에 harness 를 하드코딩하면 운영자가 정한 기본값과 화면이 갈라진다 —
 * 그때 사용자는 자기가 보는 값이 운영자가 정한 것인지 이 컴포넌트가 지어낸 것인지 모른다.
 */
const emptyDraft = (defaults: AgentDefaults): Draft => ({
  handle: '', instructions: '',
  harness: defaults.harness as AgentConfig['harness'],
  model: defaults.model ?? '', effort: defaults.effort ?? '', workingDir: '',
  mentionPermission: 'auto', ownerAccountId: null, sharedInstructions: null,
});

const draftOf = (a: AgentView): Draft => ({
  handle: a.handle,
  instructions: a.instructions,
  harness: a.harness,
  model: a.model ?? '',
  effort: a.effort ?? '',
  workingDir: a.workingDir ?? '',
  mentionPermission: a.mentionPermission,
  ownerAccountId: a.ownerAccountId,
  sharedInstructions: a.sharedInstructions ?? null,
});

/** 만들었다는 팝업이 머무는 시간. 읽고 닫을 새도 없이 사라지지 않을 만큼만. */
export const CREATED_TOAST_MS = 5000;

/** 탭 이름의 사전 키. 템플릿 문자열로 키를 짓지 않는다 — 사전 검사가 못 잡는다. */
const DETAIL_TAB_LABEL = {
  overview: 'agents.detail.tab.overview',
  profile: 'agents.detail.tab.profile',
  run: 'agents.detail.tab.run',
  permissions: 'agents.detail.tab.permissions',
  memory: 'agents.detail.tab.memory',
} as const satisfies Record<AgentDetailTab, string>;

/**
 * 저장 바에 걸린 것이 **어느 탭의 칸인가**(A3 수정, designer). 저장이 실패하면 오류 줄은 그 칸 자리에
 * 서는데, 그 탭이 안 보이면 사람에게는 바만 남는다 — 바가 이 표로 그 탭을 가리킨다. 탭 이름 옆의
 * 점(바뀐 것이 있는 탭)도 이 표를 읽는다.
 */
const DRAFT_FIELD_TAB = {
  handle: 'profile', instructions: 'profile', sharedInstructions: 'profile',
  harness: 'run', model: 'run', effort: 'run',
  workingDir: 'permissions', mentionPermission: 'permissions', ownerAccountId: 'permissions',
} as const satisfies Record<keyof Draft, AgentDetailTab>;
/** `usePendingEdit` 로 등록하는 칸의 탭. */
const PENDING_KEY_TAB: Record<string, AgentDetailTab> = { 'local-folder': 'run', pickable: 'permissions' };
/** 여러 탭이면 탭 순서로 앞의 것. */
const firstTab = (tabs: Iterable<AgentDetailTab>): AgentDetailTab | null => {
  const set = new Set(tabs);
  return AGENT_DETAIL_TABS.find((x) => set.has(x)) ?? null;
};

/** 보관 칸의 열림 상태 열쇠. 접두어 묶음 열쇠(`mem/pr-`)와 겹치지 않는다. */
const ARCHIVED_GROUP = 'archived';
/** 목록/상세를 나란히 두는 최소 폭(48rem). 한 칸 24rem 이 줄 하나(체크·slug·꼬리표 둘·버튼)를 담는 폭이다. */
export const MEMORY_TWO_PANE_MIN_PX = 768;

/**
 * 한 단 스택인 탭(프로필·실행·권한)과 새 에이전트 폼의 상한 — form 꼴 880px(설정 폭 시안 v1). 본문 겹은 cards 1680
 * 이라 이것이 없으면 입력 칸이 1600px 까지 늘어난다(designer #1256 수정 1). 두 칸으로 바꾸는 PR 2b 에서 탭별로 푼다.
 * 겹 안에서 왼쪽에 붙어 머리·탭과 왼쪽 끝이 맞는다.
 */
const FORM_PANEL = 'space-y-4 max-w-[880px]';

export function AgentsSettings({ targetId, onOpenSection }: { targetId?: string; onOpenSection?: (section: SectionId) => void }) {
  // 시간 표기는 언어를 따른다(`lib/time.ts`). 접두는 사전을 지난다.
  const t = useT();
  const locale = useLocale();
  const [agents, setAgents] = useState<AgentView[]>([]);
  const [selected, setSelected] = useState<AgentView | null>(null);
  /**
   * 지금 무엇을 보고 있는가 — **그리드냐 상세냐**(identity 문서 Task 15).
   *
   * `selected` 로는 이 질문에 답할 수 없다: `null` 이 '아무것도 안 골랐다'와 '새 에이전트를
   * 만드는 중'을 겸하기 때문이다. 그래서 화면 상태를 따로 든다.
   *
   * **두 화면을 나란히 두지 않는 이유**: 문서의 목업이 그리드에는 곁창을 그리지 않았고,
   * 상세에는 `← 에이전트` 로 돌아가는 길을 그렸다 — 즉 **한 번에 한 화면**이다. 나란히 두면
   * 상세의 폭이 좁아져 문서가 세운 세 묶음이 다시 한 줄로 흐른다.
   */
  const [view, setView] = useState<'grid' | 'detail'>('grid');
  /** 상세의 탭(`agentDetailTabs.ts`). 새 에이전트 만들기에는 탭이 없다 — 칸이 셋뿐이다. */
  const [detailTab, setDetailTab] = useState<AgentDetailTab>('overview');
  /**
   * **묶음 둘 — 에이전트 / 팀** (`docs/desktop-agent-cards.html` 4단계).
   *
   * 그 단계가 팀을 이 화면으로 옮기면서 설정 목차의 `Teams` 를 없앴다(`sections.ts`).
   * 근거는 문서의 첫 문장이다: *"팀은 에이전트를 묶는 일이다. 묶을 대상이 옆 화면에 있으면
   * 사람은 이름을 외워서 옮겨 적는다."*
   *
   * **`view` 와 다른 축이다.** `view` 는 *"격자냐 상세냐"* 이고 이것은 *"무엇의 격자냐"* 다.
   * 한 값으로 합치면(`'agent-grid' | 'agent-detail' | 'team-grid' | 'team-detail'`) 상세에서
   * 돌아올 때 어느 묶음으로 가야 하는지를 그 값 자체가 잃는다 — 지금은 `view` 만 되돌리면
   * 묶음이 그대로 남는다.
   */
  const [group, setGroup] = useState<'agents' | 'teams'>('agents');
  /**
   * 방금 만든 에이전트의 id. 만든 뒤에는 **격자로 돌아가고**(아래 `submit`) 이 id 의 카드를
   * 팝업이 떠 있는 동안 강조한다 — 사람이 방금 만든 것을 목록에서 찾지 않아도 된다.
   * 격자에서 새 초안(`startNew`)이나 다른 카드(`pick`)로 가면 지운다.
   */
  const [createdAgentId, setCreatedAgentId] = useState<string | null>(null);
  /**
   * 방금 만든 에이전트의 이름 — **만들었다는 팝업**의 재료.
   *
   * 예전에는 만들기 화면이 만든 뒤에도 그대로 서 있어 사람이 격자로 돌아가 카드를 찾아봐야
   * 했다. 지금은 격자로 넘어가고, 이 팝업은 **격자 위에** 뜬다(상세·격자 두 화면 모두 그린다).
   *
   * `Notice` 에 싣지 않는다 — 그 자리는 실패 전용이다(저절로 사라지지 않는 경고색). 이건
   * 확인일 뿐이라 몇 초 뒤 스스로 걷힌다.
   */
  const [createdToast, setCreatedToast] = useState<string | null>(null);
  /** 만든 직후 한 번만 뜨는 「명령 허용」 안내 띠의 에이전트 id(시안 v1 결정 7). 다른 에이전트를 열거나 닫으면 걷힌다. */
  const [toolAllowBandFor, setToolAllowBandFor] = useState<string | null>(null);
  /** 띠의 [명령 허용 주기] — 「권한」 탭의 명령 허용 폼을 연 채로 그 자리까지 내려간다. */
  const [openToolAllowFor, setOpenToolAllowFor] = useState<string | null>(null);
  useEffect(() => {
    if (!createdToast) return;
    const timer = setTimeout(() => setCreatedToast(null), CREATED_TOAST_MS);
    return () => clearTimeout(timer);
  }, [createdToast]);
  /**
   * 만든 뒤 격자로 넘어오면 **그 카드가 보이도록** 굴린다 — 에이전트가 많아 격자가 길면 새 카드는
   * 맨 끝에 서서 화면 밖이다. 다시 읽기(`reload`)로 카드 자리가 바뀌어도 한 번 더 맞춘다.
   * `scrollIntoView` 가 없는 환경(jsdom)에서는 아무것도 하지 않는다.
   */
  const gridRef = useRef<HTMLDivElement>(null);
  const highlightId = view === 'grid' && createdToast ? createdAgentId : null;
  useEffect(() => {
    if (!highlightId) return;
    const card = gridRef.current?.querySelector<HTMLElement>('[data-selected="true"]');
    card?.scrollIntoView?.({ block: 'nearest', behavior: 'smooth' });
  }, [highlightId, agents]);
  /** 에이전트별 계정 풀 배정(기기 로컬). 이 값은 서버로 가지 않는다 — `useAgentPool` 주석. */
  const agentPool = useAgentPool(selected?.id ?? createdAgentId);
  /**
   * 그 풀 순서가 **이 맥에서 쓰이는가**(2026-10-15, `lib/poolGate.ts`). 서버 배정과 이 맥 오퍼레이터 설정을
   * 맞춰 본다 — 어긋나면 순서를 잠그고 이유를 띠로 보인다. 만들기 화면(`selected` 없음)은 판정하지 않는다
   * (그쪽은 「이 맥에서 돌리기」 체크가 풀 칸을 보이거나 감춘다).
   */
  const localPresence = useLocalAgentPresence(selected?.id ?? null);
  /** API 키 연결(이 맥 로컬 설정, `useProviderLane`). 상세에서만 읽는다 — 만들기에는 고를 대상이 없다. */
  const providerLane = useProviderLane(selected?.id ?? null);
  /** 띠로 옮긴 뒤 자격 목록을 다시 읽게 하는 틱(s363 R6). */
  const [execCredTick, setExecCredTick] = useState(0);
  /**
   * 자격 목록에서 지금 쓰이는 줄이 키 줄인가(s363 R6b) — 머리의 「API 키」 알약이 기기 설정뿐 아니라 키 줄로 돌 때도 서게 한다.
   * 고르자마자 한 번 읽고(실행 탭을 열지 않아도 머리는 보인다), 그 뒤로는 목록이 읽힐 때마다 목록이 알린다(`onHead`).
   */
  const [keyHead, setKeyHead] = useState(false);
  /**
   * 이 기기의 API 키 설정과 계정 풀 순서가 쓰이는 정도(s363 R6c, `execLaneUse`) — 로컬 줄로 도는 스레드에만 쓰인다.
   * null = 아직 모른다(못 읽음). 모를 때는 「지금 씀」도 「쓰이지 않는다」도 말하지 않는다.
   */
  const [laneUse, setLaneUse] = useState<ExecLaneUse | null>(null);
  const headAgentId = selected?.id ?? null;
  const headHarness = selected?.harness ?? null;
  useEffect(() => {
    setKeyHead(false);
    setLaneUse(null);
    if (!headAgentId || !headHarness) return;
    let live = true;
    void (async () => {
      try {
        const r = await getController().api.agentExecCredentials(headAgentId);
        if (!live) return;
        setKeyHead(execHeadKind(r.credentials, headHarness) === 'key');
        setLaneUse(execLaneUse(r.configured, r.credentials));
      } catch { /* 못 읽으면 알약만 빠진다 */ }
    })();
    return () => { live = false; };
  }, [headAgentId, headHarness]);
  const laneActive = providerLane.available && providerLane.present && providerLane.lane !== null;
  /** 키가 턴 env 로 가는 길(기기 설정 또는 키 줄)로 도는가 — stdio MCP 경고를 세울지 정한다. */
  const keyRun = providerLane.lane !== null || keyHead;
  /** 이 에이전트에 붙은 외부 stdio MCP(harkroom 제외) — API 키 연결의 키가 그 자식에도 넘어가므로 경고에 이름을 띄운다(security n1). */
  const [stdioServers, setStdioServers] = useState<string[]>([]);
  useEffect(() => {
    const names = (selected?.mcpServers ?? []).filter((n) => n !== 'harkroom');
    if (!keyRun || !names.length) { setStdioServers([]); return; }
    let live = true;
    void listLocalMcpServers()
      .then((r) => { if (live) setStdioServers(names.filter((n) => r.servers.some((d) => d.name === n && d.transport === 'stdio'))); })
      .catch(() => { if (live) setStdioServers([]); });
    return () => { live = false; };
  }, [selected?.mcpServers, keyRun]);
  const poolGate = selected ? poolGateOf(selected.assignment?.operatorId ?? null, localPresence) : null;
  const [poolGateBusy, setPoolGateBusy] = useState(false);
  const [assignmentFlash, setAssignmentFlash] = useState(false);
  // 다른 머신에서 도는 에이전트만 턴을 읽는다 — 그 머신의 러너가 실어 온 풀을 보이려고(E4).
  const poolTurns = useAgentTurns(poolGate?.kind === 'elsewhere');
  const recentPoolTurn: RecentPoolTurn | null = (() => {
    if (!selected || poolGate?.kind !== 'elsewhere' || poolTurns.kind !== 'known') return null;
    const mine = poolTurns.turns
      // 이름 칸(`claudePool`)은 서버가 늘 버린다(계정 칩 ①) — 순번이 실린 턴을 고른다(designer seq 63800 #1).
      .filter((x) => x.agentAccountId === selected.id
        && (x.claudeAccountRank === null || isAccountRank(x.claudeAccountRank) || isPoolRank(x.claudePoolRank)))
      .sort((a, b) => b.startedAt.localeCompare(a.startedAt))[0];
    return mine ? { pool: isPoolRank(mine.claudePoolRank) ? mine.claudePoolRank : null, account: mine.claudeAccountRank } : null;
  })();
  /**
   * 상세를 열고 있는 팀. `null` 이면 격자다 — `selected`(에이전트)와 **같은 짝**이고,
   * 두 값이 동시에 서지 않는 것은 `group` 이 한 번에 하나이기 때문이다.
   */
  const [selectedTeam, setSelectedTeam] = useState<AgentTeamRow | null>(null);
  /** 새 팀 만들기 폼을 여는가. 에이전트의 `selected === null && view === 'detail'` 과 같은 자리. */
  const [creatingTeam, setCreatingTeam] = useState(false);
  const [newTeamName, setNewTeamName] = useState('');
  /**
   * 팀마다의 **팀원 명단**. `GET /teams/:id` 를 팀 수만큼 부른 결과를 여기 모은다.
   *
   * ## N+1 왕복이다 — **그리고 지금은 그것이 맞다** (문서 4단계 · 코디네이터 실측)
   *
   * > *"팀원 명단은 `GET /teams/:id` 에만 있다. 카드 격자가 팀마다 그것을 부르면 팀 열이면
   * > 왕복 열하나다 — **N+1 로 시작해도 된다**(화면은 그려진다). 실측 후 필요하면 그때
   * > 최소로 얹는 것이 맞고, **지금 서버를 고치지 않는 쪽이 싸다.** 다만 그 사실을 주석에
   * > 적어라."*
   *
   * 그래서 여기 적는다. 함께 적어 둘 실측 셋:
   *
   * 1. **카드는 이 왕복을 기다리지 않는다.** `TeamGrid` 는 `members` 가 `undefined` 면
   *    얼굴 자리를 점선으로 두고 나머지(이름 · `팀 · N명`)를 그대로 그린다 — 수는
   *    `memberCount` 가 목록에 실려 오기 때문이다(`AgentTeamRow.memberCount`). 즉 왕복이
   *    느려도 화면이 비지 않고, 얼굴만 나중에 채워진다
   * 2. **왕복은 팀 목록이 바뀔 때만 돈다**(아래 `useEffect` 의 의존이 `teams` 다). 격자를
   *    다시 그릴 때마다 도는 것이 아니라 팀이 늘거나 줄 때만이다
   * 3. **실패는 얼굴 자리에만 남는다.** 한 팀의 명단을 못 받아도 그 카드의 얼굴만 점선이고
   *    다른 카드와 격자 전체는 멀쩡하다 — `Promise.all` 로 묶어 하나가 실패하면 전부
   *    비는 모양을 피한다(그래서 아래가 팀마다 따로 `.then` 한다)
   *
   * **서버를 고치는 쪽은 `memberCount` 옆에 얼굴 넷을 실어 주는 것**이다(`GET /accounts` 가
   * `teams` 를 함께 주는 그 자리). 그것이 필요해지는 조건은 팀 수가 많아져 이 왕복이
   * 눈에 보이는 때이고, 그때 재는 값은 왕복 수가 아니라 **얼굴이 채워지기까지의 시간**이다.
   */
  const [teamMembers, setTeamMembers] = useState<Record<string, AgentTeamMemberRow[]>>({});

  // 초안이 null 인 것은 '무엇을 기본으로 둘지 아직 모른다'는 뜻이다 — 기본값을 못 읽었는데
  // 조용히 채워 넣으면 화면이 거짓을 말한다(docs/design.md 4절).
  const [draft, setDraft] = useState<Draft | null>(null);
  // #171: 기본값은 **세 상태**다 — null(아직 안 읽음) / 'error'(못 읽음) / 값.
  // 아래 PAT 로더가 실패를 `setPats([])` 로 삼켜 '없음'과 같은 화면을 만드는데, 그것을
  // 따라 하지 않는다. 실패는 사람에게 보인다.
  const [defaults, setDefaults] = useState<AgentDefaults | 'error' | null>(null);
  // `startNew` 는 이 ref 로 읽는다 — 응답이 풀린 뒤 다시 그리기 전에 「새 에이전트」를 누르면 그 버튼의
  // 클로저는 아직 `defaults === null` 인 렌더의 것이라, 방금 채운 초안을 `null` 로 덮어 「Loading the
  // defaults…」 상자가 영영 남았다(CI `agentCreatedToast` 플레이크, 10-07).
  const defaultsRef = useRef<AgentDefaults | 'error' | null>(null);
  // null 이면 'harness 기본값 사용'. 되돌릴 때 model·effort 를 명시적 null 로 비워야 한다.
  const [customized, setCustomized] = useState(false);
  /**
   * #251: PAT 목록도 **세 상태**다 — null(아직 안 읽음) / 'error'(못 읽음) / 목록.
   * 러너는 v0.2.9 부터 PAT 를 쓰지 않고 발급도 닫혔다(서버 410) — 이 칸은 **살아 있는 옛 토큰을
   * 지우는 자리**로만 남는다. '못 읽었다'를 0개로 그리면 지워야 할 토큰이 있는데 칸이 사라진다.
   */
  const [pats, setPats] = useState<PatView[] | 'error' | null>(null);
  const [revoking, setRevoking] = useState<string | null>(null);
  /** [모두 폐기] 확인창(security 조건 a). 토큰마다 DELETE 를 불러 감사 `pat.revoked` 가 하나씩 남는다. */
  const [confirmingRevokeAll, setConfirmingRevokeAll] = useState(false);
  /** 폐기되지 않은 토큰만. 이 칸은 이것이 하나라도 있을 때만 선다. */
  const livePats = Array.isArray(pats) ? pats.filter((p) => !p.revokedAt) : [];
  // #139: 메모리는 **세 상태**다 — null(아직 안 읽음) / 'error'(못 읽음) / 목록.
  // 실패를 빈 배열로 삼키면 "기억이 없다" 와 "못 읽었다" 가 구분되지 않는다
  // (docs/design.md 4절). 러너 쪽 MemoryContext 가 같은 이유로 세 상태다.
  const [memories, setMemories] = useState<MemoryEntry[] | 'error' | null>(null);
  /**
   * 배정 고르개의 후보(스펙 2026-09-20 §3). 상세를 열 때 한 번 읽는다 — 목록은 짧고
   * 화면을 여는 동안 바뀔 일이 드물다. `'error'` 는 "못 읽었다"이고 빈 배열은 "없다"다 —
   * 둘을 같게 그리면 등록된 오퍼레이터가 있는데도 "먼저 등록하라"고 말한다.
   */
  const [operators, setOperators] = useState<OperatorView[] | 'error' | null>(null);
  const [assigning, setAssigning] = useState(false);
  /**
   * **이 기기의 오퍼레이터** — 만들기 화면의 기본 배정처(#856).
   *
   * 없이는 만든 에이전트가 멈춘 채로 선다: 서버는 계정을 만들지만 러너를 띄우는 것은
   * 오퍼레이터이고, 오퍼레이터는 배정받은 것만 띄운다. 그 배정을 사람이 두 화면(이 기기 ·
   * 배정)을 거쳐 손으로 하게 두면, 기본 경로(자기 노트북에서 돌린다)가 가장 긴 길이 된다.
   *
   * `null` 은 아직 안 읽음, `'none'` 은 이 빌드에 오퍼레이터 표면이 없거나(웹) 이 커뮤니티에
   * 등록된 적이 없다 — 둘 다 체크박스를 그리지 않는다. `'error'` 는 못 읽었다이고, 그때는
   * 체크박스를 그리되 잠그고 사유를 적는다(`LocalOperatorRow` 와 같은 규율).
   */
  const [localOperator, setLocalOperator] = useState<{ baseUrl: string; operatorId: string } | 'none' | 'error' | null>(null);
  /**
   * 모델 고르개의 재료 — **이 에이전트를 돌릴 오퍼레이터**가 올린 하네스 능력(`ModelPicker`).
   * 배정된 오퍼레이터가 있으면 그것, 없으면(만들기·미배정) 이 기기의 오퍼레이터다 — 모델
   * 목록은 머신마다 다르다(opencode 는 그 머신의 제공자 설정을 따른다). `null` 은 아직 안
   * 읽음, `'unknown'` 은 못 읽음(오프라인·권한 없음·오퍼레이터를 모름)이다.
   */
  const [modelCaps, setModelCaps] = useState<OperatorCapabilities['harnesses'] | 'unknown' | null>(null);
  /** 만들기 화면의 '이 기기에서 돌린다'. 기본이 켜짐이다 — 그것이 흔한 답이다. */
  const [runHere, setRunHere] = useState(true);
  /** 만들기 화면의 API 키 연결 초안(n19). 상세에서는 쓰지 않는다(상세는 `ModelConnectionField`). */
  const [createLane, setCreateLane] = useState<CreateLaneDraft>({ mode: 'pool', url: '', secretId: '' });
  /** 만들기 고르개의 내 비밀(이름만, security G2). null = 못 읽음, undefined = 읽는 중. */
  const [myLaneSecrets, setMyLaneSecrets] = useState<CreateLaneSecret[] | null | undefined>(undefined);
  /** 만들기 중간 실패 상자(n19 ③). 만든 뒤 격자로 가도 남는다. */
  const [createLaneFailure, setCreateLaneFailure] = useState<{ agentId: string; handle: string; secretName: string; result: CreateLaneResult } | null>(null);
  const [confirmingSlug, setConfirmingSlug] = useState<string | null>(null);
  /**
   * **접힌 줄이 기본이다** — 펼친 것만 센다(#139 4단계).
   *
   * 여럿을 함께 펼칠 수 있게 둔 이유: 이 화면의 일은 기억을 견주며 지울 것을 고르는
   * 것이고, 하나만 열리는 방식이면 다음을 열 때마다 앞의 것이 닫혀 비교가 끊긴다.
   */
  const [openSlugs, setOpenSlugs] = useState<string[]>([]);
  /**
   * 상세 칸에 연 기억 하나(Memory 탭 PR 4 — 목록/상세 두 칸). 여럿을 펼치던 앞판과 달리 하나다:
   * 상세는 본문·이전 판·고치기를 담아 길어서, 둘을 나란히 펼치면 목록이 다시 무너진다.
   * 에이전트를 바꾸면 비운다 — 같은 이름의 기억이 다른 에이전트에도 있을 수 있다.
   */
  const [memSelected, setMemSelected] = useState<string | null>(null);
  /** 「정리 맡기기」 시트(PR 5). 고른 범위만 DM 초안에 싣는다. */
  const [memCleanup, setMemCleanup] = useState<CleanupScope[] | null>(null);
  const [memCleanupBusy, setMemCleanupBusy] = useState(false);
  const [memCleanupError, setMemCleanupError] = useState<string | null>(null);
  /** 방금 보낸 것 — 같은 요청을 곧바로 또 보내지 않게 버튼 옆에 말한다(#1211 designer nit 4). */
  const [memCleanupSent, setMemCleanupSent] = useState<{ agentId: string; at: number; dmId: string } | null>(null);
  /**
   * 목록/상세를 나란히 둘 만큼 넓은가(#1209 designer B1·B2). 컨테이너 쿼리 대신 잰다 — 좁을 때는 상세를
   * **고른 줄 바로 아래** 펼쳐야 하는데(목록에서 자리를 잃지 않게), 그 자리는 CSS 만으로 옮길 수 없다.
   * ResizeObserver 가 없으면(jsdom) 좁은 쪽이다.
   */
  const [memWide, setMemWide] = useState(false);
  const memLayoutObserver = useRef<ResizeObserver | null>(null);
  const memLayoutRef = useCallback((el: HTMLDivElement | null) => {
    memLayoutObserver.current?.disconnect();
    memLayoutObserver.current = null;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => setMemWide(el.getBoundingClientRect().width >= MEMORY_TWO_PANE_MIN_PX));
    ro.observe(el);
    memLayoutObserver.current = ro;
  }, []);
  /** 상세가 새로 열릴 때 한 번 그쪽으로 옮긴다 — `[[링크]]`·짝 이름으로 넘어갈 때 화면 밖에 열리지 않게. */
  const memPaneScrolled = useRef<string | null>(null);
  const [openGroups, setOpenGroups] = useState<string[]>([]);
  const [memQuery, setMemQuery] = useState('');
  const [memSort, setMemSort] = useState<MemorySort>('recent');
  /**
   * 정리 후보(#1186 audit). **못 받아도 목록은 그대로 뜬다** — 옛 서버(404)나 일시 실패에
   * 칩이 없을 뿐이다. 칩 하나를 누르면 그 후보만 보인다(`memChip`).
   */
  const [memAudit, setMemAudit] = useState<MemoryAudit | null>(null);
  const [memChip, setMemChip] = useState<CleanupChip | null>(null);
  /** 여러 개 고르기 — 보관·되살리기를 한 번에(결정 2). */
  const [memPicked, setMemPicked] = useState<string[]>([]);
  const [memNotice, setMemNotice] = useState<{ tone: 'ok' | 'warn'; text: string; dmId?: string } | null>(null);
  const [memBusy, setMemBusy] = useState(false);
  // #251: 비활성화는 되돌릴 수 없는 작업이므로 확인 단계를 거친다.
  const [confirmingDisable, setConfirmingDisable] = useState(false);
  // #836: 삭제도 두 걸음이다. 비활성화와 달리 **handle 을 그대로 쳐야** 확인 버튼이 선다 —
  // 두 위험이 나란히 있는 화면에서 확인 모양까지 같으면, 끄려던 손이 지우는 쪽을 누른다.
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleteConfirmText, setDeleteConfirmText] = useState('');
  const [error, setError] = useState<string | null>(null);
  // 오류 문장 아래에 따로 보일 명령 한 줄. **그 문장이 떠 있는 동안만** 그린다(`forError === error`) —
  // `setError` 를 부르는 곳마다 이것까지 지우게 하면 한 곳만 빠뜨려도 남의 오류 밑에 명령이 남는다.
  const [errorCommand, setErrorCommand] = useState<{ forError: string; command: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const extraOn = useExtraHarnesses();
  const myId = useActiveStore((s) => s.me?.id);
  // 만들기 문은 역할이 아니라 **능력**을 본다 — 서버(`POST /accounts/agents`·`POST /teams`)가 `requireCap` 이라
  // member 도 grant 를 받으면 만든다. `isAdmin` 으로 막으면 grant 를 받은 member 에게 문이 끝내 안 선다.
  const canCreateAgent = useActiveStore((s) => hasCapability(s.me, 'agent.create'));
  const canCreateTeam = useActiveStore((s) => hasCapability(s.me, 'team.create'));
  const isGuest = useActiveStore((s) => s.me?.role === 'guest');
  // 권한이 없을 때 청할 사람 — owner 가 먼저, 없으면 첫 admin(가나다). 디렉터리에 `role` 이 없는 옛 서버면 이름 없이 말한다.
  const askAdminHandle = useActiveStore((s) => {
    const humans = Object.values(s.accounts).filter((a) => a.kind === 'human' && !a.disabled && !a.deleted);
    const pick = humans.find((a) => a.role === 'owner')
      ?? humans.filter((a) => a.role === 'admin').sort((a, b) => a.handle.localeCompare(b.handle))[0];
    return pick?.handle ?? null;
  });
  const creating = draft !== null && !selected;
  const { shared, reload: reloadShared, adopt: adoptShared } = useSharedReceive(selected);
  // [API key] 를 고를 때만 읽는다(API 키만 되는 하네스는 처음부터) — 계정 풀로 만드는 대부분은 비밀 목록을 부르지 않는다.
  const needsLaneSecrets = creating && (createLane.mode === 'apiKey' || LANE_ONLY_HARNESSES.includes(draft?.harness ?? ''));
  useEffect(() => {
    if (!needsLaneSecrets || myId === undefined) return;
    let live = true;
    setMyLaneSecrets(undefined);
    void Promise.resolve()
      .then(() => getController().listSecrets())
      .then((r) => {
        if (!live) return;
        const now = Date.now();
        // 내 비밀만, 이름만 — 값·reveal 은 부르지 않는다(security G2). 남의 비밀은 줄 수 없으니 싣지 않는다.
        setMyLaneSecrets(r.secrets.filter((s) => s.ownerAccountId === myId)
          .map((s) => ({ id: s.id, name: s.name, expired: s.expiresAt !== null && Date.parse(s.expiresAt) <= now })));
      })
      .catch(() => { if (live) setMyLaneSecrets(null); });
    return () => { live = false; };
  }, [needsLaneSecrets, myId]);
  // #250: 이 앱이 띄운 러너의 상태. 실행기가 스토어에 밀어 넣고 화면은 읽기만 한다.
  const runnerStates = useActiveStore((s) => s.runnerStates);
  /**
   * #443: daemon 이 직접 확인한 사실. 위 `runnerStates`(이 앱의 판정)와 **다른 그릇**이고
   * 그 이유는 `appStore.ts::daemonRunners` 주석의 표에 있다.
   */
  const daemonRunners = useActiveStore((s) => s.daemonRunners);
  /**
   * 뒤처진 러너를 세는 기준 — 에이전트마다 **배정된 오퍼레이터의 버전**(`runnerVersions.ts` 머리말).
   * 보는 앱의 버전이 아니다: 그것을 기준으로 삼으면 어느 데스크탑에서 보느냐에 따라 판정이 갈린다.
   */
  const operatorVersions = useOperatorVersions();
  const accounts = useActiveStore((s) => s.accounts);
  // #176: 생존(presence)과 마지막 활동은 **다른 두 사실**이라 두 자리에서 온다 — presence 는
  // 소켓 이벤트로 살아 있는 목록이고(#124), 마지막 활동은 `AgentView.lastTurnAt` 이다.
  // `connected` 를 함께 보는 이유: 소켓이 끊겼으면 `online` 은 그냥 빈 배열이라, 그것을
  // '오프라인'으로 그리면 실제로는 잘 돌고 있는 러너를 전부 죽은 것으로 표시한다.
  const online = useActiveStore((s) => s.online);
  const connected = useActiveStore((s) => s.connected);
  const humanAccounts = Object.values(accounts).filter((a) => a.kind === 'human');

  const reload = () => {
    void getController().listAgents().then(setAgents).catch(() => setError(t('agents.grid.listFailed')));
  };
  useEffect(reload, []);

  /**
   * 목록 카드의 「머지 N」(스레드 febe9ff8 P1). **내가 소유한 에이전트만** 센다 — 머지 권한을 주는 사람이 소유자뿐이라
   * (서버 F2) 이 숫자가 쓸모 있는 사람도 소유자다. 에이전트마다 `GET /accounts/:id/grants` 한 번, 격자 폴링(5초)과
   * 엮지 않으려고 **소유한 에이전트 id 의 집합이 바뀔 때만** 다시 읽는다. 상세에서 주고 거두면 그 절이
   * `onCountChange` 로 바로 고친다. 못 읽은 에이전트는 숫자를 그리지 않는다(없는 것을 0 이라고 하지 않는다).
   */
  const [mergeCounts, setMergeCounts] = useState<Record<string, MergeCount>>({});
  const ownedKey = myId === undefined ? '' : agents.filter((a) => a.ownerAccountId === myId).map((a) => a.id).sort().join(',');
  useEffect(() => {
    if (!ownedKey) return;
    let live = true;
    for (const id of ownedKey.split(',')) {
      void Promise.resolve().then(() => getController().listGrants(id))
        .then((rows) => { if (live) setMergeCounts((prev) => ({ ...prev, [id]: liveMergeCount(rows) })); })
        .catch(() => { /* 숫자를 안 그린다 */ });
    }
    return () => { live = false; };
  }, [ownedKey]);

  const modelOperatorId = selected?.assignment?.operatorId
    ?? (typeof localOperator === 'object' && localOperator !== null ? localOperator.operatorId : null);
  const modelOperatorKnown = selected?.assignment != null || localOperator !== null;
  useEffect(() => {
    if (!modelOperatorId) { setModelCaps(modelOperatorKnown ? 'unknown' : null); return; }
    let live = true;
    setModelCaps(null);
    void Promise.resolve()
      .then(() => getController().operatorCapabilities(modelOperatorId))
      .then((c) => { if (live) setModelCaps(c.harnesses); })
      .catch(() => { if (live) setModelCaps('unknown'); });
    return () => { live = false; };
  }, [modelOperatorId, modelOperatorKnown]);

  /**
   * 이 기기의 오퍼레이터를 한 번 읽는다 — 만들기 화면의 기본 배정처(`localOperator`).
   *
   * **`operatorId` 가 근거다.** 이름으로 고르지 않는다: `GET /operators` 에는 같은 이름의
   * 기기가 둘 있을 수 있고, 그때 기본값이 남의 머신을 가리키면 사람의 노트북이 아니라
   * 남의 노트북에 프로세스가 뜬다. 오퍼레이터가 적어 둔 id 가 없으면(한 번도 붙지 못한
   * 옛 설정) 기본값을 세우지 않는다 — 지어내는 것보다 손으로 고르는 편이 낫다.
   */
  useEffect(() => {
    if (!hasOperatorLocalSurface()) { setLocalOperator('none'); return; }
    const baseUrl = getController().api?.baseUrl ?? null;
    if (!baseUrl) { setLocalOperator('none'); return; }
    void listLocalAgents()
      .then((r) => {
        const c = r.communities.find((x) => x.baseUrl === baseUrl);
        setLocalOperator(c?.registered && c.operatorId ? { baseUrl, operatorId: c.operatorId } : 'none');
      })
      .catch(() => setLocalOperator('error'));
  }, []);

  /**
   * **격자를 열어 둔 동안 목록을 계속 다시 읽는다** (2026-09-08 실측).
   *
   * ## 무엇이 문제였나
   *
   * `agents` 를 읽는 자리는 바로 위 `useEffect(reload, [])` **하나뿐**이었다 — 마운트 시
   * 한 번. 그래서 카드에 실린 세 값(러너 버전 · 마지막 활동 · 멈추는 중)이 **화면을 연
   * 그 순간에 굳었다.** 재기동을 걸어 새 러너가 뜨고 서버가 새 `runnerVersion` 을 들어도
   * 칩은 계속 `· 뒤처짐` 이었고, 사람이 확인하는 유일한 길이 *"다른 화면을 갔다가 오는 것"*
   * 이었다(그 왕복이 이 컴포넌트를 다시 마운트시켜 위 한 줄을 다시 돌린다).
   *
   * `runnerStates` 는 이미 실시간이다(스토어) — 굳어 있던 것은 **서버가 아는 사실** 쪽이다.
   * 그래서 고칠 자리가 이 한 줄이다.
   *
   * ## 왜 소켓이 아니라 폴인가
   *
   * `agent.updated` 류의 이벤트가 아직 없다(`#428` 주석이 같은 사실을 적어 뒀다). 그것을
   * 만드는 것은 이 결함의 범위를 넘고, `listAgents()` 는 초기 로드에도 쓰는 가벼운 목록
   * 조회다 — 새 엔드포인트 없이 그대로 재사용한다.
   *
   * ## 간격 5초 · 격자에서만 · 창이 보일 때만
   *
   * - **5초**는 `#428` 이 이미 고른 값이다(실측 수령 4초). 두 폴이 다른 박자로 돌 이유가 없다
   * - **격자에서만** 돈다. 상세를 여는 순간 멈춘다 — 상세는 사람이 글을 쓰는 화면이고,
   *   그 화면이 필요로 하는 갱신은 `#428` 의 좁은 폴이 이미 맡고 있다
   * - **`document.hidden` 이면 건너뛴다.** 창을 내려 둔 사람 수만큼 목록 조회가 늘 이유가
   *   없다. 타이머는 계속 돌되 왕복만 접으므로, 창을 되살리면 늦어도 5초 뒤 최신이 된다
   *
   * `selected` 는 **건드리지 않는다.** 이 폴이 상세의 값까지 갈아 끼우면 사람이 쓰던 초안
   * 위로 서버 값이 덮인다 — 그것을 하는 자리는 `#428` 의 폴 하나이고, 그쪽은 대상을
   * *"종료 요청했지만 아직 못 받음"* 하나로 좁혀 뒀다.
   */
  useEffect(() => {
    if (view !== 'grid') return;
    const timer = window.setInterval(() => {
      if (document.hidden) return;
      // 폴링 실패를 화면 오류로 띄우지 않는다 — 다음 tick 이 다시 시도한다(`#428` 과 같은
      // 규율). 여기서 `setError` 를 부르면 잠깐의 네트워크 끊김이 붉은 줄로 남는다.
      void getController().listAgents().then(setAgents).catch(() => undefined);
    }, 5_000);
    return () => window.clearInterval(timer);
  }, [view]);

  /**
   * 팀 목록. **스토어에서 읽는다 — 여기서 따로 받지 않는다.**
   *
   * `HandleGroupsSettings` 가 집합에 대해 세운 것과 **같은 두 이유**다(그 파일 주석):
   *
   * ① `GET /teams` 는 admin 전용이다(`teamRoutes.ts`). 비-admin 에게 읽기 전용 격자를
   *    보이려면 그 라우트로는 403 이 돌아온다. 팀 목록은 `GET /accounts` 가 계정과 함께
   *    주고(`#570`) 컨트롤러가 기동 시 스토어에 넣는다(`controller.ts` 의 `teams ?? null`) —
   *    비-admin 이 목록을 보는 경로는 그것뿐이다. **그래서 이 화면은 `null` 을 그대로
   *    받는다**: 그 필드를 안 싣는 서버에서 빈 배열로 바꾸면, 격자가 `POST /teams` 로
   *    실제로 만들어진 팀을 "아직 팀이 없다"고 단언한다(`appStore.ts::teams` 의 그 표)
   * ② 이 화면에서 바꾼 것이 **작성창의 멘션 후보에 즉시 반영돼야 한다.** 화면이 자기만의
   *    사본을 들고 있으면 두 목록이 갈라진다 — 여기서는 새 이름, 후보에는 옛 이름
   *    (`controller.ts:873` 이 `teams.map((t) => t.name)` 으로 그 후보를 만든다)
   *
   * 그래서 팀을 바꾼 뒤 `refreshAccounts()` 를 부른다(아래 `reloadTeams`) — 목록을 여기서
   * 갱신하는 것이 아니라 **스토어를 갱신해** 두 자리가 함께 따라오게 한다.
   */
  const teams = useActiveStore((s) => s.teams);

  /**
   * 팀이 바뀐 뒤 스토어를 다시 읽는다. `GET /accounts` 하나가 계정·집합·팀을 함께 주므로
   * (`#570`) 팀만 따로 받는 경로를 만들지 않는다 — 만들면 위 ①의 admin 게이트가 되돌아온다.
   */
  const reloadTeams = () => {
    // **`force` 가 필요하다.** `refreshAccounts` 는 5초 스로틀이 걸려 있고(그 함수의
    // `ACCOUNTS_REFRESH_INTERVAL_MS`), 그 스로틀은 *"미지의 작성자가 연달아 오면 요청이
    // 폭주한다"* 를 막으려고 있는 것이다 — 사람이 방금 누른 조작은 그 경우가 아니다.
    // 없으면 팀을 만들고 5초 안에 이름을 바꿨을 때 격자가 옛 이름을 그대로 들고 있다.
    void getController().refreshAccounts({ force: true })
      .catch(() => setError(t('agents.teams.listFailed')));
  };

  /**
   * **팀원 명단을 팀마다 받는다** — N+1 이고, 그것이 지금 맞는 선택인 근거는 `teamMembers`
   * 상태의 주석에 있다.
   *
   * `Promise.all` 로 묶지 않는 것이 요점이다: 한 팀의 명단이 실패하면 그 카드의 얼굴만
   * 점선으로 남고 나머지 카드는 채워진다. 묶으면 하나가 실패할 때 격자 전체의 얼굴이
   * 비고, 그것은 *"화면은 그려진다"* 는 이 결정의 전제를 깬다.
   *
   * 의존이 팀의 **id 목록을 문자열로 접은 것**이다(`teams` 배열 자체가 아니다) — 스토어가
   * 계정을 갱신할 때마다 새 배열 객체가 오므로, `teams` 를 그대로 의존에 두면 팀이 하나도
   * 안 바뀌었는데 왕복이 팀 수만큼 다시 돈다. `refreshAccounts` 는 소켓 이벤트로도 불리니
   * (`controller.ts` 의 `swallow(this.refreshAccounts())` 자리들) 그 재실행이 드물지 않다.
   *
   * **id 를 그 문자열에서 되꺼내 쓴다.** 왕복에 필요한 것이 id 뿐이라 `teams` 를 효과
   * 안에서 읽지 않아도 되고, 그래서 의존 목록이 **실제로 쓰는 값과 정확히 같아진다** —
   * 억제 주석 없이 정직한 의존이 된다.
   */
  const teamIdKey = (teams ?? []).map((t) => t.id).sort().join(',');
  useEffect(() => {
    let live = true;
    for (const id of teamIdKey ? teamIdKey.split(',') : []) {
      void getController().getTeam(id)
        .then(({ members }) => {
          if (live) setTeamMembers((prev) => ({ ...prev, [id]: members }));
        })
        // 명단을 못 받은 팀은 **키를 안 넣는다** — `undefined` 가 "아직 모른다"이고
        // `TeamGrid` 가 그것을 점선 얼굴로 그린다(`TeamCardSubject` 의 그 표). 빈 배열로
        // 삼키면 그 카드가 "팀원 0명"으로 그려져 자기가 아는 `memberCount` 와 어긋난다.
        .catch(() => undefined);
    }
    return () => { live = false; };
  }, [teamIdKey]);

  /**
   * #428: 종료 요청 뒤 **수령**(`stopAckedAt`)을 화면에 반영한다.
   *
   * `requestStop` 이 받는 응답은 요청을 건 그 순간의 스냅샷이라 `stopAckedAt` 이 항상
   * `null` 이다 — 러너가 그 값을 채우는 것은 요청을 읽어 간 **그 뒤**(실측 4초)이기
   * 때문이다. 그런데 지금까지는 그 뒤를 다시 읽는 경로가 하나도 없었다: `agents` 는
   * 마운트 시 한 번만 읽고(바로 위 `useEffect(reload, [])`), 사이드바에서 같은 에이전트를
   * 다시 골라도(`pick`) `agents` 안의 그 stale 항목을 그대로 쓴다 — "화면을 다시 열면
   * 새로 읽는가"도 확인해 보니 안 됐다.
   *
   * **폴링 범위를 "요청했지만 아직 못 받음" 상태로 좁힌다.** 세 상태 중 이 하나만 시간이
   * 지나면 값이 바뀔 수 있는 상태다(요청 전은 사람이 버튼을 눌러야 바뀌고, 이미 받아 간
   * 뒤로는 더 바뀔 값이 없다) — 그래서 이 상태를 벗어나는 순간 스스로 멈춘다.
   *
   * **간격 5초.** 실측 수령까지 4초였다 — 25초 프레즌스 폴(#124)만큼 성기면 몇 번의
   * 확인 전에는 "아직 못 봤다"만 보인다. 그렇다고 1초처럼 짧게 하면 이 화면을 열어 둔
   * 사람 수만큼 목록 조회가 늘어 서버 부하만 커지고, 실측 수령 시간(4초)보다 촘촘해 봐야
   * 체감 차이가 없다. `listAgents()` 는 초기 로드에도 쓰는 가벼운 목록 조회라 새 엔드포인트
   * 없이 재사용한다 — 소켓 이벤트(`agent.updated` 류)가 없는 지금, 새로 만드는 것은 이
   * 이슈 범위를 넘는다.
   */
  useEffect(() => {
    if (!selected || !selected.stopRequestedAt || selected.stopAckedAt) return;
    const id = selected.id;
    const timer = window.setInterval(() => {
      void getController().listAgents().then((next) => {
        setAgents(next);
        setSelected((prev) => (prev && prev.id === id ? next.find((a) => a.id === id) ?? prev : prev));
      }).catch(() => { /* 다음 tick 이 다시 시도한다 — 폴링 실패를 화면 오류로 띄우지 않는다 */ });
    }, 5_000);
    return () => window.clearInterval(timer);
  }, [selected?.id, selected?.stopRequestedAt, selected?.stopAckedAt]);

  /**
   * 멘션에서 이 화면으로 왔다면 그 에이전트를 고른 상태로 시작한다(#279).
   *
   * **한 targetId 에 한 번만** 고른다. `agents` 는 저장·재조회마다 새 배열이라 그것만 보고
   * 다시 고르면, 사람이 다른 에이전트를 고른 뒤 저장한 순간 화면이 원래 대상으로 튀고
   * `pick` 이 초안을 갈아 사람이 쓰던 편집이 사라진다.
   */
  const pickedFor = useRef<string | null>(null);
  useEffect(() => {
    if (!targetId || pickedFor.current === targetId) return;
    const target = parseAgentTarget(targetId);
    const agent = agents.find((a) => a.id === target.agentId);
    if (!agent) return;
    pickedFor.current = targetId;
    // 다른 화면에서 다른 에이전트를 열 때도 저장 안 한 초안을 묻지 않고 버리지 않는다(security n2).
    guardLeave(() => pick(agent, target.tab ?? 'overview'));
  }, [targetId, agents]);

  // 기본값은 admin 전용 라우트다(`GET /settings/agent-defaults`). admin 이 아닌 사람에게
  // 부르면 403 이 나고, 그 403 을 오류로 그리면 아무 잘못도 없는 화면에 붉은 글이 뜬다.
  useEffect(() => {
    if (!isAdmin) return;
    void getController().agentDefaults()
      .then((d) => {
        defaultsRef.current = d;
        setDefaults(d);
        // 처음 열린 화면은 '새 에이전트'다 — 그 초안을 지금 채운다. 이미 다른 에이전트를
        // 골랐다면 건드리지 않는다.
        setDraft((prev) => prev ?? emptyDraft(d));
        setCustomized((prev) => prev || d.model !== null || d.effort !== null);
      })
      .catch(() => { defaultsRef.current = 'error'; setDefaults('error'); });
  }, [isAdmin]);

  /**
   * PAT·메모리를 읽을 수 있는가(#253 의 표: 소유자 또는 admin).
   *
   * **판정을 대상 에이전트에서 직접 뽑는 이유**: 이 값을 `useState` 에 담고 `pick` 안에서
   * 세팅하면, 같은 `pick` 이 곧바로 부르는 아래 두 조회는 아직 **갱신 전 값**을 읽는다
   * (React 의 상태 갱신은 다음 렌더에 보인다). 실측으로 그래서 소유자가 에이전트를 처음
   * 고르면 PAT·메모리 패널은 그려지는데 조회가 한 번도 나가지 않아 영영 비어 있었다.
   */
  const canReadSecrets = (a: AgentView) => isAdmin || (myId !== undefined && a.ownerAccountId === myId);

  /**
   * 지금 고른 에이전트의 소유자인가(admin 은 아니다). **상태가 아니라 파생값**이다 —
   * 상태로 두면 `pick` 이 세팅한 값을 같은 `pick` 안의 조회가 못 본다(위 주석).
   */
  const isOwner = !isAdmin && selected !== null && myId !== undefined && selected.ownerAccountId === myId;

  const loadPats = (a: AgentView) => {
    if (!canReadSecrets(a)) return;
    setPats(null);
    void getController().listPats(a.id).then(setPats).catch(() => setPats('error'));
  };

  /** 지금 화면이 보는 에이전트 — 늦게 온 응답이 다른 에이전트의 목록을 덮지 않게. */
  const memAgentRef = useRef<string | null>(null);
  /**
   * `refresh` 는 같은 에이전트를 다시 읽을 때다(보관·지우기·고치기 뒤). 그때는 **이전 목록과 칩을
   * 둔 채로** 새 값이 오면 바꾼다 — 비우고 읽으면 누를 때마다 목록·칩이 깜빡이고, 눌러 둔 칩
   * 필터가 전체로 튀었다가 돌아온다(#1196 designer n1). 비우는 것은 에이전트를 바꿀 때뿐이다.
   */
  const loadMemories = (a: AgentView, refresh = false) => {
    if (!canReadSecrets(a)) return;
    // 다시 읽기는 **지금 보는 에이전트일 때만**이다. 옛 렌더의 `selected`(A)를 쥔 콜백이 B 로
    // 바꾼 뒤에 불러도 화면을 A 로 되돌리지 못하게(#1196 security n1) — 되돌리면 A 의 줄이 B 칸에
    // 그려지고, 그 줄의 보관·지우기가 B 의 같은 이름 slug 로 간다.
    if (refresh && memAgentRef.current !== a.id) return;
    memAgentRef.current = a.id;
    const current = () => memAgentRef.current === a.id;
    if (!refresh) { setMemories(null); setMemAudit(null); }
    void getController().agentMemory(a.id)
      .then((list) => { if (current()) setMemories(list); })
      .catch(() => { if (current()) setMemories('error'); });
    // 표면이 없거나 던지는 것도 "후보 없음"으로 접힌다 — 칩은 덤이고 목록을 막지 않는다.
    void Promise.resolve()
      .then(() => getController().agentMemoryAudit(a.id))
      .then((audit) => { if (current()) setMemAudit(audit); })
      .catch(() => { if (current() && !refresh) setMemAudit(null); });
  };

  /**
   * 목록을 그리기 **전에** 줄로 편다. 묶고 고르는 판정은 `lib/memoryList.ts` 한 벌이고
   * 여기서는 그 결과를 받기만 한다 — 화면이 제 손으로 묶으면 회귀선이 닿지 않는 자리가
   * 생긴다(그 파일 머리말).
   */
  const memoryAll = Array.isArray(memories) ? memories : null;
  /**
   * 사람 목록 API 는 보관된 것도 함께 준다. **숫자와 목록은 살아 있는 것만** — 서버 상한이
   * 보관을 빼고 세므로, 섞어 세면 `213 / 200` 처럼 있을 수 없는 숫자가 뜬다.
   */
  const memoryParts = memoryAll ? splitArchived(memoryAll) : null;
  const memorySplit = memoryParts ? splitCore(memoryParts.active) : null;
  const memoryArchived = memoryParts ? filterMemories(memoryParts.archived, memQuery) : [];
  const memoryArchivedSet = new Set(memoryParts?.archived.map((m) => m.slug) ?? []);
  const memoryChips = memAudit ? cleanupChips(memAudit, memoryArchivedSet) : [];
  const memoryArchivedLinks = memAudit ? archivedLinks(memAudit, memoryArchivedSet) : new Map<string, string[]>();
  /** 칩이 눌려 있으면 그 후보만. 칩이 사라졌으면(정리돼 0) 거르지 않는다. */
  const memoryChipSet = memoryChips.find((c) => c.key === memChip)?.slugs ?? null;
  /** 종류별 칸(결정 1). 칸 안에서 접두어로 묶는다(lib `memorySections`). */
  const memoryKindSections = memorySplit
    ? memorySections(
      memoryChipSet ? memorySplit.rest.filter((m) => memoryChipSet.has(m.slug)) : memorySplit.rest,
      { query: memQuery, sort: memSort },
    )
    : [];
  const memoryVisible = memoryKindSections.flatMap((sec) => sec.rows);
  const memoryActiveSet = new Set(memoryParts?.active.map((m) => m.slug) ?? []);
  /** 상세 칸의 기억. 보관·지우기로 사라졌으면 칸이 닫힌다(없는 것을 그리지 않는다). */
  const memorySelectedEntry = memSelected && memoryAll
    ? memoryAll.find((m) => m.slug === memSelected && m.slug !== 'core') ?? null
    : null;
  const memoryPickedActive = memoryParts
    ? memoryParts.active.filter((m) => memPicked.includes(m.slug)).map((m) => m.slug) : [];
  const memoryPickedArchived = memoryParts
    ? memoryParts.archived.filter((m) => memPicked.includes(m.slug)).map((m) => m.slug) : [];
  /**
   * 고른 것 중 지금 검색·칩에 안 걸려 **안 보이는** 수(#1196 designer n4). 필터가 바뀔 때 고르기를
   * 풀지 않는 이유: 칩을 옮겨 가며 후보를 모으는 것이 주 흐름이다 — 풀면 모은 것이 사라진다.
   * 대신 막대에 그 수를 말해 보이지 않는 것이 함께 보관되는 것을 모르고 누르지 않게 한다.
   */
  const memoryShown = new Set<string>([
    ...memoryVisible.flatMap((r) => (r.kind === 'item' ? [r.item.slug] : r.group.items.map((m) => m.slug))),
    ...memoryArchived.map((m) => m.slug),
  ]);
  const memoryPickedHidden = memPicked.filter((s) => !memoryShown.has(s)).length;
  /** 이만큼 보관하면 300 상한에서 조용히 밀려나는 수(security n2) — 누르기 전에 말한다. */
  const memoryOverflow = memoryParts ? archiveOverflow(memoryParts.archived.length, memoryPickedActive.length) : 0;
  /** 「정리 맡기기」 범위별 기억(PR 5). 지금 화면이 아는 audit·고른 것에서 센다. */
  const memoryCleanupSlugs = cleanupScopeSlugs(memoryChips, memoryPickedActive);
  const memoryCleanupBody = memCleanup && selected
    ? cleanupRequestBody(
      memCleanup.filter((sc) => memoryCleanupSlugs[sc].length > 0).map((sc) => ({
        scope: sc, label: t(`agents.memory.cleanupScope.${sc}`), slugs: memoryCleanupSlugs[sc],
      })),
      {
        intro: t('agents.memory.cleanupIntro'),
        more: (n) => t('agents.memory.cleanupMore', { n }),
        outro: t('agents.memory.cleanupOutro'),
      },
    )
    : '';
  /**
   * 한도가 차면 **새 기억이 조용히 거절된다**(`services/memory.ts` 의 `too_many`). 그때
   * 사람이 할 수 있는 일은 지우는 것뿐인데 앞판 화면에는 몇 개인지조차 없었다. 9할에서
   * 색을 바꾼다 — 차고 나서 알면 늦다.
   */
  const memoryNearLimit = memoryParts !== null
    && memoryParts.active.length >= Math.floor(MAX_MEMORY_ITEMS_PER_ACCOUNT * 0.9);
  /** 검색 중에는 묶음을 연 채로 둔다 — 걸린 것을 접어 두면 찾은 보람이 없다. */
  const memorySearching = memQuery.trim() !== '';

  const toggleIn = (list: string[], key: string): string[] =>
    (list.includes(key) ? list.filter((k) => k !== key) : [...list, key]);

  /**
   * 「정리 맡기기」 보내기(PR 5, 결정 3). 보내는 대상은 **누른 순간의 에이전트**다 — 그 뒤 다른 에이전트로
   * 바꿔도 글은 원래 대상에게 가고, 결과 문구만 지금 칸이 그 에이전트일 때 적는다(security: 늦은 응답).
   */
  /**
   * 이 에이전트가 지금 DM 으로 턴을 띄울 수 있나(#1211 designer nit 5). 서버는 사람이 DM 에 쓴 글마다
   * 상대에게 'dm' inbox 를 **호출 게이트 없이** 만들고(`services/messages.ts` DM 절), 러너는 inbox 이유를
   * 가리지 않고 턴을 띄운다 — 호출 범위 설정과 무관하다. 턴이 안 뜨는 것은 꺼졌거나·지워졌거나·
   * 오퍼레이터에 배정되지 않은 에이전트뿐이다. 그때는 보내도 답이 없으니 막고 이유를 말한다.
   */
  const memoryCleanupBlocked = !!selected && (selected.disabled || selected.deleted || !selected.assignment);
  const memoryCleanupSend = () => {
    if (!selected || !memCleanup || !memoryCleanupBody || memoryCleanupBlocked) return;
    const agent = selected;
    const body = memoryCleanupBody;
    setMemCleanupBusy(true);
    setMemCleanupError(null);
    void getController().sendDm(agent.id, body)
      .then((dmId) => {
        if (memAgentRef.current !== agent.id) return;
        setMemCleanup(null);
        setMemCleanupSent({ agentId: agent.id, at: Date.now(), dmId });
        setMemNotice({ tone: 'ok', text: t('agents.memory.cleanupSent', { handle: agent.handle }), dmId });
      })
      // 실패는 시트 안 [보내기] 옆에 — 화면 위쪽 오류 줄은 시트에서 멀다(nit 3).
      .catch(() => { if (memAgentRef.current === agent.id) setMemCleanupError(t('agents.memory.cleanupFailed')); })
      .finally(() => setMemCleanupBusy(false));
  };

  /**
   * 보관·되살리기(#1186). 결과는 slug 마다 온다 — **안 된 것은 고른 채로 둔다**(되살리기가 200 에
   * 막힌 것을 사람이 자리를 비운 뒤 다시 누를 수 있게). 된 것만 고르기에서 뺀다.
   */
  const memoryBatch = (op: 'archive' | 'unarchive', slugs: string[]) => {
    if (!selected || slugs.length === 0) return;
    const agent = selected;
    setMemBusy(true);
    setMemNotice(null);
    const call = op === 'archive'
      ? getController().archiveAgentMemories(agent.id, slugs)
      : getController().unarchiveAgentMemories(agent.id, slugs);
    void call
      .then((results: { slug: string; result: MemoryBatchResult }[]) => {
        // 그 사이 다른 에이전트로 바꿨으면 결과를 지금 칸에 적지 않는다(security n1).
        if (memAgentRef.current !== agent.id) return;
        const done = results.filter((r) => r.result === 'ok').map((r) => r.slug);
        const tooMany = results.filter((r) => r.result === 'too_many').length;
        const skipped = results.length - done.length - tooMany;
        setMemPicked((prev) => prev.filter((s) => !done.includes(s)));
        const parts: string[] = [];
        if (done.length) {
          parts.push(t(op === 'archive' ? 'agents.memory.archivedDone' : 'agents.memory.unarchivedDone', { n: done.length }));
        }
        if (tooMany) parts.push(t('agents.memory.unarchiveTooMany', { n: tooMany, max: MAX_MEMORY_ITEMS_PER_ACCOUNT }));
        if (skipped) parts.push(t('agents.memory.batchSkipped', { n: skipped }));
        setMemNotice({ tone: tooMany || skipped ? 'warn' : 'ok', text: parts.join(' · ') });
        loadMemories(agent, true);
      })
      .catch(() => { if (memAgentRef.current === agent.id) setError(t('agents.memory.batchFailed')); })
      .finally(() => setMemBusy(false));
  };

  /**
   * 지우기의 확인 한 쌍. **`core` 카드와 목록 줄이 같은 것을 쓴다** — 두 벌로 두면
   * 한쪽만 고치는 날이 온다. 되돌릴 수 없으니 한 번 더 묻는 규칙은 `MessageItem` 과 같다.
   */
  const memoryDelete = (slug: string, agentId: string) => (
    confirmingSlug === slug ? (
      <span className="flex flex-none gap-1">
        <button
          className="rounded-row border border-danger-border bg-danger-surface px-1.5 text-meta text-danger"
          onClick={() => {
            setConfirmingSlug(null);
            void getController().deleteAgentMemory(agentId, slug)
              .then(() => { if (selected) loadMemories(selected, true); })
              .catch(() => setError(t('agents.memory.deleteFailed')));
          }}
        >
          {t('agents.memory.deleteConfirm')}
        </button>
        <button
          className="rounded-row border border-border px-1.5 text-meta text-fg-muted"
          onClick={() => setConfirmingSlug(null)}
        >
          {t('agents.memory.keep')}
        </button>
      </span>
    ) : (
      <button
        className="flex-none rounded-row border border-border px-1.5 text-meta text-fg-muted"
        aria-label={t('agents.memory.deleteAction', { slug })}
        onClick={() => setConfirmingSlug(slug)}
      >
        {t('agents.memory.deleteStart')}
      </button>
    )
  );

  /**
   * 기억 한 줄. **접힌 것이 기본**이고 누르면 그 자리에서 펼친다.
   *
   * 묶음 안과 밖을 **같은 함수**가 그린다 — 두 벌로 두면 묶음 안의 줄만 낡는 날이 온다.
   * 지우기를 펼친 뒤에만 보이게 두지 않은 이유: 한도에 닿았을 때 사람이 하는 일이 바로
   * 훑으며 지우는 것이고, 그때마다 펼치게 만들면 접은 값이 도로 사라진다.
   */
  const memoryRow = (m: MemoryEntry, inGroup: boolean, inArchive = false) => {
    const open = memSelected === m.slug;
    const reasons = chipsFor(m.slug, memoryChips);
    // 두 칸이면 왼쪽 칸이 ~30rem 이라 꼬리표는 하나만 — 반쯤 잘린 표는 없는 것보다 나쁘다. 나머지는 옆 상세의
    // 「왜 후보인가」에 문장으로 다 나온다(#1209 designer).
    const maxReasons = memWide ? 1 : MAX_ROW_REASONS;
    const pointsToArchived = memoryArchivedLinks.get(m.slug) ?? [];
    const usage = usageOf(m);
    const archiveKey = `archive:${m.slug}`;
    return (
      <div
        key={m.slug}
        data-testid={`memory-row-${m.slug}`}
        className="border-t border-border first:border-t-0"
      >
        {/* 고른 줄은 배경으로 말한다 — 표시 글자를 넣으면 slug 가 밀린다(#1209 designer nit 1). */}
        <div className={`flex items-baseline gap-2 px-2 py-1 ${inGroup ? 'pl-6' : ''} ${open ? 'bg-surface-hover' : ''}`}>
          <input
            type="checkbox"
            className="flex-none self-center"
            checked={memPicked.includes(m.slug)}
            aria-label={t('agents.memory.pick', { slug: m.slug })}
            onChange={() => setMemPicked((prev) => toggleIn(prev, m.slug))}
          />
          <button
            className="flex min-w-0 flex-1 items-baseline gap-2 text-left"
            aria-expanded={open}
            aria-current={open ? 'true' : undefined}
            aria-label={t(open ? 'agents.memory.collapse' : 'agents.memory.expand', { slug: m.slug })}
            onClick={() => setMemSelected((prev) => (prev === m.slug ? null : m.slug))}
          >
            <span className="flex min-w-0 flex-1 flex-col">
            {/* 꼬리표가 많아 넘치면 이 줄 안에서 잘린다 — 옆 버튼 위로 겹쳐 그리지 않게. */}
            <span className="flex min-w-0 items-baseline gap-2 overflow-hidden">
            {/* 두 칸일 때 왼쪽 칸이 좁아도 이름이 0 으로 접히지 않게 최소 폭을 둔다(꼬리표가 먼저 줄어든다). */}
            <span className="min-w-[8rem] shrink truncate text-meta font-medium">{m.slug}</span>
            {/* 종류(M5): 주제가 아닌 것만 표를 단다 — 대부분인 주제에까지 달면 표가 소음이 된다. */}
            {m.kind && m.kind !== 'topic' && (
              <span data-testid="memory-kind" className="flex-none rounded-sm bg-surface-hover px-1 text-meta text-fg-subtle">
                {kindLabel(t, m.kind)}
              </span>
            )}
            {/* 보관함 안에서는 칸 이름이 이미 말한다 — 같은 말을 줄마다 되풀이하지 않는다. */}
            {m.archivedAt && !inArchive && (
              <span data-testid="memory-archived-badge" className="flex-none rounded-sm bg-surface-hover px-1 text-meta text-fg-subtle">
                {t('agents.memory.archivedTag')}
              </span>
            )}
            {/* 쓰기 검사(서버 080)에 걸린 판 — 사람이 확인할 때까지 에이전트 프롬프트에 안 실린다. */}
            {m.flaggedAt && (
              <span data-testid="memory-flag-badge" className="flex-none rounded-sm bg-warning-surface px-1 text-meta text-warning">
                {t('agents.memory.flaggedTag')}
              </span>
            )}
            {/* 요약(에이전트가 쓴 한 줄)이 있으면 그것을, 없으면 첫 줄을 제목처럼 쓴다. 넘치면 잘린다. */}
            {/* 왜 정리 후보인가 — 칩과 같은 말. 칩을 누르지 않아도 줄에서 보인다. */}
            {/* 좁은 창에서 요약을 밀어내지 않게 둘까지만, 나머지는 「+n」(#1196 designer n3). */}
            {reasons.slice(0, maxReasons).map((r) => (
              <span key={r} data-testid={`memory-reason-${r}`} className="flex-none rounded-sm bg-warning-surface px-1 text-meta text-warning">
                {t(`agents.memory.chip.${r}`)}
              </span>
            ))}
            {reasons.length > maxReasons && (
              <span
                data-testid="memory-reason-more"
                title={reasons.slice(maxReasons).map((r) => t(`agents.memory.chip.${r}`)).join(', ')}
                className="flex-none rounded-sm bg-warning-surface px-1 text-meta text-warning"
              >
                {`+${reasons.length - maxReasons}`}
              </span>
            )}
            </span>
            {/* 두 줄 요약 — 한 줄에서 잘리면 무슨 기억인지 펼쳐야만 알았다. */}
            <span data-testid="memory-summary" className="line-clamp-2 min-w-0 pl-4 text-meta text-fg-subtle">{m.description || memorySummary(m.value)}</span>
            </span>
          </button>
          {/* 보관된 기억을 가리키는 [[링크]] 는 깨짐(빨강)이 아니다 — 되살릴지 정할 일이다. */}
          {pointsToArchived.length > 0 && (
            <button
              data-testid="memory-points-archived"
              className="flex-none rounded-row border border-border px-1.5 text-meta text-fg-muted"
              title={`${t('agents.memory.pointsToArchived', { n: pointsToArchived.length })}: ${pointsToArchived.join(', ')}`}
              aria-label={t('agents.memory.pointsToArchived', { n: pointsToArchived.length })}
              disabled={memBusy}
              onClick={() => memoryBatch('unarchive', pointsToArchived)}
            >
              {/* 줄에는 짧게 — 긴 문구가 이름 자리를 먹는다. 전체 문구는 툴팁·aria 에. */}
              {t('agents.memory.pointsToArchivedShort', { n: pointsToArchived.length })}
            </button>
          )}
          {/* 0 은 그리지 않는다 — 모든 줄에 「쓰임 0」이 서면 쓰인 줄이 묻힌다(#1196 n5 → #1209 nit 3). */}
          {usage > 0 && (
            <span data-testid="memory-usage" className="flex-none text-meta text-fg-subtle">
              {t('agents.memory.usage', { n: usage })}
            </span>
          )}
          <span
            className="flex-none text-meta text-fg-subtle"
            title={new Date(m.updatedAt).toLocaleString(locale)}
          >
            {agoLabel(new Date(m.updatedAt).getTime(), Date.now(), locale, t)}
          </span>
          {/*
            줄의 기본 버튼은 **보관**이다(결정 2) — 되살릴 수 있다. 완전히 지우기는 펼친 안쪽에만.
            보관함이 300 을 넘기게 되면 한 번 더 묻는다(security n2: 넘치면 오래된 것이 조용히 밀린다).
          */}
          {inArchive ? (
            <button
              className="flex-none rounded-row border border-border bg-surface px-1.5 text-meta text-fg-muted"
              aria-label={t('agents.memory.unarchiveSlug', { slug: m.slug })}
              disabled={memBusy}
              onClick={() => memoryBatch('unarchive', [m.slug])}
            >
              {t('agents.memory.unarchiveAction')}
            </button>
          ) : confirmingSlug === archiveKey ? (
            <span className="flex flex-none gap-1">
              <button
                className="rounded-row border border-warning-border bg-warning-surface px-1.5 text-meta text-warning"
                onClick={() => { setConfirmingSlug(null); memoryBatch('archive', [m.slug]); }}
              >
                {t('agents.memory.archiveOverflowConfirm')}
              </button>
              <button className="rounded-row border border-border px-1.5 text-meta text-fg-muted" onClick={() => setConfirmingSlug(null)}>
                {t('agents.memory.keep')}
              </button>
              {/* 왜 한 번 더 묻는지를 툴팁에만 두지 않는다(#1196 designer n2). */}
              <span data-testid="memory-row-overflow" className="text-meta text-warning">
                {t('agents.memory.archiveOverflowShort', { n: 1 })}
              </span>
            </span>
          ) : (
            <button
              className="flex-none rounded-row border border-border bg-surface px-1.5 text-meta text-fg-muted"
              aria-label={t('agents.memory.archiveSlug', { slug: m.slug })}
              disabled={memBusy}
              onClick={() => (memoryParts && archiveOverflow(memoryParts.archived.length, 1) > 0
                ? setConfirmingSlug(archiveKey)
                : memoryBatch('archive', [m.slug]))}
            >
              {t('agents.memory.archiveAction')}
            </button>
          )}
        </div>
        {/* 좁으면 상세는 고른 줄 바로 아래(#1209 designer B2) — 목록 위에 열리면 화면 밖이라 안 보인다. */}
        {open && !memWide && memorySelectedEntry && (
          <div className="px-2 pb-2">{memoryDetailPane(memorySelectedEntry, selected!.id)}</div>
        )}
      </div>
    );
  };

  /**
   * 상세 칸(PR 4). 본문은 읽는 모양으로(`MemoryBody`), `[[링크]]` 는 그 기억을 이 칸에 연다.
   * 「왜 후보인가」는 칩이 이름만 말하던 것의 근거다. 완전히 지우기는 여기에만 있다(결정 2).
   * `key` 에 에이전트를 넣는다 — 같은 이름의 기억이 다른 에이전트에도 있을 때 앞 칸의 편집·판
   * 상태가 넘어오지 않게(security: 두 칸 사이 상태 누수).
   */
  const memoryDetailPane = (m: MemoryEntry, agentId: string) => {
    const why = memAudit ? candidateReasons(m.slug, memAudit, memoryArchivedSet) : [];
    const openLink = (target: string) => {
      const r = resolveWikiLink(target, memoryActiveSet, memoryArchivedSet);
      if (!r.slug) return;
      // 좁은 창에서 상세는 그 줄 안에 그려진다 — 줄이 접힌 칸(보관함·접두어 묶음) 안이면 칸부터 연다(#1209 security 메모).
      const entry = memoryAll?.find((e) => e.slug === r.slug);
      const prefix = memoryGroupKey(r.slug);
      const keys = [
        ...(r.state === 'archived' ? [ARCHIVED_GROUP] : []),
        ...(r.state === 'active' && prefix ? [`${entry?.kind ?? 'topic'}:${prefix}`] : []),
      ];
      setOpenGroups((prev) => [...prev, ...keys.filter((k) => !prev.includes(k))]);
      setMemSelected(r.slug);
    };
    const ago = (iso: string) => agoLabel(new Date(iso).getTime(), Date.now(), locale, t);
    return (
      <div
        key={`${agentId}:${m.slug}`}
        data-testid="memory-detail-pane"
        className="space-y-2 rounded-row border border-border bg-surface p-2"
        ref={(el) => {
          const k = `${agentId}:${m.slug}`;
          if (!el || memPaneScrolled.current === k) return;
          memPaneScrolled.current = k;
          el.scrollIntoView?.({ block: 'nearest' });
        }}
      >
        <div className="flex items-baseline gap-2">
          <span className="min-w-0 flex-1 break-all text-meta font-medium">{m.slug}</span>
          <span className="flex-none rounded-sm bg-surface-hover px-1 text-meta text-fg-subtle">{kindLabel(t, m.kind ?? 'topic')}</span>
          {m.archivedAt && (
            <span className="flex-none rounded-sm bg-surface-hover px-1 text-meta text-fg-subtle">{t('agents.memory.archivedTag')}</span>
          )}
          <button
            className="flex-none text-meta text-fg-muted"
            aria-label={t('agents.memory.closeDetail')}
            onClick={() => setMemSelected(null)}
          >
            ✕
          </button>
        </div>
        {why.length > 0 && (
          <ul data-testid="memory-why" className="space-y-0.5 rounded-row bg-warning-surface p-1.5 text-meta text-warning">
            {why.map((w) => (
              <li key={w.key} data-testid={`memory-why-${w.key}`}>
                {w.key === 'flagged' ? t('agents.memory.why.flagged', { reason: w.reason ?? '' })
                  : w.key === 'stale' ? t('agents.memory.why.stale', { ago: ago(w.lastUsedAt) })
                    : w.key === 'pairs' ? (
                      <>
                        {t('agents.memory.why.pairs')}{' '}
                        {w.with.map((p, i) => (
                          <Fragment key={p}>
                            {i > 0 && ', '}
                            {/* 목록 줄이 없는 상대(core·이미 사라진 것)는 눌러도 열 곳이 없다 — 글자로 둔다(nit 4). */}
                            {p !== 'core' && memoryAll?.some((e) => e.slug === p)
                              ? <button className="underline decoration-dotted" onClick={() => setMemSelected(p)}>{p}</button>
                              : <span>{p}</span>}
                          </Fragment>
                        ))}
                      </>
                    )
                      : w.key === 'brokenLinks' ? t('agents.memory.why.brokenLinks', { targets: w.targets.join(', ') })
                        : t(`agents.memory.why.${w.key}`)}
              </li>
            ))}
          </ul>
        )}
        <MemoryDetail
          agentId={agentId}
          entry={m}
          onChanged={() => { if (selected) loadMemories(selected, true); }}
          body={(
            <MemoryBody
              value={m.value}
              linkState={(target) => resolveWikiLink(target, memoryActiveSet, memoryArchivedSet).state}
              onOpenLink={openLink}
            />
          )}
        />
        <div className="flex justify-end gap-1 px-2">
          {m.archivedAt && (
            <button
              className="rounded-row border border-border px-1.5 text-meta text-fg-muted"
              disabled={memBusy}
              onClick={() => memoryBatch('unarchive', [m.slug])}
            >
              {t('agents.memory.unarchiveAction')}
            </button>
          )}
          {memoryDelete(m.slug, agentId)}
        </div>
      </div>
    );
  };

  /**
   * 고친 것이 있는가. **서버가 준 값과 지금 초안을 견준다** — 별도 플래그를 두면 어느
   * 시점에 내려야 하는지가 저장·재조회·전환 세 곳에 흩어지고, 그중 하나를 잊는다.
   */
  const dirty = selected !== null && draft !== null
    && JSON.stringify(draft) !== JSON.stringify(draftOf(selected));

  /**
   * 저장 바(A3, `pendingEdits.tsx`). 이 화면 자신의 초안(이름·지시문·실행 설정)은 바뀐 칸 수로
   * 세고, 따로 저장하는 칸(폴더·모델 목록)은 등록한 수를 더한다. 합이 0 이면 바는 안 선다.
   */
  const pendingHandlers = useRef(new Map<string, PendingHandlers>());
  const [pendingCounts, setPendingCounts] = useState<Record<string, number>>({});
  const registerPending = useCallback<RegisterPending>((key, count, handlers) => {
    if (handlers) pendingHandlers.current.set(key, handlers);
    else pendingHandlers.current.delete(key);
    setPendingCounts((prev) => ((prev[key] ?? 0) === count ? prev : { ...prev, [key]: count }));
  }, []);
  // [하네스 기본값 쓰기]는 초안 칸이 아니라 `customized` 를 내린다 — 그것도 저장할 변경 하나다.
  const draftTabs: AgentDetailTab[] = selected !== null && draft !== null
    ? [
      ...(Object.keys(draft) as (keyof Draft)[])
        .filter((k) => draft[k] !== draftOf(selected)[k])
        .map((k) => DRAFT_FIELD_TAB[k]),
      ...(customized !== (selected.model !== null || selected.effort !== null) ? ['run' as const] : []),
    ]
    : [];
  const draftChanges = draftTabs.length;
  const pendingTotal = draftChanges + Object.values(pendingCounts).reduce((a, b) => a + b, 0);
  /** 바뀐 것이 있는 탭 — 탭 이름 옆에 점을 찍는다(designer n1). */
  const pendingTabs = new Set<AgentDetailTab>([
    ...draftTabs,
    ...Object.entries(pendingCounts).filter(([, n]) => n > 0).map(([k]) => PENDING_KEY_TAB[k] ?? 'overview'),
  ]);
  /** 마지막 [저장]에서 저장하지 못한 것의 수와 그 칸이 있는 탭. 다시 저장하거나 되돌리면 지운다. */
  const [saveFailed, setSaveFailed] = useState<{ n: number; tab: AgentDetailTab } | null>(null);
  /** 저장 안 한 것이 있는데 상세를 떠나려 할 때 — 떠날 길을 들고 묻는다. */
  const [leaving, setLeaving] = useState<{ go: () => void } | null>(null);
  const guardLeave = (go: () => void) => {
    if (selected !== null && pendingTotal > 0) setLeaving({ go });
    else go();
  };
  // 설정 목차·← 뒤로로 화면째 떠날 때도 같은 것을 묻는다 — 저장 안 한 것이 있는 동안만 건다.
  const hasPending = selected !== null && pendingTotal > 0;
  useEffect(() => (hasPending ? setLeaveGuard((go) => setLeaving({ go })) : undefined), [hasPending]);

  /**
   * 사진을 걸거나(파일) 지운다(null). 단계·확인·진행률은 `useAvatarEdit` 이 센다 —
   * `ProfileSettings` 와 같은 것을 두 벌 세면 한쪽만 고치는 날이 온다.
   *
   * 오류를 `setError`(이 화면 위쪽의 공용 오류 줄)로 올리지 않는다: 사진의 실패는 사진
   * 옆에 서야 하고, 저장 실패와 같은 자리에 겹치면 어느 조작이 실패했는지 알 수 없다.
   */
  const selectedId = selected?.id ?? null;
  const applyAvatar = useCallback(
    async (save: AvatarEditInput | null, onProgress?: (f: number) => void): Promise<void> => {
      if (!selectedId) return;
      // 맞추기를 켠 훅이라 파일이 그대로 올 일은 없다. 오면 null(=지우기)로 바꾸지 말고 멈춘다.
      if (save instanceof File) throw new Error('avatar crop required');
      const avatarAttachmentId = await getController().setAgentAvatar(selectedId, save, onProgress);
      // 이 화면은 고른 에이전트(`selected`)와 목록(`agents`)을 **자기 상태로** 들고 있다 — 스토어의 계정 표만
      // 고치면 사이드바·메시지는 바뀌는데 바로 여기 설정 화면과 그리드의 사진은 옛 첨부 id 에 머물러, 다른 화면에
      // 다녀와야(목록을 다시 받아야) 바뀌었다(소유자 신고 10-14). 그래서 서버가 받은 id 로 두 상태도 함께 고친다.
      const patch = (a: AgentView) => (a.id === selectedId ? { ...a, avatarAttachmentId } : a);
      setSelected((prev) => (prev ? patch(prev) : prev));
      setAgents((prev) => prev.map(patch));
    },
    [selectedId],
  );
  const avatarEdit = useAvatarEdit(applyAvatar, { accountId: selectedId, avatarAttachmentId: selected?.avatarAttachmentId });

  const pick = (a: AgentView, tab: AgentDetailTab = 'overview') => {
    setSelected(a);
    setDetailTab(tab);
    setCreatedAgentId(null);
    setToolAllowBandFor(null);
    setView('detail');
    setDraft(draftOf(a));
    setCustomized(a.model !== null || a.effort !== null);
    setPats(null);
    setRevoking(null);
    setConfirmingRevokeAll(false);
    setError(null);
    setConfirmingSlug(null);
    setConfirmingDisable(false);
    // 앞 에이전트에서 펼쳐 둔 줄·검색어가 남으면 다음 에이전트의 목록이 남의 상태로 열린다.
    setOpenSlugs([]);
    setMemSelected(null);
    setMemCleanup(null);
    setMemCleanupError(null);
    setOpenGroups([]);
    setMemQuery('');
    setMemSort('recent');
    setMemChip(null);
    setMemPicked([]);
    setMemNotice(null);
    loadPats(a);
    loadMemories(a);
    setOperators(null);
    // 프로미스 안에서 부른다 — 표면이 없거나 던지는 것도 "못 읽었다"로 접힌다(`loadPats` 와 달리
    // 이 절은 상세를 열 때마다 뜨므로, 여기서 동기로 던지면 상세 자체가 안 열린다).
    void Promise.resolve().then(() => getController().operators()).then(setOperators).catch(() => setOperators('error'));
  };

  const startNew = () => {
    setSelected(null);
    // 앞 초안에서 껐다면 그것이 다음 초안의 기본이 될 이유가 없다 — 기본은 늘 '이 기기'다.
    setRunHere(true);
    // 앞서 만든 에이전트의 id 를 남기면 새 초안의 풀 선택이 **그 에이전트**에 쓰인다.
    setCreatedAgentId(null);
    setView('detail');
    // 기본값을 모르면 초안도 만들지 않는다 — 지어낸 값으로 채우면 그것이 운영자가 정한
    // 기본값인지 구분할 수 없다.
    const current = defaultsRef.current;
    const known = current !== null && current !== 'error' ? current : null;
    setDraft(known ? emptyDraft(known) : null);
    setCustomized(known !== null && (known.model !== null || known.effort !== null));
    setPats(null);
    setRevoking(null);
    setConfirmingRevokeAll(false);
    setError(null);
    setConfirmingDisable(false);
  };

  /** 'harness 기본값 사용'이면 명시적 null 로 비운다 — 필드를 안 보내면 서버가 기존 값을 유지한다. */
  /**
   * 저장 본문. **admin 전용 필드(`mentionPermission`·`ownerAccountId`)는 admin 일 때만
   * 싣는다**(#253·#299).
   *
   * 서버는 키의 **존재**로 판정한다 — 값이 바뀌지 않았어도 키가 있으면 403 이고 아무것도
   * 저장되지 않는다(`accountRoutes.ts` 의 `ADMIN_ONLY_FIELDS` 주석: 부분 적용 금지).
   * 그래서 이 두 키를 늘 싣던 동안 소유자의 저장 버튼은 **무엇을 고치든 반드시 실패**했다 —
   * 화면은 그저 "저장하지 못했다" 만 띄웠다. 실측으로 나온 결함이다.
   */
  const configPatch = (d: Draft): Partial<AgentConfig> => ({
    instructions: d.instructions,
    harness: d.harness,
    model: customized && d.model ? d.model : null,
    effort: customized && d.effort ? d.effort : null,
    workingDir: d.workingDir || null,
    ...(isAdmin ? { mentionPermission: d.mentionPermission, ownerAccountId: d.ownerAccountId } : {}),
  });

  /** 만들 때와 바꿀 때가 같은 규칙이다 — 서버의 `^[a-z0-9_-]{2,32}$` 와 같은 문법. */
  const validHandle = (h: string) => /^[a-z0-9_-]{2,32}$/.test(h);

  /** 고른 에이전트의 초안을 저장한다. 실패는 화면 위쪽 오류 줄이 말하고 `false` 를 돌려준다(저장 바가 센다). */
  const saveSelected = async (): Promise<boolean> => {
    setError(null);
    if (!draft || !selected) return false;
    if (!validHandle(draft.handle)) {
      setError(t('agents.create.invalidName'));
      return false;
    }
    const receive = draft.sharedInstructions !== draftOf(selected).sharedInstructions ? draft.sharedInstructions : null;
    const ownerChanged = draft.ownerAccountId !== selected.ownerAccountId;
    // 받기는 주인이 읽고 켜는 것이라, 주인이 바뀌는 저장에 함께 실을 수 없다(서버도 거절한다).
    if (receive !== null && ownerChanged) {
      setError(t('agents.shared.ownerToo'));
      return false;
    }
    setBusy(true);
    try {
      const { ownerAccountId, ...config } = configPatch(draft);
      const updated = await getController().updateAgent(selected.id, {
        // 바뀐 때만 싣는다. 늘 실으면 이름 말고 다른 것을 고치러 온 저장이 전부
        // 이름 변경 감사·WS 이벤트를 끌고 다닌다.
        ...(draft.handle !== selected.handle ? { handle: draft.handle } : {}),
        ...config,
        ...(receive !== null && shared
          ? { sharedInstructions: receive, sharedInstructionsRevision: shared.view.current.revision }
          : ownerAccountId === undefined ? {} : { ownerAccountId }),
      });
      setSelected(updated);
      // 주인이 바뀌면 서버가 받기를 「아직 안 정함」으로 되돌린다 — 초안이 옛 값을 들고 「바뀐 것 1개」로 남지 않게 한다.
      setDraft((d) => (d ? { ...d, sharedInstructions: updated.sharedInstructions ?? null } : d));
      if (receive !== null || ownerChanged) reloadShared();
      reload();
      return true;
    } catch (e) {
      // 읽은 판이 아닌 새 글이 실릴 뻔했다 — 초안은 두고 새 글을 보인다.
      const newer = receive !== null ? conflictOf(e)?.current : undefined;
      if (newer) {
        adoptShared(newer);
        setError(t('agents.shared.newer', { n: newer.revision }));
        return false;
      }
      // 이름 충돌은 **고칠 수 있는 실패**다. "저장하지 못했다"로 뭉뚱그리면 사람은
      // 무엇을 고쳐야 할지 모른 채 같은 이름으로 다시 누른다.
      setError(e instanceof ApiError && e.code === 'handle_taken'
        ? t('agents.detail.handleTaken')
        : t('agents.detail.saveFailed'));
      return false;
    } finally { setBusy(false); }
  };

  const submit = async () => {
    setError(null);
    if (!draft) return;
    if (selected) {
      await saveSelected();
      return;
    }
    if (!validHandle(draft.handle)) {
      setError(t('agents.create.invalidName'));
      return;
    }
    const attachTo = runHere && typeof localOperator === 'object' && localOperator !== null ? localOperator : null;
    // API 키 연결(n19): [API key] 를 골랐으면 주소·내 비밀이 다 차야 만든다. API 키만 되는 하네스(omp)는 늘 이 길이다.
    const wantsLane = attachTo !== null && LANE_HARNESSES.includes(draft.harness)
      && (createLane.mode === 'apiKey' || LANE_ONLY_HARNESSES.includes(draft.harness));
    const laneSel = wantsLane ? createLaneSelection({ ...createLane, mode: 'apiKey' }, myLaneSecrets) : null;
    if (wantsLane && !laneSel) {
      setError(t('agents.lane.createIncomplete'));
      return;
    }
    setCreateLaneFailure(null);
    setBusy(true);
    try {
      const opts = {
        // 고른 풀을 **여기서** 넘긴다 — 러너가 뜨기 전에 쓰여야 첫 러너가 그 풀로 돈다
        // (`controller.createAgent` 의 근거). `''` 은 배정 없음이라 넘길 것이 없다.
        ...(agentPool.chain.length ? { claudePools: agentPool.chain } : {}),
        // 이 기기에서 돌린다 — 로컬 설정에 넣고 배정까지 쓴다. 이것이 없으면 만든
        // 에이전트는 계정만 있고 아무도 안 띄우는, 멈춘 상태로 선다.
        ...(attachTo ? { localOperator: { ...attachTo, ...(draft.workingDir ? { workingDir: draft.workingDir } : {}) } } : {}),
        // 만들기·설정 저장·띄우기·비밀 주기를 한 번에(`controller.createWithLane`, security G1~G5).
        ...(laneSel ? { providerLane: laneSel } : {}),
      };
      const { agent, poolError, attachError, lane } = await getController().createAgent(
        { handle: draft.handle, displayName: draft.handle, ...configPatch(draft) },
        // 넘길 것이 없으면 인자 자체를 넘기지 않는다 — 빈 객체는 "아무것도 고르지 않았다"와
        // 같은 뜻이지만, 부르는 쪽이 그것을 구분해 읽을 이유를 만들지 않는다.
        Object.keys(opts).length ? opts : undefined,
      );
      setCreatedAgentId(agent.id);
      setCreatedToast(agent.handle ?? draft.handle);
      // **목록으로 간다**(소유자 지시, 스레드 fe5505ea). 다시 읽기가 오기 전에도 카드가 서도록
      // 응답의 정의를 먼저 끼운다 — 그래야 강조·스크롤이 빈 자리를 가리키지 않는다.
      setAgents((prev) => (prev.some((a) => a.id === agent.id) ? prev : [...prev, agent]));
      setGroup('agents');
      // 그 에이전트 상세를 열고 「명령 허용」 안내 띠를 한 번 띄운다(명령 허용 줄 시안 v1 결정 7, 소유자 승인 2026-10-30 —
      // 위 「목록으로 간다」를 이 경우에 한해 바꾼다). 미리 허용할 명령은 채널이 정해진 뒤라야 줄 수 있어 만들기 폼 안에는 칸이 없다.
      pick(agent);
      setCreatedAgentId(agent.id);
      setToolAllowBandFor(agent.id);
      // 배정 실패는 **생성 실패가 아니다.** 에이전트는 이미 만들어졌다.
      // 둘 다 실패하면 앞의 것만 보인다 — 한 줄에 둘을 이어 붙이면 사람이 무엇을 고쳐야
      // 하는지가 흐려진다. 나머지는 상세 화면의 같은 절이 다시 말한다.
      if (poolError) setError(t('agents.create.poolFailed', { reason: poolError }));
      else if (attachError) setError(t('agents.create.attachFailed', { reason: attachError }));
      if (lane && laneSel && createLaneFailed(lane)) {
        setCreateLaneFailure({ agentId: agent.id, handle: agent.handle ?? draft.handle, secretName: laneSel.config.secretName, result: lane });
      }
      setCreateLane({ mode: 'pool', url: '', secretId: '' });
      reload();
    } catch (e) {
      // 이름 겹침은 **고칠 수 있는 실패**다(상세 화면의 `agents.detail.handleTaken` 과 같은 규율) —
      // 무엇을 고칠지(이름)를 바로 말한다. 서버 원문은 싣지 않는다.
      setError(e instanceof ApiError && e.code === 'handle_taken'
        ? t('agents.create.handleTaken', { handle: draft.handle })
        : t('agents.create.failed'));
    } finally { setBusy(false); }
  };

  /** 저장 바의 [저장] — 바뀐 칸을 차례로 저장한다. 실패한 칸은 제 자리에 이유를 그리고 바는 남는다. */
  const saveAll = async (): Promise<boolean> => {
    setSaveFailed(null);
    let failed = 0;
    const failedTabs: AgentDetailTab[] = [];
    if (draftChanges > 0 && !(await saveSelected())) { failed += draftChanges; failedTabs.push(...draftTabs); }
    for (const [key, h] of [...pendingHandlers.current.entries()]) {
      if (!(await h.save())) { failed += pendingCounts[key] ?? 1; failedTabs.push(PENDING_KEY_TAB[key] ?? 'overview'); }
    }
    const tab = firstTab(failedTabs);
    if (failed > 0 && tab) setSaveFailed({ n: failed, tab });
    return failed === 0;
  };
  /** 저장 바의 [되돌리기] — 서버 값으로. 고른 에이전트를 다시 고르면 초안이 다시 채워진다(`pick`). */
  const revertAll = () => {
    setSaveFailed(null);
    if (selected) pick(selected, detailTab);
    for (const h of [...pendingHandlers.current.values()]) h.revert();
  };

  /**
   * 화면의 **중지** 버튼(#129, 어휘는 #493). 러너를 지금 끊는 것이 아니라 "진행 중인 턴을
   * 끝내고 스스로 물러나 달라"는 요청이고, 서버 API 도 그대로 `requestAgentStop` 이다 —
   * 바뀐 것은 버튼에 쓰인 말뿐이다.
   *
   * 목록 전체를 다시 받지 않고 응답으로 온 정의만 갈아끼운다 — 방금 누른 사람이 자기
   * 조작의 결과(요청 시각)를 곧바로 봐야 한다.
   */
  /** [재시작] — 배정은 두고 러너만 갈아 띄운다. 새 MCP config·지시문이 여기서 읽힌다. */
  const [restartSent, setRestartSent] = useState(false);
  const restartRunner = async () => {
    if (!selected) return;
    setError(null);
    setRestartSent(false);
    setBusy(true);
    try {
      await getController().restartAgent(selected.id);
      setRestartSent(true);
    } catch {
      setError(t('agents.restart.failed'));
    } finally { setBusy(false); }
  };

  const requestStop = async () => {
    if (!selected) return;
    setError(null);
    setBusy(true);
    try {
      const updated = await getController().requestAgentStop(selected.id);
      setSelected(updated);
      setAgents((prev) => prev.map((a) => (a.id === updated.id ? withHarnessSet(a, updated) : a)));
    } catch {
      setError(t('agents.stop.stopFailed'));
    } finally { setBusy(false); }
  };

  /**
   * 화면의 **실행** 버튼(#427, 어휘는 #493). 서버 API 는 그대로 `undoAgentStopRequest` 다 —
   * 서버 정의에서 시각 둘을 지우면 `startAll` 이 다음에 도는 순간 이 에이전트를 다시 고르고,
   * `#431` 2단계 뒤로는 그 뒤를 daemon 이 실제로 spawn 한다(#482). 그래서 화면에 "실행"이라고
   * 써도 거짓이 아니다 — 자세한 근거는 아래 UI 절의 `#129 → #427 → #493` 주석에 있다.
   *
   * **이 함수가 지금 프로세스를 띄우지는 않는다.** 하는 일은 "자동 기동 대상에 다시 넣는다"
   * 까지이고, 그래서 화면 문구도 "다음 기동부터"라고 적는다.
   *
   * `requestStop` 과 같은 이유로 응답으로 온 정의만 갈아끼운다 — 누른 사람이 자기 조작의
   * 결과(중지가 풀렸다)를 곧바로 봐야 한다. 그리고 그 갱신이 위 폴링(#428)도 멈춘다:
   * 폴은 "중지했으나 러너가 아직 못 받음" 상태에서만 도는데 이 조작이 그 상태를 벗어나게 한다.
   */
  const undoStopRequest = async () => {
    if (!selected) return;
    setError(null);
    setBusy(true);
    try {
      const updated = await getController().undoAgentStopRequest(selected.id);
      setSelected(updated);
      setAgents((prev) => prev.map((a) => (a.id === updated.id ? withHarnessSet(a, updated) : a)));
    } catch {
      setError(t('agents.stop.startFailed'));
    } finally { setBusy(false); }
  };

  /** #251: 에이전트를 비활성화하거나 다시 활성화한다. 비활성화는 되돌릴 수 없는 작업이므로
   * 확인 단계가 필요하고, 그 문구에 PAT 폐기·재발급 필요를 적어야 한다. */
  const toggleDisabled = async () => {
    if (!selected) return;
    const willDisable = !selected.disabled;
    if (willDisable && !confirmingDisable) {
      setConfirmingDisable(true);
      return;
    }
    setError(null);
    setBusy(true);
    try {
      const updated = await getController().setAgentDisabled(selected.id, willDisable);
      setSelected(updated);
      setAgents((prev) => prev.map((a) => (a.id === updated.id ? withHarnessSet(a, updated) : a)));
      // **양쪽 다** 다시 읽는다. 켤 때는 0개라는 사실이 재발급 안내의 근거이고, 끌 때는
      // 확인 문구가 "모든 PAT 가 폐기된다"고 말한 것이 화면에도 나타나야 한다 — 안 읽으면
      // 방금 폐기된 토큰이 살아 있는 것처럼 남는다.
      loadPats(selected);
    } catch {
      // 켜기·끄기가 **한 오류 문구를 나눠 쓰지 않는다** — 사람이 방금 누른 것이
      // 무엇이었는지가 오류에 남아야 어느 쪽이 실패했는지 알 수 있다.
      setError(willDisable ? t('agents.disable.disableFailed') : t('agents.disable.enableFailed'));
    } finally {
      setBusy(false);
      setConfirmingDisable(false);
    }
  };

  /**
   * #836: 에이전트를 명부에서 내린다. **비활성화와 다른 조작이다** — 되돌리지 않는다.
   *
   * 성공하면 격자로 돌아간다. 상세에 남으면 이미 없는 에이전트의 설정 칸이 그대로 서 있고,
   * 거기서 누른 저장은 404 로 죽는다 — 사람은 자기가 방금 지웠다는 것을 잊는다.
   */
  const removeAgent = async () => {
    if (!selected || deleteConfirmText !== selected.handle) return;
    setError(null);
    setBusy(true);
    try {
      await getController().deleteAgent(selected.id);
      setAgents((prev) => prev.filter((a) => a.id !== selected.id));
      setSelected(null);
      setView('grid');
      setConfirmingDelete(false);
      setDeleteConfirmText('');
    } catch {
      setError(t('agents.delete.failed'));
    } finally {
      setBusy(false);
    }
  };

  const revokePat = async (label: string) => {
    if (!selected) return;
    setError(null);
    try {
      await getController().revokePat(selected.id, label);
      loadPats(selected);
    } catch {
      setError(t('agents.pat.revokeFailed'));
    }
    setRevoking(null);
  };

  /**
   * 살아 있는 옛 토큰을 **라벨마다** 폐기한다. 일괄 라우트를 새로 두지 않는 이유: 라벨 DELETE 가
   * 감사 `pat.revoked` 를 토큰마다 남기고(security 조건 a), 서버를 바꾸지 않으면 이 화면은 옛 서버에서도 된다.
   * 하나라도 실패하면 거기서 멈추고 목록을 다시 읽는다 — 무엇이 남았는지는 다시 읽은 목록이 말한다.
   */
  const revokeAllPats = async () => {
    if (!selected || !Array.isArray(pats)) return;
    const labels = [...new Set(pats.filter((p) => !p.revokedAt).map((p) => p.label))];
    setError(null);
    setBusy(true);
    try {
      for (const label of labels) await getController().revokePat(selected.id, label);
    } catch {
      setError(t('agents.pat.revokeFailed'));
    } finally {
      setBusy(false);
      setConfirmingRevokeAll(false);
      loadPats(selected);
    }
  };

  /*
   * **이 화면의 묶음 상자 안은 아랫단 11px 이다** — 라벨·안내 문구·버튼이 모두 그 단이다.
   *
   * 색으로 가르지 않고 **이미 서 있던 것을 따랐다**: 이 파일은 상자 안의 상태·오류·안내
   * (`불러오는 중…`·`기억이 없다`·PAT 폐기 경고)를 앞서부터 `text-meta` 로 쓰고 있었고,
   * 남아 있던 12px(`text-xs`)은 그 상자의 라벨과 버튼이었다. 버튼만 본문단으로 올리면
   * **경고 문구보다 버튼이 큰** 상자가 되고, 그것은 위계가 뒤집힌 것이다.
   *
   * 입력칸만 예외로 본문단 13px 이다(`field` 에 크기가 없어 앱 기본값을 물려받는다) —
   * 방금 친 글자를 다시 읽는 자리다. `settings/primitives.tsx` 가 같은 짝을 쓴다.
   */
  const field = 'w-full rounded-row border border-border bg-field px-3 py-2 text-fg placeholder-fg-subtle';
  const label = 'block text-meta font-medium text-fg-muted';

  /**
   * 새 팀. 이름 문법은 **`HANDLE_PATTERN` 을 그대로 쓴다** — 팀 이름이 계정과 같은
   * 네임스페이스이고 서버가 같은 상수로 검사하므로(`teamRoutes.ts`), 리터럴로 다시 적으면
   * 화면이 통과시킨 이름을 서버가 400 으로 거절하거나 그 반대가 된다. `TeamDetail` 의
   * 이름 바꾸기가 같은 상수를 쓴다.
   */
  const submitCreateTeam = async () => {
    const name = newTeamName.trim();
    if (!name) return;
    if (!new RegExp(`^${HANDLE_PATTERN}$`).test(name)) {
      setError(t('agents.teams.invalidName'));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const created = await getController().createTeam(name);
      setNewTeamName('');
      setCreatingTeam(false);
      reloadTeams();
      // 만든 팀의 상세로 곧바로 간다 — 만드는 이유가 팀원을 넣는 것이고, 격자로
      // 되돌리면 방금 만든 카드를 다시 찾아 눌러야 한다.
      setSelectedTeam(created);
    } catch (e) {
      setError(errorText(e, t, t('agents.teams.createFailed')));
    } finally { setBusy(false); }
  };

  /**
   * 두 묶음의 탭. **`Segmented` 프리미티브를 쓰지 않는다.**
   *
   * 그 프리미티브는 고른 칸에 `bg-accent` 를 칠하는데, 강조 예산이 그것을 막는다(규칙 04 ·
   * `test/accentBudget.test.tsx`): 강조는 *"나를 막는 것"* 과 *"화면당 주 동작 버튼 하나"*
   * 에만 쓴다. 어느 묶음을 보고 있는지는 나를 막지 않는다.
   *
   * 그리고 하는 일이 다르다 — `Segmented` 가 서 있는 자리(`AgentDefaultsSettings`)는
   * **저장할 값을 고르는 폼 컨트롤**이고(그래서 `role="radiogroup"` 이다), 이것은 지금
   * 무엇을 보고 있는지를 가르는 **탭**이다. `radio` 로 두면 스크린리더에 "값을 고르는 중"
   * 이라고 말하게 된다.
   *
   * 모양은 목업의 밑줄 탭이다. 고른 칸을 **밑줄과 글자 무게**로 말한다 — 색을 안 쓰므로
   * 예산에 들지 않고, 이 저장소가 이미 쓰는 어휘다.
   */
  const tab = (id: 'agents' | 'teams', text: string) => (
    <button
      key={id}
      data-testid={`agent-group-${id}`}
      role="tab"
      aria-selected={group === id}
      className={`-mb-px border-b-2 px-3 py-2 text-body ${
        group === id
          ? 'border-fg font-semibold text-fg'
          : 'border-transparent text-fg-muted hover:text-fg'
      }`}
      onClick={() => {
        setGroup(id);
        // 묶음을 옮기면 **그 묶음의 격자로 간다.** 상세를 열어 둔 채 탭만 바꾸면 다른
        // 묶음의 상세가 남아 화면이 무엇에 관한 것인지 흐려진다 — `view` 와 `group` 이
        // 다른 축인 이유가 이것이다(그 상태 주석).
        setView('grid');
        setSelected(null);
        setSelectedTeam(null);
        setCreatingTeam(false);
        setError(null);
      }}
    >
      {text}
    </button>
  );

  /** 두 격자가 공유하는 머리 — 제목 · 탭. 묶음을 옮겨도 이 자리가 안 흔들린다. */
  const groupTabs = (
    <div role="tablist" aria-label={t('agents.grid.tablist')} className="mb-4 flex border-b border-border">
      {tab('agents', t('agents.grid.tabAgents'))}
      {tab('teams', t('agents.grid.tabTeams'))}
    </div>
  );

  /**
   * ## 팀 묶음 (`docs/desktop-agent-cards.html` 4단계)
   *
   * **에이전트 묶음과 같은 세 상태**다 — 격자 · 상세 · 만들기. `view` 를 공유하지 않는
   * 이유는 `group` 상태의 주석에 있다(두 축이다).
   *
   * 여기가 `if (view === 'grid')` **앞**인 것이 요점이다: 팀 상세는 에이전트 상세와 다른
   * 화면이고, 뒤에 두면 `view` 가 `'detail'` 인 동안 에이전트 상세가 먼저 잡는다.
   */
  if (group === 'teams') {
    if (selectedTeam) {
      return (
        <TeamDetail
          team={selectedTeam}
          /* 후보는 **이 화면이 이미 받아 둔 `listAgents()` 의 결과**다 — 새 왕복이 아니고,
             그래서 후보 목록이 옆 묶음의 격자와 같은 목록이다(`TeamMemberPicker` 주석의
             *"왜 forge 만 보이나"*). */
          agents={agents}
          onBack={() => { setSelectedTeam(null); setError(null); }}
          onChanged={({ deleted }) => {
            reloadTeams();
            // 지운 팀의 상세에 남아 있을 수 없다. 이름만 바뀐 경우는 상세에 머무는데,
            // `selectedTeam.name` 이 낡으므로 스토어가 갱신되면 아래 격자가 새 이름을
            // 그린다 — 상세의 제목은 다시 열 때 맞춰진다. 그 어긋남을 지금 고치지 않는
            // 이유: `updateTeam` 의 응답을 `setSelectedTeam` 에 넣으면 되지만, 그러면
            // 이 콜백이 "무엇이 바뀌었는지"를 알아야 하고 그 판단이 두 곳에 생긴다.
            if (deleted) setSelectedTeam(null);
          }}
        />
      );
    }
    return (
      <div className="flex h-full min-h-0 flex-col bg-surface-raised p-5">
        {groupTabs}
        <div className="mb-4">
          <h2 className="text-name font-semibold">{t('agents.teams.heading')}</h2>
          {/*
            **이름의 뜻을 말하는 자리 ①**(문서 4단계). 격자 머리에서 한 번, 이름을 정하는
            칸 아래에서 한 번 말한다(`TeamDetail` 의 `team-mention-note`) — 두 자리인 것이
            중복이 아닌 이유는 답하는 질문이 다르기 때문이다: 여기는 *"이 격자에 있는 것이
            무엇인가"* 이고, 저기는 *"이 이름을 지으면 무슨 일이 일어나는가"* 다.

            `#570` 이 팀 멘션을 열었으므로 이것은 **지금 되는 일**이다(`services/messages.ts`).
          */}
          <p className="text-meta text-fg-subtle">{t('agents.teams.note')}</p>
        </div>
        {error && <p role="alert" className="mb-2 text-meta text-danger">{error}</p>}
        {/*
          만들기 폼. 에이전트가 상세 화면에서 만드는 것과 달리 **격자 위 한 줄**인 이유:
          팀을 만들 때 필요한 것이 이름 하나뿐이다(`createTeam(name)`). 그 하나를 위해
          화면을 갈아 끼우면 만든 직후 팀원을 넣으러 다시 상세로 들어가는 왕복이 생긴다 —
          지금은 만들면 곧바로 상세가 열린다(`submitCreateTeam`).
        */}
        {creatingTeam && (
          <div className="mb-4 flex items-center gap-2 rounded-card border border-border p-3">
            <input
              data-testid="team-name-input"
              aria-label={t('agents.teams.nameLabel')}
              className="flex-1 rounded-row border border-border bg-field px-3 py-2"
              placeholder="team-name"
              value={newTeamName}
              onChange={(e) => { setNewTeamName(e.target.value); setError(null); }}
            />
            <Button
              variant="primary"
              disabled={busy || !newTeamName.trim()}
              onClick={() => void submitCreateTeam()}
            >
              {t('agents.teams.create')}
            </Button>
            <Button onClick={() => { setCreatingTeam(false); setNewTeamName(''); setError(null); }}>
              {t('agents.teams.cancel')}
            </Button>
          </div>
        )}
        <TeamGrid
          /* 명단을 카드에 실어 준다. 키가 없는 팀은 `members` 가 `undefined` 이고, 그것이
             "아직 모른다"다(`TeamCardSubject` 의 그 표 · `teamMembers` 주석의 N+1 절). */
          teams={teams === null ? null : teams.map((t) => ({ ...t, members: teamMembers[t.id] }))}
          accounts={accounts}
          runnerStates={runnerStates}
          online={online}
          connected={connected}
          onPick={setSelectedTeam}
          onCreate={() => { setCreatingTeam(true); setError(null); }}
          /* 팀을 만들 수 있는 것은 `team.create` 를 가진 사람뿐이다(서버 `requireCap`) — 없는 사람에게
             `+` 를 내주면 눌렀을 때 403 이고, 그건 "할 수 있다"는 거짓 신호다
             (`agentTeams.test.tsx` 머리 주석이 그 규율을 적어 뒀다). */
          canCreate={canCreateTeam}
        />
      </div>
    );
  }

  /**
   * 만들었다는 팝업. **격자와 상세 두 화면이 같은 것을 그린다** — 만든 뒤 격자로 넘어가므로
   * 팝업은 격자 위에 서야 하고, 상세에 남는 경우(만든 직후 사람이 다른 카드를 연 때)도 그대로 보인다.
   */
  const createdToastEl = createdToast ? (
    <div
      data-testid="agent-created-toast"
      // 확인이지 경보가 아니다 — `Notice` 의 `alert` 보다 약하게 둔다(`UpdateToast` 와 같은 판단).
      role="status"
      className="absolute bottom-4 left-1/2 z-50 flex max-w-[90%] -translate-x-1/2 items-center gap-2 rounded-full bg-surface-raised py-1.5 pl-3 pr-1.5 text-body shadow-float"
    >
      <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-accent-brand" />
      <span className="truncate">{t('agents.create.created', { handle: createdToast })}</span>
      <button
        className="rounded-full px-1.5 text-fg-muted hover:bg-surface-hover"
        aria-label={t('agents.create.createdDismiss')}
        onClick={() => setCreatedToast(null)}
      >
        ×
      </button>
    </div>
  ) : null;

  /**
   * **한 번에 한 화면이다**(identity 문서). 그리드를 보거나 상세를 보거나 — 나란히 두지
   * 않는다. 문서의 목업이 그리드에는 곁창을 그리지 않았고 상세에는 `← 에이전트` 로 돌아가는
   * 길을 그렸다. 나란히 두면 상세의 폭이 좁아져 세 묶음이 다시 한 줄로 흐른다.
   */
  if (view === 'grid') {
    return (
      <div ref={gridRef} className="relative flex h-full min-h-0 flex-col bg-surface-raised p-5">
        {groupTabs}
        <div className="mb-4">
          {/* **칸 제목은 이름줄단 15px 이다.** 이 화면은 `SettingsPage` 를 쓰지 않고 두 칸을
              직접 짜므로, 여기 `h2` 는 화면 제목이 아니라 왼쪽 칸의 이름이다 —
              `primitives.tsx` 의 `SettingsPage` 제목(17px)과 갈라 둔 근거를 그 파일에
              적어 뒀다. 16px(`text-base`)이었고 4단 밖이었다. */}
          {/* 칸 제목은 목차 줄과 같은 키다(UX ④a 규칙, ⑥b 에서 줄 이름이 "목록" 이 됐다). */}
          <h2 className="text-name font-semibold">{t(navKey('agents'))}</h2>
          <p className="text-meta text-fg-subtle">{t('agents.grid.note')}</p>
        </div>
        {error && <p role="alert" className="mb-2 text-meta text-danger">{error}</p>}
        {createLaneFailure && (
          <CreateLaneFailure
            handle={createLaneFailure.handle}
            secretName={createLaneFailure.secretName}
            result={createLaneFailure.result}
            {...(onOpenSection ? { onOpenSecrets: () => onOpenSection('secrets') } : {})}
            onOpenAgent={() => {
              const a = agents.find((x) => x.id === createLaneFailure.agentId);
              if (a) pick(a, 'overview');
            }}
          />
        )}
        <StaleRunnerBar
          agents={agents}
          runnerStates={runnerStates}
          operators={operatorVersions}
          /* 자식이 훅을 다시 부르지 않고 **같은 번역기를 받는다** — 부모가 이미 든 값이라
             두 번 부를 이유가 없고, 받아 두면 이 컴포넌트가 언어를 따라오는지가 부모의
             렌더 한 곳에서만 결정된다. */
          t={t}
        />
        <AgentGrid
          agents={agents}
          mergeCounts={mergeCounts}
          /* 방금 만든 에이전트만 강조한다 — 팝업이 떠 있는 동안. 격자에는 「골랐다」는 상태가 없으므로
             이 테가 다른 뜻으로 읽힐 일이 없고, 팝업과 함께 걷혀 계속 남는 표지가 되지 않는다. */
          selectedId={highlightId}
          runnerStates={runnerStates}
          online={online}
          connected={connected}
          onPick={(a) => pick(a)}
          onCreate={startNew}
          canCreate={canCreateAgent}
          /* guest 는 채널 하나의 손님 자리라 청할 것도 없다 — 칸을 비운다. */
          {...(!canCreateAgent && !isGuest ? {
            createBlocked: {
              title: t('agents.create.noPermission'),
              hint: askAdminHandle
                ? t('agents.create.noPermissionAsk', { handle: askAdminHandle })
                : t('agents.create.noPermissionAskAny'),
            },
          } : {})}
          /*
            **`■` 가 부르는 것**(`docs/desktop-agent-cards.pdf` 2쪽 하단). 상세의 `중지`
            버튼과 **같은 API** 다(`requestAgentStop`) — 격자에서 누르는 것과 상세에서
            누르는 것이 다른 일을 하면 사람이 어느 쪽을 믿을지 고르게 된다.

            권한 술어는 `▶` 와 같은 것을 본다: 러너를 띄울 수 있는 사람이 멈출 수도 있다.
            위 `onRelaunch` 와 같은 이유로 콜백 **안에서** 거른다 — 이 화면은 `canRelaunch`
            를 넘기지 않는 것이 계약이고(그 prop 주석), 여기만 술어를 넘기면 이 변경이
            건드리지 않아야 할 `▶` 의 모양까지 바꾼다.

            **목록만 갈아끼운다.** 상세의 `requestStop` 은 응답을 `setSelected` 에도 넣는데
            여기서는 상세를 안 열고 있다(`view === 'grid'`). 그리고 이 갱신이 위 폴링(`#428`)
            을 켜지 않는다 — 그 폴은 `selected` 를 보고, 격자에서 멈춘 카드는 `selected` 가
            아니다. 카드의 `멈추는 중` 표시는 이 응답이 담은 `stopRequestedAt` 하나로 서고,
            수령 뒤 사라지는 것은 사람이 상세를 열거나 화면을 다시 열 때 갱신된다 — 격자
            전체를 5초마다 다시 읽는 것은 이 변경의 범위가 아니다(`#428` 이 그 범위를 상세
            하나로 좁힌 근거가 그 주석에 있다).
          */
          onStop={(a) => {
            if (!canSeeAgentConfig(a, myId ? { id: myId, isAdmin } : null)) return;
            void getController().requestAgentStop(a.id)
              .then((updated) => setAgents(
                (prev) => prev.map((x) => (x.id === updated.id ? withHarnessSet(x, updated) : x)),
              ))
              .catch(() => setError(t('agents.stop.stopFailed')));
          }}
          /* 버전 칩의 기준. `StaleRunnerBar` 가 읽는 그 값이다 — 띠와 카드가 같은 기준을
             봐야 "3대"가 격자에서 어느 셋인지 맞는다(문서 2쪽 「러너 버전」). */
          operatorVersions={operatorVersions}
        />
        {createdToastEl}
      </div>
    );
  }

  /**
   * 탭 칸의 속성. **안 보이는 탭도 그린다**(`hidden`) — 탭을 옮겨도 칸이 언마운트되지 않으므로
   * 고치던 초안·펼친 줄·조회 결과가 그대로 남고, 칸의 동작이 탭 전과 같다(A2 는 옮기기만 한다).
   * 새 에이전트 만들기에는 탭이 없으니 전부 보인다.
   */
  const detailPanel = (id: AgentDetailTab) => (selected
    ? {
      id: `agent-tabpanel-${id}`,
      role: 'tabpanel' as const,
      'aria-labelledby': `agent-tab-${id}`,
      'data-testid': `agent-tabpanel-${id}`,
      hidden: detailTab !== id,
      // 한 단 폼은 프로필 하나만 남았다 — 실행·권한은 2b 에서 두 칸이 됐다(입력 칸 상한은 칸 폭이 맡는다).
      className: id === 'profile' ? FORM_PANEL : 'space-y-4',
    }
    : { className: FORM_PANEL });

  /**
   * 비활성화/활성화 칸 한 벌. 개요 곁 칸이 상태에 따라 **두 자리 중 하나**에 세운다 — enabled 면 위험 구역 안,
   * disabled 면 그 위 중립 카드(designer #1256 수정 2). 마크업·확인 단계(`confirmingDisable`)는 옮기기 전과 같다.
   */
  const disableSection = (agent: AgentView) => (
                <div data-testid="agent-disable-section">
                  <div className="text-meta font-medium text-fg-muted">
                    {agent.disabled ? t('agents.disable.headingDisabled') : t('agents.disable.headingEnabled')}
                    <ImmediateBadge label={t('agents.detail.immediate')} />
                  </div>
                  {agent.disabled ? (
                    <div className="mt-2">
                      <p className="text-meta text-fg-subtle mb-2">{t('agents.disable.noteDisabled')}</p>
                      <button
                        className="rounded-row border border-accent bg-accent-surface px-2 py-1 text-meta font-medium text-accent hover:bg-surface-hover disabled:opacity-50"
                        aria-label={t('agents.disable.enableAction')}
                        disabled={busy}
                        onClick={() => void toggleDisabled()}
                      >
                        {t('agents.disable.enable')}
                      </button>
                    </div>
                  ) : confirmingDisable ? (
                    <div className="mt-2">
                      <p className="text-meta text-danger mb-2">
                        {emphasize(t('agents.disable.warning'), {
                          strongRevoked: t('agents.disable.warningRevoked'),
                        })}
                      </p>
                      <div className="flex gap-1">
                        <button
                          className="rounded-row border border-danger-border bg-danger-surface px-2 py-1 text-meta font-medium text-danger hover:bg-danger-surface-strong disabled:opacity-50"
                          aria-label={t('agents.disable.confirm')}
                          disabled={busy}
                          onClick={() => void toggleDisabled()}
                        >
                          {t('agents.disable.confirm')}
                        </button>
                        <button
                          className="rounded-row border border-border px-2 py-1 text-meta text-fg-muted hover:bg-surface-sunken"
                          onClick={() => setConfirmingDisable(false)}
                        >
                          {t('agents.disable.cancel')}
                        </button>
                      </div>
                    </div>
                  ) : (
                    <div className="mt-2">
                      <p className="text-meta text-fg-subtle mb-2">
                        {emphasize(t('agents.disable.noteEnabled'), {
                          strongRevoked: t('agents.disable.noteEnabledRevoked'),
                        })}
                      </p>
                      <button
                        className="rounded-row border border-danger-border bg-danger-surface px-2 py-1 text-meta font-medium text-danger hover:bg-danger-surface-strong disabled:opacity-50"
                        aria-label={t('agents.disable.disableAction')}
                        disabled={busy}
                        onClick={() => void toggleDisabled()}
                      >
                        {t('agents.disable.disable')}
                      </button>
                    </div>
                  )}
                </div>
  );

  return (
    <PendingEditsContext.Provider value={registerPending}>
    <div className="relative flex h-full min-h-0 bg-surface-raised">


        <div className="flex min-w-0 flex-1 flex-col">
          {/* 머리·탭·본문·저장 바는 **같은 꼴(cards)의 겹에 각각** 선다(설정 폭 시안 v1 규칙 ②). 선은 바깥이
              창 끝까지 긋고, 글자·단추는 겹이 상한 안에 세운다 — 중지/재시작이 본문 오른쪽 끝에 맞는다
              (전에는 머리만 창 끝까지 가서 넓은 창에서 단추와 본문이 2000px 가까이 떨어졌다). */}
          <header className="border-b border-border">
          <SettingsWrap layout="cards" className="flex items-center gap-3 py-3">
            {/*
              **돌아가는 길**(문서의 목업이 `← 에이전트` 로 그린 것). 한 번에 한 화면이므로
              이것이 없으면 상세에 들어간 사람이 목록으로 나올 방법이 없다.
            */}
            <button
              data-testid="agent-back"
              className="rounded-row px-1.5 py-0.5 text-body text-fg-muted hover:bg-surface-hover"
              onClick={() => guardLeave(() => { setView('grid'); setSelected(null); setError(null); })}
            >
              {t('agents.detail.back')}
            </button>
            <h2 className="text-name font-semibold">
              {selected ? t('agents.detail.titleEdit', { handle: selected.handle }) : t('agents.detail.titleNew')}
            </h2>
            {/*
              **생존·마지막 활동·러너 실패는 여기로 내려온다**(Task 15-2). 카드에서는 뺐지만
              (문서: "카드는 조용하다") **없애면 안 되는 사실들**이다 — #124 는 러너 없는
              에이전트가 정상으로 보이던 것을, #176 은 생존과 활동이 서로를 대체하던 것을,
              #368 은 기동 실패가 presence 문구에 묻히던 것을 각각 닫았다. 셋을 나란히 둔다.
            */}
            {selected && (
              <span className="flex flex-wrap items-center gap-2 text-meta">
                <span
                  data-testid={`agent-presence-${selected.id}`}
                  data-online={connected ? String(online.includes(selected.id)) : 'unknown'}
                  className={connected && online.includes(selected.id) ? 'text-success' : 'text-fg-muted'}
                >
                  {connected
                    ? (online.includes(selected.id) ? t('agents.detail.online') : t('agents.detail.offline'))
                    : t('agents.detail.disconnected')}
                </span>
                {/*
                  #181 소유자. **세 경우를 구별한다** — 없다 / 있고 디렉터리에 있다 / 있는데
                  디렉터리에 없다. 마지막을 빈 칸으로 그리면 "없다"와 구분되지 않고,
                  그것이 design.md 4절이 금지하는 형태의 거울상이다.
                */}
                <span className={accounts[selected.ownerAccountId ?? '']?.handle ? 'text-accent' : 'text-fg-muted'}>
                  {selected.ownerAccountId === null
                    ? t('agents.detail.ownerNone')
                    : (accounts[selected.ownerAccountId]?.handle ?? t('agents.detail.ownerUnknown'))}
                </span>
                <span
                  data-testid={`agent-last-turn-${selected.id}`}
                  title={selected.lastTurnAt ? dateTimeText(selected.lastTurnAt, locale) : undefined}
                  className="text-fg-subtle"
                >
                  {lastTurnLabel(selected.lastTurnAt, Date.now(), locale, t)}
                </span>
                {/* 실행 위치(designer A2: 머리에 상태·소유자·실행 위치). 고르는 자리는 실행 탭에 있고
                    여기는 읽기만 한다 — 배정이 없으면 안 그린다(「배정 없음」은 실행 탭이 말한다). */}
                {selected.assignment && (
                  <span data-testid="agent-header-location" className="text-fg-subtle">
                    {t('agents.detail.runsOn', {
                      name: (Array.isArray(operators)
                        ? operatorNameOf(operators.find((o) => o.id === selected.assignment!.operatorId))
                        : undefined) ?? t('agents.assignment.unknownOperator'),
                    })}
                  </span>
                )}
                {/* API 키로 도는 에이전트의 보라 칩(designer v3 ③) — 새 스레드가 이 기기 설정으로 돌거나(모를 때 포함) 목록의 1번이 키 줄일 때.
                    격자 카드의 칩은 아직 이 기기 설정만 본다(카드마다 목록을 읽지 않는다). */}
                {((providerLane.lane && (laneUse === 'runs' || laneUse === null)) || keyHead) && (
                  <span data-testid="agent-header-lane" title={providerLane.pending ? t('agents.lane.pending') : undefined}
                    className={`rounded-full bg-surface-lane px-1.5 text-meta font-semibold text-fg-lane ${providerLane.pending ? 'opacity-70' : ''}`}>
                    {/* 대기 중이면 아직 적용 전이다 — 실행 탭을 열지 않아도 알게(designer n13). */}
                    {providerLane.pending ? `⏳ ${t('agents.lane.chipPending')}` : t('agents.lane.chip')}
                  </span>
                )}
                {runnerStates[selected.id]?.status === 'failed' && (
                  <span
                    data-testid={`agent-runner-failed-${selected.id}`}
                    className="whitespace-normal text-danger"
                  >
                    {/* 사유가 있으면 그것을 문장 안에 받는다 — 화면이 `—` 를 손으로 잇지
                        않는 이유는 그 이음매가 언어마다 다르기 때문이다. */}
                    {runnerStates[selected.id]?.message
                      ? t('agents.detail.launchFailedReason', { reason: runnerStates[selected.id]!.message! })
                      : t('agents.detail.launchFailed')}
                  </span>
                )}
              </span>
            )}
            {selected && isAdmin && (<>
              {/* 머리로 올린 자리(소유자 "멈춤은 머리"). admin 만 — 전과 같은 조건이다.

                  #493: 켜는 길과 끄는 길을 **한 자리**에 겹쳐 둔다. `#427` 이 "되돌리는 길을
                  요청과 같은 자리에 둔다"고 한 것을 한 걸음 더 민 것이다 — 다른 자리로 보내면
                  "설정에서 껐으니 설정에서 켜겠지"로 읽는 사람이 그것을 못 찾고, 못 찾으면
                  DB 를 고치러 간다(#427 이 실제로 밟힌 경로다).

                  한 자리이므로 "누를 것이 없는 버튼"이 애초에 생기지 않는다 — 이 자리에는
                  항상 지금 할 수 있는 조작 하나만 서 있다.

                  서버 API 는 그대로다 — 실행은 `undoAgentStopRequest`, 중지는 `requestAgentStop`.
                  화면 어휘만 사람의 어휘로 바꿨고 장부·라우트는 건드리지 않았다. */}
              <div data-testid="agent-header-actions" className="ml-auto flex shrink-0 gap-2">
                {selected.stopRequestedAt ? (
                  <button
                    className="rounded-row border border-border px-2 py-1 text-meta font-medium text-fg-default hover:bg-surface-sunken disabled:opacity-50"
                    aria-label={t('agents.stop.startAction')}
                    disabled={busy}
                    onClick={() => void undoStopRequest()}
                  >
                    {t('agents.stop.start')}
                  </button>
                ) : (
                  <button
                    className="rounded-row border border-warning-border bg-warning-surface px-2 py-1 text-meta font-medium text-warning hover:bg-warning-surface-strong disabled:opacity-50"
                    aria-label={t('agents.stop.stopAction')}
                    disabled={busy}
                    onClick={() => void requestStop()}
                  >
                    {t('agents.stop.stop')}
                  </button>
                )}
                {!selected.stopRequestedAt && (
                  <button
                    className="rounded-row border border-border px-2 py-1 text-meta font-medium text-fg-default hover:bg-surface-sunken disabled:opacity-50"
                    aria-label={t('agents.restart.action')}
                    data-testid="agent-restart"
                    disabled={busy}
                    onClick={() => void restartRunner()}
                  >
                    {t('agents.restart.label')}
                  </button>
                )}
                {restartSent && <span className="self-center text-meta text-fg-muted" role="status">{t('agents.restart.sent')}</span>}
              </div>
            </>)}
          </SettingsWrap>
          </header>

          {/* 상세의 탭(designer A2). 머리 바로 아래 고정이다 — 스크롤 안에 두면 긴 기억 목록을
              내려간 사람이 다른 탭으로 가는 길을 잃는다. 밑줄 탭은 격자의 에이전트·팀 탭과 같은 어휘다. */}
          {selected && (
            <div className="border-b border-border">
            <SettingsWrap layout="cards">
            <div role="tablist" aria-label={t('agents.detail.tablist')} className="flex">
              {AGENT_DETAIL_TABS.map((id) => (
                <button
                  key={id}
                  id={`agent-tab-${id}`}
                  data-testid={`agent-tab-${id}`}
                  role="tab"
                  aria-selected={detailTab === id}
                  aria-controls={`agent-tabpanel-${id}`}
                  className={`-mb-px border-b-2 px-3 py-2 text-body ${
                    detailTab === id
                      ? 'border-fg font-semibold text-fg'
                      : 'border-transparent text-fg-muted hover:text-fg'
                  }`}
                  onClick={() => setDetailTab(id)}
                >
                  {t(DETAIL_TAB_LABEL[id])}
                  {/* 바뀐 것이 있는 탭(designer n1). 저장 바는 모든 탭에 걸치므로 어디서 고쳤는지 기억할 필요가 없게. */}
                  {pendingTabs.has(id) && (
                    <span
                      data-testid={`agent-tab-dot-${id}`}
                      role="img"
                      aria-label={t('agents.detail.tabChanged')}
                      className="ml-1 inline-block size-1.5 rounded-full bg-fg-muted align-middle"
                    />
                  )}
                </button>
              ))}
            </div>
            </SettingsWrap>
            </div>
          )}

          {/*
            본문 폭은 **탭과 무관하게 cards 상한 하나**다(규칙 ⑧). 전에는 Memory 탭만 max-w-5xl 로 넓혔다(#1209 —
            max-w-2xl 안쪽으로는 두 칸 MEMORY_TWO_PANE_MIN_PX 에 닿지 않았다) — 그래서 탭을 옮길 때마다 폭이 튀었다.
            1680 상한이면 두 칸 문턱에 넉넉히 닿는다. 스크롤은 바깥이 맡아 스크롤바가 창 끝에 선다.
          */}
          <div className="w-full flex-1 overflow-y-auto">
          <SettingsWrap layout="cards" className="space-y-4 py-5">
            {/* #171 의 '새 에이전트 기본값' 편집 절은 **설정 › Agent defaults 로 옮겼다**
                (identity 문서 원칙 04). 개별 에이전트를 고치는 이 화면에 워크스페이스 전체에
                걸리는 값이 앉아 있으면 지금 무엇을 고치고 있는지가 사라진다.
                읽기는 여기 남는다 — 새 에이전트 초안(`emptyDraft`)을 채우는 서식이기 때문이다. */}
            {draft === null && (
              // 기본값을 못 읽은 것은 **오류**다 — `role="alert"` 로 알린다. 불러오는 중이거나
              // 권한이 없는 것은 오류가 아니므로 같은 역할을 주지 않는다(붉은 글이 뜬다).
              <div
                role={defaults === 'error' ? 'alert' : undefined}
                /* 시험이 **이 상자가 사라지는 것**을 기다린다(`AgentsSettings.test.tsx`
                   의 `openCreate`). 기본값이 오기 전에는 폼 자체가 없으므로, 폼의 필드를
                   바로 찾아 나서면 `findBy*` 의 기본 1초 창이 CI 부하에서 넘친다 —
                   실제로 그렇게 한 번 빨개졌다. 글자가 아니라 이 이름으로 집으므로
                   로케일 기본값이 바뀌어도 안 깨진다. */
                data-testid="agent-defaults-box"
                // 크기를 안 적어 본문단 13px 을 물려받는다 — 이 상자가 뜨는 동안 오른쪽
                // 칸의 **내용 전부**다(초안을 못 만들었으니 폼이 없다). 아래 묶음 상자들의
                // 단(11px)을 여기 주면 화면 하나가 통째로 가장 작은 글자가 된다.
                className={`rounded-row border border-border p-3 ${defaults === 'error' ? 'text-danger' : 'text-fg-subtle'}`}
              >
                {defaults === 'error'
                  ? t('agents.run.defaultsFailed')
                  : (isAdmin ? t('agents.run.defaultsLoading') : t('agents.run.defaultsNotAdmin'))}
              </div>
            )}

            {selected && toolAllowBandFor === selected.id && selected.ownerAccountId === myId && (
              <div role="status" data-testid="agent-tool-allow-band"
                className="mb-3 flex flex-wrap items-center gap-2 rounded-row border border-accent bg-accent-surface px-3 py-2 text-body text-fg">
                <span className="min-w-0 flex-1">{t('toolAllow.band')}</span>
                <button className="rounded-row border border-border bg-accent px-2 py-1 text-meta font-medium text-accent-fg"
                  onClick={() => { setToolAllowBandFor(null); setOpenToolAllowFor(selected.id); setDetailTab('permissions'); }}>
                  {t('toolAllow.bandOpen')}
                </button>
                <button className="rounded-row px-2 py-1 text-meta text-fg-muted hover:bg-surface-hover"
                  aria-label={t('toolAllow.bandDismiss')} onClick={() => setToolAllowBandFor(null)}>✕</button>
              </div>
            )}
            <div {...detailPanel('overview')}>
              {/* 개요 — 지금 돌고 있나, 그리고 맨 끝에 되돌릴 수 없는 조작(designer A2). 사용 중지·삭제는
                  전에 기억 바로 아래, 화면 한가운데 있었다 — 위아래가 곧 세기라 끝으로 보낸다. */}
              {/* 개요는 주 칸(러너) + 곁 칸(위험 구역)이다(설정 폭 시안 v1). 좁으면 지금처럼 러너 → 위험 구역 순으로
                  쌓인다. 비활성·삭제의 확인 단계와 admin 조건은 **옮기기만 했다** — 칸 안의 마크업은 그대로다. */}
              <SettingsColumns
                testId="agent-overview-columns"
                main={<>
              {selected && isAdmin && (
                <div className="rounded-row border border-border p-3">
                  {/* #129 → #427 → #493: "재시작"을 금지한 원칙은 그대로 살아 있고, **사실관계만
                      바뀌었다.** 지우지 말고 이 이력을 읽어라 — 그러지 않으면 다음 사람이 이
                      자리를 또 뒤집는다.

                      `#129`(2026-08) 이 못박은 것: *"재시작"이라고 쓰지 않는다. harkroom 는 러너를
                      띄우지 않으므로 재시작은 harkroom 가 할 수 있는 일이 아니고, **할 수 없는 일을
                      버튼 이름으로 약속하면 그것이 곧 거짓 신호다**(docs/design.md 4절).*
                      그때는 참이었다 — harkroom 는 "외부 접속형"이었고 러너를 띄우는 것은 사람과
                      그 머신의 launchd/systemd 감독의 몫이었다.

                      **무엇이 바뀌었나**: `#431` 2단계에서 **daemon 이 러너의 오퍼레이터가 됐고,
                      이 앱이 그 daemon 을 통해 실제로 러너를 띄운다**(`#482`).
                      `controller.startRunners` → `runnerLauncher.startAll` → `daemon_spawn_runner`
                      → daemon 의 `spawn(detached)` 까지 실제 경로가 있다. 그래서 "실행"은 이제
                      이 앱이 못 하는 일을 약속하는 말이 아니다. `#129` 의 원칙(할 수 없는 일을
                      이름으로 약속하지 마라)은 그대로 지켜지고, 그 원칙이 걸러 내던 대상이
                      사라졌을 뿐이다.

                      **다만 이 버튼이 프로세스를 지금 띄우지는 않는다.** `startAll` 은 앱 기동 뒤
                      첫 `presence.snapshot` 에서 한 번만 돈다(`controller.ts` 의
                      `runnerAutoStartDone` 플래그) — 주기 타이머가 아니다. 이 버튼이 하는 일은
                      "자동 기동 대상에 다시 넣는다"까지고, 실제 spawn 은 **다음 기동**이다.
                      그래서 아래 문구도 "다음 기동에서 뜬다"라고 쓴다 — "지금 뜬다"라고 쓰면
                      `#129` 가 금지한 그 거짓 신호를 이름만 바꿔 되살리는 셈이 된다.

                      **`#141` 재기동이 그 위에 하나를 더 얹었다.** 그리드의 [뒤처진 러너 전체
                      재기동]과 프로필의 [새 버전으로 재기동]은 **실제로 죽이고 다시 띄운다**
                      (`RunnerLauncher.restart` → daemon 의 `killRunner` → 종료 확인 → spawn).
                      이 절의 [실행]과 갈라 두는 이유: 그것은 "자동 기동 대상에 넣는다"이고
                      저것은 "지금 도는 러너를 갈아 준다"다 — 하나로 뭉치면 어느 쪽도 정확히
                      말하지 못한다. 그리고 **"새 버전으로"는 뒤처졌다고 확인된 때만** 쓴다:
                      버전을 모르는 러너에는 그냥 [러너 재기동]이다(`runnerVersions.ts`).

                      **그래도 여전히 금지인 것**: "멈췄다"·"종료됨" 류의 **생사 단정**. 러너가
                      종료하면 다음 GET /agent/config 자체가 오지 않아 서버는 프로세스가 실제로
                      죽었는지 영원히 모른다(019_agent_stop_request.sql). daemon 이 생사를 아는
                      문제는 `#443` 의 자리이고, 이 절이 답하는 질문이 아니다 — 이 절은
                      "이 에이전트가 자동 기동 대상에 들어와 있는가"에만 답한다. */}
                  <div className="text-meta font-medium text-fg-muted">{t('agents.stop.heading')}</div>
                  {/* #493: 버튼이 "종료 요청"/"요청 되돌리기" 둘에서 **한 자리 토글**로 접혔다.
                      "요청"·"되돌리기"는 서버 API 의 대칭(`stop` ↔ `stop/undo`)에서 온 **내부
                      어휘**였다. 사람은 "내가 보낸 요청을 취소한다"고 생각하지 않는다 —
                      "이 에이전트를 다시 켠다"고 생각한다.

                      버튼 이름이 짧아진 만큼 **잃으면 안 되는 뉘앙스가 이 문단으로 왔다**:
                      중지는 즉시 죽이는 것이 아니라 **진행 중인 턴을 마친 뒤 스스로 물러나는**
                      것이고, 턴 중간에 끊기지 않는다. 버튼만 보면 "중지 = 지금 끊긴다"로 읽히므로
                      이 사실은 반드시 글로 남아 있어야 한다.

                      **여기서 daemon 의 생사를 말하지는 않는다** — `#443` 의 자리다. */}
                  <p className="mt-1 text-meta text-fg-subtle max-w-[68ch]">
                    {emphasize(t('agents.stop.note'), {
                      strongStop: t('agents.stop.noteStop'),
                      strongFinish: t('agents.stop.noteFinish'),
                      strongSkipped: t('agents.stop.noteSkipped'),
                      strongStart: t('agents.stop.noteStart'),
                      strongNextStart: t('agents.stop.noteNextStart'),
                    })}
                  </p>
                  {/* #493: **세 상태를 버튼이 아니라 이 상태 표시로 옮겼다.**

                      버튼 자리는 하나여야 한다 — 사람이 답해야 하는 질문은 "지금 켤까 끌까" 하나뿐이고,
                      그 질문에 버튼 둘을 내밀면 어느 쪽이 지금 상태인지를 사람이 역산해야 한다.
                      그러나 **세 상태는 접으면 안 된다.** 특히 `stopAckedAt` 이 없는 동안은
                      "중지를 걸었는데 그 요청이 아직 러너에게 닿지 않았다"는 뜻이고, 이것은 사람이
                      알아야 할 사실이다 — 러너가 붙어 있지 않으면 읽어 갈 쪽이 없어 요청은 계속
                      미수령으로 남는다. 접어 버리면 사람은 "눌렀는데 왜 안 멈추지"를 알 길이 없다.

                      그래서 **버튼은 이분(실행/중지), 상태 표시는 삼분**으로 나눈다. 둘은 같은 값을
                      다른 해상도로 읽는다: 버튼은 `stopRequestedAt` 의 유무만, 상태 표시는 거기에
                      `stopAckedAt` 을 더해 셋을 가른다.

                      **'멈췄다'고 쓰지 않는다** — 위 주석과 019 마이그레이션이 그 이유를 적었다. */}
                  <div className="mt-2 text-meta" role="status">
                    {!selected.stopRequestedAt && (
                      <span className="text-fg-muted">{t('agents.stop.notRequested')}</span>
                    )}
                    {selected.stopRequestedAt && !selected.stopAckedAt && (
                      <span className="text-warning">
                        {/* 시각은 `dateTimeText` 가 앱 언어로 낸다 — **사전에 넣지 않는다**(`Intl` 이
                            로케일을 안다). 문장은 그 값을 자리표시자로 받는다. */}
                        {t('agents.stop.requested', {
                          requestedAt: dateTimeText(selected.stopRequestedAt, locale),
                        })}
                      </span>
                    )}
                    {selected.stopRequestedAt && selected.stopAckedAt && (
                      <span className="text-fg-muted">
                        {t('agents.stop.acked', {
                          requestedAt: dateTimeText(selected.stopRequestedAt, locale),
                          ackedAt: dateTimeText(selected.stopAckedAt, locale),
                        })}
                        {/* #427 → #493: 러너가 이미 읽어 간 뒤가 오히려 다시 켤 필요가 생기는
                            자리다 — 그 뒤로는 자동 기동이 이 에이전트를 영영 건너뛴다. 실행을
                            누른다고 이미 물러난 러너가 그 자리에서 되살아나지는 않으므로
                            '다음 기동부터'라고 쓴다. */}
                        {t('agents.stop.ackedResume')}
                      </span>
                    )}
                  </div>
                  {/* [멈춤]/[실행]·[다시 시작] 버튼은 **상세 머리**로 올라갔다(소유자 "멈춤은 머리", designer 시안 c1ae17e6).
                      어느 탭에서든 누를 수 있어야 한다. 이 절에는 그 버튼이 무엇을 하는지(위 문단)와 지금 상태(삼분)만 남는다. */}
                </div>
              )}

              {/* #251: 에이전트 비활성화/활성화. 관리 행위이므로 admin 만 보인다. */}
                </>}
                secondary={selected && isAdmin ? (
                  <AgentAtAGlance agent={selected} operatorName={Array.isArray(operators) ? operatorNameOf(operators.find((o) => o.id === selected.assignment?.operatorId)) ?? null : null} mergeCount={mergeCounts[selected.id]} memoryCount={Array.isArray(memories) && memAgentRef.current === selected.id ? memories.length : null} onOpen={setDetailTab} />
                ) : undefined}
                side={selected && isAdmin ? (<>
                  {/* 비활성 상태의 「활성화」는 되돌릴 수 있는 조작이라 위험 구역 밖 중립 카드에 선다(designer #1256 수정 2 —
                      전에도 disabled 면 중립 면이었다). 「비활성화」(PAT 폐기)는 위험 구역 안, 확인 단계 그대로. */}
                  {selected.disabled && (
                    <div data-testid="agent-reenable-card" className="rounded-compose border border-border bg-surface-raised px-4 py-3">
                      {disableSection(selected)}
                    </div>
                  )}
                  <DangerZone testId="agent-danger-zone">
                  {!selected.disabled && disableSection(selected)}
              {/* #836: 에이전트 삭제. 비활성화 **아래**에 둔다 — 위아래가 곧 세기라, 되돌릴 수
                  있는 것을 먼저 보여 주고 되돌릴 수 없는 것을 그 다음에 둔다. 관리 행위이므로
                  admin 만 보인다(비활성화와 같은 문). */}
              {selected && isAdmin && (
                <div data-testid="agent-delete-section">
                  <div className="text-meta font-medium text-fg-muted">{t('agents.delete.heading')}</div>
                  {confirmingDelete ? (
                    <div className="mt-2">
                      <p className="text-meta text-danger mb-2">
                        {emphasize(t('agents.delete.warning'), {
                          strongIrreversible: t('agents.delete.warningIrreversible'),
                          strongHistory: t('agents.delete.warningHistory'),
                        })}
                      </p>
                      {/* 이름을 그대로 치게 한다. 버튼 하나 더 누르는 확인은 "예"를 두 번
                          누르는 것과 같아서, 지우려던 것이 이 에이전트가 맞는지는 묻지 않는다. */}
                      <label className="block text-meta text-fg-subtle mb-1" htmlFor="agent-delete-confirm">
                        {t('agents.delete.confirmPrompt', { handle: selected.handle })}
                      </label>
                      <input
                        id="agent-delete-confirm"
                        data-testid="agent-delete-confirm-input"
                        className="mb-2 w-full rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg"
                        value={deleteConfirmText}
                        autoComplete="off"
                        onChange={(e) => setDeleteConfirmText(e.target.value)}
                      />
                      <div className="flex gap-1">
                        <button
                          className="rounded-row border border-danger-border bg-danger-surface px-2 py-1 text-meta font-medium text-danger hover:bg-danger-surface-strong disabled:opacity-50"
                          data-testid="agent-delete-confirm"
                          aria-label={t('agents.delete.confirm')}
                          disabled={busy || deleteConfirmText !== selected.handle}
                          onClick={() => void removeAgent()}
                        >
                          {t('agents.delete.confirm')}
                        </button>
                        <button
                          className="rounded-row border border-border px-2 py-1 text-meta text-fg-muted hover:bg-surface-sunken"
                          onClick={() => { setConfirmingDelete(false); setDeleteConfirmText(''); }}
                        >
                          {t('agents.delete.cancel')}
                        </button>
                      </div>
                    </div>
                  ) : (
                    <div className="mt-2">
                      <p className="text-meta text-fg-subtle mb-2">
                        {emphasize(t('agents.delete.note'), {
                          strongIrreversible: t('agents.delete.noteIrreversible'),
                          strongHistory: t('agents.delete.noteHistory'),
                        })}
                      </p>
                      <button
                        className="rounded-row border border-danger-border bg-danger-surface px-2 py-1 text-meta font-medium text-danger hover:bg-danger-surface-strong disabled:opacity-50"
                        data-testid="agent-delete"
                        aria-label={t('agents.delete.action')}
                        disabled={busy}
                        onClick={() => { setConfirmingDelete(true); setDeleteConfirmText(''); }}
                      >
                        {t('agents.delete.delete')}
                      </button>
                    </div>
                  )}
                </div>
              )}
                  </DangerZone>
                </>) : undefined}
              />
            </div>

            <div {...detailPanel('profile')}>
              {/*
                **상세는 묶음으로 나뉜다**(identity 문서 Task 15-3 → designer A2): 세 묶음(프로필 · 실행 · 권한)이
                이제 각자의 탭이다. 전에는 아홉 필드가 한 줄로 흘러 무엇이 무엇과 묶이는지 알 수 없었다.
              */}
              {draft !== null && (
                <FieldGroup title={t('agents.profile.title')} note={t('agents.profile.note')}>
                {/*
                  사진(identity 문서 Task 15-4). **에이전트는 자기 사진을 올릴 손이 없다** —
                  소유자가 대신 올려 주지 않으면 영원히 색 하나로 남는다. 문서가 이 화면의 성패를
                  여기에 걸었다: "결국 이 화면의 성패는 사람이 사진을 올리게 만드는 것에 달린다."
                  (`handleColor()` 의 12색은 26개 밀도에서 이미 시끄럽고, 색은 **사진이 없을 때의
                  임시값**이라는 뜻이다.)

                  새 에이전트에는 그리지 않는다 — 아직 계정이 없어 걸 대상이 없다.
                */}
                {selected && (
                  <div>
                    <div className="flex items-center gap-3">
                      <AvatarAdjustTrigger edit={avatarEdit} enabled={!!selected.avatarAttachmentId} testId="agent-avatar-adjust-photo">
                        <Identity account={selected} className="h-12 w-12 text-base" variant="avatar" />
                      </AvatarAdjustTrigger>
                      <input
                        ref={avatarEdit.pickRef}
                        type="file"
                        data-testid="agent-avatar-file"
                        accept={AVATAR_ACCEPT}
                        className="hidden"
                        onChange={avatarEdit.onPicked}
                      />
                      <Button disabled={avatarEdit.busy} onClick={avatarEdit.openPicker}>
                        {t('agents.profile.avatarUpload')}
                      </Button>
                      {selected.avatarAttachmentId && (
                        <Button disabled={avatarEdit.busy} onClick={avatarEdit.openAdjust}>
                          {t('avatarCrop.adjust')}
                        </Button>
                      )}
                      {/*
                        지우기는 **두 걸음**이다(같은 화면의 `confirmingDisable` 과 같은 모양).
                        한 걸음이던 동안은 스친 클릭 하나로 사진이 사라졌고, 사라진 뒤에도
                        아무 말이 없어 눌린 것인지조차 알 수 없었다.
                      */}
                      {selected.avatarAttachmentId && (avatarEdit.confirmingRemove ? (
                        <>
                          <Button variant="danger" disabled={avatarEdit.busy} onClick={avatarEdit.confirmRemove}>
                            {t('agents.profile.avatarRemoveConfirm')}
                          </Button>
                          <Button onClick={avatarEdit.cancelRemove}>{t('agents.profile.avatarRemoveCancel')}</Button>
                        </>
                      ) : (
                        <Button variant="danger" disabled={avatarEdit.busy} onClick={avatarEdit.askRemove}>
                          {t('agents.profile.avatarRemove')}
                        </Button>
                      ))}
                      {/* `AVATAR_FORMATS` 는 형식 목록(`PNG · JPEG · …`)이라 번역하지 않는다 —
                          파일 형식의 이름이고, 사람이 파일 고르개에서 보는 그 말이다. */}
                      <span className="text-meta text-fg-subtle">
                        {t('agents.profile.avatarFormats', { formats: AVATAR_FORMATS })}
                      </span>
                    </div>
                    <AvatarStatus phase={avatarEdit.phase} />
                    <AvatarCropHost edit={avatarEdit} name={selected.displayName || selected.handle} settingsPx={48} />
                  </div>
                )}
                {/*
                  #843: **만든 뒤에도 이름을 바꾼다.** 오래 `disabled` 였고, 그 자리에 붙은 안내가
                  "나중에 바꿀 수 없다"였다 — 이름을 잘못 지은 사람에게 남은 길은 에이전트를 지우고
                  다시 만드는 것뿐이었고, 그러면 계정 id 가 바뀌어 러너 상태가 통째로 날아갔다.
                  막았던 근거(러너 상태 디렉터리가 이름으로 스코프된다)는 `agent/stateDir.ts` 에서
                  없앴다. 그래서 여기서도 잠그지 않는다.

                  안내 문구가 만들 때와 고칠 때 갈리는 이유: 처음에는 "이게 부르는 이름이다"를
                  알려야 하고, 바꿀 때는 **무엇이 따라오는지**를 알려야 한다. 이름을 바꾸는 사람이
                  가장 먼저 걱정하는 것이 "지난 대화가 깨지나"인데, 답은 아니다 — 본문의 멘션은
                  `<@id>` 가 정본이라(#271, `shared` 의 `MENTION_TOKEN_PATTERN`) 과거 메시지도
                  새 이름으로 그려지고, 세션·워크스페이스는 `stateDir` 이 id 로 찾아 이어진다.
                  둘을 한 문장으로 합치면 둘 다 안 읽힌다.
                */}
                <label className={label}>
                  {t('agents.profile.name')}
                  <input
                    className={field}
                    aria-label={t('agents.profile.name')}
                    placeholder="architect"
                    value={draft.handle}
                    onChange={(e) => setDraft({ ...draft, handle: e.target.value })}
                  />
                  <span className="text-meta text-fg-subtle">
                    {selected ? t('agents.profile.renameNote') : t('agents.profile.handleNote')}
                  </span>
                </label>

                {selected && shared && (
                  <SharedReceiveBox
                    agent={selected}
                    shared={shared}
                    value={draft.sharedInstructions}
                    onChange={(next) => setDraft({ ...draft, sharedInstructions: next })}
                    definitionChanged={draft.instructions !== selected.instructions || draft.harness !== selected.harness
                      || draft.workingDir !== (selected.workingDir ?? '')}
                    {...(onOpenSection ? { onOpenShared: () => guardLeave(() => onOpenSection('shared-instructions')) } : {})}
                  />
                )}

                <label className={label}>
                  {t('agents.profile.instructions')}
                  <textarea
                    className={`${field} resize-y`}
                    aria-label={t('agents.profile.instructions')}
                    rows={6}
                    placeholder={t('agents.profile.instructionsPlaceholder')}
                    value={draft.instructions}
                    onChange={(e) => setDraft({ ...draft, instructions: e.target.value })}
                  />
                </label>

                </FieldGroup>
              )}
            </div>

            <div {...detailPanel('run')}>
              {/* 실행은 「무엇으로 도나」(주 칸) | 「어디서 도나」(배정·러너, 둘째 칸) 두 칸이다(설정 폭 시안 v1, designer #1256 nit 1 —
                  2490 에서 880 폼과 머리 단추 사이가 비던 것). 좁으면 지금처럼 위아래로 쌓인다. 칸은 옮기기만 했다. */}
              <SettingsColumns
                testId="agent-run-columns"
                main={<>
              {draft !== null && (() => {
                // Run 을 두 절로 나눈다(재설계 AG7, 시안 v3 ②). 모델 절은 하네스 → 모델 → effort 순서다 — 하네스가 모델 목록과
                // 쓸 수 있는 자격을 정하므로 맨 위다. 칸은 옮기기만 했고 동작·저장 길은 그대로다.
                const modelGroup = (
                <FieldGroup title={t('agents.run.modelSection.title')} note={t('agents.run.modelSection.note')}>
                <label className={label}>
                  {t('agents.run.harness')}
                  <select
                    className={field}
                    aria-label={t('agents.run.harness')}
                    value={draft.harness}
                    onChange={(e) => {
                      const harness = e.target.value as AgentConfig['harness'];
                      // API 키 연결의 모델 칸은 하네스와 상관없이 gateway 가 받는 이름 그대로다 — opencode 의 lane 머리는 러너가 안에서
                      // 붙인다(2026-10-24). 예전에 붙여 둔 머리가 남아 있으면 하네스를 바꿀 때 뗀다.
                      const laneModel = providerLane.lane ? laneModelRaw(draft.model ?? null) : null;
                      setDraft({ ...draft, harness, ...(laneModel ? { model: laneModel } : {}) });
                    }}
                  >
                    {/* 지금 고를 수 있는 것만 보인다. 이 에이전트가 이미 숨긴 하네스면 그 값만 「꺼짐」으로 남긴다 — 다른 하네스인 척하지 않는다. */}
                    {harnessChoices(draft.harness, extraOn).map(({ value, off }) => (
                      <option key={value} value={value} disabled={off}>
                        {t(off ? 'agents.run.harnessOff' : 'agents.run.harnessOptionDefault', { harness: value })}
                      </option>
                    ))}
                  </select>
                </label>

                <div>
                  {/* 두 단추는 아래 모델·Effort 칸과 같은 12px 이다 — 글자 크기를 안 적으면 단추는 브라우저 기본 16px 로 서서
                      한 단계 커 보였다(designer #1263 nit 3). */}
                  <div className={label}>{t('agents.run.aiConfig')}</div>
                  <div className="mt-1 flex gap-1">
                    <button
                      className={`flex-1 rounded-row px-3 py-2 text-meta ${customized ? 'bg-surface-sunken text-fg-muted' : 'bg-surface-raised ring-1 ring-border'}`}
                      onClick={() => setCustomized(false)}
                    >
                      {t('agents.run.useDefaults')}
                    </button>
                    <button
                      className={`flex-1 rounded-row px-3 py-2 text-meta ${customized ? 'bg-surface-raised ring-1 ring-border' : 'bg-surface-sunken text-fg-muted'}`}
                      onClick={() => setCustomized(true)}
                    >
                      {t('agents.run.customize')}
                    </button>
                  </div>
                </div>

                {/* 모델·Effort 는 **무엇으로 도는가**의 답이라 이 묶음이다(UX ⑨b, designer 사양 ⑨). 전에는 "권한" 묶음에
                    서 있었다 — 바로 위의 [하네스 기본값 / 이 에이전트만] 고르기와 그것이 여는 칸이 두 묶음으로 갈렸다. */}
                {customized && (
                  <div className="grid grid-cols-2 gap-3">
                    <label className={label}>
                      {t('agents.run.model')}
                      <ModelPicker
                        className={field}
                        value={draft.model}
                        models={modelCaps === null ? null : modelCaps === 'unknown' ? undefined : modelCaps[draft.harness]?.models}
                        onChange={(model) => setDraft({ ...draft, model })}
                      />
                    </label>
                    <label className={label}>
                      {t('agents.run.effort')}
                      <select
                        className={field}
                        aria-label={t('agents.run.effort')}
                        value={draft.effort}
                        onChange={(e) => setDraft({ ...draft, effort: e.target.value })}
                      >
                        <option value="">{t('agents.run.harnessDefault')}</option>
                        {EFFORTS.map((e) => <option key={e} value={e}>{e}</option>)}
                      </select>
                    </label>
                  </div>
                )}

                {/* H8(H0 D4): 하네스별 기본 모델. 하네스 집합은 풀·키 줄이 정하니(D3) 예전 「더 돌릴 하네스」 체크 칸은 없앴다.
                    하네스·모델을 고르는 곳이 한 탭에 모이도록 실행 탭 모델 절 맨 아래에 둔다(designer #3038 block 1 — 전에는 권한 탭).
                    서버 문이 사람·소유자라서 소유자에게만 그린다. 옛 서버(404)면 절이 스스로 숨는다. */}
                {selected && myId !== undefined && selected.ownerAccountId === myId && (
                  <AgentHarnessModelSection agent={selected} caps={modelCaps} disabled={busy}
                    draft={draft ? { harness: draft.harness, model: draft.model || null, effort: draft.effort || null } : undefined} />
                )}
                </FieldGroup>
                );
                // 풀 순서(RT6): 상세에서는 「기기 로그인」 줄 안에 접혀 서고, 만들기에서는 [계정 풀] 칸에 펼쳐 선다 — 같은 부품이다.
                const poolBlock = agentPool.available && harnessHasAccountPool(draft.harness)
                && (selected || createdAgentId || (runHere && localOperator !== 'none')) && (
                <PoolOrderFold
                  title={t(selected ? 'agents.run.poolFold' : 'agents.run.pool')}
                  summary={agentPool.chain.length > 0 ? agentPool.chain.join(' → ') : null}
                  // 접히면 머리 줄만 보인다 — 잠겼거나(다른 기기·배정 없음·반쪽) 목록의 다른 줄이 먼저면 이 순서로 돌지 않는다고 적는다(designer s415 #1).
                  // 「모름」은 잠그지 않으니 붙이지 않고, 옛 스레드가 이 순서로 도는 'pinned' 도 칩과 같이 붙이지 않는다.
                  unusedLabel={poolOrderUnused(poolGate, selected ? laneUse : null)
                    ? t('agents.run.poolChain.chip.unused') : null}
                  // 만들기에서는 [계정 풀]을 고른 자리라 펼쳐 둔다. 상세에서는 할 일이 있을 때(경고 띠·오류)만 펼친다(designer s415 B).
                  // `poolGate` 는 상세에서 늘 값이 있다 — 띠가 없는 「여기서 씀」·안내뿐인 「모름」·다른 기기 안내는 접어 둔다.
                  defaultOpen={!selected || poolGate?.kind === 'unassigned' || poolGate?.kind === 'half' || !!agentPool.error}
                >
                  {poolGate && (
                    <PoolGateBand
                      gate={poolGate}
                      operatorName={poolGate.kind === 'elsewhere' && Array.isArray(operators)
                        ? operatorNameOf(operators.find((o) => o.id === poolGate.operatorId)) ?? null : null}
                      recent={recentPoolTurn}
                      busy={poolGateBusy || !agentPool.ready}
                      canAct={isAdmin || isOwner}
                      canRunHere={typeof localOperator === 'object' && localOperator !== null}
                      onRunHere={() => {
                        if (!selected || typeof localOperator !== 'object' || localOperator === null) return;
                        setPoolGateBusy(true);
                        setError(null);
                        const target = localOperator;
                        // 누르기 직전에 배정을 다시 읽는다(security n3) — 화면이 들고 있는 "배정 없음"이 낡았으면
                        // 그 사이 다른 머신에 붙은 배정을 덮어 그 러너를 멈추게 된다. 바뀌었으면 화면만 고친다.
                        void getController().listAgents()
                          .then(async (fresh) => {
                            const now = fresh.find((x) => x.id === selected.id);
                            if (now?.assignment) {
                              setSelected(now);
                              setAgents(fresh);
                              return;
                            }
                            const assignment = await getController().assignAgentHere(selected.id, target);
                            const updated = { ...selected, assignment };
                            setSelected(updated);
                            setAgents((prev) => prev.map((x) => (x.id === updated.id ? withHarnessSet(x, updated) : x)));
                          })
                          .catch((err: unknown) => setError(t('agents.assignment.failed', { reason: errorText(err, t) })))
                          .finally(() => setPoolGateBusy(false));
                      }}
                      onEnableHere={() => {
                        const baseUrl = getController().api?.baseUrl ?? null;
                        if (!selected || !baseUrl) return;
                        setPoolGateBusy(true);
                        // 다시 읽고 **없을 때만** 넣는다(security n2) — 그 사이 다른 곳에서 켰다면 다시 쓰면 작업 폴더가 지워진다.
                        void listLocalAgents()
                          .then((r) => (r.communities.find((c) => c.baseUrl === baseUrl)?.agents[selected.id] === undefined
                            ? setLocalAgent(baseUrl, selected.id, {})
                            : undefined))
                          .catch((err: unknown) => setError(t('agents.local.failed', { reason: errorText(err, t) })))
                          .finally(() => setPoolGateBusy(false));
                      }}
                      onGoToAssignment={() => {
                        document.querySelector('[data-testid="agent-assignment-section"]')
                          ?.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
                        setAssignmentFlash(true);
                        window.setTimeout(() => setAssignmentFlash(false), 1600);
                      }}
                    />
                  )}
                  {/* **풀 순서 목록**(2026-10-15 풀 n개). 앞 풀의 계정이 모두 소진되면 다음 풀로
                      넘어가고, 앞 풀이 풀리면 새 스레드부터 돌아온다. 판정은 러너와 같은 식이다
                      (`useAgentPool` 의 `state`). */}
                  <AgentPoolChain
                    chain={agentPool.chain}
                    pools={agentPool.pools}
                    defaultPool={agentPool.defaultPool}
                    state={agentPool.state}
                    ready={agentPool.ready}
                    onChange={(next) => void agentPool.setChain(next)}
                    locked={poolGate !== null && !poolGateEditable(poolGate)}
                    bypassed={selected && laneUse !== null && laneUse !== 'runs' ? laneUse : false}
                  />
                  {poolGate !== null && !poolGateEditable(poolGate) && agentPool.chain.length > 0 && (
                    <PoolGateKept busy={poolGateBusy || !agentPool.ready} onClear={() => void agentPool.setChain([])} />
                  )}
                  {/* 만들기와 상세에서 **적용 시점이 다르다.** 상세는 고치는 즉시 데몬에 쓰이고
                      러너가 5초마다 다시 읽어 **다음 새 스레드부터** 적용된다(재시작 필요 없음).
                      만들기에는 쓸 대상이 아직 없어 생성 시점에 쓰인다. */}
                  {(poolGate === null || poolGateEditable(poolGate)) && <span className="mt-1 block text-meta text-fg-subtle">
                    {t('agents.run.poolLocalNote')}{' '}
                    {selected || createdAgentId
                      ? t('agents.run.poolNextThreadNote')
                      : t('agents.run.poolOnCreateNote')}
                  </span>}
                  {agentPool.error && (
                    <span className="mt-1 block text-meta text-danger">{agentPool.error}</span>
                  )}
                </PoolOrderFold>
                );
                const linesGroup = (
                <FieldGroup title={t('agents.run.title')} note={t('agents.run.note')}>
                {/* 쓸 자격(CR7 결정 2) — 모델 칸 바로 아래. 「무엇으로 도나」를 한 곳에서 읽는다. 저장 바와 따로 바로 쓴다. */}
                {/* 기기 API 키 설정을 목록으로 옮기는 띠(s363 R6) — 이 기기에 그 설정이 있을 때만 선다. 옮기면 목록을 다시 읽는다. */}
                {selected && (
                  <ExecLaneMoveBand
                    agentId={selected.id}
                    harness={selected.harness}
                    lane={providerLane}
                    canEdit={myId !== undefined && selected.ownerAccountId === myId}
                    onMoved={() => setExecCredTick((n) => n + 1)}
                    use={laneUse}
                    stdioServers={stdioServers}
                    onOpenPermissions={() => setDetailTab('permissions')}
                  />
                )}
                {selected && (
                  <AgentExecCredentials
                    key={`${selected.id}:${execCredTick}`}
                    agentId={selected.id}
                    harness={selected.harness}
                    canEdit={myId !== undefined && selected.ownerAccountId === myId}
                    runsOnOperatorId={selected.assignment?.operatorId ?? null}
                    laneActive={laneActive}
                    onHead={(kind, use) => { setKeyHead(kind === 'key'); setLaneUse(use); }}
                    stdioServers={stdioServers}
                    onOpenPermissions={() => setDetailTab('permissions')}
                    localExtra={poolBlock || undefined}
                    devices={(isAdmin || isOwner) ? {
                      assignedOperatorId: selected.assignment?.operatorId ?? null,
                      operators,
                      isAdmin,
                      myId,
                      disabled: busy || assigning,
                    } : undefined}
                  />
                )}

                {/* 계정 풀 — **이 기기에만 저장된다.** 위 필드들과 저장 경로가 다르므로
                    (서버 PATCH 가 아니라 로컬 데몬) 고르는 즉시 쓰고, 그 사실을 적는다.
                    표면이 없으면 아예 그리지 않는다 — 그려 두면 고를 수 있는데 아무 일도 안 난다.

                    **읽는 중·읽기 실패는 "없음"이 아니다.** 그때도 칸은 그리고 잠그기만 한다 —
                    감추면 아래 `agentPool.error` 를 그릴 자리도 같이 사라져, 데몬이 대답을 못 한
                    것뿐인데 사람은 "이 앱에 그런 기능이 없다"고 읽는다. */}
                {/* **하네스를 함께 본다(2026-09-11).** 앞 판본은 `agentPool.available` 만 보고
                    그렸다 — 그래서 codex 에이전트 만들기 화면에도 claude 풀 선택이 떴고, 사람이
                    고른 값을 러너는 그대로 버렸다(`mentionTurn` 이 claude 턴에만 싣는다).
                    사람은 배정했고 화면은 배정됐다고 말하는데 아무 일도 안 일어나는 자리였다.

                    **감추지 않고 이유를 적는다.** 빈 자리는 사람이 원인을 지어내게 만든다 —
                    `useAgentPool` 이 조회 실패를 감추지 않는 것과 같은 규율이다. 그래서 풀이
                    없는 하네스에는 선택 대신 한 줄을 그린다. */}
                {agentPool.available && !harnessHasAccountPool(draft.harness) && (
                  <span className="block text-meta text-fg-subtle">
                    {t('agents.run.poolNotForHarness', { harness: draft.harness })}
                  </span>
                )}
                {/* 만들기 화면은 「이 맥에서 돌리기」를 끄면 풀 칸을 감춘다 — 이 맥에서 돌지 않을 에이전트의 순서는 아무 데도
                    쓰이지 않는다(풀 ↔ 이 맥 배정). 이 기기 오퍼레이터를 못 읽었으면(error) 감추지 않는다. */}
                {/* 만들기: 「이 맥에서 돌리기」를 모델 연결 **위로** 둔다(n19 designer ①) — 모델 연결이 이 체크에 달려 있다. */}
                {!selected && localOperator !== 'none' && (
                  <label className="flex items-start gap-2 text-meta text-fg">
                    <input
                      type="checkbox"
                      aria-label={t('agents.create.runHere')}
                      checked={runHere && localOperator !== 'error'}
                      disabled={localOperator === 'error' || localOperator === null}
                      onChange={(e) => setRunHere(e.target.checked)}
                    />
                    <span>
                      {t('agents.create.runHere')}
                      <span className="mt-1 block text-meta text-fg-subtle">
                        {localOperator === 'error'
                          ? t('agents.local.listFailed')
                          : t('agents.create.runHereNote')}
                      </span>
                    </span>
                  </label>
                )}
                {(() => {
                  // API 키 연결(designer v3 안 A): 상세 화면에서 이 맥 로컬 설정에 이 에이전트가 있으면 풀 칸이 「모델 연결」의
                  // [계정 풀] 자리로 들어간다. 이 맥에 없으면 고를 수 없다(설정이 이 기기에 산다 — `useProviderLane`).
                  // 만들기(n19): [계정 풀 | API 키]를 만들 때 고른다. API 키를 고르면 만들기가 내 비밀을 새 에이전트에게 준다.
                  if (!selected) {
                    return (
                      <CreateModelConnectionField
                        harness={draft.harness}
                        runHere={runHere && typeof localOperator === 'object' && localOperator !== null}
                        value={createLane}
                        onChange={setCreateLane}
                        pool={poolBlock || null}
                        label={label}
                        secrets={myLaneSecrets}
                        handle={draft.handle}
                      />
                    );
                  }
                  // 상세(s363 R6): 「모델 연결」 칸은 걷었다 — API 키는 위 자격 목록의 키 줄로 쓴다. 이 기기에 옛 API 키 설정이
                  // 남아 있으면 위의 띠(`ExecLaneMoveBand`)가 목록으로 옮기게 한다. 계정 풀 순서는 위 목록의 「기기 로그인」 줄 안에 선다(RT6).
                  return null;
                })()}

                {/* **어디서 돌리나 — 만들기의 기본값**(#856).

                    상세 화면은 이 질문에 두 곳으로 답한다(위의 `LocalOperatorRow` 와 배정 고르개).
                    만들기에는 그 둘이 없어서, 만든 에이전트가 계정만 있고 아무도 안 띄우는 상태로
                    섰다 — 화면 어디에도 "왜 멈춰 있나"가 적혀 있지 않았다. 여기서 켜면 만든 직후
                    로컬 설정에 넣고 배정까지 쓴다(`controller.attachToLocalOperator`).

                    **끄는 자리를 남긴다.** 다른 기기에서 돌릴 에이전트가 있고, 그때 이 기기에
                    먼저 배정해 두면 러너가 떴다가 다시 옮겨지는 왕복이 생긴다. */}

                </FieldGroup>
                );
                // 상세: 도는 자격이 먼저, 모델이 그다음(시안 v3 ①②). 만들기: 하네스를 먼저 골라야 자격 칸이 정해지므로 모델 절이 먼저다.
                return selected ? <>{linesGroup}{modelGroup}</> : <>{modelGroup}{linesGroup}</>;
              })()}

                </>}
                secondary={selected && (isAdmin || isOwner) ? (<>
              {(providerLane.lane || providerLane.pending) && <ModelConnectionStatus lane={providerLane} harness={selected.harness} onRestart={() => void restartRunner()} />}
              {/* 스펙 2026-09-20 §3: **어디서 돌리나.** 앱은 러너를 띄우지 않는다 — 이 고르개가
                  서버에 배정을 쓰면 그 오퍼레이터가 러너를 띄운다. 러너 실행·중지 절 바로 뒤에
                  두는 이유: 그 절의 '실행'이 실제로 무엇을 켜는지가 이 배정으로 정해진다. */}
              {selected && (isAdmin || isOwner) && (
                <div data-testid="agent-assignment-section" data-flash={assignmentFlash || undefined}
                  className={`rounded-row border p-3 transition-shadow ${assignmentFlash ? 'border-accent ring-2 ring-accent' : 'border-border'}`}>
                  <div className="text-meta font-medium text-fg-muted">{t('agents.assignment.heading')}</div>
                  <p className="mt-1 max-w-[68ch] text-meta text-fg-subtle" data-testid="agent-assignment-current">
                    {(() => {
                      const asg = selected.assignment;
                      if (!asg) return t('agents.assignment.none');
                      const op = Array.isArray(operators) ? operators.find((o) => o.id === asg.operatorId) : undefined;
                      const name = operatorNameOf(op) ?? t('agents.assignment.unknownOperator');
                      return op && !op.online
                        ? t('agents.assignment.currentOffline', { name })
                        : t('agents.assignment.current', { name });
                    })()}
                  </p>
                  {/* 오퍼레이터가 배정을 거절한 사유(스펙 §7·§6). 서버 메모리의 사실이라 러너가 뜨면 사라진다 —
                      이것이 없으면 사람은 "배정했는데 왜 안 뜨나"를 오퍼레이터 로그에서 찾아야 한다. */}
                  {selected.runnerRefusal && (
                    <p className="mt-1 text-meta text-warning" data-testid="agent-assignment-refused">
                      {refusalText(selected.runnerRefusal.reason, t)}
                    </p>
                  )}
                  {/* `role="alert"` 를 안 단다 — 이것은 사람이 방금 한 조작의 결과가 아니라 목록
                      조회의 실패이고, 화면의 alert 는 조작 결과(위 `error`) 하나여야 한다. */}
                  {operators === 'error' && (
                    <p className="mt-2 text-meta text-danger">{t('operators.listFailed')}</p>
                  )}
                  {Array.isArray(operators) && operators.length === 0 && (
                    <p className="mt-2 max-w-[68ch] text-meta text-fg-subtle">{t('agents.assignment.noOperators')}</p>
                  )}
                  {Array.isArray(operators) && operators.length > 0 && (
                    <div className="mt-2 flex flex-wrap items-center gap-2">
                      <select
                        aria-label={t('agents.assignment.label')}
                        className="rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg"
                        disabled={assigning || busy}
                        value={selected.assignment?.operatorId ?? ''}
                        onChange={(e) => {
                          const operatorId = e.target.value;
                          if (!operatorId || operatorId === selected.assignment?.operatorId) return;
                          setError(null);
                          setAssigning(true);
                          // controller 는 **여기서 한 번** 잡는다 — 응답을 기다리는 사이 커뮤니티를 바꾸면
                          // 늦게 다시 부른 `getController()` 는 다른 커뮤니티의 주소를 명령에 찍는다.
                          const controller = getController();
                          const baseUrl = controller.api?.baseUrl ?? null;
                          const agentId = selected.id;
                          void controller.assignAgent(agentId, operatorId)
                            .then((assignment) => {
                              // 응답의 배정을 **그대로** 앉힌다 — 목록을 다시 읽지 않아도 방금 고른
                              // 것이 화면에 선다(`requestStop` 과 같은 규율).
                              const updated = { ...selected, assignment };
                              setSelected(updated);
                              setAgents((prev) => prev.map((x) => (x.id === updated.id ? withHarnessSet(x, updated) : x)));
                            })
                            .catch((err: unknown) => {
                              if (err instanceof ApiError && err.code === 'not_capable') {
                                // 앱이 없는 기기(리눅스 서버 등)는 로컬 목록을 CLI 로만 채운다 — 그대로 칠 수 있는
                                // 명령을 문장 아래 칸에 따로 보인다. 주소를 모르면 칸을 뺀다: 자리표시 글자(`<url>`)가
                                // 든 명령은 붙여 넣는 순간 셸이 리다이렉트로 읽는다.
                                const text = t('agents.assignment.notCapable');
                                setError(text);
                                setErrorCommand(baseUrl
                                  ? { forError: text, command: t('agents.assignment.notCapableCmd', { id: agentId, baseUrl }) }
                                  : null);
                                return;
                              }
                              setError(t('agents.assignment.failed', { reason: errorText(err, t) }));
                            })
                            .finally(() => setAssigning(false));
                        }}
                      >
                        <option value="">{t('agents.assignment.pick')}</option>
                        {/* 보이는 이름이 겹칠 때만 「— 호스트명」(designer) — 같은 VM 의 work·personal 을 가른다. */}
                        {operators.map((o) => (
                          <option key={o.id} value={o.id}>
                            {operatorPickerLabels(operators).get(o.id)}{o.online ? '' : ` (${t('operators.offline')})`}
                          </option>
                        ))}
                      </select>
                      {selected.assignment && (
                        <button
                          className="rounded-row border border-border px-2 py-1 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50"
                          disabled={assigning || busy}
                          onClick={() => {
                            setError(null);
                            setAssigning(true);
                            void getController().unassignAgent(selected.id)
                              .then(() => {
                                const updated = { ...selected, assignment: null };
                                setSelected(updated);
                                setAgents((prev) => prev.map((x) => (x.id === updated.id ? withHarnessSet(x, updated) : x)));
                              })
                              .catch((err: unknown) => setError(
                                t('agents.assignment.failed', { reason: errorText(err, t) }),
                              ))
                              .finally(() => setAssigning(false));
                          }}
                        >
                          {t('agents.assignment.unassign')}
                        </button>
                      )}
                    </div>
                  )}
                  <p className="mt-2 max-w-[68ch] text-meta text-fg-subtle">{t('agents.assignment.note')}</p>
                  {/* 「추가로 돌릴 기기」(MO6)는 실행 탭의 실행 줄 목록 안으로 옮겼다(RT6) — 기기를 더할 때 그 기기에서 쓸 줄을 함께 고른다. */}
                  {/* 양쪽 동의의 둘째 절반 — 이 머신의 오퍼레이터 로컬 설정(스펙 §3 능력). */}
                  <LocalOperatorRow agentId={selected.id} disabled={busy} />
                </div>
              )}

              {/* #250: 이 앱이 띄운 러너의 상태와 회전 버튼. **소유자에게도 보인다** —
                  실행기의 대상 판정이 `ownerAccountId === 내 id` 이므로, admin 에게만 보이면
                  자기 러너를 띄운 소유자가 그 상태를 볼 수도 재발급할 수도 없다.

                  이 절은 위 "러너 실행" 명령 틀(#177)과 **둘 다** 남는다: 앱이 띄우는 것은
                  내가 소유한 에이전트뿐이고, 남의 머신에서 손으로 띄우는 길은 그대로 있다.

                  **앞 판본은 여기에 "그렇게 뜬 러너는 '외부에서 실행 중'으로 보인다"고
                  적어 뒀었다. 두 군데가 틀렸다**(`#482`, `#430`):

                  1. `external` 이라는 상태가 없어졌다 — 지금 값은 `adopted` 이고 화면 문구는
                     `RunnerStatus.tsx::runnerStatusLabel` 이 정한다.
                  2. 더 중요하게, **손으로 띄운 러너는 그렇게 보이지 않는다.** `adopted` 는
                     *"이 daemon 의 장부에 있고 `kill(pid, 0)` 으로 살아 있음을 확인했다"* 이고,
                     장부에는 **이 daemon 이 spawn 한 것만** 들어간다. 남이 띄운 러너는 장부에
                     없으므로 daemon 은 그 존재를 모른다 — 서버 presence 에 보이면 그 어긋남을
                     사유 한 줄로 말할 뿐 상태로 삼지 않는다(`runnerLauncher.ts::STRANGER_ATTACHED`).
                     판정을 presence 추측에서 daemon 관측으로 옮긴 것이 `#430` 의 핵심이었다. */}
              {selected && (isAdmin || (myId !== undefined && selected.ownerAccountId === myId)) && (
                <div className="rounded-row border border-border p-3">
                  <div className="text-meta font-medium text-fg-muted">{t('agents.runner.heading')}</div>
                  {/* 상태 문구를 여기 하드코딩하지 않는다 — `runnerStatusLabel` 에서 받아 온다.
                      이 설명이 낡았던 이유가 정확히 그 하드코딩이었다: `#482` 가 `external` 을
                      `adopted` 로 바꾸며 `RunnerStatus.tsx` 의 문구를 고쳤는데, 같은 말을 제 손으로
                      적어 둔 이 문장은 따라오지 않아 화면 두 자리가 서로 다른 말을 했다.
                      같은 출처에서 내면 다음 개명도 저절로 따라온다. */}
                  <p className="mt-1 max-w-[68ch] text-meta text-fg-subtle">
                    {/* `{label}` 은 `runnerStatusLabel` 이 낸다 — 상태 이름을 이 문장이 제 손으로
                        적으면 `RunnerStatus.tsx` 가 바뀔 때 여기만 낡는다(위 import 주석). */}
                    {emphasize(
                      t('agents.runner.ownedNote', {
                        label: runnerStatusLabel({ agentId: '', status: 'adopted', exitCode: null, message: null }, t),
                      }),
                      {
                        strongOwn: t('agents.runner.ownedNoteOwn'),
                        strongDaemon: t('agents.runner.ownedNoteDaemon'),
                      },
                    )}
                  </p>
                  {/* 남이 띄운 러너를 이 화면이 못 본다는 것은 **한계 고백**이라 따로 적는다.
                      앞 문장에 "누가 띄웠든"으로 뭉쳐 두면 사람은 손으로 띄운 러너도 여기
                      나타날 것으로 읽고, 안 나타나면 앱이 고장 났다고 판단한다. */}
                  <p className="mt-1 max-w-[68ch] text-meta text-fg-subtle">
                    {emphasize(t('agents.runner.daemonScope'), {
                      strongOnlyOwn: t('agents.runner.daemonScopeOnlyOwn'),
                    })}
                  </p>
                  <div className="mt-2">
                    <RunnerStatusLine state={runnerStates[selected.id]} />
                  </div>
                  {/* #443: **daemon 이 직접 확인한 사실**을 바로 위 판정 옆에 얹는다
                      (정본 문서 `docs/desktop-agent-cards.html` 3단계).

                      ## 새 구획을 만들지 않았다

                      이 절('러너 (이 앱)')이 이미 러너를 말하는 자리이고, 위
                      `RunnerStatusLine` 이 **이 앱의 판정**을 내놓는다. daemon 의 사실을 다른
                      구획으로 보내면 사람은 같은 러너에 대한 두 이야기를 화면 두 곳에서
                      찾아 맞춰 봐야 한다 — 그리고 이 정보가 필요해지는 순간(*"눌렀는데 왜 안
                      죽지"*)에는 그 둘을 **나란히** 봐야 답이 나온다.

                      ## 카드에는 안 올린다

                      문서가 명시했다: *"카드에 올릴 것은 아니지만 상세에는 있어야 한다."*
                      `AgentGrid` 의 `place` 축과 사이드바 격리 회귀선은 손대지 않았다.

                      ## 강조색을 쓰지 않는다 (규칙 04)

                      이 정보는 **나를 막지 않는다** — 사실 조회이고, 사람이 지금 무언가를
                      해야 한다는 신호가 아니다. 그래서 회색 단으로만 적는다. 이 절에서
                      강조·경고색을 갖는 것은 실패 사유(`RunnerStatusLine` 의 `danger`)와
                      옛 PAT 폐기 버튼뿐이고, 그 톤을 침범하지 않는다. */}
                  <DaemonFacts
                    runner={daemonRunners[selected.id]}
                    stopRequestedAt={selected.stopRequestedAt}
                    stopAckedAt={selected.stopAckedAt}
                  />
                </div>
              )}
                </>) : undefined}
              />
            </div>

            <div {...detailPanel('permissions')}>
              {/* 에이전트 머지 권한(스레드 3deac356) — 「권한」 탭 맨 위(스레드 febe9ff8 P1, designer f1·f2: 「호출 범위·
                  자격증명」 아래에서는 찾지 못했다). 주는 것은 소유자인 사람만(서버 F2), 거두기는 소유자·admin. */}
              {selected && (isAdmin || isOwner) && myId !== undefined && (
                <AgentGrantsSection
                  agent={selected}
                  canGrant={selected.ownerAccountId === myId}
                  canRevoke={isAdmin || isOwner}
                  disabled={busy}
                  localOperatorId={typeof localOperator === 'object' && localOperator !== null ? localOperator.operatorId : null}
                  deviceAgentIds={typeof localOperator === 'object' && localOperator !== null
                    ? agents.filter((a) => a.ownerAccountId === myId && a.assignment?.operatorId === localOperator.operatorId).map((a) => a.id)
                    : undefined}
                  assignedOperatorName={Array.isArray(operators) ? operatorNameOf(operators.find((o) => o.id === selected.assignment?.operatorId)) ?? null : null}
                  openToolAllow={openToolAllowFor === selected.id}
                  onToolAllowOpened={() => setOpenToolAllowFor(null)}
                  onCountChange={(n) => setMergeCounts((prev) => (prev[selected.id]?.repos === n.repos && prev[selected.id]?.orgs === n.orgs ? prev : { ...prev, [selected.id]: n }))}
                />
              )}
              {/* 실행 줄에서 만든 비밀(AG7) — 보이기만 하고 바꾸기·빼기는 실행 탭으로 잇는다. 열려 있는 탭에서만 읽는다. */}
              {selected && (isAdmin || isOwner) && detailTab === 'permissions' && (
                <AgentLineSecrets agentId={selected.id} onOpenRun={() => setDetailTab('run')} />
              )}

              {/* 권한은 머지·API 권한(꽉 찬 폭) 아래에 설정 두 칸이다 — 권한 | 누가 부를 수 있나 + 고를 수 있는 모델
                  (설정 폭 시안 v1). 머지·API 권한은 맨 위 그대로 둔다(스레드 febe9ff8 designer f1·f2 — 아래에서는 못 찾았다). */}
              <SettingsColumns
                testId="agent-permissions-columns"
                main={<>
              {draft !== null && (
                <FieldGroup title={t('agents.permissions.title')} note={t('agents.permissions.note')}>
                {/* #253 의 표에서 `mentionPermission` 은 **admin 전용**이다. 소유자에게는 비활성
                    입력이 아니라 **아예 그리지 않는다** — 눌러도 안 되는 것을 보여 주면 사람은
                    자기가 뭘 잘못했다고 생각한다(#299). 값 자체는 아래 읽기 전용 칸에 적는다. */}
                {isAdmin && (
                  <label className={label}>
                    {t('agents.permissions.mention')}
                    <select
                      className={field}
                      aria-label={t('agents.permissions.mention')}
                      value={draft.mentionPermission}
                      onChange={(e) => setDraft({ ...draft, mentionPermission: e.target.value as MentionPermission })}
                    >
                      {/* 값(`auto`·`readonly`)은 저장·전송용이라 번역하지 않는다 — 라벨이
                          그 값을 앞에 세우는 것은 같은 말이 API·설정 파일에도 나오기 때문이다. */}
                      <option value="auto">{t('agents.permissions.mentionAuto')}</option>
                      <option value="readonly">{t('agents.permissions.mentionReadonly')}</option>
                    </select>
                    <span className="text-meta text-fg-subtle">{t('agents.permissions.mentionNote')}</span>
                  </label>
                )}


                <label className={label}>
                  {t('agents.permissions.workingDir')}
                  <input
                    className={field}
                    aria-label={t('agents.permissions.workingDir')}
                    placeholder={t('agents.permissions.workingDirPlaceholder')}
                    value={draft.workingDir}
                    onChange={(e) => setDraft({ ...draft, workingDir: e.target.value })}
                  />
                </label>

                {selected && isAdmin && (
                  <label className={label}>
                    {t('agents.permissions.ownerLabel')}
                    <select
                      className={field}
                      aria-label={t('agents.permissions.ownerLabel')}
                      value={draft.ownerAccountId ?? ''}
                      onChange={(e) => setDraft({ ...draft, ownerAccountId: e.target.value || null })}
                    >
                      <option value="">{t('agents.permissions.ownerNone')}</option>
                      {humanAccounts.map((a) => (
                        <option key={a.id} value={a.id}>{a.handle}</option>
                      ))}
                    </select>
                    <span className="text-meta text-fg-subtle">{t('agents.permissions.ownerNote')}</span>
                  </label>
                )}

                {!isAdmin && selected && (
                  <div className="rounded-row border border-border bg-surface p-3">
                    <div className="text-meta text-fg-subtle">
                      {draft.ownerAccountId
                        ? t('agents.permissions.ownerReadOnly', { handle: accounts[draft.ownerAccountId]?.handle ?? '?' })
                        : t('agents.permissions.ownerReadOnlyNone')}
                    </div>
                    {/* admin 전용 필드의 **값**은 숨길 것이 아니다 — 숨기면 소유자는 자기 에이전트가
                        읽기 전용인지도 모른 채 부른다. 바꿀 수 없다는 것만 분명히 한다. */}
                    <div className="mt-1 text-meta text-fg-subtle">
                      {t('agents.permissions.mentionReadOnlyValue', { value: draft.mentionPermission })}
                    </div>
                  </div>
                )}

                </FieldGroup>
              )}

                </>}
                secondary={selected && (isAdmin || isOwner) ? (<>
              {/* 스펙 2026-09-20 §6: 누가 깨울 수 있고 무슨 자격증명을 쥐나. 배정 뒤에 두는 이유는
                  personal 자격증명이 배정을 제한하기 때문이다(소유자 자신의 오퍼레이터에만). */}
              {selected && (isAdmin || isOwner) && (
                <AgentScopeSection
                  agent={selected}
                  agents={agents}
                  disabled={busy}
                  {...(onOpenSection ? { onOpenSection } : {})}
                  onUpdated={(updated) => {
                    setSelected(updated);
                    setAgents((prev) => prev.map((x) => (x.id === updated.id ? withHarnessSet(x, updated) : x)));
                  }}
                />
              )}

              {/* 087: 다른 에이전트가 부르며 고를 수 있는 (모델·effort). 서버 문이 사람·**소유자**라서
                  admin 이어도 소유자가 아니면 그리지 않는다(저장이 403 owner_only). */}
              {selected && myId !== undefined && selected.ownerAccountId === myId && (
                <AgentPickableSection agent={selected} disabled={busy} />
              )}

                </>) : undefined}
              />

              {/* 옛 러너 토큰(결정 harkroom 스레드 c4f4dab4). 러너는 오퍼레이터 토큰으로 서고 발급은 닫혔다 —
                  **살아 있는 것이 있을 때만** 그것을 지우는 자리로 선다. 0개면 칸 자체가 없다. 폐기된 줄은
                  보이지 않는다(할 일이 없는 줄이다). 못 읽었으면 그 사실을 말한다 — 숨기면 지울 토큰이 있는데
                  칸이 사라진다. 「없다 — 새로 발급하라」 안내는 지웠다(security 조건 b): 다 폐기한 사람에게
                  쓸모없는 토큰을 다시 찍으라고 시켰다. */}
              {selected && (isAdmin || isOwner) && (pats === 'error' || livePats.length > 0) && (
                <div className="rounded-row border border-border p-3" data-testid="legacy-pats">
                  <div className="text-meta font-medium text-fg-muted">{t('agents.pat.heading')}<ImmediateBadge label={t('agents.detail.immediate')} /></div>
                  {pats === 'error' ? (
                    <div className="mt-2 text-meta text-danger" role="alert">{t('agents.pat.listFailed')}</div>
                  ) : (
                    <>
                      <p className="mt-1 text-meta text-fg-muted">{t('agents.pat.legacyNote')}</p>
                      <div className="mt-2 space-y-2">
                        {livePats.map((p) => (
                          <div key={`${p.label}:${p.createdAt}`} className="flex items-center justify-between rounded-row bg-surface px-2 py-1.5">
                            <div className="text-meta">
                              <span className="font-medium">{p.label}</span>
                              <span className="ml-2 text-fg-muted">
                                {dateText(p.createdAt, locale)}
                              </span>
                            </div>
                            {revoking === p.label ? (
                              <div className="flex items-center gap-1">
                                <button
                                  className="rounded-row border border-danger-border bg-danger-surface px-1.5 py-0.5 text-meta text-danger"
                                  onClick={() => void revokePat(p.label)}
                                >
                                 {t('agents.pat.revokeConfirm')}
                                </button>
                                <button
                                  className="px-1.5 py-0.5 text-meta text-fg-subtle"
                                  onClick={() => setRevoking(null)}
                                >
                                 {t('agents.pat.revokeCancel')}
                                </button>
                              </div>
                            ) : (
                              <button
                                className="text-meta text-danger hover:underline"
                                onClick={() => setRevoking(p.label)}
                              >
                                {t('agents.pat.revoke')}
                              </button>
                            )}
                          </div>
                        ))}
                      </div>
                      <div className="mt-2">
                        <button
                          data-testid="pat-revoke-all"
                          className="rounded-row border border-danger-border bg-danger-surface px-2 py-1 text-meta font-medium text-danger disabled:opacity-50"
                          disabled={busy}
                          onClick={() => setConfirmingRevokeAll(true)}
                        >
                          {t('agents.pat.revokeAll', { n: String(livePats.length) })}
                        </button>
                      </div>
                    </>
                  )}
                </div>
              )}
            </div>

            <div {...detailPanel('memory')}>
              {selected && (isAdmin || isOwner) && (
                <div className="rounded-row border border-border p-3">
                  <div className="flex items-baseline justify-between gap-2">
                    <div className="text-meta font-medium text-fg-muted">{t('agents.memory.heading')}</div>
                    {memoryAll !== null && memoryAll.length > 0 && (
                      <div
                        data-testid="memory-count"
                        title={memoryNearLimit ? t('agents.memory.limitNote') : undefined}
                        className={`text-meta ${memoryNearLimit ? 'text-warning' : 'text-fg-subtle'}`}
                      >
                        {t('agents.memory.count', {
                          n: memoryParts!.active.length, max: MAX_MEMORY_ITEMS_PER_ACCOUNT,
                        })}
                        {memoryParts!.archived.length > 0 && (
                          <span data-testid="memory-archived-count">
                            {` · ${t('agents.memory.archivedCount', { n: memoryParts!.archived.length })}`}
                          </span>
                        )}
                      </div>
                    )}
                  </div>
                  <AgentMemoryCleanup
                    key={selected.id}
                    agentId={selected.id}
                    harness={selected.harness}
                    apiKey={providerLane.present && providerLane.lane !== null}
                    archived={memoryParts?.archived.length ?? 0}
                    onReverted={() => loadMemories(selected, true)}
                  />
                  {/* 읽기·삭제만이다. 편집을 넣지 않는 이유(#139): 사람이 고쳐도 에이전트가
                      다음 턴에 덮어쓰면 **사람은 자기 수정이 왜 사라졌는지 알 수 없다.** */}
                  <div className="mt-2 space-y-2">
                    {memories === null && <div className="text-meta text-fg-muted">{t('agents.memory.loading')}</div>}
                    {memories === 'error' && (
                      <div role="alert" className="text-meta text-danger">{t('agents.memory.failed')}</div>
                    )}
                    {memoryAll !== null && memoryAll.length === 0 && (
                      <div className="text-meta text-fg-muted">{t('agents.memory.empty')}</div>
                    )}

                    {/*
                      건강 띠와 「정리할 것」 칩(#1186 audit). 숫자는 위 머리의 N/200 과 같은 셈이고,
                      칩 숫자는 **기억 수**다(lib `cleanupChips`). 0 인 칩은 그리지 않는다.
                    */}
                    {memoryParts && memoryParts.active.length > 0 && (
                      <div data-testid="memory-health" className="flex flex-wrap items-center gap-x-3 gap-y-1 text-meta text-fg-subtle">
                        <span>
                          {t('agents.memory.journalCount', {
                            n: memoryParts.active.filter((m) => m.kind === 'journal').length,
                            max: MAX_JOURNAL_MEMORIES_PER_ACCOUNT,
                          })}
                        </span>
                        <span>{t('agents.memory.usedRecently', { n: usedWithin(memoryParts.active, 7, Date.now()) })}</span>
                      </div>
                    )}
                    {memoryChips.length > 0 && (
                      <div data-testid="memory-chips" className="flex flex-wrap items-center gap-1" role="group" aria-label={t('agents.memory.cleanupHeading')}>
                        <span className="mr-1 text-meta font-medium text-fg-muted">{t('agents.memory.cleanupHeading')}</span>
                        {memoryChips.map((c) => (
                          <button
                            key={c.key}
                            data-testid={`memory-chip-${c.key}`}
                            aria-pressed={memChip === c.key}
                            className={`rounded-row border px-1.5 text-meta ${
                              memChip === c.key ? 'border-warning-border bg-warning-surface text-warning' : 'border-border text-fg-muted'
                            }`}
                            onClick={() => setMemChip((prev) => (prev === c.key ? null : c.key))}
                          >
                            {`${t(`agents.memory.chip.${c.key}`)} ${chipCount(c)}`}
                          </button>
                        ))}
                      </div>
                    )}
                    {/*
                      「정리 맡기기」(PR 5). 합치기·증류처럼 판단이 필요한 일은 그 에이전트에게 DM 으로 맡긴다.
                      초안에는 **이름과 범위만** 싣고 본문은 싣지 않는다(lib `cleanupRequestBody`). 보낸 뒤에도
                      이 탭에 머문다 — 사람은 하던 정리를 이어 가고, 답은 DM 에 온다.
                    */}
                    {memoryParts && memoryParts.active.length > 0 && memCleanup === null && (
                      <button
                        data-testid="memory-cleanup-open"
                        className="rounded-row border border-border bg-surface px-1.5 text-meta text-fg-muted"
                        onClick={() => setMemCleanup(CLEANUP_SCOPES.filter((sc) => (
                          sc === 'picked' ? memoryPickedActive.length > 0 : memoryCleanupSlugs[sc].length > 0)))}
                      >
                        {t('agents.memory.cleanupOpen', { handle: selected.handle })}
                      </button>
                    )}
                    {memCleanup === null && memCleanupSent?.agentId === selected.id && (
                      <span data-testid="memory-cleanup-sent" className="ml-2 text-meta text-fg-subtle">
                        {t('agents.memory.cleanupSentAgo', { ago: agoLabel(memCleanupSent.at, Date.now(), locale, t) })}
                      </span>
                    )}
                    {memCleanup !== null && (
                      <div data-testid="memory-cleanup-sheet" className="space-y-2 rounded-row border border-border bg-surface p-2">
                        <div className="text-meta font-semibold">{t('agents.memory.cleanupTitle', { handle: selected.handle })}</div>
                        <div className="text-meta text-fg-subtle">{t('agents.memory.cleanupNote')}</div>
                        {memoryCleanupBlocked && (
                          <div data-testid="memory-cleanup-blocked" role="note" className="text-meta text-warning">
                            {t('agents.memory.cleanupBlocked', { handle: selected.handle })}
                          </div>
                        )}
                        <div className="flex flex-col gap-0.5">
                          {CLEANUP_SCOPES.map((sc) => {
                            const n = memoryCleanupSlugs[sc].length;
                            return (
                              <label key={sc} className={`flex items-baseline gap-2 text-meta ${n === 0 ? 'text-fg-subtle' : ''}`}>
                                <input
                                  type="checkbox"
                                  data-testid={`memory-cleanup-scope-${sc}`}
                                  disabled={n === 0}
                                  checked={n > 0 && memCleanup.includes(sc)}
                                  onChange={() => setMemCleanup((prev) => (prev ? toggleIn(prev, sc) as CleanupScope[] : prev))}
                                />
                                <span>{t(`agents.memory.cleanupScope.${sc}`)}</span>
                                <span className="text-fg-subtle">{n}</span>
                              </label>
                            );
                          })}
                        </div>
                        {memoryCleanupBody && (
                          // 본문 글꼴로, 끝까지 — 맨 끝 절차 문구가 사람이 무엇을 시키는지 확인할 문장이다(nit 1).
                          <div data-testid="memory-cleanup-preview" className="rounded-sm bg-surface-sunken p-1.5 font-sans text-meta whitespace-pre-wrap break-words text-fg-muted">
                            {memoryCleanupBody}
                          </div>
                        )}
                        <div className="flex gap-1">
                          <button
                            data-testid="memory-cleanup-send"
                            className="rounded-row border border-border bg-surface-agent px-2 text-meta text-fg-agent disabled:opacity-50"
                            disabled={memCleanupBusy || memoryCleanupBlocked || !memCleanup.some((sc) => memoryCleanupSlugs[sc].length > 0)}
                            onClick={memoryCleanupSend}
                          >
                            {t('agents.memory.cleanupSend', { handle: selected.handle })}
                          </button>
                          <button className="rounded-row border border-border px-2 text-meta text-fg-muted" onClick={() => { setMemCleanup(null); setMemCleanupError(null); }}>
                            {t('agents.memory.cancelEdit')}
                          </button>
                          {memCleanupError && (
                            <span data-testid="memory-cleanup-error" role="alert" className="self-center text-meta text-danger">{memCleanupError}</span>
                          )}
                        </div>
                      </div>
                    )}
                    {memNotice && (
                      <div
                        data-testid="memory-notice"
                        role="status"
                        className={`text-meta ${memNotice.tone === 'warn' ? 'text-warning' : 'text-fg-muted'}`}
                      >
                        {memNotice.text}
                        {/* 답이 오는 DM 으로 가는 길 — 이 탭은 그대로 두고 새 창으로 연다(nit 2). */}
                        {memNotice.dmId && (
                          <button
                            data-testid="memory-notice-open-dm"
                            className="ml-2 underline decoration-dotted"
                            onClick={() => openWindow({ kind: 'channel', channelId: memNotice.dmId! })}
                          >
                            {t('agents.memory.cleanupOpenDm')}
                          </button>
                        )}
                      </div>
                    )}
                    {memPicked.length > 0 && (
                      <div data-testid="memory-picked-bar" className="flex flex-wrap items-center gap-2 rounded-row border border-border bg-surface-sunken px-2 py-1">
                        <span className="text-meta font-medium">{t('agents.memory.picked', { n: memPicked.length })}</span>
                        {memoryPickedHidden > 0 && (
                          <span data-testid="memory-picked-hidden" className="text-meta text-warning">
                            {t('agents.memory.pickedHidden', { n: memoryPickedHidden })}
                          </span>
                        )}
                        {memoryPickedActive.length > 0 && (
                          <button
                            data-testid="memory-archive-picked"
                            className={`rounded-row border px-1.5 text-meta ${
                              memoryOverflow > 0 ? 'border-warning-border bg-warning-surface text-warning' : 'border-border text-fg-muted'
                            }`}
                            disabled={memBusy}
                            onClick={() => memoryBatch('archive', memoryPickedActive)}
                          >
                            {t(memoryOverflow > 0 ? 'agents.memory.archivePickedAnyway' : 'agents.memory.archivePicked', { n: memoryPickedActive.length })}
                          </button>
                        )}
                        {memoryPickedArchived.length > 0 && (
                          <button
                            data-testid="memory-unarchive-picked"
                            className="rounded-row border border-border px-1.5 text-meta text-fg-muted"
                            disabled={memBusy}
                            onClick={() => memoryBatch('unarchive', memoryPickedArchived)}
                          >
                            {t('agents.memory.unarchivePicked', { n: memoryPickedArchived.length })}
                          </button>
                        )}
                        <button className="ml-auto text-meta text-fg-muted" onClick={() => setMemPicked([])}>
                          {t('agents.memory.clearPicks')}
                        </button>
                        {memoryOverflow > 0 && (
                          <div data-testid="memory-archive-overflow" className="w-full text-meta text-warning">
                            {t('agents.memory.archiveOverflow', { n: memoryOverflow, max: MAX_ARCHIVED_MEMORIES })}
                          </div>
                        )}
                      </div>
                    )}

                    {/*
                      `core` 는 목록에 서지 않는다. **매 턴 통째로 프롬프트에 실리는 것은
                      이것뿐**이고 나머지는 필요할 때만 열리므로, 같은 줄에 두면 화면이 그
                      차이를 말하지 않게 된다. 강조색을 쓰지 않는 이유(#488 B2): 이 카드는
                      나를 막지 않는다 — 에이전트의 것을 가리키는 축(`surface-agent`)이 제자리다.
                    */}
                    {memorySplit?.core && (
                      <div
                        data-testid="memory-core"
                        className="rounded-row border border-border-agent bg-surface-agent px-2 py-1.5"
                      >
                        <div className="flex items-baseline gap-2">
                          <button
                            className="flex min-w-0 flex-1 items-baseline gap-2 text-left"
                            aria-expanded={openSlugs.includes(memorySplit.core.slug)}
                            aria-label={t(
                              openSlugs.includes(memorySplit.core.slug)
                                ? 'agents.memory.collapse' : 'agents.memory.expand',
                              { slug: memorySplit.core.slug },
                            )}
                            onClick={() => setOpenSlugs((prev) => toggleIn(prev, 'core'))}
                          >
                            <span aria-hidden="true" className="flex-none text-meta text-fg-agent">
                              {openSlugs.includes(memorySplit.core.slug) ? '▾' : '▸'}
                            </span>
                            <span className="flex-none text-meta font-medium">{memorySplit.core.slug}</span>
                            <span className="flex-none rounded-full border border-border-agent px-1.5 text-meta text-fg-agent">
                              {t('agents.memory.coreTag')}
                            </span>
                            {/* core 는 칩에서 빠지므로(lib `cleanupChips`) 걸린 판이면 카드가 직접 말한다. */}
                            {memorySplit.core.flaggedAt && (
                              <span data-testid="memory-flag-badge" className="flex-none rounded-sm bg-warning-surface px-1 text-meta text-warning">
                                {t('agents.memory.flaggedTag')}
                              </span>
                            )}
                            <span className="min-w-0 flex-1 truncate text-meta text-fg-subtle">
                              {memorySummary(memorySplit.core.value)}
                            </span>
                          </button>
                          {memoryDelete(memorySplit.core.slug, selected.id)}
                        </div>
                        {/* 길이가 곧 매 턴의 비용이다 — 게이지가 그것을 수가 아니라 자리로 말한다. */}
                        <div className="mt-1.5 flex items-center gap-2">
                          <div className="h-1 flex-1 overflow-hidden rounded-full bg-border">
                            <div
                              className={`h-full rounded-full ${
                                memorySplit.core.value.length >= MAX_CORE_MEMORY_LENGTH * 0.9
                                  ? 'bg-warning' : 'bg-fg-agent'
                              }`}
                              style={{
                                width: `${Math.min(100, Math.round(
                                  (memorySplit.core.value.length / MAX_CORE_MEMORY_LENGTH) * 100,
                                ))}%`,
                              }}
                            />
                          </div>
                          <span className="flex-none text-meta text-fg-subtle">
                            {t('agents.memory.charsOfMax', {
                              n: memorySplit.core.value.length.toLocaleString(locale),
                              max: MAX_CORE_MEMORY_LENGTH.toLocaleString(locale),
                            })}
                          </span>
                        </div>
                        <div className="mt-1 text-meta text-fg-subtle">{t('agents.memory.coreNote')}</div>
                        {openSlugs.includes(memorySplit.core.slug) && (
                          <div className="mt-1">
                            <MemoryDetail agentId={selected.id} entry={memorySplit.core} onChanged={() => loadMemories(selected, true)} />
                          </div>
                        )}
                      </div>
                    )}

                    {/*
                      목록/상세 두 칸(PR 4). 갈림은 창이 아니라 이 칸의 실제 폭(`memWide`)으로 한다. 좁으면 상세는
                      고른 줄 아래에 펼친다.
                    */}
                    <div ref={memLayoutRef}>
                    <div className={memWide ? 'grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)] items-start gap-2' : ''}>
                    <div className="min-w-0 space-y-2">
                    {/* 남은 것이 모두 보관됐어도 보관함을 찾을 수 있게 검색창은 둘 중 하나만 있어도 선다. */}
                    {memorySplit && (memorySplit.rest.length > 0 || memoryParts!.archived.length > 0) && (
                      <>
                        <div className="flex flex-wrap items-center gap-2">
                          <input
                            className="min-w-0 flex-1 rounded-row border border-border bg-field px-2 py-1 text-meta"
                            value={memQuery}
                            placeholder={t('agents.memory.search')}
                            aria-label={t('agents.memory.search')}
                            onChange={(e) => setMemQuery(e.target.value)}
                          />
                          {/* 두 축뿐이라 고르는 자리를 접지 않는다 — 셀렉트로 두면 지금 무엇으로
                              정렬돼 있는지를 누르기 전에는 알 수 없다. */}
                          <div className="flex flex-none overflow-hidden rounded-row border border-border" role="group" aria-label={t('agents.memory.sortLabel')}>
                            {(['recent', 'name'] as const).map((k) => (
                              <button
                                key={k}
                                aria-pressed={memSort === k}
                                className={`px-2 py-1 text-meta ${
                                  memSort === k ? 'bg-surface-sunken font-medium' : 'text-fg-muted'
                                }`}
                                onClick={() => setMemSort(k)}
                              >
                                {t(k === 'recent' ? 'agents.memory.sortRecent' : 'agents.memory.sortName')}
                              </button>
                            ))}
                          </div>
                        </div>

                        {memorySplit.rest.length > 0 && (
                        <div className="overflow-hidden rounded-row border border-border">
                          {/*
                            **"없다" 와 다르다** — 이 검색어에 걸리는 것이 없을 뿐이다. 보관함에만 걸렸으면
                            그렇게 말한다 — "결과 없음" 바로 아래에 결과가 보이면 화면이 스스로 어긋난다.
                          */}
                          {memoryVisible.length === 0 && (
                            <div data-testid="memory-no-match" className="px-2 py-1 text-meta text-fg-muted">
                              {memoryArchived.length > 0 && memorySearching
                                ? t('agents.memory.noMatchActive', { n: memoryArchived.length })
                                : t('agents.memory.noMatch')}
                            </div>
                          )}
                          {memoryKindSections.map((sec) => (
                            <div key={sec.kind} data-testid={`memory-section-${sec.kind}`} className="border-t border-border first:border-t-0">
                              {/* 칸 머리가 그 안의 접두어 묶음 머리보다 약하면 위계가 뒤집힌다(nit 2). */}
                              <div className="flex items-baseline gap-2 bg-surface-sunken px-2 py-0.5 text-meta font-semibold text-fg">
                                <span>{t(`agents.memory.section.${sec.kind}`)}</span>
                                <span className="ml-auto font-normal">{t('agents.memory.groupCount', { n: sec.count })}</span>
                              </div>
                          {sec.rows.map((row) => {
                            if (row.kind === 'item') return memoryRow(row.item, false);
                            const groupKey = `${sec.kind}:${row.group.key}`;
                            const openGroup = memorySearching || openGroups.includes(groupKey);
                            return (
                              <div key={groupKey} className="border-t border-border">
                                <button
                                  data-testid={`memory-group-${row.group.key}`}
                                  className="flex w-full items-baseline gap-2 bg-surface-agent px-2 py-1 text-left text-fg-agent"
                                  aria-expanded={openGroup}
                                  aria-label={t(
                                    openGroup ? 'agents.memory.groupCollapse' : 'agents.memory.groupExpand',
                                    { key: row.group.key },
                                  )}
                                  onClick={() => setOpenGroups((prev) => toggleIn(prev, groupKey))}
                                >
                                  <span aria-hidden="true" className="flex-none text-meta">{openGroup ? '▾' : '▸'}</span>
                                  <span className="text-meta font-medium">{`${row.group.key}…`}</span>
                                  <span className="ml-auto flex-none text-meta">
                                    {t('agents.memory.groupCount', { n: row.group.items.length })}
                                  </span>
                                </button>
                                {openGroup && row.group.items.map((m) => memoryRow(m, true))}
                              </div>
                            );
                          })}
                            </div>
                          ))}
                        </div>
                        )}
                      </>
                    )}

                    {/*
                      보관된 것(서버 097)은 에이전트 목록·recall·상한에서 빠진다 — 그래서 위 목록과
                      숫자에 섞지 않고 맨 아래 접힌 칸에 둔다. 검색 중에는 걸린 것만 연 채로 보인다.
                    */}
                    {memoryArchived.length > 0 && (
                      <div data-testid="memory-archived" className="overflow-hidden rounded-row border border-border">
                        <button
                          className="flex w-full items-baseline gap-2 px-2 py-1 text-left text-fg-muted"
                          aria-expanded={memorySearching || openGroups.includes(ARCHIVED_GROUP)}
                          aria-label={t(
                            memorySearching || openGroups.includes(ARCHIVED_GROUP)
                              ? 'agents.memory.archivedCollapse' : 'agents.memory.archivedExpand',
                          )}
                          onClick={() => setOpenGroups((prev) => toggleIn(prev, ARCHIVED_GROUP))}
                        >
                          <span aria-hidden="true" className="flex-none text-meta">
                            {memorySearching || openGroups.includes(ARCHIVED_GROUP) ? '▾' : '▸'}
                          </span>
                          <span className="text-meta font-medium">{t('agents.memory.archivedHeading')}</span>
                          <span className="ml-auto flex-none text-meta">
                            {t('agents.memory.groupCount', { n: memoryArchived.length })}
                          </span>
                        </button>
                        {(memorySearching || openGroups.includes(ARCHIVED_GROUP)) && (
                          <>
                            <div className="border-t border-border px-2 py-1 text-meta text-fg-subtle">
                              {t('agents.memory.archivedNote')}
                            </div>
                            {memoryArchived.map((m) => memoryRow(m, true, true))}
                          </>
                        )}
                      </div>
                    )}
                    </div>
                    {memWide && memorySelectedEntry && (
                      <div className="sticky top-0 min-w-0">{memoryDetailPane(memorySelectedEntry, selected.id)}</div>
                    )}
                    </div>
                    </div>
                  </div>
                </div>
              )}
            </div>

            {/* #176: 목록 조회가 실패하면 마지막 활동도 presence 도 알 수 없다 — 그때 빈 화면을
                그리면 '에이전트가 없다'와 '못 읽었다'가 같아진다. 위 PAT 로더가 실패를
                `setPats([])` 로 삼키는데, 그것을 따라 하지 않는다. role 을 주는 이유: 색만으로
                는 스크린리더에 아무 말도 하지 않는다. */}
            {error && (
              // 문장과 명령을 한 덩어리로 묶는다 — 따로 두면 부모의 간격만큼 벌어져 남남으로 보인다.
              <div>
                <p role="alert" className="text-meta text-danger">{error}</p>
                {errorCommand?.forError === error && <CommandLine command={errorCommand.command} />}
              </div>
            )}


          </SettingsWrap>
          </div>

          {/*
            **저장 바**(designer A3). 고른 에이전트에서는 **바뀐 것이 있을 때만** 서고 그 수를 말한다 —
            전에는 고친 것이 없어도 [Save changes] 가 같은 모양으로 떠 있어 무엇이 저장 대기인지
            알 수 없었다. 칸마다 있던 [Save]·[Save list] 는 여기로 모였다(`pendingEdits.tsx`).
            새 에이전트 만들기는 만들 단추가 하나뿐이라 그대로 늘 선다.
          */}
          {(!selected || pendingTotal > 0) && (
            <footer
              data-testid={selected ? 'agent-save-bar' : undefined}
              className="border-t border-border"
            >
            <SettingsWrap layout="cards" className="flex items-center gap-2 py-3">
              {selected && (
                <span data-testid="agent-save-count" className="text-meta text-fg-muted">
                  {t('agents.detail.pendingCount', { n: String(pendingTotal) })}
                </span>
              )}
              {/* 저장하지 못한 것(designer A3 수정 b). 오류 줄은 칸 자리에 그대로 두고, 바는 **어느 탭인지만**
                  가리킨다 — 그 칸이 안 보이는 탭에 있으면 사람에게는 바만 남기 때문이다. */}
              {selected && saveFailed && (
                <span role="alert" data-testid="agent-save-failed" className="flex items-center gap-1 text-meta text-danger">
                  {t('agents.detail.saveFailedCount', { n: String(saveFailed.n) })}
                  {saveFailed.tab !== detailTab && (
                    <button
                      data-testid="agent-save-failed-goto"
                      className="rounded-row px-1 underline hover:bg-surface-hover"
                      onClick={() => setDetailTab(saveFailed.tab)}
                    >
                      {t('agents.detail.saveFailedGoto', { tab: t(DETAIL_TAB_LABEL[saveFailed.tab]) })}
                    </button>
                  )}
                </span>
              )}
              {selected && (
                <Button variant="secondary" disabled={busy} onClick={revertAll}>
                  {t('agents.detail.revert')}
                </Button>
              )}
              <Button
                variant="primary"
                disabled={busy || draft === null}
                onClick={() => void (selected ? saveAll() : submit())}
              >
                {selected ? t('agents.detail.save') : t('agents.detail.submitNew')}
              </Button>
              {/* 만들기 단추가 하는 일이 늘었다 — API 키로 만들 때만 네 단계를 미리 보인다(n19 designer ④). */}
              {!selected && draft !== null && runHere && typeof localOperator === 'object' && localOperator !== null
                && LANE_HARNESSES.includes(draft.harness) && (createLane.mode === 'apiKey' || LANE_ONLY_HARNESSES.includes(draft.harness)) && (
                createLaneSelection({ ...createLane, mode: 'apiKey' }, myLaneSecrets)
                  ? <span className="text-meta text-fg-subtle" data-testid="create-lane-steps">{t('agents.lane.createSteps')}</span>
                  // 다 차지 않았으면 무엇이 빠졌는지 경고색으로(designer n2). 단추를 눌러도 같은 말로 막는다(`submit`).
                  : <span className="text-meta text-warning" data-testid="create-lane-steps">{t('agents.lane.createIncomplete')}</span>
              )}
            </SettingsWrap>
            </footer>
          )}
        </div>
      {createdToastEl}
      {confirmingRevokeAll && selected && (
        <ConfirmDialog
          title={t('agents.pat.revokeAllTitle', { count: livePats.length })}
          detail={t('agents.pat.revokeAllDetail')}
          detailKind="note"
          confirmLabel={t('agents.pat.revokeAllConfirm')}
          cancelLabel={t('agents.pat.revokeCancel')}
          danger
          busy={busy}
          onConfirm={() => void revokeAllPats()}
          onCancel={() => setConfirmingRevokeAll(false)}
        />
      )}
      {leaving && (
        <ConfirmDialog
          title={t('agents.detail.leaveTitle', { n: String(pendingTotal) })}
          detail={t('agents.detail.leaveNote')}
          detailKind="note"
          confirmLabel={t('agents.detail.leaveDiscard')}
          cancelLabel={t('agents.detail.leaveStay')}
          danger
          busy={busy}
          extraLabel={t('agents.detail.leaveSave')}
          // 저장하고 나간다(designer n2). 하나라도 못 저장하면 떠나지 않는다 — 실패를 말할 자리(바)가
          // 이 화면에 있다.
          onExtra={() => {
            const go = leaving.go;
            void saveAll().then((ok) => { setLeaving(null); if (ok) go(); });
          }}
          onConfirm={() => { const go = leaving.go; setLeaving(null); go(); }}
          onCancel={() => setLeaving(null)}
        />
      )}
    </div>
    </PendingEditsContext.Provider>
  );
}

/**
 * 상세의 한 묶음(identity 문서 Task 15-3). 프로필 · 실행 · 권한 셋뿐이다.
 *
 * 전에는 아홉 필드가 한 줄로 흘러 **무엇이 무엇과 묶이는지** 알 수 없었다 — 문서가
 * "이 화면 위계 혼란"이라고 부른 것의 절반이 여기서 나온다(나머지 절반이 워크스페이스
 * 기본값이었고 그것은 Task 16 이 뺐다).
 */
function FieldGroup({ title, note, children }: {
  title: string; note: string; children: React.ReactNode;
}) {
  return (
    <section className="space-y-3">
      <div>
        <h3 className="text-body font-semibold text-fg">{title}</h3>
        <p className="text-meta text-fg-subtle">{note}</p>
      </div>
      {children}
    </section>
  );
}

/**
 * 개요의 「한눈에」 — 다른 탭이 이미 가진 값만 한 줄씩 적고, 누르면 그 탭으로 간다(설정 폭 시안 v1,
 * designer #1256 nit 2: 러너 카드 오른쪽이 비던 자리). **새로 불러오는 값은 없다** — 기억 개수는 기억 탭을
 * 이미 열었을 때만 「항목 N개」이고, 아니면 「—」다(0 으로 적으면 「없다」로 읽힌다).
 */
function AgentAtAGlance({ agent, operatorName, mergeCount, memoryCount, onOpen }: {
  agent: AgentView;
  operatorName: string | null;
  mergeCount: MergeCount | undefined;
  /** 기억 탭이 **이미** 불러 둔 이 에이전트의 항목 수. 아직 안 열었으면 null → 「—」(designer #1263 nit 2). */
  memoryCount: number | null;
  onOpen: (tab: AgentDetailTab) => void;
}) {
  const t = useT();
  const dflt = t('agents.run.harnessDefault');
  const rows: Array<{ tab: AgentDetailTab; value: string }> = [
    { tab: 'profile', value: agent.displayName || agent.handle },
    {
      tab: 'run',
      value: [agent.model ?? dflt, agent.effort ?? dflt, agent.assignment ? (operatorName ?? '?') : t('agents.glance.unassigned')].join(' · '),
    },
    {
      tab: 'permissions',
      value: mergeCount
        ? `${agent.mentionPermission} · ${t('agents.glance.merge', { n: String(mergeCount.repos + mergeCount.orgs) })}`
        : agent.mentionPermission,
    },
    { tab: 'memory', value: memoryCount === null ? '—' : t('agents.glance.memory', { n: String(memoryCount) }) },
  ];
  return (
    <section data-testid="agent-glance" className="rounded-row border border-border p-3">
      <h3 className="text-meta font-medium text-fg-muted">{t('agents.glance.heading')}</h3>
      <div className="mt-2 grid grid-cols-1 gap-2 @min-[480px]/settings:grid-cols-2">
        {rows.map(({ tab, value }) => (
          <button
            key={tab}
            type="button"
            data-testid={`agent-glance-${tab}`}
            className="min-w-0 rounded-row border border-border bg-surface px-3 py-2 text-left hover:bg-surface-hover"
            onClick={() => onOpen(tab)}
          >
            <span className="flex items-baseline justify-between gap-2">
              <span className="text-meta text-fg-subtle">{t(DETAIL_TAB_LABEL[tab])}</span>
              <span aria-hidden className="text-meta text-accent">→</span>
            </span>
            <span className="block truncate text-meta text-fg-muted">{value}</span>
          </button>
        ))}
      </div>
    </section>
  );
}

/**
 * **daemon 이 직접 확인한 것**을 상세에 적는다(`#443`, 정본 문서 3단계).
 *
 * ## 이 컴포넌트가 하는 일은 그리기뿐이다
 *
 * 무엇을 적을지·무엇을 적지 않을지는 전부 `lib/daemonFacts.ts` 가 정한다. 그 파일이
 * 지키는 규율 셋(없는 것을 그리지 않는다 · 사실만 적고 판정하지 않는다 · 종료 요청은
 * 누가 했는지 함께 적는다)을 여기서 다시 판정하면 회귀선이 렌더를 거쳐야만 그것을 잴 수
 * 있고, 그러면 규율이 깨졌을 때 무엇이 깨졌는지가 문구 대조로만 드러난다.
 *
 * ## 행이 하나도 없으면 **구획 자체가 없다**
 *
 * daemon 이 이 에이전트를 모르거나(장부에 없다) 옛 daemon 이라 아무 필드도 안 보내면
 * 빈 배열이 온다. 그때 제목만 남겨 두면 *"daemon 이 직접 확인한 것: (없음)"* 이 되고,
 * 사람은 그것을 "daemon 이 확인해 봤는데 아무것도 아니었다"로 읽는다 — 사실은 **묻지
 * 못했거나 daemon 이 그 질문을 모른다**다(규칙 06).
 *
 * ## 시각 파싱이 여기 있는 이유
 *
 * 서버는 ISO 문자열을 주고 `daemonFacts` 는 ms 를 받는다. 파싱을 순수 함수 안에 넣으면
 * 그 함수가 파싱 실패를 문구로 꾸미기 시작한다 — 여기서 `NaN` 이면 `null` 로 접어
 * "그 사실은 없다"로 다룬다. 못 읽은 시각을 지어낸 시각으로 그리는 것보다 낫다.
 */
function DaemonFacts({ runner, stopRequestedAt, stopAckedAt }: {
  runner: ObservedRunner | undefined;
  stopRequestedAt: string | null;
  stopAckedAt: string | null;
}) {
  // 이 컴포넌트가 사전에서 꺼내는 것은 **제목 하나뿐**이다 — 행의 라벨·값은
  // `lib/daemonFacts.ts` 가 정하고, 그 파일은 이 PR 의 범위 밖이다(`en.ts` 머리말).
  const t = useT();
  const locale = useLocale();
  const ms = (iso: string | null): number | null => {
    if (iso === null) return null;
    const parsed = Date.parse(iso);
    return Number.isNaN(parsed) ? null : parsed;
  };
  const rows = daemonFactRows(runner, {
    requestedAtMs: ms(stopRequestedAt),
    ackedAtMs: ms(stopAckedAt),
  }, Date.now(), locale, t);
  if (rows.length === 0) return null;

  return (
    <div className="mt-2" data-testid="daemon-facts">
      {/* 제목이 **출처를 말한다**. 이 절의 다른 문장들은 이 앱이 하는 일을 말하는데,
          이 표만은 daemon 이 말한 것이라 그 차이가 보여야 한다 — 안 보이면 사람은
          `alive` 를 서버가 아는 사실로 오해하고, 그 오해가 `#428` 이 정직하게 적어 둔
          "실제로 종료했는지는 harkroom 가 알 수 없다"와 정면으로 어긋난다. */}
      <div className="text-meta text-fg-muted">{t('agents.runner.factsHeading')}</div>
      {/* `dl` 인 이유: 라벨과 값의 짝이다. `div` 두 개로 그리면 스크린리더가 어느 값이
          어느 라벨의 것인지 말할 수 없고, 이 표는 값만 봐서는 뜻이 안 통한다(`48127`).

          `dt`·`dd` 를 격자의 **직접 자식**으로 둔다 — 행마다 `div` 로 감싸면 그 `div` 가
          `dl` 의 자식이 되어 라벨-값 짝이 한 겹 더 깊어지고, `subgrid` 로 다시 정렬을
          맞춰야 한다. 이 저장소에 그 패턴을 쓰는 자리가 없어서 여기서 새로 만들지 않는다.
          행을 이름으로 집는 축(`data-fact`)은 `dt` 가 든다. */}
      <dl className="mt-1 grid grid-cols-[4.5rem_1fr] gap-x-2 gap-y-1 text-meta">
        {rows.map((row) => (
          <Fragment key={row.key}>
            <dt className="text-fg-subtle" data-fact={row.key}>{row.label}</dt>
            {/* 값은 등폭이다 — pid·세대·시각이 이 표의 대부분이고, 그것을 비례폭으로
                적으면 자리마다 폭이 달라 두 에이전트를 번갈아 볼 때 눈이 흔들린다. */}
            <dd className="font-mono text-fg-muted" data-fact-value={row.key}>{row.value}</dd>
          </Fragment>
        ))}
      </dl>
    </div>
  );
}

/**
 * 뒤처진 러너를 **한 번에** 새 번들로 갈아 띄우는 자리.
 *
 * ## 왜 이것이 필요한가
 *
 * 러너는 daemon 이 소유하고 앱의 수명을 넘어 산다(`#431`). 앱을 새로 설치해도 도는 러너는
 * 옛 번들 그대로이고, `RunnerLauncher.doStartOne` 은 장부에 살아 있는 러너를 보면
 * `adopted` 로 두고 새로 띄우지 않는다(중복 금지). 그래서 번들에 담긴 수정이 도는 러너에
 * 닿는 길은 **그 러너를 한 번 종료시키는 것** 하나뿐이고, 에이전트가 여럿이면 그것을
 * 하나씩 누르는 것이 곧 이 화면의 일이 된다.
 *
 * ## 개수를 이름에 넣는 이유
 *
 * "전체 재기동"만 적으면 몇 대가 끊길지 모르고 누른다. 그리고 이 조작은 진행 중인 턴을
 * 기다리므로(SIGTERM 은 graceful 이다) 되돌리기 어렵다 — 개수가 곧 영향 범위다.
 *
 * ## 0 이어도 버튼을 없애지 않는다
 *
 * 사라지면 "이 기능이 없다"로 읽힌다. 비활성 버튼 + 이유가 "전부 최신이다"라는 **사실**을
 * 말한다 — 없는 것과 할 일이 없는 것은 다르다(docs/design.md §4).
 */
function StaleRunnerBar({ agents, runnerStates, operators, t }: {
  agents: AgentView[];
  runnerStates: Record<string, { status: string } | undefined>;
  /** 오퍼레이터별 버전 — 에이전트마다 자기 배정의 값과 견준다. `null` 은 목록을 못 읽었다. */
  operators: OperatorVersions | null;
  /** 부모가 이미 든 번역기를 받는다 — 여기서 `useT` 를 다시 부를 이유가 없다(그 prop 주석). */
  t: Translate;
}) {
  /**
   * **띠에서 버튼이 사라졌다**(스펙 2026-09-20 §2). 앞 판본은 여기서 뒤처진 러너 전체를
   * 새 번들로 갈아 띄웠다 — 그 러너를 띄운 것이 이 앱이었기 때문이다. 이제 러너는
   * 오퍼레이터가 띄우고, 새 번들로 가는 길은 그 오퍼레이터를 갱신하는 것이다. 이 띠가
   * 남아 있는 이유는 **사실**이 남아서다: 어느 러너가 **자기 오퍼레이터보다** 옛 번들인지는
   * 사람이 여전히 알아야 한다(오퍼레이터가 갱신된 뒤 adopted 로 남은 러너다).
   *
   * 대상은 이 머신의 오퍼레이터 장부에 살아 있는 것(`runnerStates`)이고, 그 밖의 뒤처진
   * 러너는 `elsewhere` 로 따로 센다 — 앞 판본이 *"전부 이 번들이다"* 라고 단정하다 들킨
   * 자리다(2026-09-08 실측).
   */
  const live = new Set(
    agents
      .filter((a) => {
        const status = runnerStates[a.id]?.status;
        return status === 'running' || status === 'adopted';
      })
      .map((a) => a.id),
  );
  const { stale, unknown } = staleRunners({ agents, live, operators });
  const elsewhere = staleRunners({
    agents,
    live: new Set(agents.map((a) => a.id)),
    operators,
  }).stale.length - stale.length;

  return (
    <div className="mb-3 rounded-row border border-border p-3">
      <p className="text-meta text-fg-subtle" data-testid="stale-runners-summary">
        {operators === null
          // 오퍼레이터 목록을 못 얻었으면 비교 기준이 없다. "전부 최신이다"로 적으면 확인하지
          // 않은 것을 단정하는 셈이다.
          ? t('agents.stale.unknownOperatorVersions')
          : stale.length > 0
            ? t('agents.stale.here', { count: stale.length })
            : elsewhere > 0
              ? t('agents.stale.elsewhere', { count: elsewhere })
              : t('agents.stale.allCurrent')}
      </p>
      {/* **모르는 것을 뒤처졌다고 하지 않는다**(`runnerVersions.ts` 의 판정). */}
      {unknown.length > 0 && (
        <p className="mt-1 text-meta text-fg-subtle">
          {t('agents.stale.unknownVersion', { count: unknown.length })}
        </p>
      )}
      <p className="mt-1 text-meta text-fg-subtle">
        {emphasize(t('agents.stale.note'), { strong: t('agents.stale.noteStrong') })}
      </p>
    </div>
  );
}

/**
 * 다른 기기의 터미널에 붙여 넣을 명령 한 줄 — 고정폭 칸 + 복사 버튼(designer, #2491).
 *
 * 오류 문장 안에 섞으면 빨간 본문 글씨라 명령이 어디서 시작하는지 안 보이고, 창 너비에 따라
 * id·플래그 가운데서 줄이 갈린다. 여기서는 빈칸에서만 접고(`whitespace-pre-wrap` + 낱말 nowrap) 긴 낱말은
 * 자르지 않고 가로로 스크롤한다 — `break-all` 은 id 를 두 줄로 갈라 읽는 눈을 속인다.
 * 복사는 코드 블록과 같은 길(`lib/clipboard`)이다: 실패하면 칸을 선택해 두고 그 사실을 말한다.
 */
function CommandLine({ command }: { command: string }) {
  const t = useT();
  const codeRef = useRef<HTMLElement>(null);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const id = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(id);
  }, [copied]);
  const copy = async () => {
    const outcome = await copyText(command, codeRef.current);
    if (outcome === 'copied') {
      setCopied(true);
      return;
    }
    useActiveStore.getState().pushNotice(
      outcome === 'selected' ? t('message.code.copyFailedSelected') : t('message.code.copyFailedManual'),
    );
  };
  return (
    <div className="mt-1 flex max-w-full items-start gap-2 rounded-row border border-border bg-surface-sunken px-2 py-1" data-testid="error-command">
      <code ref={codeRef} className="min-w-0 flex-1 overflow-x-auto whitespace-pre-wrap font-mono text-meta text-fg">
        {/* 줄은 **빈칸에서만** 접는다 — 낱말마다 nowrap 을 걸지 않으면 브라우저가 id 의 `-` 뒤에서도 접는다.
            글자는 그대로라 선택·복사한 내용은 명령 한 줄과 같다. */}
        {command.split(' ').map((word, i) => (
          <Fragment key={i}>{i > 0 && ' '}<span className="whitespace-nowrap">{word}</span></Fragment>
        ))}
      </code>
      <button
        type="button"
        // 이름은 눌린 뒤에도 그대로 둔다 — 글자만 「복사됨」으로 바뀐다(코드 블록과 같은 규율).
        aria-label={t('message.code.copy')}
        onClick={() => void copy()}
        className="shrink-0 rounded-sm px-1 py-0.5 text-meta text-fg-subtle hover:bg-surface-raised hover:text-fg"
      >
        {copied ? t('message.code.copied') : t('message.code.copy')}
      </button>
    </div>
  );
}

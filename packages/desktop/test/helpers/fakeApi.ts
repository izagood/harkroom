import { vi } from 'vitest';
import type {
  InboxEntry, AccountView, AgentActivityView, AgentSessionView, AgentTeamRow, ChannelPrefRow, ChannelRow, HandleGroupRow, MeView, MessageRow, PinRow } from '@harkroom/shared';
import { CAPABILITIES } from '@harkroom/shared';
import type { ApiClient } from '../../src/lib/api';

// #186: 상태는 옵셔널이 아니라 **필수 필드**다 — fixture 도 그것을 적어야 한다.
// 기본값은 서버의 기본값과 같은 'available' 이고, 상태를 보는 테스트가 덮어쓴다.
// #181: ownerAccountId 도 필수다 — 에이전트는 null 이 정상이고, 사람 계정에도 null 이다.
// #159: 아바타도 필수 필드다. 기본은 null(사진 없음)이고, 아바타를 보는 테스트가 extra 로 덮어쓴다.
// 스펙 2026-09-20 §6: `/auth/me` 는 capability 목록까지 준다(MeView). 이 헬퍼가 그 모양을 내면
// `me` 목과 계정 목록 목이 같은 값을 쓸 수 있다 — MeView 는 AccountView 에 대입 가능하다.
export const acc = (id: string, handle: string, kind: 'human' | 'agent' = 'human', isAdmin = false,
  extra: Partial<MeView> = {}): MeView =>
  ({ id, handle, displayName: handle, kind, isAdmin, role: isAdmin ? 'admin' : 'member', disabled: false, deleted: false, status: 'available', statusText: null,
    ownerAccountId: null, avatarAttachmentId: null,
    capabilities: isAdmin ? [...CAPABILITIES] : ['operator.register'], ...extra });

// #285: 구성원 수도 **필수 필드**다 — fixture 가 그것을 적어야 한다. 기본은 0(빈 집합)이고,
// 후보의 수 표시를 보는 테스트가 마지막 인자로 덮어쓴다.
export const grp = (id: string, handle: string, displayName: string, memberCount = 0): HandleGroupRow =>
  ({ id, handle, displayName, createdAt: new Date().toISOString(), memberCount });

/**
 * 에이전트 팀(#172). `grp` 와 같은 모양으로 둔다 — 둘 다 "한 이름으로 여럿을 부른다"이고
 * 그 수(`memberCount`)가 조용한 실패 판정의 유일한 출처다(`AgentTeamRow.memberCount`).
 *
 * 팀에는 표시 이름이 없다 — `name` 하나가 곧 부르는 문자열이다.
 */
export const tm = (
  id: string, name: string, memberCount = 0, leadAccountId: string | null = null,
): AgentTeamRow =>
  ({ id, name, createdBy: 'u1', createdAt: new Date().toISOString(), memberCount, leadAccountId, invokeScope: 'community', ownerAccountId: null });

/**
 * `GET /accounts` 의 응답 모양(#230). 계정 목록과 집합 목록을 함께 준다.
 *
 * 헬퍼로 두는 이유: 이 모양을 fake 마다 손으로 적으면 서버가 필드를 하나 더 줄 때
 * 고칠 자리가 테스트 파일 수만큼 생긴다 — 아래 `fakeApi` 주석이 경계하는 그 결함이다.
 */
export function accountsResult(
  accounts: AccountView[], groups: HandleGroupRow[] = [], teams: AgentTeamRow[] = [],
): { accounts: AccountView[]; groups: HandleGroupRow[]; teams: AgentTeamRow[] } {
  // 팀 목록도 이 응답에 있다(#172) — 자동완성 후보의 원천이 하나여야 하기 때문이다
  // (`directoryRoutes.ts`). 기본값이 빈 배열인 것은 대다수 테스트가 팀을 안 보기
  // 때문이고, 그 경우에도 **필드는 있다**: 옛 서버(`teams` 없음)를 흉내내려면 이 헬퍼를
  // 쓰지 않고 응답을 손으로 적어야 하고, 그 구분이 실수로 섞이지 않는다.
  return { accounts, groups, teams };
}

// #182: 공개 범위도 **필수 필드**다 — fixture 가 그것을 적어야 한다. 기본값은 서버의
// 기본값과 같은 'public' 이고, private 을 보는 테스트가 마지막 인자로 덮어쓴다.
// #180: 생성 시각도 **필수 필드**다 — 채널 디렉터리의 "생성순" 정렬이 이 값으로 비교한다.
// 기본값은 모든 채널이 같은 고정 시각이고, 순서를 보는 테스트가 extra 로 서로 다르게 덮어쓴다.
// 고정값을 쓰는 이유: 호출 시각을 쓰면 fixture 를 나열한 순서가 곧 생성순이 되어, 비교 함수를
// 지워도 테스트가 우연히 초록으로 남는다.
export const chan = (
  id: string, name: string, repo: string | null = null,
  visibility: 'public' | 'private' = 'public',
  extra: Partial<ChannelRow> = {},
): ChannelRow =>
  ({ id, name, topic: '', kind: 'standard', repo, archivedAt: null, visibility,
    createdAt: '2024-01-01T00:00:00.000Z', ...extra });

/**
 * 인박스 항목 하나. **네 가지 재료**(#488 C2)를 기본값으로 채운다 — 줄이 "누가 ·
 * 무슨 말 · 무엇을 · 언제·어디"를 말하려면 이 다섯 필드가 있어야 한다.
 */
export const inboxEntry = (
  id: number, messageId: string, reason: InboxEntry['reason'],
  extra: Partial<InboxEntry> = {},
): InboxEntry =>
  ({ id, messageId, reason, readAt: null, channelId: 'c1',
    authorId: 'u1', body: '', meta: {}, createdAt: '2024-01-01T00:00:00.000Z',
    threadRootId: null, ...extra });

export const msg = (id: string, channelId: string, seq: number, body: string, authorId = 'u1',
  extra: Partial<MessageRow> = {}): MessageRow =>
  // #161: 스레드 메타데이터는 **루트에만** 붙고 옵셔널이 아니라 명시적 null 이다 —
  // fixture 도 그것을 적어야 한다. 루트 메시지를 만드는 테스트는 extra 로 덮어쓴다.
  ({ id, seq, channelId, threadRootId: null, authorId, body, kind: 'user', meta: {}, createdAt: new Date().toISOString(), editedAt: null, reactions: [], attachments: [], replyCount: null, activityCount: null, lastReplyAt: null, participantIds: null, openAskHumanCount: null, openAskAccountIds: null, openAskLinks: null, failureCount: null, unresolvedFailureCount: null, lastKind: null, lastAuthorId: null, alsoInChannel: false, deletedAt: null, ...extra });

// #218: 핀은 메시지를 통째로 싣는다 — 목록이 본문 한 줄을 미리 보여 줘야 쓸모가 있어서다.
// 그래서 fixture 도 메시지를 함께 만든다(기본은 그 자리에서 만든 한 줄짜리 메시지다).
export const pin = (messageId: string, channelId: string, pinnedBy = 'u1', message?: MessageRow): PinRow =>
  ({
    messageId, channelId, pinnedBy, pinnedAt: new Date().toISOString(),
    message: message ?? msg(messageId, channelId, 1, 'pinned body', pinnedBy),
  });

/**
 * 진행 중인 에이전트 PTY 세션(#141). 기본값은 러너가 announce 한 모양 그대로다 —
 * 옵셔널 필드가 없으므로(스펙 §5) fixture 도 전부 적는다.
 */
export const sess = (overrides: Partial<AgentSessionView> = {}): AgentSessionView =>
  ({ sessionId: 'sess-1', agentAccountId: 'a1', channelId: 'c1', threadRootId: null,
    harness: 'claude-code', startedAt: '2026-09-04T00:00:00.000Z',
    // #369: 기본은 입력이 닿는 세션(인터랙티브 턴)이다 — 멘션 턴을 흉내내는 테스트가
    // `acceptsInput: false` 를 명시적으로 넘긴다.
    acceptsInput: true, ...overrides });

// override 를 ApiClient 의 실제 시그니처로 받는다. 이전에는 값 타입이 `unknown` 이어서
// 반환 형태가 어긋난 fake 를 tsc 가 통과시켰다 — 실제로 api.messages() 가 배열에서
// {messages, hasMore} 로 바뀐 뒤 stale fake 가 그대로 컴파일돼 main 이 빨강이 됐다(#42).
// 안전망은 CI 가 아니라 여기서 서야 한다: base 쪽 캐스트는 남지만, 각 테스트가 갈아끼우는
// override 는 이제 타입이 검사된다.
export function fakeApi(overrides: Partial<ApiClient> = {}): ApiClient {
  const base = {
    baseUrl: 'http://x',
    probeResponseTime: vi.fn(async () => 48),
    onAccessChange: vi.fn(() => () => {}),
    setToken: vi.fn(),
    login: vi.fn(), bootstrap: vi.fn(),
    me: vi.fn(async () => acc('u1', 'admin')),
    // 베이스가 클라이언트 표면을 다 덮어야 한다 — 빠져 있으면 "호출되지 않았다" 를 단언할 수 없다.
    logout: vi.fn(async () => undefined),
    // 실행 자격(CR7) — 기본은 「길 없음」(옛 서버)이다: 화면은 자격 칸을 접는다. 자격을 보는 시험이 덮어쓴다.
    execCredentials: vi.fn(async () => { throw new Error('no exec credentials'); }),
    renameExecCredential: vi.fn(async () => undefined),
    execKeyLinks: vi.fn(async () => []),
    createExecKeyCredential: vi.fn(async () => ({ id: 'new' })),
    enterAgentExecKey: vi.fn(async () => ({ id: 'new-key' })),
    replaceAgentExecKey: vi.fn(async () => ({ id: 'k1' })),
    // 한곳에서 다루는 키 — 기본은 「길이 없는 서버」다.
    execKeys: vi.fn(async () => null),
    execKeyImpactOfProvider: vi.fn(async () => []),
    execKeyImpactOfKey: vi.fn(async () => []),
    enterExecKey: vi.fn(async () => ({ id: 'new-key', agents: [] })),
    giveExecKey: vi.fn(async (_id: string, agentId: string) => ({ agentId, already: false, newHarness: null, grantsSuspended: 0 })),
    setExecKeyDevices: vi.fn(async (_id: string, agentId: string, operatorIds: string[]) => ({ agentId, operatorIds })),
    replaceExecKey: vi.fn(async () => ({ id: 'k1' })),
    execKeySettings: vi.fn(async () => null),
    editExecKey: vi.fn(async () => ({ id: 'k1' })),
    deleteExecKey: vi.fn(async () => undefined),
    agentExecCredentials: vi.fn(async () => { throw new Error('no exec credentials'); }),
    // 줄 상태(AG1) — 기본은 「길이 없는 서버」다.
    agentExecLines: vi.fn(async () => null),
    // 단계(X7) — 기본은 「단계 고르기가 꺼진 서버」다(단계 칸 없음).
    agentExecCredentialTierGroups: vi.fn(async () => null),
    agentCredentialPreference: vi.fn(async () => null),
    setAgentExecCredentialTierGroups: vi.fn(async () => undefined),
    allowAgentExecCredential: vi.fn(async () => undefined),
    disallowAgentExecCredential: vi.fn(async () => undefined),
    setAgentExecCredentialDefault: vi.fn(async () => undefined),
    threadAgentCredentials: vi.fn(async () => { throw new Error('no thread credentials'); }),
    threadAgentCredentialOptions: vi.fn(async () => []),
    setThreadAgentCredential: vi.fn(async () => undefined),
    reads: vi.fn(async () => []),
    markChannelRead: vi.fn(async () => undefined),
    markChannelUnread: vi.fn(async () => undefined),
    accounts: vi.fn(async () => accountsResult([acc('u1', 'admin'), acc('u2', 'bot', 'agent')])),
    channels: vi.fn(async () => [chan('c1', 'general')]),
    dms: vi.fn(async () => []),
    leases: vi.fn(async () => []),
    // #267: 베이스가 덮지 않으면 컨트롤러의 상태 조회가 TypeError 로 떨어져, 모든
    // 테스트가 "투영 상태를 못 읽었다" 화면 위에서 돌게 된다.
    projectionStatus: vi.fn(async () => ({
      state: 'ok' as const, configured: true, repo: null, lastLogIndex: 0,
      lastPolledAt: Date.now(), lastAdvancedAt: null, lastError: null,
    })),
    channelPrefs: vi.fn(async () => []),
    // 섹션 표(136)를 모르는 서버 흉내가 기본이다 — 옛 섹션 시험들이 그 모양 위에 서 있다.
    // `channelPrefs` 를 덮은 시험이 그대로 돌도록 그 함수를 거쳐 읽는다(`this` = 완성된 목).
    channelPrefsAndSections: vi.fn(async function (this: { channelPrefs: () => Promise<ChannelPrefRow[]> }) {
      return { prefs: await this.channelPrefs(), sections: null };
    }),
    createChannelSection: vi.fn(async (body: { name: string; position?: number }) =>
      ({ section: { id: `sec-${body.name}`, name: body.name, position: body.position ?? 0, collapsed: false, createdAt: '2026-10-21T00:00:00.000Z' }, prefs: [] })),
    updateChannelSection: vi.fn(async (id: string, patch: { name?: string; collapsed?: boolean }) =>
      ({ section: { id, name: patch.name ?? id, position: 0, collapsed: !!patch.collapsed, createdAt: '2026-10-21T00:00:00.000Z' } })),
    deleteChannelSection: vi.fn(async (id: string) =>
      ({ section: { id, name: id, position: 0, collapsed: false, createdAt: '2026-10-21T00:00:00.000Z' }, channelIds: [] as string[] })),
    reorderChannelSections: vi.fn(async () => ({ sections: [] })),
    agentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
    // 스레드 × 에이전트 모델 지정(079). 기본은 "지정 없음" — 머리 줄이 `모두 기본` 으로 접힌다.
    threadAgentModels: vi.fn(async () => []),
    setThreadAgentModel: vi.fn(async () => null),
    agentModelOptions: vi.fn(async () => ({ harness: 'claude-code' as const, model: null, effort: null })),
    updateAgentDefaults: vi.fn(async () => ({ harness: 'claude-code', model: null, effort: null })),
    agentMemory: vi.fn(async () => []),
    deleteAgentMemory: vi.fn(async () => undefined),
    messages: vi.fn(async () => ({ messages: [], hasMore: false })),
    // #178: 링크가 가리키는 메시지 하나. 베이스가 이것을 덮어야 "부르지 않았다" 를 단언할 수 있다.
    message: vi.fn(async () => msg('m-link', 'c1', 1, 'linked')),
    // 발화는 **봉투**를 돌려준다(계획 Task 8 Step 3) — 메시지와 "누가 불렸는지"를 함께.
    // 기본값의 `notified` 가 `null`('모른다')인 이유: 헤더를 안 싣는 서버·재생 응답이 그
    // 모양이고, 부름의 결과를 보는 테스트가 명시적으로 덮어써야 한다. 기본을 `count: 0` 으로
    // 두면 집합을 부르지 않은 모든 발화가 "아무도 안 깼다"를 들고 다녀, 조용한 실패 판정이
    // 우연히 초록이 되거나 우연히 빨개진다.
    postMessage: vi.fn(async () => ({ message: msg('m-post', 'c1', 99, 'sent'), notified: null })),
    // #222: 예약 발송. 베이스가 덮어야 컴포저를 띄우는 화면 테스트가 실제 배선을
    // 그대로 재현한다 — 이것이 없으면 컴포저가 실제로 부르는 표면이 목에 없어,
    // 프로덕션 코드에 "없으면 건너뛴다" 를 넣어 초록을 사는 유혹이 생긴다.
    scheduledMessages: vi.fn(async () => []),
    scheduleMessage: vi.fn(),
    cancelScheduledMessage: vi.fn(async () => undefined),
    inboxUnread: vi.fn(async () => []),
    markRead: vi.fn(async () => undefined),
    wsTicket: vi.fn(async () => 'murt_fake'),
    editMessage: vi.fn(async () => ({ message: msg('m-edit', 'c1', 1, 'edited'), mentionSkipped: null })),
    deleteMessage: vi.fn(async () => undefined),
    // #231 되돌리기: 거두면 **같은 메시지**가 `alsoInChannel: false` 로 돌아온다 —
    // 지우기가 아니라 갱신이라는 사실을 fake 도 그렇게 말해야 한다.
    recallFromChannel: vi.fn(async (_c: string, messageId: string) =>
      msg(messageId, 'c1', 1, 'recalled', 'u1', { threadRootId: 'm1', alsoInChannel: false })),
    // 반대 방향도 **같은 메시지**를 돌려준다 — 새 메시지가 아니므로 seq 도 그대로다.
    postToChannel: vi.fn(async (_c: string, messageId: string) =>
      msg(messageId, 'c1', 7, '흘린 말', 'u1', { threadRootId: 'm1', alsoInChannel: true })),
    addReaction: vi.fn(async () => undefined),
    removeReaction: vi.fn(async () => undefined),
    createDm: vi.fn(),
    channelMembers: vi.fn(async () => []),
    inviteChannelMember: vi.fn(async () => []),
    removeChannelMember: vi.fn(async () => undefined),
    updateChannel: vi.fn(async (id: string, input: { topic?: string; repo?: string | null; archived?: boolean }) =>
      chan(id, id, input.repo ?? null)),
    archiveChannel: vi.fn(async (id: string, _archived: boolean) =>
      chan(id, id, null)),
    search: vi.fn(async () => ({ messages: [], hasMore: false })),
    // #215: 링크 미리보기 카드. 베이스가 덮어야 "부르지 않았다" 를 단언할 수 있고, 본문에
    // URL 이 있는 다른 테스트가 없는 표면을 부르지 않는다.
    // 앱 안 링크 칩(P2) — 기본은 옛 서버(404): 본문은 지금처럼 맨 링크다. 칩을 보는 시험이 덮어쓴다.
    messagePreviews: vi.fn(async () => { throw Object.assign(new Error('not found'), { status: 404 }); }),
    attachmentMeta: vi.fn(async () => { throw Object.assign(new Error('not found'), { status: 404 }); }),
    getLinkPreview: vi.fn(async () => { throw Object.assign(new Error('not found'), { status: 404 }); }),
    // #232: 채널 파일 색인. 베이스가 덮어야 "부르지 않았다" 를 단언할 수 있다.
    channelFiles: vi.fn(async () => ({ files: [], hasMore: false })),
    // 파일 패널의 항목 클릭은 **이동이지 내려받기가 아니다.** 그것을 단언하려면
    // 내려받기 경로도 베이스에 있어야 한다.
    fetchAttachment: vi.fn(async () => new Blob(['x'])),
    // #218: 베이스가 핀 표면을 덮어야 openChannel 이 조용히 던지지 않고, "부르지 않았다" 도 단언할 수 있다.
    pins: vi.fn(async () => []),
    // #173: 자동 멘션 표면. 베이스가 덮어야 openChannel 이 조용히 던지지 않는다.
    channelAutoMentions: vi.fn(async () => []),
    setChannelAutoMention: vi.fn(async (channelId: string, agentAccountId: string) =>
      ({ channelId, agentAccountId, handle: agentAccountId, createdBy: 'u1', createdAt: new Date().toISOString() })),
    unsetChannelAutoMention: vi.fn(async () => undefined),
    // #188: 채널 문서. 베이스가 덮어야 "부르지 않았다" 를 단언할 수 있고, 아직 아무도
    // 쓰지 않은 문서의 모양(본문 '', 누가·언제 null)이 fixture 에도 적혀 있어야 한다.
    channelDoc: vi.fn(async (channelId: string) =>
      ({ channelId, body: '', updatedBy: null, updatedAt: null })),
    updateChannelDoc: vi.fn(async (channelId: string, body: string) =>
      ({ channelId, body, updatedBy: 'u1', updatedAt: new Date().toISOString() })),
    pinMessage: vi.fn(async (channelId: string, messageId: string) => pin(messageId, channelId)),
    unpinMessage: vi.fn(async () => undefined),
    // #219: 담아 둔 메시지 표면. 베이스가 덮어야 Controller.start 가 조용히 던지지 않고,
    // "부르지 않았다" 도 단언할 수 있다.
    savedMessages: vi.fn(async (_state: 'open' | 'done') => []),
    savedSummary: vi.fn(async () => ({ openCount: 0, messageIds: [] as string[] })),
    // 다른 스레드에 남은 일(목록의 상태) — 기본은 없음.
    channelElsewhere: vi.fn(async () => ({ threads: {} })),
    inboxTodayOpen: vi.fn(async () => ({ items: [], truncated: false, counts: { running: 0, waiting: 0 }, seenAt: null })),
    inboxTodaySeen: vi.fn(async () => undefined),
    saveMessage: vi.fn(),
    updateSavedMessage: vi.fn(),
    unsaveMessage: vi.fn(async () => undefined),
    // #285: 핸들 집합
    createHandleGroup: vi.fn(async (input: { handle: string; displayName: string }) =>
      grp('g-new', input.handle, input.displayName)),
    getHandleGroup: vi.fn(async () => ({ group: grp('g1', 'test', 'Test'), members: [] })),
    updateHandleGroup: vi.fn(async () => grp('g1', 'test', 'Updated')),
    deleteHandleGroup: vi.fn(async () => undefined),
    addHandleGroupMembers: vi.fn(async () => ({ members: ['u1'] })),
    removeHandleGroupMembers: vi.fn(async () => ({ members: [] })),
    // #250: 러너 실행기가 부르는 표면. 베이스가 덮어야 `Controller.start` 뒤의 자동 기동이
    // 조용히 던지지 않고, "발급을 부르지 않았다" 도 단언할 수 있다.
    listAgents: vi.fn(async () => []),
    // 스펙 2026-09-20 §3: 오퍼레이터·배정 표면. 기본은 "등록된 것이 없다"다.
    operators: vi.fn(async () => []),
    operatorRegisterCode: vi.fn(async () => ({ code: 'hkreg_base', expiresAt: new Date(0).toISOString() })),
    operatorCapabilities: vi.fn(async () => ({ agentIds: [], harnesses: {} })),
    revokeOperator: vi.fn(async () => undefined),
    assignAgent: vi.fn(async (agentId: string, operatorId: string) =>
      ({ agentId, operatorId, assignedBy: 'u1', assignedAt: new Date(0).toISOString() })),
    unassignAgent: vi.fn(async () => undefined),
    listPats: vi.fn(async () => []),
    revokePat: vi.fn(async () => ({ revoked: 1 })),
    // #141: 터미널 패널이 부르는 표면. 베이스가 덮어야 패널을 띄우는 배선 테스트가
    // "못 물어봤다"(error) 화면 위에서 돌지 않고, "세션을 묻지 않았다" 도 단언할 수 있다.
    // 기본은 **진행 중인 턴이 없는** 상태다 — 세션이 있는 화면은 각 테스트가 덮어쓴다.
    agentSessions: vi.fn(async (): Promise<AgentSessionView[]> => []),
    visibleTurns: vi.fn(async (): Promise<AgentActivityView[]> => []),
    // 쓰기 차례는 응답이 아니라 attach 뒤 `writer` 프레임이 알린다(스펙 §5-2 결정 2) —
    // 베이스에서는 아무 프레임도 안 오므로 읽기 전용이다. 쓰기를 열려면 테스트가 가짜
    // 소켓으로 `{type:'writer', writer:true}` 를 직접 흘려야 한다.
    attachAgentSession: vi.fn(async (sessionId: string) => ({ ticket: 'murt_base', session: sess({ sessionId }) })),
    // #337: [터미널 열기] — 진행 중인 턴이 없어도 러너가 세션을 만들어 티켓을 준다.
    // 베이스가 덮어야 "부르지 않았다"도 단언할 수 있다.
    // #384: `handoff` 를 받고 `waiting` 을 답한다 — 기본은 "열렸다"다. 기다림(예약)을
    // 검증하는 테스트가 이 목을 그때만 덮는다.
    openInteractiveSession: vi.fn(async (agentAccountId: string, channelId: string, threadRootId: string, _handoff: boolean) =>
      ({
        ticket: 'murt_interactive',
        session: sess({ sessionId: 'sess-interactive', agentAccountId, channelId, threadRootId }),
        waiting: false,
      })),
    // #157/#323: 채널 선호를 쓰는 표면. 베이스가 덮어야 사이드바를 띄운 배선 테스트가
    // 실제 배선(Sidebar → Controller → ApiClient)을 그대로 지나가고, "부르지 않았다" 도
    // 단언할 수 있다. 여기가 비어 있으면 프로덕션이 끊겨 있어도 목이 대신 초록을 낸다.
    // `hidden`(#376)도 되돌려 준다 — 컨트롤러가 응답을 그대로 스토어에 넣으므로, 여기서
    // 무시하면 숨기기를 누른 배선 테스트가 프로덕션과 무관하게 초록이 된다.
    updateChannelPref: vi.fn(async (
      channelId: string,
      patch: { section?: string | null; sortOrder?: number | null; hidden?: boolean },
    ) =>
      ({ accountId: 'u1', channelId, mutedAt: null, starredAt: null, notifyLevel: 'all' as const,
        section: patch.section ?? null, sortOrder: patch.sortOrder ?? null,
        hiddenAt: patch.hidden ? '2026-09-04T00:00:00.000Z' : null })),
    renameSection: vi.fn(async (_oldName: string, _newName: string | null) => ({ prefs: [] })),
    ...overrides,
  };
  // 접속 주소는 따로 정하지 않으면 열쇠와 같다(`ApiClient.accessUrl`).
  if (!('accessUrl' in base)) Object.defineProperty(base, 'accessUrl', { get: () => base.baseUrl });
  return base as unknown as ApiClient;
}

export function fakeWsFactory() {
  const callbacks: { current: import('../../src/lib/ws').WsCallbacks | null } = { current: null };
  const makeWs = ((_url: () => string, _getTicket: import('../../src/lib/ws').TicketProvider, cb: import('../../src/lib/ws').WsCallbacks) => {
    callbacks.current = cb;
    return { close: vi.fn(), send: vi.fn() };
  }) as typeof import('../../src/lib/ws').connectWs;
  return { makeWs, callbacks };
}

/**
 * 컴포저가 마운트되는 화면 테스트를 위한 **최소 api**(#222). 컨트롤러를 통째로 세우지
 * 않고 손으로 만든 컨트롤러 목에 `api` 로 끼워 넣는다 — 컴포저는 채널이 붙으면 예약
 * 목록을 읽으므로, 이 표면이 없으면 화면 자체가 뜨지 않는다.
 */
export const scheduledApiStub = (): {
  scheduledMessages: ReturnType<typeof vi.fn>;
  scheduleMessage: ReturnType<typeof vi.fn>;
  cancelScheduledMessage: ReturnType<typeof vi.fn>;
} => ({
  scheduledMessages: vi.fn(async () => []),
  scheduleMessage: vi.fn(),
  cancelScheduledMessage: vi.fn(async () => undefined),
});

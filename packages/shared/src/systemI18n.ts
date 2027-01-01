/**
 * 서버가 만드는 **시스템 줄의 번역 표지**(i18n P5 ①, 소유자 결정 D1-B, 2026-10-10).
 *
 * 시스템 줄(멤버 들고남·스레드 모델·머지 결과·API 호출·막힘 카드·권한 위임·비밀 알림·스킬 제안)은
 * 본문을 한국어로 저장한다(D2·D3 — 옛 앱·검색·푸시·에이전트가 계속 본문을 읽는다). 그 옆에
 * `meta.i18n = { key, args }` 를 함께 실어, 새 앱은 **앱 언어의 사전**에서 문장을 찾아 그린다.
 * 키를 모르는 앱(옛 앱)·표지가 없는 줄(옛 줄)은 본문으로 물러난다.
 *
 * ## 이 파일이 지키는 것 (security C1·C3·C4)
 *
 * - **키는 이 목록에 있는 것만**이다(C3). 서버는 쓸 때, 앱은 그릴 때 `parseSystemI18n` 을 지난다.
 *   조회는 `Object.hasOwn` 이다 — `key in obj` 나 `obj[key]` 는 `constructor`·`__proto__` 를 통과시킨다.
 * - **인자는 원시값만**, 개수·길이 상한이 있다(C4). 상한을 넘거나 모양이 틀리면 표지 전체를 버린다
 *   (`null`) — 반쯤 그리지 않고 본문으로 물러난다.
 * - 이 표지는 **서버가 만든 `kind: 'system'` 줄에만** 붙는다(C1). 사람·에이전트 글에 실려 오면 서버가
 *   지운다(`postMessage`), 앱도 `kind === 'system'` 일 때만 본다(C2, 앱 쪽 PR).
 *
 * ## 인자 이름 규약
 *
 * `...Id` 로 끝나는 인자는 **계정 id** 다. 앱이 지금 이름(handle)으로 바꿔 그리고, 모르면 「알 수 없음」 을
 * 쓴다(designer 규칙 1) — 이름을 바꾸면 지난 줄도 새 이름으로 그려진다(#329 의 `meta.accountId` 와 같은 뜻).
 * 그 밖의 인자는 그대로 끼운다(React 텍스트로만, 마크다운·링크 렌더 없음).
 */

/**
 * 키 목록. **값은 쓰지 않는다** — 문장은 앱 사전(`desktop/src/i18n`·`mobile/lib/i18n`)이 가진다.
 * 레코드로 두는 이유는 `Object.hasOwn` 으로 조회하려는 것이고, 키마다 받는 인자를 적어 둔다
 * (서버 빌더·앱 사전·시험이 같은 표를 본다).
 */
export const SYSTEM_I18N_ARGS = Object.freeze({
  'system.member.added': ['accountId'],
  'system.member.left': ['accountId'],
  'system.member.removed': ['accountId'],
  // 누가 넣었나·내보냈나(2026-10-24 시스템 줄 C안 c6). 그 사람은 author 칸이 아니라 본문에만 나온다.
  'system.member.addedBy': ['actorId', 'accountId'],
  'system.member.removedBy': ['actorId', 'accountId'],
  'system.threadModel.set': ['accountId', 'agentId', 'value'],
  'system.threadModel.setByAgent': ['accountId', 'agentId', 'value'],
  'system.threadModel.cleared': ['accountId', 'agentId'],
  'system.threadModel.clearedByAgent': ['accountId', 'agentId'],
  // 스레드 × 에이전트 자격 지정(CR2b) — 사람이 정하거나 바꿀 때 서버가 쓴다. value 는 자격 줄 이름이다.
  'system.threadCredential.set': ['accountId', 'agentId', 'value'],
  'system.threadCredential.changed': ['accountId', 'agentId', 'value'],
  'system.merge.approvalUsed': ['repo', 'number', 'head', 'ghUser'],
  'system.merge.approvalUsedRelaxed': ['repo', 'number', 'head', 'ghUser'],
  'system.merge.merged': ['repo', 'number', 'sha'],
  // 스레드 계획판 P6 — 자동 갱신으로 새로 시작 가능해진 단계·그룹(「s3 제목 · g2 제목」, 서버가 400자로 자른다).
  'system.plan.ready': ['n', 'ids'],
  // 자동 진행 켜짐·꺼짐. 켠 근거 글을 사람이 바로 보게 한다.
  'system.plan.autoOn': ['accountId', 'until'],
  'system.plan.autoOffHuman': ['accountId'],
  'system.plan.autoOffManager': [],
  'system.plan.autoOffDone': [],
  'system.plan.autoOffManagerChanged': [],
  'system.plan.closed': ['accountId'],
  'system.plan.reopened': [],
  'system.plan.autoOffSourceGone': [],
  'system.plan.autoOffByGone': [],
  'system.plan.autoOffMandate': [],
  'system.plan.autoOffFlagged': [],
  'system.plan.autoOffUntilGone': [],
  'system.plan.autoOffRangeChanged': [],
  'system.plan.autoOffUnreachable': [],
  // 체크 목록(카탈로그 v5 Checklist) notify: all_done 목록이 처음 다 찼다(s290). 라벨·제목은 싣지 않는다.
  'system.uiCheck.allDone': ['total'],
  'system.merge.mergedGranted': ['repo', 'number', 'sha', 'granterId'],
  'system.merge.queued': ['repo', 'number', 'head'],
  'system.merge.queuedGranted': ['repo', 'number', 'head', 'granterId'],
  'system.merge.approvalUsedCiOverride': ['repo', 'number', 'head', 'ghUser', 'approverId'],
  // 계정을 비운 1회 승인(G1) — 오퍼레이터가 고른다. 계정 인자 없이 「gh (오퍼레이터가 고름)」(designer n3).
  'system.merge.approvalUsedOperatorPick': ['repo', 'number', 'head'],
  'system.merge.approvalUsedRelaxedOperatorPick': ['repo', 'number', 'head'],
  'system.merge.approvalUsedCiOverrideOperatorPick': ['repo', 'number', 'head', 'approverId'],
  'system.merge.mergedIgnoring': ['repo', 'number', 'sha', 'granterId', 'checks'],
  'system.merge.mergedCiOverride': ['repo', 'number', 'sha', 'granterId', 'checks'],
  'system.merge.mergedCiOverrideGrew': ['repo', 'number', 'sha', 'granterId', 'checks'],
  'system.merge.queuedIgnoring': ['repo', 'number', 'head', 'granterId', 'checks'],
  'system.merge.queuedCiOverride': ['repo', 'number', 'head', 'granterId', 'checks'],
  'system.merge.queuedCiOverrideGrew': ['repo', 'number', 'head', 'granterId', 'checks'],
  'system.merge.failed': ['repo', 'number', 'head'],
  'system.merge.denied': ['repo', 'number', 'head', 'code'],
  'system.merge.deniedAutomation': ['repo', 'number', 'head', 'code'],
  'system.apiCall.done': ['connector', 'method', 'path', 'status'],
  'system.apiCall.doneGranted': ['connector', 'method', 'path', 'status', 'granterId'],
  'system.apiCall.unreachable': ['connector', 'method', 'path'],
  'system.apiCall.unreachableGranted': ['connector', 'method', 'path', 'granterId'],
  'system.apiCall.tokenFailed': ['connector', 'method', 'path'],
  'system.apiCall.tokenFailedGranted': ['connector', 'method', 'path', 'granterId'],
  'system.apiBlocked': ['agentId', 'connector', 'request', 'code'],
  'system.apiBlocked.noConnector': ['agentId', 'request', 'code'],
  'system.delegation.pending': ['fromId', 'toId', 'scope', 'rootId'],
  'system.delegation.done': ['fromId', 'toId', 'scope', 'rootId'],
  'system.secret.createdGenerated': ['agentId', 'name', 'type', 'ownerId'],
  'system.secret.createdImported': ['agentId', 'name', 'ownerId'],
  'system.secret.rotatedGenerated': ['agentId', 'name', 'version', 'type', 'ownerId'],
  'system.secret.rotatedImported': ['agentId', 'name', 'version', 'ownerId'],
  'system.permission.approvedByUser': ['actorId', 'agentId', 'kind', 'target', 'ownerId'],
  'system.operator.outdated': ['operatorName', 'version', 'min'],
  'system.operator.outdatedUnknown': ['operatorName', 'min'],
  'system.operator.sandboxMixed': ['operatorName'],
  // 새로 돌 수 있게 된 기기(`crates/harkroom-server/src/core/run_device_notice.rs`) — secrets 는 쉼표로 이은 비밀 이름, others 는 다른 사람이 허락한 비밀 수.
  // 이름이 길면 count(내 비밀 수)만 온다. 돌게 만든 연결은 인자가 아니라 `meta.runDevice.connections` 에서 앱이 읽는다.
  'system.runDevice.added': ['agentId', 'operatorName'],
  'system.runDevice.addedSecrets': ['agentId', 'operatorName', 'secrets'],
  'system.runDevice.addedOthers': ['agentId', 'operatorName', 'others'],
  'system.runDevice.addedSecretsOthers': ['agentId', 'operatorName', 'secrets', 'others'],
  'system.runDevice.addedManySecrets': ['agentId', 'operatorName', 'count'],
  'system.runDevice.addedManySecretsOthers': ['agentId', 'operatorName', 'count', 'others'],
  // 공통 지시문 주인 알림(`crates/harkroom-server/src/core/shared_instructions_apply.rs`) — 남이 새 판을 저장했거나 받기를 껐다(켜기는 주인만 한다).
  'system.sharedInstructions.saved': ['actorId', 'revision', 'agents', 'suspended'],
  'system.sharedInstructions.receiveOff': ['actorId', 'agents', 'suspended'],
  // 자격 바뀜(`crates/harkroom-server/src/core/cred_line.rs`) — 키 하루 상한이 있던 때(지금은 없다) 같은 턴에서 다음 키(to)로 돈 옛 줄(`keyCap`).
  // `quota` 는 이제 새로 서지 않는다 — 옛 넘김 길이 남긴 지난 줄을 읽으려고 둔다.
  // from·to 는 자격 줄의 이름이다(스레드 자격 줄 `system.threadCredential.*` 의 value 와 같은 것).
  'system.credFailover.quota': ['agentId', 'from', 'to'],
  'system.credFailover.keyCap': ['agentId', 'from', 'to'],
  // 자격 길 줄(P2 s47, `crates/harkroom-server/src/core/cred_route.rs`) — 선호 빗나감 ↪ · 선호로 돌아옴 ↩ · 단계 넘어감 ⤵ · 첫 단계로 돌아옴 ⤴.
  // 서버는 인자로 agentId 만 싣고, 문장 재료(자격 이름·하네스·단계·까닭)는 `meta.credRoute` 에 싣는다 — 앱이 그것을 따로 검사해 끼운다
  // (desktop `credRouteArgs`, mobile `credRouteArgs`). 재료가 틀리면 번역을 버리고 본문으로 물러난다.
  'system.credRoute.prefMiss': ['agentId'],
  'system.credRoute.prefBack': ['agentId'],
  'system.credRoute.tierDown': ['agentId'],
  'system.credRoute.tierUp': ['agentId'],
  'system.credRoute.turnMiss': ['agentId'],
  'system.credRoute.kindMiss': ['agentId'],
  'system.skill.proposed': ['slug'],
  'system.skill.proposedFlagged': ['slug', 'reason'],
  'system.chatApproval.negated': [],
  'system.chatApproval.question': [],
  'system.chatApproval.bypass': [],
  'system.chatApproval.conflict': [],
  'system.chatApproval.denyNeedsLink': [],
  'system.chatApproval.needsExplicit': [],
  'system.chatApproval.noWord': [],
  'system.chatApproval.notFinal': [],
  'system.chatApproval.denyNotFinal': [],
  'system.chatApproval.tooMany': [],
  'system.chatApproval.noCard': [],
  'system.chatApproval.askCard': [],
  'system.chatApproval.askMany': [],
  'system.chatApproval.askNoMatch': [],
  'system.chatApproval.askNoRecommended': [],
  'system.chatApproval.askIrreversible': [],
  'system.chatApproval.askAnswered': [],
  'system.chatApproval.hidden': [],
  'system.chatApproval.headChanged': [],
  'system.chatApproval.ciWord': [],
  'system.chatApproval.settled': [],
  'system.chatApproval.noRequest': [],
  'system.chatApproval.notBefore': [],
  'system.chatApproval.decided': [],
  'system.chatApproval.expired': [],
  'system.chatApproval.onceOnCard': [],
  'system.chatApproval.readOnly': [],
  'system.chatApproval.mergeNoMandate': [],
  'system.chatApproval.failed': [],
  // 러너 알림 줄(2026-11-02, `server/src/services/runnerNotices.ts`). agentId 는 그 줄을 남긴 에이전트 — 시스템 줄은
  // author 를 그리지 않으므로 문장에 싣는다. handle 은 조종을 연 사람의 handle(계정 id 가 아니다).
  'system.runner.blockedByTurn': ['agentId'],
  'system.runner.fenced': ['agentId'],
  'system.runner.controlled': ['agentId', 'handle', 'pending'],
  // handle 을 모를 때 — 「소유자/the owner」는 사전이 고른다(인자에 한 언어의 낱말을 넣지 않는다).
  'system.runner.controlledByOwner': ['agentId', 'pending'],
  // 에이전트가 설정 도구로 바꾼 것 한 묶음. names 는 바뀐 에이전트의 이름(서버가 비밀로 보이는 것을 가리고 200자 안으로 자른다).
  'system.setting.changed': ['agentId', 'n', 'names'],
  'system.setting.deleted': ['agentId', 'names'],
  'system.setting.automationDeleted': ['agentId', 'names'],
  'system.setting.skillDeleted': ['agentId', 'names'],
  // 사람이 그 변경을 되돌렸다(`setting_revert.rs`).
  'system.setting.reverted': ['actorId', 'names'],
} as const satisfies Record<string, readonly string[]>);

export type SystemI18nKey = keyof typeof SYSTEM_I18N_ARGS;
export type SystemI18nArgs = Record<string, string | number>;
/**
 * 키마다 받는 인자를 **타입으로** 매긴다(security n1-a). 서버 빌더가 이것을 받으므로 인자 이름을 틀리거나
 * 빠뜨리면 tsc 가 막는다 — 실행 중에 던지는 자리가 머지·호출 기록을 남기는 곳이라, 거기서 터지면
 * 기록이 통째로 빠진다.
 */
export type SystemI18nArgsOf<K extends SystemI18nKey> = Record<(typeof SYSTEM_I18N_ARGS)[K][number], string | number>;
export interface SystemI18n { key: SystemI18nKey; args: SystemI18nArgs }

/** 인자 개수 상한. 가장 많이 받는 키가 5개다 — 여유를 두되 끝없이 받지 않는다. */
export const SYSTEM_I18N_MAX_ARGS = 8;
/** 문자열 인자 길이 상한. 경로·저장소 이름·스코프 글이 가장 길다. */
export const SYSTEM_I18N_MAX_ARG_LENGTH = 200;

export function isSystemI18nKey(key: unknown): key is SystemI18nKey {
  return typeof key === 'string' && Object.hasOwn(SYSTEM_I18N_ARGS, key);
}

/**
 * `meta.i18n` 을 믿을 수 있는 모양으로 읽는다. 하나라도 어긋나면 `null` — 그때 화면은 본문을 그린다.
 *
 * - 키가 목록에 있다
 * - `args` 는 평범한 객체이고 그 키가 받는 인자 이름만, 빠짐없이 있다
 * - 값은 문자열(길이 상한) 또는 유한한 수
 */
export function parseSystemI18n(value: unknown): SystemI18n | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null;
  const { key, args } = value as { key?: unknown; args?: unknown };
  if (!isSystemI18nKey(key)) return null;
  if (typeof args !== 'object' || args === null || Array.isArray(args)) return null;
  const names = Object.keys(args);
  const expected: readonly string[] = SYSTEM_I18N_ARGS[key];
  if (names.length > SYSTEM_I18N_MAX_ARGS || names.length !== expected.length) return null;
  const out: SystemI18nArgs = {};
  for (const name of expected) {
    if (!Object.hasOwn(args, name)) return null;
    const v = (args as Record<string, unknown>)[name];
    if (typeof v === 'string') {
      if (v.length > SYSTEM_I18N_MAX_ARG_LENGTH) return null;
      out[name] = v;
    } else if (typeof v === 'number' && Number.isFinite(v)) {
      out[name] = v;
    } else {
      return null;
    }
  }
  return { key, args: out };
}

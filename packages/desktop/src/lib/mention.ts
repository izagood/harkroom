import { CHANNEL_MENTION_HANDLE, denormalizeMentions, fillSystemAccount, MENTION_PATTERN, MENTION_TOKEN_PATTERN, mentionedHandles, mentionScanText, mentionTargetKey, type MessageRow, renderMentions, splitCode } from '@harkroom/shared';
import type { Translate } from '../i18n';
import { systemTextNow } from './systemText';

// 멘션 문법은 @harkroom/shared 에 있다 — 서버의 알림 발송과 같은 규칙을 봐야 한다. 갈라지면
// 두 방향으로 거짓말을 한다: 강조되지 않은 것이 몰래 알림을 보내거나(me@x.com), 강조된
// 것이 알림을 보내지 않는다(@Fizz).
const MENTION_IN_TEXT = new RegExp(MENTION_PATTERN, 'g');

/** 커서 바로 앞의 미완성 @토큰. 자동완성은 @ 만 쳐도 떠야 하므로 0자를 허용한다. */
const PARTIAL_AT_CARET = new RegExp(`(^|[^a-zA-Z0-9_-])@([a-zA-Z0-9_-]{0,32})$`);

export interface MentionQuery {
  /** @ 뒤에 이미 입력된 부분. 빈 문자열이면 방금 @ 를 쳤다는 뜻이다. */
  query: string;
  /** @ 문자의 위치. 치환할 구간의 시작이다. */
  start: number;
}

/** 지금 커서 자리에서 자동완성을 띄워야 하는가. 아니면 null. */
export function mentionQueryAt(text: string, caret: number): MentionQuery | null {
  const before = text.slice(0, caret);
  const m = PARTIAL_AT_CARET.exec(before);
  if (!m) return null;
  const query = m[2] ?? '';
  return { query, start: caret - query.length - 1 };
}

/** 미완성 토큰을 고른 handle 로 치환한다. 커서 뒤 글자는 보존한다(중간 삽입). */
export function applyMention(
  text: string, q: MentionQuery, handle: string,
): { text: string; caret: number } {
  const head = text.slice(0, q.start);
  const tail = text.slice(q.start + 1 + q.query.length);
  const inserted = `@${handle} `;
  return { text: `${head}${inserted}${tail}`, caret: head.length + inserted.length };
}

export type MessagePart =
  | { kind: 'text'; text: string }
  | { kind: 'mention'; text: string; handle: string; isGroup?: boolean };

/**
 * 본문을 텍스트와 멘션 조각으로 나눈다. **존재하는 handle 만** 멘션으로 표시한다 —
 * 아무 @단어나 칠하면 오타가 멘션처럼 보이고, 사용자가 알림이 갔다고 착각한다.
 *
 * `accountsMap` 은 **맨 뒤**에 있다. 가운데에 두면 기존 호출부의 `groupHandles` 가 조용히
 * 이 자리에 묶여서, 집합 멘션이 `isGroup` 을 잃고도 컴파일된다 — 실제로 그렇게 놓였고
 * 기존 테스트 한 줄이 `undefined` 를 끼워 넣는 쪽으로 고쳐졌다(#271). 새 인자는 더한다,
 * 끼우지 않는다.
 *
 * @param body 입력 본문 (<@id> 또는 @handle 형식)
 * @param knownHandles 알려진 handle 목록
 * @param groupHandles (선택) 집합 handle 목록. 이 목록에 있으면 `isGroup` 플래그가 켜진다.
 * @param accountsMap (선택) account ID -> handle 맵. 있으면 <@id> 토큰을 현재 handle 로 렌더링한다.
 */
export function splitMentions(
  body: string, knownHandles: string[], groupHandles: string[] = [],
  accountsMap?: Map<string, string>,
  // 못 찾은 계정 자리에 세울 말이 사전을 지난다. **맨 뒤에 두되 선택이다** — 이 함수는
  // `accountsMap` 없이도 불리고(그때는 그 말이 안 쓰인다), 있는 호출처만 넘기면 된다.
  t?: Translate,
): MessagePart[] {
  // <@id> 토큰이 있으면 현재 handle 로 렌더링한다(#271)
  let processedBody = body;
  if (accountsMap && accountsMap.size > 0) {
    processedBody = renderMentions(body, accountsMap, t ? t('mention.unknownAccount') : 'unknown');
  }
  // `@channel`(#225)은 그 handle 의 계정이 없어도 칠한다 — 서버가 채널 전체에 알림을
  // 보내기 때문이다. 여기서 빼면 위 주석이 경계하는 바로 그 불일치가 된다: 강조되지 않은
  // 것이 몰래 알림을 보낸다. 계정이 있으면 `knownHandles` 에 이미 들어 있어 중복이 없다.
  const known = new Set([...knownHandles.map((h) => h.toLowerCase()), CHANNEL_MENTION_HANDLE]);
  const groupSet = new Set(groupHandles.map((h) => h.toLowerCase()));
  const parts: MessagePart[] = [];
  let cursor = 0;

  for (const m of processedBody.matchAll(MENTION_IN_TEXT)) {
    const handle = (m[2] ?? '').toLowerCase();
    if (!known.has(handle) && !groupSet.has(handle)) continue;
    // m.index 는 선행 문자를 포함한다 — @ 의 실제 위치를 다시 계산한다.
    const at = m.index + (m[1] ?? '').length;
    if (at > cursor) parts.push({ kind: 'text', text: processedBody.slice(cursor, at) });
    parts.push({ kind: 'mention', text: `@${m[2]}`, handle, isGroup: groupSet.has(handle) });
    cursor = at + 1 + (m[2] ?? '').length;
  }
  if (cursor < processedBody.length) parts.push({ kind: 'text', text: processedBody.slice(cursor) });
  return parts.length ? parts : [{ kind: 'text', text: processedBody }];
}

/** 보내기 전에 보여 줄 한 항목. `kind` 는 표시에만 쓰인다 — 판정은 이미 끝났다. */
export interface BodyRecipient {
  handle: string;
  /** `account` | `group`(집합, #230) | `channel`(채널 전체, #225) */
  kind: 'account' | 'group' | 'channel';
}

/**
 * 지금 본문이 부를 상대(#278). **`splitMentions` 을 그대로 통과시킨다** — 새 정규식을
 * 쓰지 않는 것이 이 함수의 존재 이유다. 보내기 전 목록과 보낸 뒤 강조가 서로 다른 규칙을
 * 쓰면 이 기능이 막으려는 착각을 오히려 만든다: 목록에 없던 사람에게 알림이 가거나,
 * 목록에 있던 사람에게 가지 않는다.
 *
 * 그래서 호출부는 `MessageBody` 와 **같은 인자**를 준다(계정 handle 전부, 집합 handle 전부).
 * `@channel`(#225)은 계정이 없어도 대상이다 — `splitMentions` 가 이미 그렇게 판정하고
 * 서버도 채널 전체에 알림을 넣는다. 여기서 빼면 `@channel` 을 쓴 사람만 자기가 누구를
 * 부르는지 못 보게 된다.
 *
 * 작성자 자신은 뺀다. `splitMentions` 는 자기 멘션도 칠하지만(`data-self`) 서버는 알림에서
 * 작성자를 걸러 낸다(`services/messages.ts`). "부를 상대" 는 알림이 갈 사람의 목록이므로
 * 자기 이름이 남으면 거짓이 된다. **판정이 아니라 표시 단계의 결정**이라 여기서 한다.
 *
 * 코드 블록(#298) 과 인용 줄(#592) 안의 `@handle` 은 여기서 **잡히지 않는다**. 이 줄은 알림이
 * 실제로 가는 쪽을 따라야 하고, 서버도 `mentionScanText` 로 그 구간을 제외한다 — 그러므로 이
 * 목록도 같은 함수를 쓴다. 앞의 결정("안 갈 사람을 보여 주는 것보다 갈 사람을 숨기는 것이
 * 더 나쁜 거짓말")은 그대로다: 바뀐 것은 **알림이 가는 범위** 자체이지 이 줄의 원칙이
 * 아니다. 여기서 따로 정규식을 쓰면 판정이 다시 두 벌이 된다.
 */
export function bodyRecipients(
  body: string,
  knownHandles: string[],
  groupHandles: string[],
  selfHandle?: string | null,
): BodyRecipient[] {
  const accountSet = new Set(knownHandles.map((h) => h.toLowerCase()));
  const self = selfHandle?.toLowerCase() ?? null;
  const seen = new Set<string>();
  const out: BodyRecipient[] = [];

  for (const part of splitMentions(mentionScanText(body), knownHandles, groupHandles)) {
    if (part.kind !== 'mention') continue;
    if (part.handle === self || seen.has(part.handle)) continue;
    seen.add(part.handle);
    // 계정이 이긴다 — 서버(`services/messages.ts`)와 같은 순서다. `@channel` 이라는
    // 이름의 계정이 있으면 그 사람이 대상이고, 채널 전체가 아니다.
    const kind = accountSet.has(part.handle)
      ? 'account'
      : part.isGroup
        ? 'group'
        : 'channel';
    out.push({ handle: part.handle, kind });
  }
  return out;
}

/**
 * 고정해 둔 상대를 본문 앞에 붙인다. 이미 본문이 부르고 있는 handle 은 건너뛴다 —
 * 알림은 어차피 한 번이지만, `@fizz @fizz` 는 읽는 사람에게 잡음이다.
 * 고정된 순서를 그대로 쓴다: 부른 순서가 바뀌면 사용자는 목록을 매번 다시 읽어야 한다.
 */
export function withStickyMentions(body: string, sticky: string[]): string {
  const already = new Set(mentionedHandles(body));
  const missing = sticky.filter((h) => !already.has(h.toLowerCase()));
  return missing.length ? `${missing.map((h) => `@${h}`).join(' ')} ${body}` : body;
}

/**
 * 방금 보낸 본문에서 새로 불린 상대를 뒤에 더한다. 이미 고정된 것의 순서는 흔들지 않는다.
 *
 * `toKey` 는 본문에서 읽은 **이름**을 저장할 **키**로 바꾼다(#848) — 고정 멘션은 이제
 * 이름이 아니라 id 로 저장하기 때문이다. 기본값이 항등이라 이름으로 쓰던 호출부는 그대로다.
 * 모르는 이름(키가 `null`)은 더하지 않는다.
 */
export function keepMentioned(
  sticky: string[], body: string, known: Set<string>,
  toKey: (name: string) => string | null = (n) => n,
): string[] {
  const kept = new Set(sticky);
  const added: string[] = [];
  for (const h of mentionedHandles(body)) {
    if (!known.has(h)) continue;
    const key = toKey(h);
    if (key === null || kept.has(key)) continue;
    kept.add(key);
    added.push(key);
  }
  return added.length ? [...sticky, ...added] : sticky;
}

/**
 * 고정 멘션(#706)이 **무엇으로 저장되는가**(#848).
 *
 * 그전에는 `@이름` 문자열이었다. 이름은 바뀌므로(#843 · 팀은 `PATCH /teams/:id`) 바뀌는
 * 순간 그 칩은 `known.has(h)` 필터에 걸려 **조용히 사라진다** — 사람은 고정해 둔 상대가
 * 빠진 채로 한 줄을 보내고, 아무도 깨지 않는다. 본문 멘션이 `<@id>` 로 간 것과 같은 이유로
 * (#271 · #845) 여기도 id 로 간다.
 *
 * 키 모양은 본문 토큰과 **같은 것**을 쓴다: 계정은 id, 집합·팀은 `group:<id>`·`team:<id>`
 * (`mentionTargetKey`). 고정 목록에는 셋이 섞여 들어오므로(컴포저의 `pickable` 이 셋을 다
 * 내놓는다) 종류를 가를 수 있어야 하고, 이미 있는 규약을 다시 만들 이유가 없다.
 */
export function stickyKeyOf(
  name: string,
  accounts: Record<string, { handle: string }>,
  groups: readonly { id: string; handle: string }[],
  teams: readonly { id: string; name: string }[],
): string | null {
  const lower = name.toLowerCase();
  for (const [id, a] of Object.entries(accounts)) {
    if (a.handle.toLowerCase() === lower) return id;
  }
  // 순서는 서버의 멘션 해석과 같다 — 계정 > 집합 > 팀(`services/messages.ts` 의 팬아웃).
  // 갈리면 화면의 칩과 실제로 깨는 대상이 달라진다.
  const group = groups.find((g) => g.handle.toLowerCase() === lower);
  if (group) return mentionTargetKey('group', group.id);
  const team = teams.find((t) => t.name.toLowerCase() === lower);
  if (team) return mentionTargetKey('team', team.id);
  return null;
}

/**
 * 저장된 키를 **지금의** 이름으로 되돌린다. 모르면 `null` — 지워진 계정·팀의 칩은 사라지는
 * 것이 맞다(없는 이름을 붙이면 멘션이 아니라 그냥 글자다).
 *
 * **옛 형식(이름 그대로)도 받는다.** 이것이 마이그레이션 전부다: 브라우저에 남아 있던
 * 이름은 여기서 그대로 이름으로 읽히고, 다음에 무엇이든 고정하거나 빼는 순간 목록 전체가
 * 키로 다시 쓰인다. 저장소를 훑어 고치는 코드를 따로 두지 않는 이유는, 하이드레이트 시점에는
 * 계정 목록이 아직 안 와 있어서 그때 고치면 **아는 것이 없어 전부 버리게** 되기 때문이다.
 */
export function stickyNameOf(
  key: string,
  accounts: Record<string, { handle: string }>,
  groups: readonly { id: string; handle: string }[],
  teams: readonly { id: string; name: string }[],
): string | null {
  if (key.startsWith('group:')) {
    return groups.find((g) => g.id === key.slice('group:'.length))?.handle.toLowerCase() ?? null;
  }
  if (key.startsWith('team:')) {
    return teams.find((t) => t.id === key.slice('team:'.length))?.name.toLowerCase() ?? null;
  }
  const account = accounts[key];
  if (account) return account.handle.toLowerCase();
  // 옛 형식: 키가 곧 이름이다. 아직 그 이름이 살아 있을 때만 남긴다.
  return stickyKeyOf(key, accounts, groups, teams) !== null ? key.toLowerCase() : null;
}

/**
 * 저장된 본문을 **사람이 다시 입력할 수 있는 형태**로 되돌린다(#271). 수정창에 채울 때와
 * 본문을 클립보드에 담을 때 쓴다.
 *
 * `renderMentions`(화면용)와 **다른 함수**를 쓴다. 화면은 모르는 id 를 `@알 수 없음` 으로
 * 그려도 되지만, 여기서 그러면 수정 저장·붙여넣기에서 그 문구가 본문에 박히고 원래 가리켰던
 * 계정을 영영 되찾을 수 없다. 그래서 모르는 id 는 `<@id>` 로 **그대로 남긴다** — 서버가
 * 저장할 때 그 토큰을 그대로 둔다.
 *
 * 왜 필요한가: 정본이 `<@id>` 가 된 뒤로 `message.body` 를 그대로 수정창에 넣으면 사람이
 * `<@0f3c…>` 를 보게 된다. 복사도 같다 — 그 문자열을 다른 곳에 붙여넣으면 아무 뜻이 없고,
 * harkroom 에 다시 붙여넣어도 그 사람을 부르지 못한다(`normalizeMentions` 는 `@handle` 만 본다).
 */
/**
 * 토큰 → **지금의** 이름. 계정은 id 가 그대로 키이고, 집합·팀은 `group:<id>`·`team:<id>` 다
 * (#845). 셋을 한 지도에 담는 이유는 `MessageBody` 의 같은 지도와 같다 — `renderMentions` 는
 * 토큰에서 잡은 글자로 한 번만 조회하므로 종류마다 지도를 두면 그 함수가 종류를 알아야 한다.
 *
 * 집합·팀을 **선택 인자**로 둔 이유: 이 지도를 쓰는 자리 중에는 스토어의 집합·팀에 닿지
 * 않는 곳이 있다. 안 주면 그 토큰만 못 풀 뿐 계정은 그대로 풀린다 — 한 종류를 못 푼다고
 * 나머지까지 못 그리게 만들 이유가 없다.
 */
export function mentionNameMap(
  accounts: Record<string, { handle: string }>,
  groups: readonly { id: string; handle: string }[] = [],
  teams: readonly { id: string; name: string }[] = [],
): Map<string, string> {
  const map = new Map<string, string>();
  for (const [id, a] of Object.entries(accounts)) map.set(id, a.handle);
  for (const g of groups) map.set(mentionTargetKey('group', g.id), g.handle);
  for (const t of teams) map.set(mentionTargetKey('team', t.id), t.name);
  return map;
}

export function bodyAsHandles(
  body: string,
  accounts: Record<string, { id: string; handle: string }>,
  groups?: readonly { id: string; handle: string }[],
  teams?: readonly { id: string; name: string }[],
): string {
  return denormalizeMentions(body, mentionNameMap(accounts, groups, teams));
}

/**
 * 사람에게 보여 줄 본문(#329). 시스템 메시지는 본문에 이름을 담지 않고 자리표시자만
 * 가지므로, `meta.accountId` 로 **지금의** handle 을 찾아 그것을 채운다. 그래서 이름을
 * 바꾸면 과거의 입·퇴장 메시지도 새 이름으로 그려진다.
 *
 * **본문을 사람에게 보여 주는 자리는 전부 이 함수를 지난다** — 메시지 행(`MessageItem`),
 * 담아 둔 목록(`SavedMessages`), 고정 미리보기(`ChannelPane`), 인박스 줄(`Inbox`),
 * 찾기 결과(`SearchPalette`), 기다림·진행 줄(`WakeRow`·`ProgressRow`),
 * OS 알림 둘(`controller` 의 `announceNewMessage`·`announceNewMentions`). 한 곳이라도 원본
 * `body` 를 그대로 쓰면 그 자리에만 `{account}` 라는 글자가 남고(초판이 메시지 행만 고쳐
 * 그랬다) `<@id>` 라는 uuid 가 남는다(`bodyWithHandles` 주석).
 *
 * 수정·복사는 이 함수를 지나지 **않는다**(`bodyAsHandles` 를 쓴다). 그 둘은 다시 저장하거나
 * 다른 곳에 붙여넣을 문자열을 만들고, 시스템 메시지는 애초에 수정할 수 없다(`canEdit`).
 *
 * `meta.accountId` 가 없는 옛 메시지(`#322` 가 이미 만든 것)는 본문에 이름이 박혀 있고
 * 자리표시자가 없다 — 치환할 것이 없으므로 본문이 그대로 돌아온다.
 */
export function displayBody(
  message: Pick<MessageRow, 'body' | 'kind' | 'meta'>,
  accounts: Record<string, { handle: string }>,
  // 집합·팀 토큰(#845). **주는 것이 기본이어야 한다** — 이 함수가 본문을 사람에게 보여 주는
  // 모든 자리를 지난다는 규약이 있으므로, 안 주면 그 자리마다 `@알 수 없음` 이 뜬다.
  // 선택으로 둔 것은 스토어의 집합·팀에 닿지 않는 호출부가 있어서다(알림 미리보기 등).
  groups?: readonly { id: string; handle: string }[],
  teams?: readonly { id: string; name: string }[],
): string {
  // 서버가 번역 표지(meta.i18n)를 실은 시스템 줄은 앱 언어의 사전 문장으로 낸다(i18n P5 ②). 못 하면 본문.
  const translated = systemTextNow(message, accounts);
  if (translated !== null) return translated;
  const filled = message.kind === 'system' && typeof message.meta.accountId === 'string'
    ? fillSystemAccount(message.body, accounts[message.meta.accountId]?.handle ?? null)
    : message.body;
  return bodyWithHandles(filled, accounts, groups, teams);
}

/**
 * 한 줄로 줄여 적는 글(제목·하는 일)의 멘션을 이름으로 바꾼다. 백틱을 먼저 걷는다 — 이런 줄은 코드로 그리지 않고 표만 지우므로,
 * 코드 구간을 비껴가는 `bodyWithHandles` 를 그대로 지나면 계정 id 가 글자로 남는다.
 */
export function lineWithHandles(...[body, ...names]: Parameters<typeof bodyWithHandles>): string {
  return bodyWithHandles(body.replace(/`/g, ''), ...names);
}

/**
 * 저장된 본문의 `<@id>` 를 **지금의** handle 로 바꾼다(#271).
 *
 * `splitMentions` 도 같은 치환을 하지만 그것은 `MessageBody` 안에서만 일어난다 — 본문을
 * **한 줄 미리보기**로 내는 자리는 그 렌더러를 지나지 않으므로 치환을 못 받고, 그 자리에는
 * `<@2c8c1910-da9c-…>` 라는 uuid 가 그대로 남는다. 실측(2026-09-08): 인박스 목록의 모든
 * 줄이 본문 대신 uuid 를 보여 주고 있었다 — 나를 부른 것이 무슨 말인지 알 수 없는 화면이고,
 * 인박스에서는 그 손실이 가장 비싸다.
 *
 * 그래서 `displayBody` 가 이것을 함께 지난다: **본문을 사람에게 보여 주는 자리는 전부 그
 * 함수를 지난다**는 규약(#329)이 이미 있고, 그 규약이 이제 `<@id>` 까지 책임진다. 본문
 * 렌더러(`MessageBody`)에도 두 번 걸리지만 치환된 뒤에는 토큰이 없어 두 번째는 아무 일도
 * 하지 않는다.
 *
 * 모르는 id 는 `@알 수 없음` 이 된다(`renderMentions` 의 기본값) — 미리보기는 다시 저장될
 * 문자열이 아니므로 화면 쪽 규칙을 따른다. 저장·붙여넣기용은 `bodyAsHandles` 다.
 *
 * `accounts` 는 **id 로 키가 잡힌 맵**이다(`appStore.accounts`). 키가 곧 계정 id 이므로
 * 값에서 `id` 를 다시 읽지 않는다.
 */
export function bodyWithHandles(
  body: string,
  accounts: Record<string, { handle: string }>,
  groups?: readonly { id: string; handle: string }[],
  teams?: readonly { id: string; name: string }[],
): string {
  // 토큰이 없으면 맵도 만들지 않고 코드 구간도 나누지 않는다 — 목록의 줄마다 불린다.
  if (!body.includes('<@')) return body;
  const idToHandle = mentionNameMap(accounts, groups, teams);

  // **코드 구간은 비껴간다**(#298 과 같은 판정, 같은 함수로). `MessageBody` 는 `splitCode`
  // 로 코드를 먼저 떼기 때문에 `` `<@id>` `` 를 그대로 보여 준다 — 여기서 본문 전체에
  // 치환을 걸면 그 규칙이 이 함수를 지나는 자리마다 깨진다(회귀선: mentionTokenRender
  // "코드 구간의 토큰은 코드로 남는다"). 원문을 잘라 붙이므로 백틱·펜스는 그대로다.
  let out = body;
  // 뒤에서부터 고친다 — 앞에서 고치면 뒤 조각의 원문 오프셋이 밀린다(`normalizeMentions`).
  for (const seg of splitCode(body).reverse()) {
    if (seg.kind !== 'plain') continue;
    const replaced = renderMentions(seg.text, idToHandle);
    if (replaced === seg.text) continue;
    out = out.slice(0, seg.start) + replaced + out.slice(seg.start + seg.text.length);
  }
  return out;
}

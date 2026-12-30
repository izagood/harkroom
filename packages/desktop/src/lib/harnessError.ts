import { readFailureMeta, type MessageRow } from '@harkroom/shared';
import type { MessageKey } from '../i18n';

/**
 * 러너가 실패의 까닭(`failure.reason`)에 적는 **AI 서비스의 오류 원문**을 사람 말로 바꾼다.
 *
 * 앞말은 러너 `turn_notice.rs` 의 `TurnFailure::message` 가 붙인다(`ApiError`·`RecordedApiError`). 그 앞말이 없으면 다른
 * 실패다 — `null` 을 주고 화면은 적힌 까닭을 그대로 쓴다. 러너가 앞말을 바꿔도 원문이 그대로 보일 뿐 사라지지 않는다.
 */
const HEAD = /^harness API (?:에러|오류\(하네스 기록\)): */;

export type HarnessErrorKind = 'subscription' | 'login' | 'limit' | 'busy' | 'network' | 'other';

/** 위에서부터 먼저 맞는 것. 구독 오류는 결제·요금제·로그인 가운데 무엇인지 원문이 말하지 않으므로 로그인으로 접지 않는다. */
const KINDS: [HarnessErrorKind, RegExp][] = [
  ['subscription', /can['’]t use your .*subscription|payment is past due|credit balance/i],
  ['limit', /usage limit|hit your .*limit|quota|extra usage/i],
  ['login', /run \/login|not logged in|invalid (?:api key|bearer token)|oauth token (?:has expired|revoked)|authentication_error|API Error:? ?401/i],
  // 429 는 요청이 몰린 것이다 — 사용 한도 때문이면 위 `limit` 의 문구가 함께 온다.
  ['busy', /overloaded|rate.?limit|\(429\)|API Error:? ?(?:429|5\d\d)/i],
  ['network', /ECONN(?:REFUSED|RESET)|ENOTFOUND|ETIMEDOUT|fetch failed|connection error|unable to connect/i],
];

export interface HarnessError {
  kind: HarnessErrorKind;
  /** 앞말을 뗀 원문 — 펼쳐야 보인다. */
  raw: string;
}

export function readHarnessError(reason: string | null | undefined): HarnessError | null {
  const text = reason?.trim() ?? '';
  const head = HEAD.exec(text);
  if (!head) return null;
  const raw = text.slice(head[0].length);
  return { kind: KINDS.find(([, re]) => re.test(raw))?.[0] ?? 'other', raw };
}

export const HARNESS_ERROR_CAUSE: Record<HarnessErrorKind, MessageKey> = {
  subscription: 'harnessError.subscription.cause',
  login: 'harnessError.login.cause',
  limit: 'harnessError.limit.cause',
  busy: 'harnessError.busy.cause',
  network: 'harnessError.network.cause',
  other: 'harnessError.other.cause',
};
export const HARNESS_ERROR_TODO: Record<HarnessErrorKind, MessageKey> = {
  subscription: 'harnessError.subscription.todo',
  login: 'harnessError.login.todo',
  limit: 'harnessError.limit.todo',
  busy: 'harnessError.busy.todo',
  network: 'harnessError.network.todo',
  other: 'harnessError.other.todo',
};

/** 저절로 다시 시도할 때의 할 일 — 같은 일을 두 번 시키지 않게 「다시 부른다」를 뺀다. `null` 이면 할 일이 없다. */
export const HARNESS_ERROR_TODO_RETRYING: Record<HarnessErrorKind, MessageKey | null> = {
  ...HARNESS_ERROR_TODO,
  limit: 'harnessError.limit.todoRetrying',
  busy: null,
};

/** 러너 `fail_text.rs` 의 `retry_notice` 한 줄 **전부**일 때만 — 뒤에 계정별 이유가 붙은 본문은 카드에 없는 말이라 남긴다. */
const RETRY_BODY = /^\(답하지 못하고 끝나 다시 시도합니다 — \d+회째(?:, 원인: (.*))?\)$/;

/** 본문이 실패 카드와 같은 오류를 한 번 더 적은 것인가. 그러면 본문을 그리지 않는다. 다시 시도한다는 말은 카드가 한다. */
export function bodyRepeatsHarnessError(message: Pick<MessageRow, 'body' | 'meta'>): boolean {
  const failure = readFailureMeta(message.meta);
  const reason = failure?.reason;
  // 표지(`code`)가 붙은 실패는 카드가 까닭을 그리지 않을 수 있다 — 본문까지 숨기면 오류가 화면에서 사라진다.
  if (failure?.code || !reason || !readHarnessError(reason)) return false;
  return RETRY_BODY.exec(message.body.trim())?.[1] === reason.trim();
}

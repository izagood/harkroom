import { LOOP_ROUND_MAX, UNKNOWN_ACCOUNT_LABEL, parseSystemI18n, readLoopStall, readFailureMeta, readQuietLine, readStuckCard, type MessageRow } from '@harkroom/shared';
import { en } from '../i18n/en';
import { detectLocale, isLocale, translator, type MessageKey, type Translate } from '../i18n';
import { usePrefsStore } from '../state/prefsStore';
import { blockedSpanLabel, stallClockLabel } from './threadPlan';

/**
 * 시스템 줄을 **앱 언어로** 적는다(i18n P5 ②, 소유자 결정 D1-B).
 *
 * 서버는 시스템 줄에 한국어 본문과 함께 `meta.i18n = { key, args }` 를 싣는다(`shared/src/systemI18n.ts`).
 * 이 함수는 그 표지를 사전 문장으로 바꾼다. 못 바꾸면 `null` — 부르는 쪽은 본문으로 물러난다(옛 줄·옛 서버).
 *
 * ## 지키는 것 (security C2·C3·C4, designer 규칙 1)
 *
 * - **C2** `kind === 'system'` 일 때만 본다. 사람·에이전트 글에 표지가 실려 와도 그리지 않는다(서버 C1 위의 한 겹).
 * - **C3** `parseSystemI18n` 을 지난다 — 목록 밖 키·모양이 틀린 인자면 `null`. 키 표의 키는 이 앱 사전의 키와
 *   같은 글자이고, 사전에 없으면(이 앱이 서버보다 옛것) 역시 `null` 이다(`Object.hasOwn`).
 * - **C4** `...Id` 인자는 계정 id 다 — 지금 이름(handle)으로 바꾸고, 모르면 「알 수 없음」(designer 규칙 1).
 *   문자열 인자는 제어 문자·방향 바꿈 문자(bidi)를 지운다. 결과는 **React 텍스트로만** 그린다 —
 *   마크다운·링크 렌더를 지나지 않는다(`MessageItem` 이 `MessageBody` 대신 글로 그린다).
 * - **security n2** 막힘 카드의 `code` 는 사전(`blocked.why.*`)에 있는 것만 옮기고, 모르는 것은 글자 그대로 둔다.
 */
export function systemText(
  message: Pick<MessageRow, 'kind' | 'meta'>,
  accounts: Record<string, { handle: string }>,
  t: Translate,
): string | null {
  if (message.kind !== 'system') return null;
  const parsed = parseSystemI18n((message.meta as Record<string, unknown> | undefined)?.i18n);
  if (!parsed || !Object.hasOwn(en, parsed.key)) return null;
  const args: Record<string, string | number> = {};
  for (const [name, v] of Object.entries(parsed.args)) {
    if (typeof v === 'number') { args[name] = v; continue; }
    if (name.endsWith('Id')) {
      const handle = Object.hasOwn(accounts, v) ? accounts[v]?.handle : undefined;
      args[name] = clean(handle ?? UNKNOWN_ACCOUNT_LABEL);
    } else {
      args[name] = clean(v);
    }
  }
  if (parsed.key.startsWith('system.credRoute.')) {
    // 자격 길 줄(P2) — 서버는 agentId 만 인자로 싣는다. 나머지는 meta.credRoute 에서 검사해 끼우고, 틀리면 본문으로 물러난다.
    const extra = credRouteArgs(message, t);
    if (!extra) return null;
    Object.assign(args, extra);
  }
  if (parsed.key.startsWith('system.runDevice.')) args.via = runDeviceVia(message, t);
  if (parsed.key.startsWith('system.threadModel.set')) {
    const value = threadModelValue(message, t);
    if (value) args.value = value;
  }
  if (typeof args.code === 'string') {
    const why = `blocked.why.${args.code}`;
    if (Object.hasOwn(en, why)) args.code = t(why as MessageKey);
  }
  return t(parsed.key as MessageKey, args);
}

/**
 * 스레드 모델 줄의 값 — 모델을 비우면 서버가 `value` 에 한국어 이름(「AI 도구 기본 모델」·「설정 모델」)을 넣는다. 그때만
 * `meta.threadAgentModel` 로 앱 언어의 값을 다시 짓는다. 모델이 있거나 표지가 없거나 모양이 틀리면 `null` — 서버 값을 그대로 쓴다.
 */
function threadModelValue(message: Pick<MessageRow, 'meta'>, t: Translate): string | null {
  const m = (message.meta as Record<string, unknown> | undefined)?.threadAgentModel as Record<string, unknown> | undefined;
  if (!m || typeof m !== 'object' || (m.model !== null && m.model !== '')) return null;
  const given = (v: unknown) => v !== null && v !== undefined && v !== '';
  const harness = routeText(m.harness);
  const effort = routeText(m.effort);
  if ((given(m.harness) && !harness) || (given(m.effort) && !effort)) return null;
  return [harness, t(harness ? 'threadModel.harnessDefault' : 'threadModel.settingsModel'), effort].filter(Boolean).join(' · ');
}

/**
 * 백스톱 카드(147)의 본문을 앱 언어로 적는다. 서버가 세운 카드(`meta.chainBackstop`)만 — 막힌 에이전트는 지금 이름으로 찾는다.
 * 모양이 틀리면 `null`(본문으로 물러난다). 결과는 시스템 줄과 같이 글로만 그린다.
 */
export function chainBackstopText(
  message: Pick<MessageRow, 'kind' | 'meta'>,
  accounts: Record<string, { handle: string }>,
  t: Translate,
): string | null {
  const b = (message.meta as Record<string, unknown> | undefined)?.chainBackstop as
    { agentId?: unknown; limit?: unknown; reason?: unknown } | undefined;
  if (!b || typeof b.agentId !== 'string' || typeof b.limit !== 'number') return null;
  const handle = Object.hasOwn(accounts, b.agentId) ? accounts[b.agentId]?.handle : undefined;
  const why = b.reason === 'age' ? t('ask.chainBackstop.age') : t('ask.chainBackstop.hops', { limit: b.limit });
  return t('ask.chainBackstop.body', { why, handle: clean(handle ?? UNKNOWN_ACCOUNT_LABEL) });
}

/**
 * 목적 확인 멈춤 카드(`meta.loopStall`)의 본문을 앱 언어로 적는다 — 서버 본문은 에이전트도 읽는 한국어 고정 문장이다.
 * 담당은 카드를 세운 계정이다(서버가 담당 이름으로 세운다). 표지 모양이 틀리면 `null`(본문으로 물러난다). 글로만 그린다.
 */
export function loopStallText(
  message: Pick<MessageRow, 'meta' | 'authorId'>,
  accounts: Record<string, { handle: string }>,
  t: Translate,
): string | null {
  const s = readLoopStall(message.meta);
  if (!s) return null;
  const handle = Object.hasOwn(accounts, message.authorId) ? accounts[message.authorId]?.handle : undefined;
  const name = clean(handle ?? UNKNOWN_ACCOUNT_LABEL);
  // 회차 상한 카드는 진전과 상관없이 멈춘다 — 「바뀐 것이 없어」로 적으면 틀린다(FX2c n5).
  if (s.cap) return `${t('ask.loopStall.capHead')}\n${t('ask.loopStall.capBody', { handle: name, max: LOOP_ROUND_MAX })}`;
  const body = t('ask.loopStall.body', { handle: name, idle: s.idle, round: s.round, max: LOOP_ROUND_MAX });
  return `${t('ask.loopStall.head')}\n${body}`;
}

/**
 * 막힘 카드(`meta.stuckCard`)와 풀림 줄(`meta.stuckResolved`)의 본문을 앱 언어로 적는다. 표지 모양이 틀리면 `null`(서버 본문). 글로만 그린다.
 */
export function stuckCardText(message: Pick<MessageRow, 'meta'>, t: Translate, locale: string): string | null {
  if (message.meta?.stuckResolved !== undefined) return t('ask.stuck.resolvedLine');
  const s = readStuckCard(message.meta);
  if (!s) return null;
  const span = blockedSpanLabel(s.minutes, locale);
  const where = s.stage === 'agent' ? t(`ask.stuck.agent.${s.why ?? 'silent'}` as const) : t(`ask.stuck.stage.${s.stage}` as const);
  const lines = [
    t(s.ended ? 'ask.stuck.headEnded' : s.again ? 'ask.stuck.headAgain' : 'ask.stuck.head', { span }),
    t('ask.stuck.where', { where: s.pr ? `${where} · ${clean(s.pr.repo)}#${s.pr.number}` : where }),
  ];
  if (s.hidden) lines.push(t('ask.stuck.hidden'));
  // 서버가 닫은 카드에는 고를 것이 없다.
  if (s.quota && !s.ended) {
    lines.push(s.quotaUntil ? t('ask.stuck.quotaUntil', { at: stallClockLabel(Date.parse(s.quotaUntil), Date.now(), locale) }) : t('ask.stuck.quota'));
  }
  return lines.join('\n');
}

/**
 * 조용할 때 한 줄(`meta.quietLine`)을 앱 언어로 적는다. 담당은 지금 이름으로 찾고, 진행 글의 멘션은 `plain` 이 이름으로 바꾼다.
 * 담당이 실려 왔는데 모르는 계정이거나 표지 모양이 틀리면 `null`(서버 본문). 글로만 그린다.
 */
export function quietLineText(
  message: Pick<MessageRow, 'meta'>, accounts: Record<string, { handle: string }>, t: Translate, locale: string, plain: (text: string) => string,
): string | null {
  const q = readQuietLine(message.meta);
  if (!q) return null;
  const who = q.agentId && Object.hasOwn(accounts, q.agentId) ? accounts[q.agentId]?.handle : undefined;
  if (q.agentId && !who) return null;
  const span = blockedSpanLabel(q.minutes, locale);
  const parts = [who ? t('speech.quiet.workingBy', { who: clean(who), span }) : t('speech.quiet.working', { span })];
  if (q.hidden) parts.push(t('speech.quiet.hidden'));
  else if (q.why === 'ci') parts.push(t('speech.quiet.ci'));
  else if (q.last) parts.push(t('speech.quiet.last', { ago: blockedSpanLabel(q.last.minutes, locale), text: clean(plain(q.last.text)) }));
  return parts.join(' · ');
}

const STALL_STEP_ID = /^s[1-9][0-9]{0,3}$/;
/** 서버가 싣는 상한(`loops/plan_progress.rs` 의 `WAKE_LIST_MAX`·`STALL_TITLE_MAX`). 제목은 서버가 글자 240개로 자르고 여기서는 UTF-16 단위로 센다 — 두 배까지 받는다. */
const STALL_STEPS_MAX = 8;
const STALL_TITLE_MAX = 480;

/**
 * 계획판 「멈춤?」 깨움 줄(`meta.planStall`)을 앱 언어로 적는다 — 사유 → 단계 목록(담당, 언제부터) → 할 일.
 * 시각은 보는 사람의 시간대로 적는다(본문은 서버가 UTC 로 적는다). 단계 목록이 없거나(옛 줄) 모양이 하나라도
 * 틀리면 `null` — 반쯤 그리지 않고 본문으로 물러난다. 제목은 남이 쓴 글이라 **글로만** 그린다(시스템 줄과 같다).
 */
export function planStallText(
  message: Pick<MessageRow, 'kind' | 'meta'>,
  accounts: Record<string, { handle: string }>,
  t: Translate,
  locale: string,
  now: number = Date.now(),
): string | null {
  if (message.kind !== 'system') return null;
  const raw = (message.meta as Record<string, unknown> | undefined)?.planStall;
  if (!raw || typeof raw !== 'object') return null;
  const { afterSec, managerId, steps, more } = raw as Record<string, unknown>;
  if (typeof afterSec !== 'number' || !Number.isFinite(afterSec) || afterSec < 3600) return null;
  if (typeof managerId !== 'string') return null;
  if (!Array.isArray(steps) || steps.length === 0 || steps.length > STALL_STEPS_MAX) return null;
  if (typeof more !== 'number' || !Number.isInteger(more) || more < 0 || more > 1000) return null;
  const name = (id: string) => clean((Object.hasOwn(accounts, id) ? accounts[id]?.handle : undefined) ?? UNKNOWN_ACCOUNT_LABEL);
  const lines = [t('plan.stallWake.head', { manager: name(managerId), span: new Intl.NumberFormat(locale, { style: 'unit', unit: 'hour', unitDisplay: 'long' }).format(Math.floor(afterSec / 3600)) })];
  for (const step of steps as unknown[]) {
    if (!step || typeof step !== 'object') return null;
    const { id, title, assigneeId, since } = step as Record<string, unknown>;
    if (typeof id !== 'string' || !STALL_STEP_ID.test(id)) return null;
    if (typeof title !== 'string' || title.length > STALL_TITLE_MAX) return null;
    if (assigneeId !== null && typeof assigneeId !== 'string') return null;
    const at = typeof since === 'string' ? Date.parse(since) : NaN;
    if (!Number.isFinite(at)) return null;
    const args = { id, title: stallTitleShort(clean(title)), since: stallClockLabel(at, now, locale) };
    lines.push(assigneeId === null
      ? t('plan.stallWake.stepNoWho', args)
      : t('plan.stallWake.step', { ...args, who: name(assigneeId) }));
  }
  if (more > 0) lines.push(t('plan.stallWake.more', { n: more }));
  lines.push(t('plan.stallWake.tail'));
  return lines.join('\n');
}

/** 앱 줄에 보이는 단계 제목의 글자 수 상한 — 8줄이 화면 반을 덮지 않게(designer nit). 본문·표지는 에이전트가 읽으므로 그대로 둔다. */
export const STALL_TITLE_SHOW = 60;

/** 제목을 [STALL_TITLE_SHOW] 글자(코드 포인트) 안으로 줄이고 넘치면 「…」를 붙인다 — 서로게이트 쌍을 가르지 않는다. */
export function stallTitleShort(title: string): string {
  const chars = Array.from(title);
  return chars.length <= STALL_TITLE_SHOW ? title : `${chars.slice(0, STALL_TITLE_SHOW - 1).join('').trimEnd()}…`;
}

/**
 * 제어 문자(C0·C1)·방향 바꿈 문자·줄/문단 구분·BOM 을 지운다 — 인자로 줄을 꾸미거나 순서를 뒤집지 못하게(C4). 줄바꿈은 공백으로.
 * 입력창 링크의 마우스 올림 주소(`ComposerEditor`)도 이것을 지난다 — 주소 안의 RLO 같은 글자가 보이는 주소를 뒤집지 못하게.
 */
export function clean(s: string): string {
  // eslint-disable-next-line no-control-regex
  return s.replace(/[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069\ufeff]/g, ' ');
}

/**
 * React 밖(`displayBody` — 미리보기·알림·검색 발췌)에서 지금 언어로 부른다. `useLocale` 과 같은 규약이다
 * (저장값이 모르는 언어면 브라우저에게 묻는다). #1305 의 `nowT()` 가 들어오면 그것으로 바꾼다.
 */
export function systemTextNow(
  message: Pick<MessageRow, 'kind' | 'meta'>, accounts: Record<string, { handle: string }>,
): string | null {
  const pref = usePrefsStore.getState().locale;
  const locale = isLocale(pref) ? pref : detectLocale();
  const t = translator(locale);
  return systemText(message, accounts, t) ?? planStallText(message, accounts, t, locale);
}

export type CredRoute = 'pref_miss' | 'pref_back' | 'tier_down' | 'tier_up' | 'turn_miss' | 'kind_miss';
const CRED_ROUTE_KEY: Record<CredRoute, string> = {
  pref_miss: 'system.credRoute.prefMiss',
  pref_back: 'system.credRoute.prefBack',
  tier_down: 'system.credRoute.tierDown',
  tier_up: 'system.credRoute.tierUp',
  turn_miss: 'system.credRoute.turnMiss',
  kind_miss: 'system.credRoute.kindMiss',
};
const CONNECTION_KIND: Record<string, MessageKey> = { pool: 'execCred.kind.pool', key: 'execCred.kind.key', local: 'execCred.kind.local' };
/** 한 줄에 적는 연결 수의 상한. */
const VIA_MAX = 50;
/** 새 기기 알림에서 돌게 만든 연결을 적는 조각(`meta.runDevice.connections`). 없거나(옛 줄·연결을 정하지 않은 에이전트) 모양이 틀리면 빈 글이다. */
function runDeviceVia(message: Pick<MessageRow, 'meta'>, t: Translate): string {
  const tag = (message.meta as Record<string, unknown> | undefined)?.runDevice as { connections?: unknown } | null | undefined;
  const list = tag?.connections;
  if (!Array.isArray(list) || list.length === 0 || list.length > VIA_MAX) return '';
  const names: string[] = [];
  for (const c of list as ({ kind?: unknown; name?: unknown; tool?: unknown } | null)[]) {
    if (typeof c?.kind !== 'string' || !Object.hasOwn(CONNECTION_KIND, c.kind)) return '';
    const kind = t(CONNECTION_KIND[c.kind]!);
    const name = routeText(c.name);
    if (c.name !== null && name === null) return '';
    // AI 도구 이름은 종류와 이름이 같은 연결이 또 있을 때만 서버가 싣는다.
    const tool = routeText(c.tool);
    names.push((name === null ? kind : t('runDevice.named', { kind, name })) + (tool ? ` (${tool})` : ''));
  }
  return t('runDevice.via', { names: names.join(', ') });
}

/** 문장이 키 표의 인자 밖에서 더 받는 자리표시자 — 앱이 `meta` 에서 읽어 끼운다. 사전 일치 시험이 이 표를 함께 본다. */
export const SYSTEM_META_ARGS: Readonly<Record<string, readonly string[]>> = Object.freeze({
  'system.runDevice.added': ['via'],
  'system.runDevice.addedSecrets': ['via'],
  'system.runDevice.addedOthers': ['via'],
  'system.runDevice.addedSecretsOthers': ['via'],
  'system.runDevice.addedManySecrets': ['via'],
  'system.runDevice.addedManySecretsOthers': ['via'],
  'system.credRoute.prefMiss': ['pref', 'to', 'why'],
  'system.credRoute.prefBack': ['to'],
  'system.credRoute.tierDown': ['fromTier', 'toTier', 'to', 'why'],
  'system.credRoute.tierUp': ['toTier', 'to'],
  'system.credRoute.turnMiss': ['from', 'to', 'why'],
  'system.credRoute.kindMiss': ['kind', 'to', 'why'],
});
const CRED_ROUTE_MISS = ['not_listed', 'no_harness', 'limited', 'not_here', 'busy', 'model'] as const;
const CRED_ROUTE_REASON = ['quota', 'key_cap', 'unreachable', 'model'] as const;
/** 서버 `plain_label` 은 UTF-16 80 단위로 자른다 — 여기서도 상한을 둔다(넘으면 버림). */
const CRED_ROUTE_TEXT_MAX = 200;

/**
 * 자격 길 줄의 갈래(`meta.credRoute.route`) — 키(`meta.i18n.key`)와 갈래가 같을 때만. 서버가 만든 `kind: 'system'` 줄만 본다.
 * 아이콘·색(`systemLine`)과 문장이 같은 판정을 쓴다.
 */
export function credRouteOf(message: Pick<MessageRow, 'kind' | 'meta'>): CredRoute | null {
  if (message.kind !== 'system') return null;
  const meta = (message.meta ?? {}) as Record<string, unknown>;
  const r = meta.credRoute as Record<string, unknown> | undefined;
  if (!r || typeof r !== 'object' || r.kind !== 'cred.route' || typeof r.route !== 'string') return null;
  if (!Object.hasOwn(CRED_ROUTE_KEY, r.route)) return null;
  const route = r.route as CredRoute;
  return parseSystemI18n(meta.i18n)?.key === CRED_ROUTE_KEY[route] ? route : null;
}

function routeText(v: unknown): string | null {
  if (typeof v !== 'string') return null;
  const s = clean(v).trim();
  return s && s.length <= CRED_ROUTE_TEXT_MAX ? s : null;
}

function routeTier(v: unknown): number | null {
  return typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 32767 ? v : null;
}

/** 서버 본문으로 물러난 자격 길 줄의 앞 화살표를 뗀다 — 화살표는 줄 왼쪽 아이콘이 이미 그린다. */
export function credRouteBody(message: Pick<MessageRow, 'kind' | 'meta'>, body: string): string {
  return credRouteOf(message) ? body.replace(/^[↪↩⤵⤴]\s*/u, '') : body;
}

/** 까닭 한 마디(`tier` 는 단계 넘어감의 앞 단계). 까닭이 `model` 인데 모델 칸이 없으면 그 연결의 모델을 아직 고르지 않은 것이다. */
function credRouteWhy(kind: 'miss' | 'reason', tag: string, rawModel: unknown, t: Translate, tier?: number): string | null {
  const key = `credRoute.${kind}.${tag}` as MessageKey;
  const args: Record<string, string | number> = tier === undefined ? {} : { fromTier: tier };
  if (tag !== 'model') return t(key, args);
  if (rawModel === undefined || rawModel === null) return t(kind === 'miss' ? 'credRoute.miss.modelUnset' : 'credRoute.reason.modelUnset', args);
  const model = routeText(rawModel);
  return model && t(key, { ...args, model });
}

/** 턴에 지정한 연결·선호 종류를 못 쓴 까닭 한 마디. 모르는 꼬리표면 `null`. */
function pickWhy(tag: unknown, rawModel: unknown, t: Translate): string | null {
  if (typeof tag !== 'string' || !(CRED_ROUTE_MISS as readonly string[]).includes(tag)) return null;
  if (tag !== 'model') return t(`credRoute.pick.${tag}` as MessageKey);
  if (rawModel === undefined || rawModel === null) return t('credRoute.pick.modelUnset');
  const model = routeText(rawModel);
  return model && t('credRoute.pick.model', { model });
}

/** 구독과 API 키 사이를 넘었으면 까닭 뒤에 붙일 말. 넘지 않았거나 모르면(칸 없음) 빈 글자, 재료가 틀리면 `null`. */
function crossedText(raw: unknown, t: Translate): string | null {
  if (raw === undefined) return '';
  const c = raw && typeof raw === 'object' ? raw as Record<string, unknown> : {};
  if (c.from === 'subscription' && c.to === 'api_key') return t('credRoute.crossed.api_key');
  if (c.from === 'api_key' && c.to === 'subscription') return t('credRoute.crossed.subscription');
  return null;
}

/**
 * 지정한 연결 때문에 시작하지 않은 턴(`meta.failure.turnPick`)의 한 줄. `required: false` 면 「꼭」 이라고 적지 않는다. 그 실패가 아니거나 재료가 틀리면 `null` —
 * 부르는 쪽이 실패 카드로 그린다. 결과는 글로만 그린다.
 */
export function turnPickStopText(message: Pick<MessageRow, 'meta' | 'authorId'>, accounts: Record<string, { handle: string }>, t: Translate): string | null {
  const raw = readFailureMeta(message.meta)?.turnPick as unknown;
  if (!raw || typeof raw !== 'object') return null;
  const { name, miss, required } = raw as Record<string, unknown>;
  const known = routeText(name);
  if (name !== null && !known) return null;
  if (required !== undefined && typeof required !== 'boolean') return null;
  // 여기에는 모델 이름이 오지 않는다.
  const why = miss === null ? t('credRoute.pick.notReceived') : miss === 'model' ? t('credRoute.pick.modelAny') : pickWhy(miss, null, t);
  if (!why) return null;
  const agent = clean((Object.hasOwn(accounts, message.authorId) ? accounts[message.authorId]?.handle : undefined) ?? UNKNOWN_ACCOUNT_LABEL);
  if (required === false) return known ? t('credRoute.stopPicked', { agent, name: known, why }) : t('credRoute.stopPickedUnnamed', { agent, why });
  return known ? t('credRoute.stop', { agent, name: known, why }) : t('credRoute.stopUnnamed', { agent, why });
}

/**
 * 자격 길 줄의 문장 재료를 `meta.credRoute` 에서 꺼낸다(security C3·C4 와 같은 규칙: 모양·길이 검사, 제어·방향 문자 지움,
 * 까닭은 사전에 있는 갈래만). 하나라도 틀리면 `null` — 반쯤 그리지 않고 본문으로 물러난다.
 */
export function credRouteArgs(message: Pick<MessageRow, 'kind' | 'meta'>, t: Translate): Record<string, string | number> | null {
  const route = credRouteOf(message);
  if (!route) return null;
  const r = (message.meta as Record<string, unknown>).credRoute as Record<string, unknown>;
  const to = r.to && typeof r.to === 'object' ? r.to as Record<string, unknown> : null;
  const toName = routeText(to?.name);
  if (!toName) return null;
  switch (route) {
    case 'pref_miss': {
      const pref = r.pref && typeof r.pref === 'object' ? r.pref as Record<string, unknown> : null;
      if (!pref || typeof r.miss !== 'string' || !(CRED_ROUTE_MISS as readonly string[]).includes(r.miss)) return null;
      const why = credRouteWhy('miss', r.miss, r.model, t);
      if (!why) return null;
      // 하네스 이름(`claude-code`)은 화면에 적지 않는다. 연결 없이 하네스만 있으면 모델을 고를 때 함께 저장된 것이다.
      const named = pref.name !== null && pref.name !== undefined;
      const prefHarness = routeText(pref.harness);
      const prefName = named ? routeText(pref.name) : prefHarness && t('credRoute.prefUnnamed');
      if (!prefName) return null;
      // 연결은 그대로고 하네스만 바뀌었으면 「A 대신 A」가 된다 — 이때도 고른 모델로 부른다.
      return { pref: prefHarness && prefName === toName ? t('credRoute.prefUnnamed') : prefName, to: toName, why };
    }
    case 'pref_back':
      return { to: toName };
    case 'tier_down': {
      const fromTier = routeTier(r.fromTier);
      const toTier = routeTier(r.toTier);
      if (fromTier === null || toTier === null || typeof r.reason !== 'string'
        || !(CRED_ROUTE_REASON as readonly string[]).includes(r.reason)) return null;
      const why = credRouteWhy('reason', r.reason, r.model, t, fromTier);
      return why ? { fromTier, toTier, to: toName, why } : null;
    }
    case 'tier_up': {
      const toTier = routeTier(r.toTier);
      return toTier === null ? null : { toTier, to: toName };
    }
    case 'turn_miss': {
      const from = r.from && typeof r.from === 'object' ? (r.from as Record<string, unknown>).name : undefined;
      const why = pickWhy(r.miss, r.model, t);
      // 지정한 뒤 지워진 연결은 이름이 없다.
      const fromName = from === null ? t('credRoute.pickUnnamed') : routeText(from) && t('credRoute.pickNamed', { name: routeText(from)! });
      const crossed = crossedText(r.crossed, t);
      return why && fromName && crossed !== null ? { from: fromName, to: toName, why: why + crossed } : null;
    }
    case 'kind_miss': {
      if (r.prefKind !== 'subscription' && r.prefKind !== 'api_key') return null;
      const kind = t(r.prefKind === 'api_key' ? 'prefKind.api_key' : 'prefKind.subscription');
      const why = r.miss === 'not_listed' ? t('credRoute.pick.kindNotListed', { kind }) : pickWhy(r.miss, r.model, t);
      const crossed = crossedText(r.crossed, t);
      return why && crossed !== null ? { kind, to: toName, why: why + crossed } : null;
    }
  }
}

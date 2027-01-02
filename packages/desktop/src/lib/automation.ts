import { timeZoneName } from './timeZoneName';
import type { AutomationMessageMeta, AutomationTrigger } from '@harkroom/shared';
import type { MessageKey, Translate } from '../i18n';

/**
 * 자동화가 쓴 메시지의 `meta.automation`(064). 모양이 어긋나면 null — 이름줄 칩은
 * 확실할 때만 선다(사람이 친 글에 ⚡ 가 붙으면 그 표시가 거짓말이 된다).
 */
export function readAutomationMeta(meta: Record<string, unknown>): AutomationMessageMeta | null {
  const a = meta.automation as Partial<AutomationMessageMeta> | undefined;
  if (!a || typeof a !== 'object' || typeof a.id !== 'string' || typeof a.name !== 'string') return null;
  return {
    id: a.id, name: a.name, trigger: typeof a.trigger === 'string' ? a.trigger : 'schedule', runId: String(a.runId ?? ''),
    // 에이전트가 `automation.run` 으로 돌린 회차(082). 옛 서버의 글에는 없다.
    ...(typeof a.initiatedBy === 'string' ? { initiatedBy: a.initiatedBy } : {}),
  };
}

/** 요일 이름은 `Intl` 이 푼다 — 사전에 일곱 낱말을 두 벌 적지 않는다. 2023-01-01 이 일요일이다. */
export function weekdayName(dow: number, locale: string): string {
  return new Date(Date.UTC(2023, 0, 1 + dow)).toLocaleDateString(locale || undefined, { weekday: 'short', timeZone: 'UTC' });
}

const GITHUB_EVENT: Record<string, MessageKey> = {
  push: 'automations.event.push',
  'pull_request.merged': 'automations.event.prMerged',
  'release.published': 'automations.event.release',
  'workflow_run.completed': 'automations.event.workflow',
};
const GITHUB_CHANGE: Record<string, MessageKey> = {
  added: 'automations.change.added', modified: 'automations.change.modified', removed: 'automations.change.removed',
};

/**
 * 트리거 한 줄 요약. "매주 월 09:00" · "example-org/app · 릴리스 게시 · main".
 * 시간대는 **`hereTz` 와 다를 때만** 적는다 — 같은 곳의 시각에는 군말이고, 다르면 빼면 안 된다.
 */
export function describeTrigger(trigger: AutomationTrigger, locale: string, t: Translate, hereTz?: string): string {
  if (trigger.kind === 'webhook') return t('automations.trigger.webhook');
  if (trigger.kind === 'failure') return t('automations.trigger.failure', { count: trigger.channelIds.length });
  if (trigger.kind === 'github') {
    const branch = trigger.branch ? ` · ${trigger.branch}` : '';
    const paths = trigger.paths?.length ? ` · ${trigger.paths.join(', ')}` : '';
    const changeKey = trigger.change ? GITHUB_CHANGE[trigger.change] : undefined;
    const change = changeKey ? ` (${t(changeKey)})` : '';
    const eventKey = GITHUB_EVENT[trigger.event];
    return t('automations.trigger.github', { repo: trigger.repo, event: eventKey ? t(eventKey) : trigger.event, rest: `${branch}${paths}${change}` });
  }
  const tail = trigger.tz === hereTz ? trigger.time : `${trigger.time} (${timeZoneName(trigger.tz, t)})`;
  if (trigger.freq === 'daily') return t('automations.trigger.daily', { at: tail });
  if (trigger.freq === 'weekly') {
    const days = trigger.weekdays.map((d) => weekdayName(d, locale)).join(', ');
    return t('automations.trigger.weekly', { days, at: tail });
  }
  return t('automations.trigger.monthly', { day: trigger.monthDay, at: tail });
}

/**
 * 본문에 넣을 수 있는 값. 이름은 서버가 실제로 채우는 것만 싣는다(`automation_hooks.rs`) —
 * 없는 이름은 `{{…}}` 글자 그대로 올라간다.
 */
export function insertableVars(kind: AutomationTrigger['kind'], event: string): { name: string; label: MessageKey }[] {
  const dates: { name: string; label: MessageKey }[] = [
    { name: 'date', label: 'automations.vars.date' },
    { name: 'yesterday', label: 'automations.vars.yesterday' },
    { name: 'lastWeek', label: 'automations.vars.lastWeek' },
    { name: 'lastWeek.start', label: 'automations.vars.lastWeekStart' },
    { name: 'lastWeek.end', label: 'automations.vars.lastWeekEnd' },
  ];
  if (kind === 'schedule') return dates;
  // 원인·횟수·링크는 서버가 본문 아래에 붙인다 — 넣을 값이 없다.
  if (kind === 'failure') return [];
  const grouped: { name: string; label: MessageKey }[] = [
    { name: 'events', label: 'automations.vars.events' },
    { name: 'events.count', label: 'automations.vars.count' },
  ];
  if (kind === 'webhook') return [...dates, { name: 'payload.', label: 'automations.vars.payload' }, ...grouped];
  const own: { name: string; label: MessageKey }[] = event === 'push'
    ? [{ name: 'files', label: 'automations.vars.files' }, { name: 'author', label: 'automations.vars.author' }, { name: 'commit.message', label: 'automations.vars.commit' }]
    : event === 'pull_request.merged'
      ? [{ name: 'pr.title', label: 'automations.vars.prTitle' }, { name: 'pr.url', label: 'automations.vars.prUrl' }, { name: 'author', label: 'automations.vars.author' }]
      : event === 'release.published'
        ? [{ name: 'release.tag', label: 'automations.vars.releaseTag' }, { name: 'release.url', label: 'automations.vars.releaseUrl' }, { name: 'author', label: 'automations.vars.author' }]
        : [{ name: 'workflow.name', label: 'automations.vars.workflowName' }, { name: 'workflow.conclusion', label: 'automations.vars.workflowResult' }];
  return [...dates, ...own, ...grouped];
}

/** 본문 맨 앞에서 부르는 이름(`@` 없이). 없으면 빈 글자. */
export function leadingHandle(body: string): string {
  return /^\s*@([\w.-]+)(?=\s|$)/.exec(body)?.[1] ?? '';
}

/** 본문 맨 앞의 부름을 `handle` 로 바꾼다. 없으면 앞에 붙인다. */
export function withLeadingHandle(body: string, handle: string): string {
  const rest = leadingHandle(body) ? body.replace(/^\s*@[\w.-]+\s*/, '') : body.trimStart();
  return `@${handle} ${rest}`;
}

/** 이 기기의 tz. 만들기 폼의 기본값이다. */
export function localTimeZone(): string {
  try { return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'; } catch { return 'UTC'; }
}

// ── 지금 한 번 돌리기(A안) ─────────────────────────────────────────────────

/** 이만큼 안에 다시 누르면 한 번 묻는다 — 반응이 없어 두 번 눌린 일(10-25)을 막는 선. */
export const RERUN_CONFIRM_MS = 10 * 60_000;

/**
 * 손으로 돌리면 서버는 이벤트 변수를 비워 둔다(`vars: {}`). 치환은 모르는 이름을 그대로
 * 남기므로 그 변수는 `{{release.tag}}` 글자 그대로 올라간다. 그런 이름을 돌려준다.
 * 일정 자동화는 손으로 돌려도 시각 변수를 지금 시각으로 채우고, `events`·`events.count` 는
 * 발송 때 늘 채워지므로 뺀다.
 */
export function unfilledManualVars(body: string, trigger: AutomationTrigger): string[] {
  if (trigger.kind === 'schedule') return [];
  const out = new Set<string>();
  for (const m of body.matchAll(/\{\{\s*([\w.]+)\s*\}\}/g)) {
    const name = m[1]!;
    if (name !== 'events' && name !== 'events.count') out.add(name);
  }
  return [...out];
}

/**
 * 회차 사유 코드 → 사람 말. **코드만 번역한다** — 서버가 준 글자를 그대로 그리지 않는다
 * (모르는 코드는 「알 수 없는 이유」). 자동 일시정지 사유 `post_refused:<code>` 도 받는다.
 */
export function runErrorText(code: string | null | undefined, t: Translate): string {
  const c = (code ?? '').replace(/^post_refused:/, '');
  switch (c) {
    case 'expired': return t('automations.err.expired');
    case 'automation_deleted': return t('automations.err.automationDeleted');
    case 'owner_deleted': return t('automations.err.ownerDeleted');
    case 'owner_disabled': return t('automations.err.ownerDisabled');
    case 'channel_deleted': return t('automations.err.channelDeleted');
    case 'channel_archived': return t('automations.err.channelArchived');
    case 'forbidden': return t('automations.err.forbidden');
    case 'rejected': return t('automations.err.rejected');
    case 'speaker_off': return t('automations.err.speakerOff');
    case 'speaker_not_yours': return t('automations.err.speakerNotYours');
    case 'speaker_forbidden': return t('automations.err.speakerForbidden');
    case 'bad_thread': return t('automations.err.badThread');
    case 'replaced_by_builtin': return t('automations.err.replacedByBuiltin');
    case 'rate_limited': return t('automations.err.rateLimited');
    case 'not_found': case 'not_yours': case 'already_attached': return t('automations.err.attachment');
    default: return t('automations.err.unknown');
  }
}

export function runStatusText(status: string, t: Translate): string {
  if (status === 'pending') return t('automations.status.pending');
  if (status === 'sent') return t('automations.status.sent');
  if (status === 'failed') return t('automations.status.failed');
  if (status === 'skipped') return t('automations.status.skipped');
  return status;
}

export function runTriggerText(kind: string, t: Translate): string {
  if (kind === 'manual') return t('automations.runTrigger.manual');
  if (kind === 'schedule') return t('automations.runTrigger.schedule');
  if (kind === 'github') return t('automations.runTrigger.github');
  if (kind === 'webhook') return t('automations.runTrigger.webhook');
  if (kind === 'failure') return t('automations.runTrigger.failure');
  return kind;
}

/** 오늘이면 시:분, 다른 날이면 월-일 시:분(사용자 시간대). */
export function runTime(iso: string, locale: string, now: Date = new Date()): string {
  const d = new Date(iso);
  const loc = locale || undefined;
  const hm = d.toLocaleTimeString(loc, { hour: '2-digit', minute: '2-digit', hour12: false });
  if (d.toDateString() === now.toDateString()) return hm;
  return `${d.toLocaleDateString(loc, { month: '2-digit', day: '2-digit' })} ${hm}`;
}

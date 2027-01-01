import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import type { AutomationEditView, AutomationGithubTrigger, AutomationIngressIssued, AutomationLastRun, AutomationRunView, AutomationTrigger, AutomationView } from '@harkroom/shared';
import { getController, type Controller } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { copyText } from '../../lib/clipboard';
import { ConfirmDialog } from '../ConfirmDialog';
import { Menu } from '../Menu';
import { setLeaveGuard } from './pendingEdits';
import { Button, Select, SettingsPage, Switch, TextInput } from './primitives';
import { TimeZoneSelect } from './TimeZoneSelect';
import { ChevronGlyph, ChoiceSeg, ConfirmBand, EmptyBox, LoadError, Mark, RowNote, Skeleton } from './rows';
import { errorText } from '../../lib/errorText';
import { useLocale, useT } from '../../i18n/useT';
import {
  describeTrigger, insertableVars, leadingHandle, localTimeZone, RERUN_CONFIRM_MS, runErrorText, runStatusText, runTime, runTriggerText,
  unfilledManualVars, weekdayName, withLeadingHandle,
} from '../../lib/automation';
import { ApiError } from '../../lib/api';

/**
 * 자동화(064) — "무슨 일이 생기면 → **내 이름으로** 정한 채널/DM 에 이 글을 쓴다".
 *
 * 액션이 글 한 줄인 이유는 서버 마이그레이션 주석에 있다: 글이 `postMessage` 를 그대로
 * 지나야 멘션·턴·진행 표시가 사람이 친 것과 똑같이 따라온다. 그래서 이 화면이 받는 것도
 * 결국 **본문**이고, 에이전트를 부르려면 본문 맨 앞에 `@handle` 을 쓴다.
 *
 * 만든 사람만 본다(서버가 `owner_id` 로 거른다). 남의 자동화가 이 목록에 없는 것은 결함이 아니다.
 *
 * 승인을 기다리는 제안은 내 자동화와 **따로** 위에 선다(설정 10판). 목록은 **최신이 위**이고 줄은 **접힌 채**
 * 선다 — 본문·밖에서 부르는 키·이력은 펼쳐야 보이고, 돌리기·고치기·삭제는 줄의 ⋯ 에 있다. 서버는 `created_at` 오름차순으로 주므로 정렬은 여기서 한다
 * (옛 서버에도 그대로 듣는다).
 */

type Kind = AutomationTrigger['kind'];

/**
 * [지금 한 번 돌리기] 한 번의 진행(A안, 스레드 314478b5). 서버는 202 로 대기 회차만 주고 글은
 * sweeper 가 15초 안쪽에 올린다 — 그래서 회차 id 로 다시 읽어 결과를 기다린다. 자동화마다
 * 따로 둔다(공용 busy 는 0.1초 켜졌다 꺼져 눌린 줄 몰랐다). 결과 줄은 저절로 사라지지 않는다.
 */
type RunState =
  | { phase: 'pending'; runId: string | null }
  | { phase: 'sent'; runId: string; at: string; messageId: string | null }
  | { phase: 'failed'; runId: string | null; code: string }
  | { phase: 'slow'; runId: string };

/** 서버가 자동화를 끄지 않는 실패 — 이것만 [다시 돌리기]를 준다. 나머지(게시 거부)는 꺼진다. */
const RETRYABLE_RUN_ERRORS = new Set(['expired', 'automation_deleted']);

const POLL_MS = 2_000;
const POLL_LIMIT_MS = 30_000;
type Freq = 'daily' | 'weekly' | 'monthly';
type GhEvent = AutomationGithubTrigger['event'];
type GhChange = NonNullable<AutomationGithubTrigger['change']>;

interface Draft {
  name: string; channelId: string; body: string; kind: Kind;
  freq: Freq; weekdays: number[]; monthDay: string; time: string; tz: string;
  repo: string; event: GhEvent; branch: string; paths: string; change: GhChange;
  /** 초. 비우거나 0 이면 이벤트마다 한 번. */
  debounce: string;
  /** 실패를 셀 채널(「같은 실패가 되풀이될 때」). */
  watch: string[];
}

/** 서버의 상한과 같다(`automation_failure.rs`). */
const WATCH_MAX = 20;

const emptyDraft = (): Draft => ({
  name: '', channelId: '', body: '', kind: 'schedule',
  freq: 'weekly', weekdays: [1], monthDay: '1', time: '09:00', tz: localTimeZone(),
  repo: '', event: 'push', branch: 'main', paths: '', change: 'any', debounce: '', watch: [],
});

function draftToTrigger(d: Draft): AutomationTrigger {
  if (d.kind === 'webhook') return { kind: 'webhook' };
  if (d.kind === 'failure') return { kind: 'failure', channelIds: d.watch };
  if (d.kind === 'github') {
    const paths = d.paths.split(/[\n,]/).map((x) => x.trim()).filter(Boolean);
    return {
      kind: 'github', repo: d.repo.trim(), event: d.event,
      ...(d.branch.trim() ? { branch: d.branch.trim() } : {}),
      ...(paths.length ? { paths } : {}),
      ...(d.change !== 'any' ? { change: d.change } : {}),
    };
  }
  if (d.freq === 'daily') return { kind: 'schedule', freq: 'daily', time: d.time, tz: d.tz };
  if (d.freq === 'weekly') return { kind: 'schedule', freq: 'weekly', weekdays: d.weekdays, time: d.time, tz: d.tz };
  return { kind: 'schedule', freq: 'monthly', monthDay: Number(d.monthDay) || 1, time: d.time, tz: d.tz };
}

function triggerToDraft(a: AutomationView): Draft {
  const t = a.trigger;
  const base = { ...emptyDraft(), name: a.name, channelId: a.channelId, body: a.body, kind: t.kind, debounce: a.debounceSec ? String(a.debounceSec) : '' };
  if (t.kind === 'webhook') return base;
  if (t.kind === 'failure') return { ...base, watch: t.channelIds };
  if (t.kind === 'github') {
    return { ...base, repo: t.repo, event: t.event, branch: t.branch ?? '', paths: (t.paths ?? []).join('\n'), change: t.change ?? 'any' };
  }
  return {
    ...base, freq: t.freq,
    weekdays: t.freq === 'weekly' ? t.weekdays : [1],
    monthDay: t.freq === 'monthly' ? String(t.monthDay) : '1',
    time: t.time, tz: t.tz,
  };
}

export function AutomationsSettings({ onOpenMessage }: {
  /** 「글 열기」 — 설정을 닫고 그 글로 간다. 없으면 링크를 세우지 않는다. */
  onOpenMessage?(messageId: string): void;
} = {}) {
  const t = useT();
  const locale = useLocale();
  const channels = useActiveStore((s) => s.channels);
  const dms = useActiveStore((s) => s.dms);
  const accounts = useActiveStore((s) => s.accounts);
  const meId = useActiveStore((s) => s.me?.id ?? null);

  const [items, setItems] = useState<AutomationView[] | 'error' | null>(null);
  /** 이미 있는 자동화의 수정 제안. 옛 서버에는 없다. */
  const [edits, setEdits] = useState<AutomationEditView[]>([]);
  /** 서버가 받는다고 할 때만 새로 고를 수 있다. 이미 그 조건인 자동화는 고치는 동안 보인다. */
  const [failureOn, setFailureOn] = useState(false);
  /** 거짓이면 서버가 세기만 한다 — 「부른다」고만 적으면 거짓말이 된다. */
  const [failureCalls, setFailureCalls] = useState(false);
  const [draft, setDraft] = useState<Draft | null>(null);
  /** 폼을 열 때의 값 — 이것과 달라졌을 때만 떠나기 전에 묻는다. */
  const [opened, setOpened] = useState<Draft | null>(null);
  const dirty = draft !== null && JSON.stringify(draft) !== JSON.stringify(opened);
  const [leaving, setLeaving] = useState<{ go: () => void } | null>(null);
  useEffect(() => (dirty ? setLeaveGuard((go) => setLeaving({ go })) : undefined), [dirty]);
  const openForm = (d: Draft) => { setOpened(d); setDraft(d); };
  const [editingId, setEditingId] = useState<string | null>(null);
  /** 펼친 줄의 실행 이력. 없으면 아직 읽는 중이다. */
  const [runs, setRuns] = useState<Record<string, AutomationRunView[] | 'error'>>({});
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  /** 펼친 카드 id. 기본은 전부 접힘이고, 다시 불러와도(reload) 펼친 것은 그대로 둔다. */
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const loadRuns = async (id: string) => {
    try {
      const got = await getController().api.getAutomation(id);
      setRuns((prev) => ({ ...prev, [id]: got.runs }));
    } catch { setRuns((prev) => ({ ...prev, [id]: 'error' })); }
  };
  const openDetails = (id: string) => { setExpanded((prev) => new Set(prev).add(id)); void loadRuns(id); };
  const toggleExpanded = (id: string) => {
    if (!expanded.has(id)) { openDetails(id); return; }
    setExpanded((prev) => { const next = new Set(prev); next.delete(id); return next; });
  };
  const [busy, setBusy] = useState(false);
  /** 실패는 누른 줄에 선다. `id` 가 없으면 만들기·고치기 칸의 것이다. */
  const [error, setError] = useState<{ id: string | null; text: string } | null>(null);
  /** 방금 받은 수신 키. **이 화면을 떠나면 다시 볼 수 없다** — 서버가 원문을 남기지 않는다. */
  const [issued, setIssued] = useState<{ id: string; ingress: AutomationIngressIssued } | null>(null);
  const baseUrl = getController().api.baseUrl;
  const [runState, setRunState] = useState<Record<string, RunState>>({});
  /** 확인을 받는 중인 자동화 — 10분 안 재실행이거나 채울 수 없는 트리거 변수가 있을 때. */
  const [confirmRun, setConfirmRun] = useState<string | null>(null);
  const alive = useRef(true);
  useEffect(() => () => { alive.current = false; }, []);

  const reload = useCallback(() => {
    const { api } = getController();
    void api.listAutomations().then((got) => { setItems(got); setEdits(api.automationEdits ?? []); setFailureOn(api.failureTrigger === true); setFailureCalls(api.failureTriggerCalls === true); }).catch(() => setItems('error'));
  }, []);
  useEffect(() => { reload(); }, [reload]);

  /** 채널 이름. 비공개·보관은 글자로도 적는다 — 승인하는 사람이 어느 채널을 여는지 이름만 보고 알게. */
  const channelText = useCallback((c: { id: string; name: string | null; visibility?: string; archivedAt?: string | null }) => {
    const marks = [c.visibility === 'private' && t('automations.channel.private'), c.archivedAt && t('automations.channel.archived')].filter(Boolean);
    return `${c.visibility === 'private' ? '🔒' : '#'}${c.name ?? c.id}${marks.length ? ` (${marks.join(', ')})` : ''}`;
  }, [t]);
  /** 대상 후보: 보관되지 않은 채널 + DM. DM 은 상대 handle 로 부른다. */
  const targets = useMemo(() => {
    const ch = channels.filter((c) => c.kind !== 'dm' && !c.archivedAt)
      .map((c) => ({ value: c.id, label: channelText(c) }));
    const dm = dms.map((d) => {
      const others = d.memberIds.filter((id) => id !== meId).map((id) => `@${accounts[id]?.handle ?? '…'}`);
      return { value: d.id, label: t('automations.form.dmLabel', { who: others.join(', ') || t('automations.form.dmSelf') }) };
    });
    return [...ch, ...dm];
  }, [channels, dms, accounts, meId, t, channelText]);
  /** 실패를 셀 수 있는 채널 — DM 은 받지 않는다. 이미 고른 채널은 보관됐거나 못 보게 됐어도 뺄 수 있게 남긴다. */
  const watchable = useMemo(() => channels.filter((c) => c.kind !== 'dm' && !c.archivedAt)
    .map((c) => ({ value: c.id, label: channelText(c) })), [channels, channelText]);
  /** 보관된 채널도 이름을 안다. 목록에 아예 없는 채널만 「볼 수 없는 채널」이다. */
  const watchLabel = (id: string) => {
    const c = channels.find((x) => x.id === id && x.kind !== 'dm');
    return c ? channelText(c) : t('automations.row.unknownTarget');
  };
  /** 폼을 열 때 이미 고른 채널이 맨 앞이다. 누르는 동안에는 자리를 바꾸지 않는다 — 그래서 `draft` 가 아니라 `opened` 를 본다. */
  const pinned = opened?.watch ?? [];
  const watchOptions = [...pinned.map((id) => ({ value: id, label: watchLabel(id) })), ...watchable.filter((c) => !pinned.includes(c.value))];
  const agents = useMemo(() => Object.values(accounts).filter((a) => a.kind === 'agent' && !a.disabled)
    .map((a) => a.handle).sort((x, y) => x.localeCompare(y)), [accounts]);
  const targetLabel = (id: string) => targets.find((x) => x.value === id)?.label ?? watchLabel(id);

  const act = async (id: string | null, fn: () => Promise<unknown>, fallback: string) => {
    setError(null);
    setBusy(true);
    try { await fn(); reload(); return true; } catch (e) {
      setError({ id, text: errorText(e, t, fallback) });
      // 본 제안이 이미 바뀌었다 — 새 내용을 보여야 다시 고를 수 있다.
      if (e instanceof ApiError && e.code === 'edit_changed') reload();
      return false;
    } finally { setBusy(false); }
  };

  const save = async () => {
    if (!draft) return;
    const debounce = Number(draft.debounce);
    const input = {
      name: draft.name.trim(), channelId: draft.channelId, body: draft.body, trigger: draftToTrigger(draft),
      debounceSec: draft.kind !== 'schedule' && draft.kind !== 'failure' && Number.isInteger(debounce) && debounce > 0 ? Math.min(debounce, 3600) : null,
    };
    const ok = await act(
      null,
      () => editingId ? getController().api.updateAutomation(editingId, input) : getController().api.createAutomation(input),
      t('automations.form.saveFailed'),
    );
    if (ok) { setDraft(null); setEditingId(null); }
  };

  /**
   * 이 화면에서 넣은 회차의 시각. 10분 확인의 기준을 `lastRun` 에만 두면 옛 서버(lastRun 없음)에서
   * 확인이 아예 안 떠 「4분 뒤 또 누름」이 그대로 난다 — 그래서 여기서 넣은 것도 기억한다.
   */
  const localRuns = useRef<Record<string, { createdAt: string; messageId: string | null }>>({});
  const recentRun = (a: AutomationView): { createdAt: string; messageId: string | null } | null => {
    const mine = localRuns.current[a.id];
    const server = a.lastRun ? { createdAt: a.lastRun.createdAt, messageId: a.lastRun.messageId } : null;
    const last = mine && (!server || mine.createdAt > server.createdAt) ? mine : server;
    return last && Date.now() - Date.parse(last.createdAt) < RERUN_CONFIRM_MS ? last : null;
  };

  const setRun = (id: string, st: RunState | null) => setRunState((prev) => {
    const next = { ...prev };
    if (st) next[id] = st; else delete next[id];
    return next;
  });

  /** 회차 id 로 2초마다 다시 읽는다(최대 30초). 옛 서버(lastRun 없음)에도 runs 로 듣는다. */
  const waitForRun = async (ctl: Controller, id: string, runId: string) => {
    const started = Date.now();
    while (alive.current && Date.now() - started < POLL_LIMIT_MS) {
      await new Promise((r) => setTimeout(r, POLL_MS));
      if (!alive.current) return;
      try {
        // 누를 때의 컨트롤러로 묻는다 — 기다리는 사이 커뮤니티를 바꾸면 다른 서버에 묻게 된다.
        const { runs: latest } = await ctl.api.getAutomation(id);
        const r = latest.find((x) => x.id === runId);
        if (r && r.status !== 'pending') {
          if (r.status === 'sent' && localRuns.current[id]) localRuns.current[id] = { ...localRuns.current[id]!, messageId: r.messageId };
          setRun(id, r.status === 'sent'
            ? { phase: 'sent', runId, at: r.finishedAt ?? r.createdAt, messageId: r.messageId }
            : { phase: 'failed', runId, code: r.error ?? r.status });
          setRuns((prev) => ({ ...prev, [id]: latest }));
          reload();
          return;
        }
      } catch { /* 한 번 못 읽은 것은 다음 박자에 다시 본다 */ }
    }
    if (alive.current) { setRun(id, { phase: 'slow', runId }); reload(); }
  };

  const doRun = async (a: AutomationView) => {
    setConfirmRun(null);
    setError(null);
    setRun(a.id, { phase: 'pending', runId: null });
    let run: AutomationRunView;
    const ctl = getController();
    try {
      run = await ctl.api.runAutomation(a.id);
    } catch (e) {
      // 429 는 서버가 자동화를 껐다는 뜻이다 — 사유 코드로 말하고 목록을 다시 읽어 꺼진 것을 보인다.
      if (e instanceof ApiError && e.code === 'rate_limited') { setRun(a.id, { phase: 'failed', runId: null, code: 'rate_limited' }); reload(); return; }
      setRun(a.id, null);
      setError({ id: a.id, text: errorText(e, t, t('automations.row.runFailed')) });
      return;
    }
    localRuns.current[a.id] = { createdAt: run.createdAt, messageId: null };
    if (!alive.current) return;
    setRun(a.id, { phase: 'pending', runId: run.id });
    reload();
    await waitForRun(ctl, a.id, run.id);
  };

  const startRun = (a: AutomationView) => {
    if (recentRun(a) || unfilledManualVars(a.body, a.trigger).length > 0) { setConfirmRun(a.id); return; }
    void doRun(a);
  };

  const openMessageLink = (messageId: string | null | undefined, label: string, testId: string) =>
    messageId && onOpenMessage ? (
      <button type="button" data-testid={testId} className="text-link hover:underline"
        onClick={() => onOpenMessage(messageId)}>{label}</button>
    ) : null;

  const canSave = !!draft && draft.name.trim() !== '' && draft.channelId !== '' && draft.body.trim() !== ''
    && (draft.kind !== 'schedule' || (/^([01]\d|2[0-3]):[0-5]\d$/.test(draft.time) && draft.tz.trim() !== ''
      && (draft.freq !== 'weekly' || draft.weekdays.length > 0)))
    && (draft.kind !== 'failure' || (draft.watch.length > 0 && draft.watch.length <= WATCH_MAX && agents.includes(leadingHandle(draft.body))))
    && (draft.kind !== 'github' || /^[\w.-]+\/[\w.-]+$/.test(draft.repo.trim()));

  const issue = async (id: string) => {
    setError(null);
    try {
      setIssued({ id, ingress: await getController().api.issueAutomationIngress(id) });
      reload();
    } catch (e) { setError({ id, text: errorText(e, t, t('automations.ingress.issueFailed')) }); }
  };

  /** 최신이 위. ISO 문자열이라 사전순 비교가 곧 시간순이다. 같으면 id 로 고정해 순서가 튀지 않게 한다. */
  const rows = useMemo(() => (Array.isArray(items) ? [...items] : [])
    .sort((x, y) => (y.createdAt > x.createdAt ? 1 : y.createdAt < x.createdAt ? -1 : y.id.localeCompare(x.id))), [items]);
  const proposals = rows.filter((a) => !a.approvedAt);
  const mine = rows.filter((a) => a.approvedAt);
  const editRows = edits.flatMap((e) => { const a = mine.find((x) => x.id === e.automationId); return a ? [{ e, a }] : []; });
  const hereTz = localTimeZone();
  const summary = (a: AutomationView) => `${describeTrigger(a.trigger, locale, t, hereTz)} → ${targetLabel(a.channelId)}`;

  /** 줄 오른쪽의 상태 한 마디. 서버가 멈춘 것이 마지막 실행보다 먼저다. */
  const rowStatus = (a: AutomationView): ReactNode => {
    if (!a.enabled && a.pausedReason) {
      return <Mark kind="attention" testId="automation-paused">{t('automations.row.paused', { reason: runErrorText(a.pausedReason, t) })}</Mark>;
    }
    const last: AutomationLastRun | null | undefined = a.lastRun;
    if (last === undefined) return null; // 옛 서버 — 모르는 것을 「없다」로 적지 않는다
    if (last === null) {
      if (runState[a.id]?.phase === 'pending') return null;
      return <span data-testid="automation-last-run" className="text-meta text-fg-muted">{t('automations.row.neverRun')}</span>;
    }
    const at = runTime(last.createdAt, locale);
    return (
      <span data-testid="automation-last-run" className="flex flex-wrap items-center gap-x-2 text-meta text-fg-muted">
        {last.status === 'sent' ? <Mark kind="ok">{t('automations.row.posted', { at })}</Mark>
          : last.status === 'failed' ? <Mark kind="off">{t('automations.row.lastFailed', { at })}{last.error ? ` · ${runErrorText(last.error, t)}` : ''}</Mark>
            : <span>{at} · {runStatusText(last.status, t)}</span>}
        {last.status === 'sent' && openMessageLink(last.messageId, t('automations.row.openMessage'), 'automation-last-run-open')}
      </span>
    );
  };

  /** 버튼 아래 결과 줄 — 이 화면에서 누른 회차일 때만. */
  const runResult = (a: AutomationView) => {
    const st = runState[a.id];
    if (!st) return null;
    const target = targetLabel(a.channelId);
    const dismiss = st.phase === 'pending' ? null : (
      <button type="button" className="text-fg-subtle hover:underline" onClick={() => setRun(a.id, null)}>{t('automations.run.dismiss')}</button>
    );
    const box = 'mt-2 flex flex-wrap items-start gap-2 rounded-row px-3 py-2 text-body';
    if (st.phase === 'pending') {
      return (
        <div role="status" data-testid="automation-run-result" data-phase="pending" className={`${box} bg-surface-sunken`}>
          <span aria-hidden className="font-bold text-fg-subtle">⋯</span>
          <span className="min-w-0 flex-1">{t('automations.run.pending', { target })}
            <span className="block text-meta text-fg-muted">{t('automations.run.pendingSub')}</span></span>
        </div>
      );
    }
    if (st.phase === 'sent') {
      return (
        <div role="status" data-testid="automation-run-result" data-phase="sent" className={`${box} bg-success-surface`}>
          <span aria-hidden className="font-bold text-success">✓</span>
          <span className="min-w-0 flex-1">{t('automations.run.sent', { at: runTime(st.at, locale), target })}
            {st.messageId && onOpenMessage && <> · {openMessageLink(st.messageId, `${t('automations.row.openMessage')} →`, 'automation-run-open')}</>}
            <span className="block text-meta text-fg-muted">{t('automations.run.sentSub')}</span></span>
          {dismiss}
        </div>
      );
    }
    if (st.phase === 'failed') {
      const limited = st.code === 'rate_limited';
      // 게시 거부는 서버가 그 자리에서 자동화를 끈다(`pauseForRefusal`) — 다시 돌려도 같은 데서 막힌다.
      const paused = !limited && !RETRYABLE_RUN_ERRORS.has(st.code);
      return (
        <div role="alert" data-testid="automation-run-result" data-phase="failed" className={`${box} bg-danger-surface`}>
          <span aria-hidden className="font-bold text-danger">!</span>
          <span className="min-w-0 flex-1">{limited ? runErrorText(st.code, t) : t('automations.run.failed', { reason: runErrorText(st.code, t) })}
            {!limited && <span className="block text-meta text-fg-muted">{t(paused ? 'automations.run.failedPausedSub' : 'automations.run.failedSub')}</span>}</span>
          {!limited && !paused && <button type="button" className="text-link hover:underline" onClick={() => void doRun(a)}>{t('automations.run.retry')}</button>}
          {dismiss}
        </div>
      );
    }
    return (
      <div role="status" data-testid="automation-run-result" data-phase="slow" className={`${box} bg-warning-surface`}>
        <span aria-hidden className="font-bold text-warning">…</span>
        <span className="min-w-0 flex-1">{t('automations.run.slow')}
          <span className="block text-meta text-fg-muted">{t('automations.run.slowSub')}</span></span>
        <button type="button" className="text-link hover:underline"
          onClick={() => openDetails(a.id)}>{t('automations.run.openHistory')}</button>
        {dismiss}
      </div>
    );
  };

  /** 10분 안 재실행·채울 수 없는 트리거 변수 — 둘 다면 한 장에 두 문장. */
  const runConfirm = (a: AutomationView) => {
    if (confirmRun !== a.id) return null;
    const recent = recentRun(a);
    const vars = unfilledManualVars(a.body, a.trigger);
    return (
      <ConfirmBand testId="automation-run-confirm" actions={<>
        {recent && openMessageLink(recent.messageId, t('automations.confirm.openRecent', { at: runTime(recent.createdAt, locale) }), 'automation-confirm-open')}
        <Button onClick={() => setConfirmRun(null)}>{t('automations.confirm.cancel')}</Button>
        <Button variant="solid" onClick={() => void doRun(a)}>
          {recent ? t('automations.confirm.again') : t('automations.confirm.sendAnyway')}
        </Button>
      </>}>
        {recent && <p>
          <b className="font-semibold">{t('automations.confirm.recent', {
            ago: Math.max(1, Math.round((Date.now() - Date.parse(recent.createdAt)) / 60_000)), at: runTime(recent.createdAt, locale),
          })}</b> {t('automations.confirm.recentSub')}
        </p>}
        {vars.length > 0 && <p>
          <b className="font-semibold">{t('automations.confirm.vars')}</b> {t('automations.confirm.varsSub', { vars: vars.map((v) => `{{${v}}}`).join(' · ') })}
        </p>}
      </ConfirmBand>
    );
  };

  const deleteConfirm = (a: AutomationView) => (confirmDelete !== a.id ? null : (
    <ConfirmBand testId="automation-delete-confirm" actions={<>
      <Button onClick={() => setConfirmDelete(null)}>{t('automations.form.cancel')}</Button>
      <Button variant="danger" disabled={busy}
        onClick={() => void act(a.id, () => getController().api.deleteAutomation(a.id), t('automations.row.deleteFailed')).then(() => setConfirmDelete(null))}>
        {t('automations.row.confirmDelete')}
      </Button>
    </>}>
      <p>{t('automations.row.deleteNote')}</p>
    </ConfirmBand>
  ));

  /** 수정 제안의 실패는 제안 줄에 선다. 제안이 사라졌으면 그 자동화의 줄에 선다 — 까닭 없이 줄만 없어지지 않게. */
  const editErrorId = (a: AutomationView) => `edit:${a.id}`;
  const rowError = (a: AutomationView) => (error?.id === a.id || (error?.id === editErrorId(a) && !editRows.some((x) => x.a.id === a.id))) && <RowNote testId="automation-row-error">{error.text}</RowNote>;

  const startNew = () => { setError(null); setEditingId(null); openForm({ ...emptyDraft(), channelId: targets[0]?.value ?? '' }); };
  /** 고치는 칸은 목록 **위**에 선다 — 아래쪽 줄에서 열면 화면 밖이라, 열 때마다 그리로 옮기고 이름 칸에 커서를 둔다. */
  const formRef = useRef<HTMLElement>(null);
  const [editTurn, setEditTurn] = useState(0);
  const startEdit = (a: AutomationView) => { setError(null); setEditingId(a.id); openForm(triggerToDraft(a)); setEditTurn((n) => n + 1); };
  useEffect(() => {
    if (editTurn === 0) return;
    formRef.current?.scrollIntoView?.({ block: 'start' });
    formRef.current?.querySelector('input')?.focus({ preventScroll: true });
  }, [editTurn]);
  const bodyRef = useRef<HTMLTextAreaElement>(null);
  /** 고른 값을 커서 자리에 넣고, 이어 칠 수 있게 커서를 그 뒤에 둔다. */
  const insertVar = (name: string) => {
    if (!draft) return;
    const el = bodyRef.current;
    const from = el?.selectionStart ?? draft.body.length;
    const to = el?.selectionEnd ?? from;
    const token = `{{${name}}}`;
    setDraft({ ...draft, body: draft.body.slice(0, from) + token + draft.body.slice(to) });
    // 받은 값은 이름을 사람이 채운다 — `{{payload.|}}` 에 커서를 둔다.
    const caret = from + token.length - (name.endsWith('.') ? 2 : 0);
    requestAnimationFrame(() => { el?.focus(); el?.setSelectionRange(caret, caret); });
  };

  const AREA = 'w-full rounded-row border border-border bg-field px-3 py-2 text-fg placeholder-fg-subtle';
  const heading = 'mb-1 text-meta font-semibold text-fg-muted';
  const box = 'divide-y divide-border rounded-card border border-border bg-surface-raised';

  /** 밖에서 부르기 — GitHub·다른 서비스 자동화에만. */
  const ingress = (a: AutomationView) => (a.trigger.kind === 'schedule' || a.trigger.kind === 'failure' ? null : (
    <div data-testid="automation-ingress">
      <div className={heading}>{t('automations.detail.outside')}</div>
      <div className="flex flex-wrap items-center gap-2">
        {a.ingressEnabledAt
          ? <Mark kind="ok">{t('automations.ingress.on')}</Mark>
          : <span className="text-meta text-fg-muted">{t('automations.ingress.off')}</span>}
        <Button onClick={() => void issue(a.id)}>
          {a.ingressEnabledAt ? t('automations.ingress.reissue') : t('automations.ingress.enable')}
        </Button>
        {a.ingressEnabledAt && (
          <Button onClick={() => void act(a.id, async () => {
            await getController().api.revokeAutomationIngress(a.id);
            if (issued?.id === a.id) setIssued(null);
          }, t('automations.ingress.issueFailed'))}>{t('automations.ingress.disable')}</Button>
        )}
      </div>
      {issued?.id === a.id && <IssuedKey ingress={issued.ingress} baseUrl={baseUrl} onClose={() => setIssued(null)} />}
      <p className="mt-2 break-keep text-meta text-fg-muted">
        {t('automations.ingress.keyNote')}{a.trigger.kind === 'github' && <> {t('automations.ingress.githubHint')}</>}
      </p>
    </div>
  ));

  const history = (a: AutomationView) => {
    const list = runs[a.id];
    return (
      <div>
        <div className={heading}>{t('automations.row.history')}</div>
        {list === undefined && <p role="status" className="text-meta text-fg-muted">{t('automations.list.loading')}</p>}
        {list === 'error' && <p role="alert" className="text-meta text-danger">{t('automations.runs.loadFailed')}</p>}
        {Array.isArray(list) && (
          <table data-testid="automation-runs" className="w-full text-meta">
            <tbody>
              {list.length === 0 && <tr><td className="text-fg-muted">{t('automations.runs.empty')}</td></tr>}
              {list.map((r) => (
                <tr key={r.id} data-testid="automation-run-row"
                  className={`border-t border-border first:border-t-0${runState[a.id]?.runId === r.id ? ' bg-surface-sunken' : ''}`}>
                  <td className="whitespace-nowrap py-1 pr-3 text-fg-muted">{runTime(r.createdAt, locale)}</td>
                  <td className="py-1 pr-3">
                    {runTriggerText(r.triggerKind, t)}
                    {r.initiatedBy && (
                      // 에이전트가 돌린 회차(082). 원인 메시지는 링크 글자로 hover 에 둔다.
                      <span data-testid="automation-run-initiator" className="ml-1 text-fg-muted"
                        title={r.causeMessageId ? t('automations.runs.causeTooltip', { link: `harkroom://message/${r.causeMessageId}` }) : undefined}
                      >{t('automations.runs.byAgent', { who: `@${accounts[r.initiatedBy]?.handle ?? '…'}` })}</span>
                    )}
                  </td>
                  <td className={`py-1 pr-3 ${r.status === 'failed' ? 'text-danger' : 'text-fg'}`}>{runStatusText(r.status, t)}</td>
                  <td className="py-1 pr-3">{r.status === 'sent' ? openMessageLink(r.messageId, t('automations.row.openMessage'), 'automation-run-open-row') : null}</td>
                  <td className="py-1 text-fg-muted">{r.error ? runErrorText(r.error, t) : ''}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    );
  };

  const bodyText = (a: AutomationView) => <pre className="whitespace-pre-wrap break-words rounded-row bg-surface-sunken p-2.5 text-body text-fg">{a.body}</pre>;

  /** 지켜볼 채널의 이름. 「세기만」은 켜져 있는 줄에만 적는다 — 제안 줄은 안내 문구가 대신 말한다. */
  const watched = (a: AutomationView) => (a.trigger.kind !== 'failure' ? null : (
    <div data-testid="automation-watched">
      <div className={heading}>{t('automations.form.watch')}</div>
      <p className="text-body text-fg [overflow-wrap:anywhere]">{a.trigger.channelIds.map(watchLabel).join(', ')}</p>
      {failureOn && a.enabled && !failureCalls && <p data-testid="automation-count-only" className="break-keep text-meta font-semibold text-fg">{t('automations.form.failureCountOnly')}</p>}
    </div>
  ));

  /** 제안 한 줄. 승인은 **한 번 누름**이고 본문은 승인 전에 펼쳐 볼 수 있다. 지켜볼 채널은 펼치지 않아도 보인다 — 수만 보고 승인하지 않게. 돌리기·고치기는 승인한 뒤의 일이다. */
  const proposalRow = (a: AutomationView) => {
    const open = expanded.has(a.id);
    const who = accounts[a.proposedBy ?? '']?.handle;
    return (
      <li key={a.id} data-testid="automation-row" className="space-y-2.5 px-3.5 py-3">
        <div className="flex flex-wrap items-center gap-x-3.5 gap-y-2">
          <div data-testid="automation-proposal" className="min-w-0 flex-[1_1_320px] break-keep [overflow-wrap:anywhere]">
            <div className="font-medium text-fg">{a.name}</div>
            <div data-testid="automation-summary" className="text-meta text-fg-muted">
              {t('automations.proposal.by', { who: `@${who ?? '…'}` })} · {summary(a)}
            </div>
            <div data-testid="automation-proposal-note" className="text-meta text-fg-muted">
              {t(a.trigger.kind === 'failure' && failureOn && !failureCalls ? 'automations.proposal.pendingCountOnly' : 'automations.proposal.pending')}
            </div>
            {a.trigger.kind === 'failure' && <div className="mt-2.5">{watched(a)}</div>}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" aria-expanded={open} data-testid="automation-toggle-details"
              className="rounded-row border border-border bg-surface-raised px-3 py-1.5 text-body font-medium text-fg hover:bg-surface-hover"
              onClick={() => setExpanded((prev) => { const next = new Set(prev); if (open) next.delete(a.id); else next.add(a.id); return next; })}>
              {t(open ? 'automations.proposal.hide' : 'automations.proposal.show')}
            </button>
            <Button variant="danger" disabled={busy || confirmDelete === a.id} onClick={() => setConfirmDelete(a.id)}>{t('automations.row.delete')}</Button>
            <Button variant="solid" disabled={busy}
              onClick={() => void act(a.id, () => getController().api.approveAutomation(a.id), t('automations.proposal.approveFailed'))}>
              {t('automations.proposal.approve')}
            </Button>
          </div>
        </div>
        {deleteConfirm(a)}
        {rowError(a)}
        {open && <div data-testid="automation-details">{bodyText(a)}</div>}
      </li>
    );
  };

  /** 수정 제안 한 줄. 바뀌는 칸마다 지금 값과 바꿀 값을 나란히 적는다 — 본문도 접지 않는다. 안 보고 승인할 수 있으면 안 된다. */
  const editRow = ({ e, a }: { e: AutomationEditView; a: AutomationView }) => {
    const kind = e.trigger?.kind;
    const noKey = kind === 'schedule' || kind === 'failure';
    const watch = (x: AutomationTrigger) => (x.kind === 'failure' ? x.channelIds.map(watchLabel).join(', ') : t('automations.edit.none'));
    const window = (n: number | null) => (n ? String(n) : t('automations.edit.none'));
    const changes: { key: string; label: string; now: string; next: string }[] = [
      ...(e.name !== null ? [{ key: 'name', label: t('automations.form.name'), now: a.name, next: e.name }] : []),
      ...(e.channelId !== null ? [{ key: 'target', label: t('automations.form.target'), now: targetLabel(a.channelId), next: targetLabel(e.channelId) }] : []),
      ...(e.trigger ? [{ key: 'kind', label: t('automations.form.kind'), now: describeTrigger(a.trigger, locale, t, hereTz), next: describeTrigger(e.trigger, locale, t, hereTz) }] : []),
      ...(e.trigger && (kind === 'failure' || a.trigger.kind === 'failure') ? [{ key: 'watch', label: t('automations.form.watch'), now: watch(a.trigger), next: watch(e.trigger) }] : []),
      ...(e.debounceSec !== null && !noKey ? [{ key: 'debounce', label: t('automations.form.debounce'), now: window(a.debounceSec), next: window(e.debounceSec) }] : []),
      ...(e.body !== null ? [{ key: 'body', label: t('automations.form.body'), now: a.body, next: e.body }] : []),
    ];
    return (
      <li key={e.id} data-testid="automation-edit" className="space-y-2.5 px-3.5 py-3">
        <div className="break-keep [overflow-wrap:anywhere]">
          <div className="font-medium text-fg">{a.name}</div>
          <div className="text-meta text-fg-muted">{t('automations.edit.by', { who: `@${accounts[e.proposedBy]?.handle ?? '…'}` })}</div>
          <div className="text-meta text-fg-muted">{t('automations.edit.pending')}</div>
          {!a.enabled && <div data-testid="automation-edit-off" className="text-meta font-semibold text-fg">{t('automations.edit.staysOff')}</div>}
          {noKey && a.ingressEnabledAt && <div data-testid="automation-edit-key" className="text-meta font-semibold text-fg">{t('automations.edit.dropsKey')}</div>}
          {kind === 'failure' && failureOn && !failureCalls && <div data-testid="automation-count-only" className="text-meta font-semibold text-fg">{t('automations.form.failureCountOnly')}</div>}
        </div>
        <dl className="space-y-2.5">
          {changes.map((c) => (
            <div key={c.key} data-testid={`automation-change-${c.key}`}>
              <dt className={heading}>{c.label}</dt>
              <dd className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-body [overflow-wrap:anywhere]">
                <span className="whitespace-nowrap text-fg-muted">{t('automations.edit.now')}</span>
                <span className="whitespace-pre-wrap text-fg-muted">{c.now}</span>
                <span className="whitespace-nowrap font-semibold text-fg">{t('automations.edit.next')}</span>
                <span className="whitespace-pre-wrap font-medium text-fg">{c.next}</span>
              </dd>
            </div>
          ))}
        </dl>
        {error?.id === editErrorId(a) && <RowNote testId="automation-row-error">{error.text}</RowNote>}
        <div className="flex flex-wrap items-center justify-end gap-2">
          <Button disabled={busy}
            onClick={() => void act(editErrorId(a), () => getController().api.declineAutomationEdit(a.id, e.id), t('automations.edit.declineFailed'))}>
            {t('automations.edit.decline')}
          </Button>
          <Button variant="solid" disabled={busy}
            onClick={() => void act(editErrorId(a), () => getController().api.approveAutomationEdit(a.id, e.id), t('automations.proposal.approveFailed'))}>
            {t('automations.proposal.approve')}
          </Button>
        </div>
      </li>
    );
  };

  const automationRow = (a: AutomationView) => {
    const open = expanded.has(a.id);
    const running = runState[a.id]?.phase === 'pending';
    return (
      <li key={a.id} data-testid="automation-row" className="space-y-2.5 px-3.5 py-3">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
          <div className="flex min-w-0 flex-[1_1_320px] items-center gap-3">
            <button type="button" data-testid="automation-toggle-details" aria-label={t('automations.row.details', { name: a.name })}
              aria-expanded={open} aria-controls={`automation-details-${a.id}`}
              className="w-5 shrink-0 rounded-sm text-fg-muted hover:text-fg" onClick={() => toggleExpanded(a.id)}>
              <ChevronGlyph open={open} />
            </button>
            <Switch testId="automation-enabled" ariaLabel={t('automations.row.toggle', { name: a.name })} checked={a.enabled} disabled={busy}
              onChange={(on) => void act(a.id, () => getController().api.updateAutomation(a.id, { enabled: on }), t('automations.form.saveFailed'))} />
            <div className="min-w-0 break-keep [overflow-wrap:anywhere]">
              <div data-testid="automation-name" className="font-medium text-fg">{a.name}</div>
              <div data-testid="automation-summary" className="text-meta text-fg-muted">
                {summary(a)}
                {a.enabled ? (a.nextAt ? ` · ${t('automations.row.next', { at: runTime(a.nextAt, locale) })}` : '') : ` · ${t('automations.row.off')}`}
              </div>
            </div>
          </div>
          <div className="ml-auto flex items-center gap-3">
            {rowStatus(a)}
            <div className="relative">
              <Menu
                placement="bottom"
                className="right-0"
                items={[
                  { label: t(running ? 'automations.row.running' : 'automations.row.runNow'), disabled: running, onSelect: () => startRun(a),
                    ...(a.trigger.kind !== 'schedule' ? { detail: t('automations.row.manualHint') } : {}) },
                  { label: t('automations.row.edit'), onSelect: () => startEdit(a) },
                  { label: t('automations.row.history'), onSelect: () => openDetails(a.id) },
                  { label: t('automations.row.deleteMenu'), onSelect: () => setConfirmDelete(a.id), tone: 'danger' as const, separatorBefore: true },
                ]}
                renderTrigger={(p) => (
                  <button {...p} type="button" data-testid="automation-more" aria-label={t('automations.row.more', { name: a.name })}
                    className="rounded-row border border-border px-2.5 py-1.5 font-medium text-fg hover:bg-surface-hover">
                    ⋯
                  </button>
                )}
              />
            </div>
          </div>
        </div>
        {deleteConfirm(a)}
        {rowError(a)}
        {runConfirm(a)}
        {runResult(a)}
        {open && (
          <div id={`automation-details-${a.id}`} data-testid="automation-details" className="space-y-3 pl-8">
            {watched(a)}
            <div><div className={heading}>{t('automations.form.body')}</div>{bodyText(a)}</div>
            {ingress(a)}
            {history(a)}
          </div>
        )}
      </li>
    );
  };

  const newButton = <Button variant="solid" onClick={startNew}>+ {t('automations.list.new')}</Button>;

  return (
    <SettingsPage section="automations" description={t('automations.subtitle')} layout="page"
      action={Array.isArray(items) && !draft ? newButton : undefined}>
      {items === null && <Skeleton label={t('automations.list.loading')} />}
      {items === 'error' && <LoadError title={t('automations.list.loadFailed')} note={t('automations.list.loadFailedNote')} onRetry={() => { setItems(null); reload(); }} />}

      {draft && (
        <section ref={formRef} data-testid="automation-form" className={`mb-6 scroll-mt-4 ${box}`}>
          <FormRow label={t('automations.form.name')}>
            <TextInput ariaLabel={t('automations.form.name')} value={draft.name} onChange={(name) => setDraft({ ...draft, name })}
              placeholder={t('automations.form.namePlaceholder')} />
          </FormRow>
          <FormRow label={t('automations.form.target')} hint={t('automations.form.targetHint')}>
            <Select ariaLabel={t('automations.form.target')} value={draft.channelId} onChange={(channelId) => setDraft({ ...draft, channelId })} options={targets} />
          </FormRow>
          <FormRow label={t('automations.form.body')}>
            <textarea ref={bodyRef} aria-label={t('automations.form.body')} className={AREA}
              rows={3} value={draft.body} placeholder={t(draft.kind === 'failure' ? 'automations.form.failureBodyPlaceholder' : 'automations.form.bodyPlaceholder')}
              onChange={(e) => setDraft({ ...draft, body: e.target.value })}
            />
            {draft.kind !== 'failure' && (
              <div className="mt-2 flex flex-wrap items-center gap-2">
                <div className="relative">
                  <Menu
                    placement="bottom"
                    className="left-0"
                    items={insertableVars(draft.kind, draft.event).map((v) => ({
                      label: t(v.label), detail: v.name.endsWith('.') ? `{{${v.name}…}}` : `{{${v.name}}}`, onSelect: () => insertVar(v.name),
                    }))}
                    renderTrigger={(p) => (
                      <button {...p} type="button" data-testid="automation-insert-var"
                        className="rounded-row border border-border px-3 py-1.5 font-medium text-fg hover:bg-surface-hover">
                        {t('automations.vars.insert')}
                      </button>
                    )}
                  />
                </div>
                <span className="text-meta text-fg-muted">{t('automations.form.bodyHint')}</span>
              </div>
            )}
          </FormRow>
          <FormRow label={t('automations.form.kind')}>
            <ChoiceSeg<Kind>
              label={t('automations.form.kind')}
              value={draft.kind}
              onChange={(kind) => setDraft({ ...draft, kind })}
              options={[
                { value: 'schedule', label: t('automations.kind.schedule') },
                { value: 'github', label: t('automations.kind.github') },
                { value: 'webhook', label: t('automations.kind.webhook') },
                ...(failureOn || draft.kind === 'failure' ? [{ value: 'failure' as const, label: t('automations.kind.failure') }] : []),
              ]}
            />
          </FormRow>
          {draft.kind === 'schedule' && (
            <FormRow label={t('automations.form.freq')}>
              <ChoiceSeg<Freq>
                label={t('automations.form.freq')}
                value={draft.freq}
                onChange={(freq) => setDraft({ ...draft, freq })}
                options={[
                  { value: 'daily', label: t('automations.freq.daily') },
                  { value: 'weekly', label: t('automations.freq.weekly') },
                  { value: 'monthly', label: t('automations.freq.monthly') },
                ]}
              />
            </FormRow>
          )}
          {draft.kind === 'schedule' && draft.freq === 'weekly' && (
            <FormRow label={t('automations.form.weekdays')}>
              <div className="flex flex-wrap gap-1.5" role="group" aria-label={t('automations.form.weekdays')}>
                {[1, 2, 3, 4, 5, 6, 0].map((d) => {
                  const on = draft.weekdays.includes(d);
                  return (
                    <button key={d} type="button" aria-pressed={on} data-testid={`weekday-${d}`}
                      className={`rounded-full border px-3 py-1 ${on ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border text-fg-muted hover:bg-surface-hover'}`}
                      onClick={() => setDraft({
                        ...draft,
                        weekdays: on ? draft.weekdays.filter((x) => x !== d) : [...draft.weekdays, d].sort(),
                      })}
                    >{on && <span aria-hidden>✓ </span>}{weekdayName(d, locale)}</button>
                  );
                })}
              </div>
            </FormRow>
          )}
          {draft.kind === 'schedule' && draft.freq === 'monthly' && (
            <FormRow label={t('automations.form.monthDay')} hint={t('automations.form.monthDayHint')}>
              <div className="max-w-24"><TextInput ariaLabel={t('automations.form.monthDay')} value={draft.monthDay} onChange={(monthDay) => setDraft({ ...draft, monthDay })} /></div>
            </FormRow>
          )}
          {draft.kind === 'schedule' && (
            <FormRow label={t('automations.form.time')}>
              <div className="flex flex-wrap gap-2">
                <div className="w-28"><TextInput ariaLabel={t('automations.form.time')} value={draft.time} onChange={(time) => setDraft({ ...draft, time })} placeholder="09:00" /></div>
                <div className="w-56"><TimeZoneSelect className="h-full w-full rounded-row border border-border bg-field px-3 py-2 text-fg" ariaLabel={t('automations.form.tz')} value={draft.tz} saved={draft.tz} onChange={(tz) => setDraft({ ...draft, tz })} /></div>
              </div>
            </FormRow>
          )}
          {draft.kind === 'github' && (
            <>
              <FormRow label={t('automations.form.repo')} hint={t('automations.form.githubKeyNote')}>
                <TextInput ariaLabel={t('automations.form.repo')} value={draft.repo} onChange={(repo) => setDraft({ ...draft, repo })} placeholder="example-org/app" />
              </FormRow>
              <FormRow label={t('automations.form.event')}>
                <Select ariaLabel={t('automations.form.event')} value={draft.event} onChange={(event) => setDraft({ ...draft, event: event as GhEvent })} options={[
                  { value: 'push', label: t('automations.event.push') },
                  { value: 'pull_request.merged', label: t('automations.event.prMerged') },
                  { value: 'release.published', label: t('automations.event.release') },
                  { value: 'workflow_run.completed', label: t('automations.event.workflow') },
                ]} />
              </FormRow>
              <FormRow label={t('automations.form.scope')}>
                <div className="space-y-2">
                  <TextInput ariaLabel={t('automations.form.branch')} value={draft.branch} onChange={(branch) => setDraft({ ...draft, branch })} placeholder={t('automations.form.branch')} />
                  {draft.event === 'push' && (
                    <>
                      <Select ariaLabel={t('automations.form.change')} value={draft.change} onChange={(change) => setDraft({ ...draft, change: change as GhChange })} options={[
                        { value: 'any', label: t('automations.change.any') },
                        { value: 'added', label: t('automations.change.added') },
                        { value: 'modified', label: t('automations.change.modified') },
                        { value: 'removed', label: t('automations.change.removed') },
                      ]} />
                      <textarea aria-label={t('automations.form.paths')} className={AREA} rows={2} value={draft.paths} placeholder={t('automations.form.paths')}
                        onChange={(e) => setDraft({ ...draft, paths: e.target.value })} />
                    </>
                  )}
                </div>
              </FormRow>
            </>
          )}
          {draft.kind === 'webhook' && (
            <FormRow label={t('automations.form.howToCall')}><p className="break-keep text-meta text-fg-muted">{t('automations.form.webhookHint')}</p></FormRow>
          )}
          {draft.kind === 'failure' && (
            <>
              <FormRow label={t('automations.form.watch')} hint={t('automations.form.watchHint', { max: WATCH_MAX, n: draft.watch.length })}>
                <div className="flex max-h-48 flex-wrap gap-1.5 overflow-y-auto" role="group" aria-label={t('automations.form.watch')}>
                  {watchOptions.map((c) => {
                    const on = draft.watch.includes(c.value);
                    return (
                      <button key={c.value} type="button" aria-pressed={on} data-testid="automation-watch"
                        disabled={!on && draft.watch.length >= WATCH_MAX}
                        className={`rounded-full border px-3 py-1 disabled:opacity-50 ${on ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border text-fg-muted hover:bg-surface-hover'}`}
                        onClick={() => setDraft({ ...draft, watch: on ? draft.watch.filter((x) => x !== c.value) : [...draft.watch, c.value] })}
                      >{on && <span aria-hidden>✓ </span>}{c.label}</button>
                    );
                  })}
                </div>
              </FormRow>
              <FormRow label={t('automations.form.callAgent')} hint={t('automations.form.callAgentHint')}>
                <Select ariaLabel={t('automations.form.callAgent')} value={agents.includes(leadingHandle(draft.body)) ? leadingHandle(draft.body) : ''}
                  onChange={(h) => { if (h) setDraft({ ...draft, body: withLeadingHandle(draft.body, h) }); }}
                  options={[{ value: '', label: t('automations.form.callAgentPick') }, ...agents.map((h) => ({ value: h, label: `@${h}` }))]} />
              </FormRow>
              <FormRow label={t('automations.form.failureWhen')}><p className="break-keep text-meta text-fg-muted">
                {!failureCalls && <><strong className="font-semibold text-fg">{t('automations.form.failureCountOnly')}</strong> </>}{t('automations.form.failureWhenNote')}
              </p></FormRow>
            </>
          )}
          {draft.kind !== 'schedule' && draft.kind !== 'failure' && (
            <FormRow label={t('automations.form.debounce')} hint={t('automations.form.debounceHint')}>
              <div className="max-w-24"><TextInput ariaLabel={t('automations.form.debounce')} value={draft.debounce} onChange={(debounce) => setDraft({ ...draft, debounce })} placeholder="0" /></div>
            </FormRow>
          )}
          <div className="flex flex-wrap items-center justify-end gap-2 px-3.5 py-3">
            {error && error.id === null && <RowNote className="mr-auto min-w-0 flex-[1_1_260px]" testId="automation-form-error">{error.text}</RowNote>}
            <Button onClick={() => { setDraft(null); setEditingId(null); setError(null); }}>{t('automations.form.cancel')}</Button>
            <Button variant="solid" disabled={!canSave || busy} onClick={() => void save()}>
              {editingId ? t('automations.form.update') : t('automations.form.create')}
            </Button>
          </div>
        </section>
      )}

      {Array.isArray(items) && rows.length === 0 && !draft && (
        <EmptyBox testId="automations-empty" title={t('automations.list.empty')} note={t('automations.list.emptyNote')} />
      )}

      {/* 승인을 기다리는 제안은 내 자동화와 섞지 않는다 — 켜진 것처럼 읽히면 안 된다. */}
      {proposals.length + editRows.length > 0 && (
        <section data-testid="automation-proposals" className="mb-6">
          <h3 className="mb-2 text-body font-semibold text-fg">{t('automations.proposal.heading')} <span className="font-normal text-fg-muted">{proposals.length + editRows.length}</span></h3>
          <ul className={box}>{editRows.map(editRow)}{proposals.map(proposalRow)}</ul>
        </section>
      )}
      {mine.length > 0 && (
        <section data-testid="automations-mine" className="mb-6">
          <h3 className="mb-2 text-body font-semibold text-fg">{t('automations.list.mine')} <span className="font-normal text-fg-muted">{mine.length}</span></h3>
          <ul className={box}>{mine.map(automationRow)}</ul>
        </section>
      )}
      {leaving && (
        <ConfirmDialog
          title={t('settings.leaveDraftTitle')}
          detail={t('agents.detail.leaveNote')}
          detailKind="note"
          danger
          confirmLabel={t('agents.detail.leaveDiscard')}
          cancelLabel={t('agents.detail.leaveStay')}
          onConfirm={() => { const go = leaving.go; setLeaving(null); go(); }}
          onCancel={() => setLeaving(null)}
        />
      )}
    </SettingsPage>
  );
}

/** 만들기 칸의 한 줄 — 왼쪽에 이름, 오른쪽에 칸. 본문이 좁으면 이름이 위로 올라간다. */
function FormRow({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <div className="grid gap-x-4 gap-y-1.5 px-3.5 py-3 @min-[620px]/settings:grid-cols-[130px_minmax(0,1fr)]">
      <div className="break-keep font-medium text-fg @min-[620px]/settings:pt-1.5">{label}</div>
      <div className="min-w-0">
        {children}
        {hint && <p className="mt-1.5 break-keep text-meta text-fg-muted">{hint}</p>}
      </div>
    </div>
  );
}

/** 방금 받은 키. 닫으면 사라진다 — 서버가 원문을 남기지 않아 다시 보여 줄 수 없다. */
function IssuedKey({ ingress, baseUrl, onClose }: { ingress: AutomationIngressIssued; baseUrl: string; onClose(): void }) {
  const t = useT();
  const ref = useRef<HTMLPreElement>(null);
  /** 복사한 **글**을 든다 — 키를 다시 받으면 글이 달라져 「복사했다」가 저절로 풀린다. */
  const [copiedText, setCopiedText] = useState<string | null>(null);
  const text = [
    ingress.githubPath ? `GitHub webhook URL: ${baseUrl}${ingress.githubPath}` : null,
    ingress.githubPath ? `Secret: ${ingress.key}` : null,
    `curl -X POST ${baseUrl}${ingress.genericPath} -H 'Authorization: Bearer ${ingress.key}' -H 'Content-Type: application/json' -d '{}'`,
  ].filter(Boolean).join('\n');
  const copied = copiedText === text;
  return (
    <div data-testid="automation-ingress-key" className="mt-3 space-y-2 rounded-row border border-accent p-3">
      <p className="break-keep font-medium text-fg">{t('automations.ingress.onceWarning')}</p>
      <pre ref={ref} className="whitespace-pre-wrap break-all rounded-row bg-surface-sunken p-2 text-meta text-fg">{text}</pre>
      <div className="flex flex-wrap gap-2">
        {/* 복사하지 못해 글자만 골라진 때는 「복사했다」고 하지 않는다. */}
        <Button variant="solid" onClick={() => void copyText(text, ref.current).then((r) => setCopiedText(r === 'copied' ? text : null))}>
          {copied ? t('automations.ingress.copied') : t('automations.ingress.copy')}
        </Button>
        <Button onClick={onClose}>{t('automations.ingress.close')}</Button>
      </div>
    </div>
  );
}

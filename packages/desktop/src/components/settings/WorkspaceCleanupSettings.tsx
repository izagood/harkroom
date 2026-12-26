/**
 * 설정 › 실행 기기 › **폴더 정리** 탭(설정 10판).
 *
 * 원장은 이 기기 오퍼레이터의 것이다(`operator/src/workspaceCleanup.ts`). 이 화면은 읽고, 켜고 끄고, 기다리는 날을 바꾸고,
 * 남겨 두기·지울 예정에 넣기(하나씩·골라서 여러 개)를 한다. 지우기는 언제나 지우기 직전 검사(`check`)를 거친다 — 회차가
 * 기한에 지우거나, 사람이 확인 창을 지나 「지금 지우기」로 지울 예정인 것만 당겨 지운다. 주인 모름은 바로 지울 수 없다 —
 * 먼저 지울 예정에 넣어야 한다.
 *
 * 목록은 한 번에 한 묶음만 선다(칩). 줄이 묶음을 옮겨 가도 스크롤 자리를 지킨다(`rowAnchor.ts`) — WKWebView 에는 스크롤
 * 앵커링이 없다.
 *
 * 남겨 두기·넣기는 확인 창 없이 바로 된다 — 되돌릴 수 있는 일이다. 지우지 못한 까닭은 툴팁이 아니라 글로 쓴다.
 * `turn-running` 은 지우지 못함이 아니라 미룸이다(사람이 할 일이 없고 곧 풀린다 — 이것까지 세면 목차의 숫자가 늘 떠 있어
 * 아무도 보지 않게 된다).
 */
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { CleanupBlockReason, CleanupItem } from '@harkroom/shared/workspaceCleanup';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n';
import {
  actWorkspaceCleanup, getWorkspaceCleanup, hasOperatorLocalSurface, setWorkspaceCleanupSettings,
  type WorkspaceCleanupView,
} from '../../lib/operatorLocal';
import { buildCleanupModel, dueTodayIf, formatBytes, isWarn, nextSweepAt, type DeferReason, type ThreadRow } from '../../lib/workspaceCleanupView';
import { captureRowAnchor, restoreRowAnchor, ROW_ANCHOR_ATTR, type RowAnchor } from '../../lib/rowAnchor';
import { ConfirmDialog } from '../ConfirmDialog';
import { Button } from './primitives';
import { Mark, SettingBox, SettingRow, SwitchRow } from './rows';
import { errorText } from '../../lib/errorText';
import type { ApiClient } from '../../lib/api';
import { onceQueue, type OnceQueue } from '../../lib/onceQueue';

const REASON_KEY: Record<CleanupBlockReason, MessageKey> = {
  uncommitted: 'cleanup.reason.uncommitted',
  unpushed: 'cleanup.reason.unpushed',
  'turn-running': 'cleanup.reason.turnRunning',
};
const DEFER_KEY: Record<DeferReason, MessageKey> = {
  'turn-running': 'cleanup.reason.turnRunning',
  'runner-off': 'cleanup.reason.runnerOff',
};

const DAY = 86_400_000;
/** 제목을 한꺼번에 몇 개까지 묻는가 — 수백 개를 한 번에 보내면 서버의 읽기 연결(기본 4개)을 이 화면이 다 쓴다. */
const TITLE_REQUESTS = 4;
const fmtTime = (d: Date) => `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
/** 화면에 보이는 경로는 홈을 `~` 로 줄인다(복사는 원래 경로). */
const shortPath = (p: string) => p.replace(/^\/(?:Users|home)\/[^/]+(?=\/|$)/, '~');
/** 처음에 세우는 줄 수. 나머지는 「N개 더 보기」 하나로 편다. */
const ROWS_SHOWN = 20;
type Bucket = 'stuck' | 'due' | 'kept' | 'unowned' | 'recent';

const ROW_BUTTON = 'shrink-0 rounded-row border border-border px-2.5 py-1.5 font-medium text-fg hover:bg-surface-hover disabled:opacity-50';

export function WorkspaceCleanupPanel({ onGoToThread, onWarnCount, now: nowProp }: {
  /** 스레드로 간다 — 설정을 닫고 그 스레드를 연다. 없으면 링크 대신 글이다. */
  onGoToThread?: (channelId: string, threadRootId: string) => void;
  /** 지금 그린 「지우지 못함」 수 — 탭의 숫자가 이 목록과 어긋나지 않게 알린다. */
  onWarnCount?: (n: number) => void;
  /** 시험용 시계. */
  now?: Date;
} = {}) {
  const t = useT();
  const locale = useLocale();
  const fmtDay = (iso: string) => new Date(iso).toLocaleDateString(locale, { month: 'short', day: 'numeric' });
  const me = useActiveStore((s) => s.me);
  const channels = useActiveStore((s) => s.channels);
  const accounts = useActiveStore((s) => s.accounts);
  const available = hasOperatorLocalSurface();
  const [view, setView] = useState<WorkspaceCleanupView | 'loading' | 'error'>('loading');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Set<string>>(new Set());
  const now = nowProp ?? new Date();

  const load = useCallback(async () => {
    try { setView(await getWorkspaceCleanup()); } catch { setView('error'); }
  }, []);
  useEffect(() => { if (available) void load(); }, [available, load]);

  // 누른 순간 붙잡은 줄 — 새 원장을 그린 뒤 그 줄이 누른 줄 자리에 오게 한다(WKWebView 에는 스크롤 앵커링이 없다).
  const anchor = useRef<RowAnchor | null>(null);
  useLayoutEffect(() => { restoreRowAnchor(anchor.current); anchor.current = null; }, [view]);

  const run = async (fn: () => Promise<WorkspaceCleanupView>) => {
    setBusy(true); setError(null);
    try { setView(await fn()); } catch (e) { anchor.current = null; setError(errorText(e, t)); } finally { setBusy(false); }
  };
  /** `from` = 누른 버튼. 그 줄(`data-anchor-key`)의 바로 아래 줄이 누른 줄 자리로 오게 붙잡는다. */
  const act = (path: string, action: 'keep' | 'unkeep' | 'list', from?: Element | null) => {
    if (!me) return;
    setNowResult(null); // 다른 손을 대면 지난 「지금 지우기」 결과는 옛 것이다(designer n4)
    anchor.current = captureRowAnchor(from?.closest(`[${ROW_ANCHOR_ATTR}]`) ?? null);
    void run(() => actWorkspaceCleanup(path, action, me.id));
  };

  // 주인 모름 골라 넣기 — 넣는 길은 하나씩 넣기와 같다(같은 act 'list', 누른 사람 id). 차례로 보내 원장 쓰기가 겹치지 않는다.
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const lastPick = useRef<number | null>(null);
  const listSelected = (from: Element | null) => {
    if (!me || selected.size === 0) return;
    const paths = [...selected];
    setNowResult(null);
    anchor.current = captureRowAnchor(from, 'self');
    void run(async () => {
      let v: WorkspaceCleanupView | null = null;
      try {
        for (const p of paths) v = await actWorkspaceCleanup(p, 'list', me.id);
      } catch (e) {
        // 도중에 실패하면 거기까지 넣은 원장을 그리고 까닭을 보인다. 넣지 못한 것은 골라 둔 채 남는다(다시 누르면 된다).
        if (!v) throw e;
        setError(errorText(e, t));
        return v;
      }
      setSelected(new Set());
      return v!;
    });
  };

  // 「지금 정리」 — 삭제 예정인 것을 기한 전에 지운다. 한 줄씩 지우기 직전 검사를 거치고, 막힌 것은 남긴다.
  const [nowConfirm, setNowConfirm] = useState(false);
  const [nowResult, setNowResult] = useState<{ deleted: number; blocked: number; handed: number; failed: number } | null>(null);
  const cleanNow = () => {
    if (!me || typeof view !== 'object') return;
    const paths = dueRows.flatMap((r) => r.parts.map((p) => p.path));
    void run(async () => {
      const r = { deleted: 0, blocked: 0, handed: 0, failed: 0 };
      let v: WorkspaceCleanupView = view;
      for (const p of paths) {
        try { v = await actWorkspaceCleanup(p, 'deleteNow', me.id); } catch { r.failed++; continue; }
        const it = v.ledger.items.find((i) => i.path === p);
        if (!it) r.deleted++;
        else if (it.state === 'blocked') r.blocked++;
        else r.handed++; // 스레드 폴더 — 그 에이전트의 러너가 다음 보고 때 지운다
      }
      setNowResult(r); setNowConfirm(false);
      return v;
    });
  };

  const model = useMemo(() => (typeof view === 'object' ? buildCleanupModel(view.ledger, now, view.live ?? null) : null), [view, now]);
  const stuckRows = model?.listed.filter((r) => r.tone === 'warn') ?? [];
  const dueRows = model?.listed.filter((r) => r.tone !== 'warn') ?? [];
  const warnCount = model?.warnCount ?? null;
  useEffect(() => { if (warnCount !== null) onWarnCount?.(warnCount); }, [warnCount, onWarnCount]);

  // 빈 묶음은 칩을 세우지 않는다. 고른 묶음이 비면 남은 첫 묶음으로 간다.
  const [chosen, setChosen] = useState<Bucket | null>(null);
  const [showAll, setShowAll] = useState(false);
  const sizes: Record<Bucket, number> = {
    stuck: stuckRows.length, due: dueRows.length, kept: model?.kept.length ?? 0, unowned: model?.unowned.length ?? 0, recent: model?.events.length ?? 0,
  };
  const buckets = (Object.keys(sizes) as Bucket[]).filter((b) => sizes[b] > 0);
  const bucket = chosen && buckets.includes(chosen) ? chosen : buckets[0] ?? null;
  // 고른 줄은 언제나 보인다 — 접힌 줄이 골라져 있으면 무엇을 지울 예정에 넣는지 모른 채 누르게 된다.
  const expanded = showAll || (bucket === 'unowned' && (model?.unowned.slice(ROWS_SHOWN).some((u) => selected.has(u.path)) ?? false));
  const shown = <T,>(rows: T[]): T[] => (expanded ? rows : rows.slice(0, ROWS_SHOWN));
  const shownRows = shown(bucket === 'stuck' ? stuckRows : bucket === 'due' ? dueRows : bucket === 'kept' ? model?.kept ?? [] : []);
  const shownEvents = bucket === 'recent' ? shown(model?.events ?? []) : [];

  // 스레드 첫 줄 — 줄의 제목. 목록에 보이는 스레드만, 화면을 연 동안 한 번씩, `TITLE_REQUESTS` 개씩 읽는다. `model` 은 그릴 때마다
  // 새로 만들어지므로(`now`) 이 effect 도 그때마다 돈다 — 이미 물은 것을 거르는 일은 줄(`onceQueue`)이 한다.
  const [titles, setTitles] = useState<Record<string, string>>({});
  const rootIds = [...new Set([...shownRows, ...shownEvents].flatMap((r) => (r.thread ? [r.thread.threadRootId] : [])))];
  const titleQueue = useRef<{ api: ApiClient; queue: OnceQueue } | null>(null);
  useEffect(() => {
    const api = getController().api;
    if (!api) return;
    // 커뮤니티를 바꾸면 물을 곳이 달라진다 — 앞 서버에서 못 읽은 제목을 새 서버에는 한 번 묻는다.
    if (titleQueue.current?.api !== api) {
      titleQueue.current?.queue.stop();
      titleQueue.current = {
        api,
        queue: onceQueue(TITLE_REQUESTS, async (id) => {
          const m = await api.message(id);
          const line = (m.body ?? '').split('\n').find((l) => l.trim())?.trim().slice(0, 80);
          if (line) setTitles((prev) => ({ ...prev, [id]: line }));
        }),
      };
    }
    titleQueue.current.queue.add(rootIds.filter((id) => titles[id] === undefined));
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rootIds.join()]);
  // 화면을 닫으면 아직 안 보낸 것은 버린다.
  useEffect(() => () => { titleQueue.current?.queue.stop(); titleQueue.current = null; }, []);

  if (!available) return <p className="text-fg-muted" data-testid="cleanup-unavailable">{t('cleanup.unavailable')}</p>;
  if (view === 'loading') return <p className="text-fg-muted" data-testid="cleanup-loading">{t('cleanup.loading')}</p>;
  if (view === 'error' || !model) {
    return (
      <div role="alert" data-testid="cleanup-load-error" className="flex flex-wrap items-center gap-3 rounded-card border border-accent bg-surface-raised px-3.5 py-3">
        <span className="min-w-0 flex-[1_1_260px] break-keep"><span aria-hidden="true" className="mr-1.5 text-accent">✕</span>{t('cleanup.loadFailed')}</span>
        <Button onClick={() => { setView('loading'); void load(); }}>{t('cleanup.retry')}</Button>
      </div>
    );
  }

  const { settings, ledger } = view;
  // 꺼져 있으면 청소기가 아무것도 지우지 않는다 — 기한·다음 정리·N일 경고로 "지운다"고 말하지 않는다(designer 수정 1).
  const off = !settings.enabled;
  const next = nextSweepAt(ledger);
  /** 계정 id → 보일 이름. 모르면 null(id 를 화면에 내지 않는다). */
  const whoOf = (id: string | null) => (id ? (id === me?.id ? me?.handle : accounts[id]?.handle) ?? null : null);
  const threadTitle = (rootId: string) => (titles[rootId] ? t('cleanup.quoted', { title: titles[rootId] }) : t('cleanup.threadTitle', { id: rootId.slice(0, 8) }));
  const channelName = (id: string) => channels.find((c) => c.id === id)?.name ?? null;
  const dueText = (iso: string | null): string => {
    if (!iso) return '';
    const ms = Date.parse(iso) - now.getTime();
    if (ms <= 0) return t('cleanup.dueNow');
    const d = new Date(iso);
    if (d.toDateString() === now.toDateString()) return t('cleanup.dueToday', { time: fmtTime(next && next > d ? next : d) });
    return t('cleanup.dueIn', { n: Math.ceil(ms / DAY), date: fmtDay(iso) });
  };
  const setDays = (n: number) => { void run(() => setWorkspaceCleanupSettings({ graceDays: n })); };
  const dueIfLower = (n: number) => (n < settings.graceDays ? dueTodayIf(ledger, n, now) : 0);

  const partLabel = (p: CleanupItem) => t(p.kind === 'worktree' ? 'cleanup.part.worktree' : 'cleanup.part.threadDir');
  const copyPath = (path: string) => <Button onClick={() => void navigator.clipboard?.writeText(path)}>{t('cleanup.copyPath')}</Button>;
  const goTo = (row: ThreadRow) => (row.thread && onGoToThread
    ? <Button onClick={() => onGoToThread(row.thread!.channelId, row.thread!.threadRootId)}>{t('cleanup.goToThread')}</Button> : null);

  // 줄을 그리는 함수다 — 컴포넌트(<Row/>)로 두면 안 된다. 이 함수는 렌더마다 새로 만들어지므로, 컴포넌트로 쓰면 React 는 렌더마다
  // 다른 형(type)으로 보고 줄을 **전부 지웠다 다시 붙인다**. WKWebView 는 그 사이 짧아진 문서에 맞춰 scrollTop 을 잘라 화면이
  // 위로 튄다.
  const renderRow = (row: ThreadRow, kept?: boolean) => {
    const isOpen = open.has(row.key);
    const first = row.parts[0]!;
    const warn = row.tone === 'warn';
    const chan = row.thread ? channelName(row.thread.channelId) : null;
    const who = whoOf(row.actedBy);
    // 제목은 스레드 첫 줄이다 — 사람은 경로로 일을 기억하지 않는다. 못 읽었으면(지워진 글·권한) 짧은 id 로.
    const title = row.thread ? threadTitle(row.thread.threadRootId) : t('cleanup.folder', { name: shortPath(first.path) });
    // 꺼져 있으면 「미룸」의 까닭도 사실이 아니다 — 지우지 못한 까닭만 남긴다.
    const reason = warn && row.blockReason ? t(REASON_KEY[row.blockReason])
      : off ? null
        : row.tone === 'deleting' ? t('cleanup.deletingNote')
          : row.deferReason ? t(DEFER_KEY[row.deferReason]) : null;
    const due = off ? t('cleanup.offNoDelete')
      : row.tone === 'deferred' ? t(row.deferReason === 'runner-off' ? 'cleanup.runnerOffWaiting' : 'cleanup.deferred')
        : row.tone === 'deleting' ? t('cleanup.deleting') : dueText(row.deleteAfter);
    return (
      <div key={row.key} className="flex flex-wrap items-center gap-2 px-3.5 py-3" data-testid="cleanup-row" data-tone={row.tone} data-anchor-key={row.key}>
        <button type="button" className="min-w-0 flex-[1_1_260px] break-keep text-left [overflow-wrap:anywhere]" aria-expanded={isOpen}
          onClick={() => setOpen((s) => { const n = new Set(s); if (n.has(row.key)) n.delete(row.key); else n.add(row.key); return n; })}>
          <span className="font-medium text-fg">{title}</span>{' '}
          <span className="text-meta text-fg-muted">
            {[
              chan ? `#${chan}` : null,
              row.prNumber !== null ? t(`cleanup.pr.${row.prState ?? 'open'}` as MessageKey, { n: row.prNumber }) : t('cleanup.pr.none'),
              ...row.parts.map(partLabel),
              formatBytes(row.sizeNow),
            ].filter(Boolean).join(' · ')}
            {/* 주인 모름을 청소기가 넣은 줄 — 사람이 넣은 것(actedBy)과 스레드 줄과 구별한다. */}
            {!kept && !row.thread && row.actedBy === null && <> · <span data-testid="cleanup-unowned-auto">{t('cleanup.part.unownedAuto')}</span></>}
            {kept && row.actedAt && <> · <span data-testid="cleanup-kept-by">{who ? t('cleanup.keptBy', { who, date: fmtDay(row.actedAt) }) : t('cleanup.keptAuto', { date: fmtDay(row.actedAt) })}</span></>}
          </span>
          {reason && (
            <span className="mt-1 flex flex-wrap items-center gap-x-2 text-meta text-fg-muted" data-testid="cleanup-reason">
              {warn && <Mark kind="attention">{t('cleanup.stuck')}</Mark>}<span>{reason}</span>
            </span>
          )}
        </button>
        {!kept && !warn && <span className="shrink-0 text-meta text-fg-muted" data-testid="cleanup-due">{due}</span>}
        {warn && copyPath(first.path)}
        {goTo(row)}
        <button type="button" className={ROW_BUTTON} disabled={busy || !me} data-testid={kept ? 'cleanup-unkeep' : 'cleanup-keep'}
          onClick={(e) => { const from = e.currentTarget; for (const p of row.parts) act(p.path, kept ? 'unkeep' : 'keep', from); }}>
          {t(kept ? 'cleanup.list' : 'cleanup.keep')}
        </button>
        {isOpen && (
          <ul className="min-w-0 basis-full space-y-1 text-meta text-fg-muted" data-testid="cleanup-parts">
            {row.parts.map((p) => (
              <li key={p.path} className="flex flex-wrap gap-x-2">
                <span className="shrink-0">{partLabel(p)}</span>
                <span className="min-w-0 flex-1 break-all font-mono">{shortPath(p.path)}</span>
                <span>{formatBytes(p.sizeNow)}</span>
                {p.branch && <span className="basis-full break-all">{t('cleanup.branch', { name: p.branch })}</span>}
              </li>
            ))}
          </ul>
        )}
      </div>
    );
  };

  const firstRun = !settings.enabled && ledger.lastSweepAt === null;
  const graceWarnN = off ? 0 : dueIfLower(settings.graceDays - 1);
  // 고른 것은 지금도 주인 모름인 것만 센다(그 사이 회차가 넣었거나 지웠을 수 있다).
  const unownedPaths = model.unowned.map((u) => u.path);
  const picked = unownedPaths.filter((p) => selected.has(p));
  const allPicked = picked.length > 0 && picked.length === unownedPaths.length;
  /** i 번째 주인 모름을 고르거나 푼다. shift 면 앞서 누른 줄부터 여기까지를 누른 줄이 될 상태로 맞춘다. */
  const pick = (i: number, shift: boolean) => {
    const p = unownedPaths[i];
    if (!p) return;
    const on = !selected.has(p);
    const from = shift && lastPick.current !== null && lastPick.current < unownedPaths.length ? lastPick.current : i;
    const range = unownedPaths.slice(Math.min(from, i), Math.max(from, i) + 1);
    setSelected((s) => { const n = new Set(s); for (const r of range) { if (on) n.add(r); else n.delete(r); } return n; });
    lastPick.current = i;
  };
  const dueBytes = dueRows.reduce((a, r) => a + (r.sizeNow ?? 0), 0);
  const chipText: Record<Bucket, string> = {
    stuck: `! ${t('cleanup.stuck')} ${sizes.stuck}`,
    due: `${t('cleanup.chip.due')} ${sizes.due} · ${formatBytes(dueBytes)}`,
    kept: `${t('cleanup.chip.kept')} ${sizes.kept}`,
    unowned: `${t('cleanup.chip.unowned')} ${sizes.unowned} · ${formatBytes(model.totals.unownedBytes)}`,
    recent: t('cleanup.recent'),
  };
  const hint = bucket === 'due' ? t('cleanup.memoryKept') : bucket === 'kept' ? t('cleanup.keptHint') : undefined;

  return (
    <div className="break-keep">
      {/* 확인 창이 떠 있으면 같은 오류를 그 창이 보인다. */}
      {error && !nowConfirm && <p role="alert" className="mb-3.5 text-danger" data-testid="cleanup-error">{error}</p>}
      <SettingBox hint={(
        <span data-testid="cleanup-next">
          {off ? t('cleanup.nextOff') : next ? t('cleanup.next', { time: fmtTime(next) }) : t('cleanup.nextUnknown')}
          {model.freedLast7Days > 0 && ` · ${t('cleanup.freed', { size: formatBytes(model.freedLast7Days) })}`}
          {firstRun && <span className="block" data-testid="cleanup-first-run">{t('cleanup.firstRun', { n: model.totals.unownedCount })}</span>}
        </span>
      )}>
        <SwitchRow label={t('cleanup.enabled')} note={t(settings.enabled ? 'cleanup.enabledOn' : 'cleanup.enabledOff')}
          checked={settings.enabled} disabled={busy} onChange={(v) => void run(() => setWorkspaceCleanupSettings({ enabled: v }))} />
        <SettingRow label={t('cleanup.graceDays')} note={(
          <>
            {t('cleanup.graceDaysHint')}
            {graceWarnN > 0 && <> <Mark kind="attention" testId="cleanup-grace-warn">{t('cleanup.graceWarn', { n: graceWarnN })}</Mark></>}
          </>
        )}>
          <div className="flex items-center gap-1" data-testid="cleanup-grace">
            <button type="button" className="size-8 rounded-row border border-border hover:bg-surface-hover disabled:opacity-50" aria-label={t('cleanup.graceLess')}
              disabled={busy || settings.graceDays <= 1} onClick={() => setDays(settings.graceDays - 1)}>−</button>
            <span className="w-12 text-center tabular-nums" data-testid="cleanup-grace-value">{t('cleanup.days', { n: settings.graceDays })}</span>
            <button type="button" className="size-8 rounded-row border border-border hover:bg-surface-hover disabled:opacity-50" aria-label={t('cleanup.graceMore')}
              disabled={busy || settings.graceDays >= 30} onClick={() => setDays(settings.graceDays + 1)}>+</button>
          </div>
        </SettingRow>
      </SettingBox>

      {/* 마지막 줄까지 지우면 묶음이 사라진다 — 결과는 목록 밖에 둬야 남는다. */}
      {nowResult && (
        <p className="mb-3 text-meta text-fg-muted" role="status" data-testid="cleanup-now-result">
          {t('cleanup.now.result', { deleted: nowResult.deleted, blocked: nowResult.blocked })}
          {nowResult.handed > 0 ? t('cleanup.now.handed', { n: nowResult.handed }) : ''}
          {nowResult.failed > 0 ? t('cleanup.now.failed', { n: nowResult.failed }) : ''}
        </p>
      )}
      {stuckRows.length + dueRows.length === 0 && (
        <div className="mb-3.5 rounded-card border border-border bg-surface-raised px-3.5 py-6 text-center text-fg-muted" data-testid="cleanup-empty">
          <p className="font-medium text-fg">{t('cleanup.empty')}</p>
          <p>{t('cleanup.emptyNote')}</p>
        </div>
      )}
      {buckets.length > 0 && (
        <div role="group" aria-label={t('cleanup.lists')} className="mb-2.5 flex flex-wrap gap-2">
          {buckets.map((b) => (
            <button key={b} type="button" aria-pressed={b === bucket} data-testid={`cleanup-chip-${b}`}
              className={`rounded-row border px-3 py-1.5 ${b === bucket ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border bg-surface-raised text-fg hover:bg-surface-hover'}`}
              onClick={() => { setChosen(b); setShowAll(false); }}>
              {b === bucket && <span aria-hidden="true" className="text-state-active">✓ </span>}{chipText[b]}
            </button>
          ))}
        </div>
      )}
      {bucket && (
        <SettingBox hint={hint}>
          {bucket === 'due' && !off && (
            <div className="flex flex-wrap items-center gap-2 px-3.5 py-2.5 text-meta text-fg-muted">
              <span className="min-w-0 flex-[1_1_260px]">{t('cleanup.dueRule')}</span>
              <button type="button" className={ROW_BUTTON} disabled={busy || !me} data-testid="cleanup-now"
                onClick={() => { setNowResult(null); setError(null); setNowConfirm(true); }}>{t('cleanup.now')}</button>
            </div>
          )}
          {shownRows.map((r) => renderRow(r, bucket === 'kept'))}
          {bucket === 'unowned' && (
            // 여러 줄을 굴리며 고른 뒤 다시 맨 위로 올라가지 않게 붙는다.
            <div className="sticky top-0 z-10 flex flex-wrap items-center gap-2 rounded-t-card bg-surface-raised px-3.5 py-2.5 text-meta text-fg-muted" data-testid="cleanup-unowned-bulk" data-anchor-key="unowned-bulk">
              <span className="min-w-0 flex-[1_1_260px]">
                {model.ownersPending && <span className="block" data-testid="cleanup-owners-pending">{t('cleanup.ownersPending')}</span>}
                {t('cleanup.unownedHint', { days: settings.graceDays })}
              </span>
              <label className="flex items-center gap-2 text-fg">
                <input type="checkbox" className="accent-state-active" data-testid="cleanup-unowned-select-all" checked={allPicked}
                  ref={(el) => { if (el) el.indeterminate = picked.length > 0 && !allPicked; }}
                  disabled={busy} onChange={() => { setShowAll(true); setSelected(allPicked ? new Set() : new Set(unownedPaths)); }} />
                {t('cleanup.select.all')}
              </label>
              <button type="button" className={ROW_BUTTON} disabled={busy || !me || picked.length === 0} data-testid="cleanup-unowned-list-selected"
                onClick={(e) => listSelected(e.currentTarget.closest(`[${ROW_ANCHOR_ATTR}]`))}>{t('cleanup.bulkList', { n: picked.length })}</button>
            </div>
          )}
          {bucket === 'unowned' && shown(model.unowned).map((u, i) => (
            <div key={u.path} className="flex flex-wrap items-center gap-2 px-3.5 py-3" data-testid="cleanup-unowned" data-anchor-key={u.path}>
              {/* shift 를 누른 채 누르면 앞서 누른 줄부터 여기까지. onChange 는 shift 를 모른다 — onClick 으로 받는다. */}
              <input type="checkbox" className="shrink-0 accent-state-active" data-testid="cleanup-unowned-select" aria-label={t('cleanup.select.row', { path: shortPath(u.path) })}
                checked={selected.has(u.path)} disabled={busy} onChange={() => {}} onClick={(e) => pick(i, e.shiftKey)} />
              {/* 이름·설명을 눌러도 고른다 — 체크박스만 노리지 않게. 단추는 따로다. */}
              <span className={`min-w-0 flex-[1_1_240px] select-none [overflow-wrap:anywhere] ${busy ? '' : 'cursor-pointer'}`} data-testid="cleanup-unowned-pick" onClick={(e) => { if (!busy) pick(i, e.shiftKey); }}>
                <span className="font-medium text-fg">{t('cleanup.folder', { name: shortPath(u.path) })}</span>{' '}
                <span className="text-meta text-fg-muted">
                  {[
                    u.branch ? t('cleanup.branch', { name: u.branch }) : t('cleanup.detached'),
                    u.pr ? t(`cleanup.pr.${u.pr.state}` as MessageKey, { n: u.pr.number }) : t('cleanup.pr.unknown'),
                    u.lastModifiedAt ? t('cleanup.lastModified', { date: fmtDay(u.lastModifiedAt) }) : null,
                    formatBytes(u.sizeNow),
                  ].filter(Boolean).join(' · ')}
                </span>
                {isWarn(u.blockReason) && (
                  <span className="mt-1 flex flex-wrap items-center gap-x-2 text-meta text-fg-muted" data-testid="cleanup-unowned-warn">
                    <Mark kind="attention">{t('cleanup.unownedWarn')}</Mark><span>{t('cleanup.unownedWarnNote')}</span>
                  </span>
                )}
              </span>
              {copyPath(u.path)}
              <button type="button" className={ROW_BUTTON} disabled={busy || !me} data-testid="cleanup-unowned-keep" onClick={(e) => act(u.path, 'keep', e.currentTarget)}>{t('cleanup.keep')}</button>
              <button type="button" className={ROW_BUTTON} disabled={busy || !me} data-testid="cleanup-unowned-list" onClick={(e) => act(u.path, 'list', e.currentTarget)}>{t('cleanup.list')}</button>
            </div>
          ))}
          {shownEvents.map((e, i) => (
            <p key={`${e.at}-${i}`} className="px-3.5 py-2.5 [overflow-wrap:anywhere]" data-testid="cleanup-event">
              <span className="text-fg-muted">{fmtDay(e.at)} {fmtTime(new Date(e.at))} · </span>
              <span className="font-medium text-fg">{t(`cleanup.event.${e.action}` as MessageKey)}</span>
              {' · '}{e.thread ? threadTitle(e.thread.threadRootId) : shortPath(e.path)}
              {e.bytes !== null && <span className="text-meta text-fg-muted"> {formatBytes(e.bytes)}</span>}
            </p>
          ))}
          {!expanded && sizes[bucket] > ROWS_SHOWN && (
            <button type="button" data-testid="cleanup-more" className="w-full px-3.5 py-2.5 text-left text-link hover:bg-surface-hover" onClick={() => setShowAll(true)}>
              {t('cleanup.more', { n: sizes[bucket] - ROWS_SHOWN })}
            </button>
          )}
        </SettingBox>
      )}
      {nowConfirm && (
        <ConfirmDialog
          title={t('cleanup.now.title', { n: dueRows.length, size: formatBytes(dueBytes) })}
          detail={t('cleanup.now.detail')}
          detailKind="note"
          confirmLabel={t('cleanup.now.confirm')} cancelLabel={t('cleanup.now.cancel')} danger busy={busy} error={error}
          onConfirm={cleanNow} onCancel={() => setNowConfirm(false)} />
      )}
    </div>
  );
}

/** 목차의 ⚠ n — 경고(`uncommitted`·`unpushed`)만 센다. 오퍼레이터 표면이 없거나 못 읽으면 0. */
export function useCleanupWarnCount(): number {
  const [n, setN] = useState(0);
  useEffect(() => {
    if (!hasOperatorLocalSurface()) return;
    let alive = true;
    void getWorkspaceCleanup().then((v) => { if (alive) setN(buildCleanupModel(v.ledger, new Date()).warnCount); }, () => {});
    return () => { alive = false; };
  }, []);
  return n;
}

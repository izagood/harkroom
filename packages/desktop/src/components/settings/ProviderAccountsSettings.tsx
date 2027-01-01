/**
 * 설정 > **AI 연결**(설정 10판). 구독 계정과 API 키가 한 목록에 선다 — 서비스는 탭이 아니라 거르기다.
 *
 * - 이 기기의 연결: 오퍼레이터의 등록부(`accountsHarnesses`) 줄마다 `HarnessAccountsSection` 하나. 거르기로 가린 묶음도 떼지 않는다 —
 *   떼면 로그인 진행과 읽은 값이 사라진다.
 * - 다른 기기에만 있는 연결: 서버가 아는 내 풀 줄에서 이 기기에 있는 것을 뺀 나머지. 로그인은 그 기기에서 하므로 명령을 준다.
 * - API 키: `ConnectionKeys`. 한곳에서 다루는 길이 없는 서버에서는 에이전트를 골라 넣는 옛 길로 물러난다.
 *
 * 섹션 id 는 `claude-accounts` 그대로다 — 저장된 마지막 섹션·딴 화면의 배선·옛 링크가 그 값을 들고 있다.
 */
import { CLAUDE_POOL_NAME_PATTERN } from '@harkroom/shared/claudePools';
import { useCallback, useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from 'react';

import { useT } from '../../i18n/useT';
import type { ExecCredentialRow } from '../../lib/api';
import { hasClaudeAccountsSurface, newClaudeAccountId } from '../../lib/claudeAccounts';
import { errorText } from '../../lib/errorText';
import { harnessOpen, useExtraHarnesses } from '../../lib/extraHarnesses';
import { FALLBACK_HARNESSES, hasHarnessAccountsSurface, listHarnesses, oneAccountHarness, type HarnessSpec } from '../../lib/harnessAccounts';
import { shellQuote } from '../../lib/operatorRegisterCommand';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import { Menu } from '../Menu';
import { HarnessAccountsSection, type AccountsPage, type AccountsSummary } from './ClaudeAccountsSettings';
import { useNames } from './accountNames';
import { DeviceLogins, SideBand, SidePanel, SideTag, sideLines } from './AccountSide';
import { AddKeyPanel, KeyLines, keyTitles, NoDeviceNote, useExecKeys, type KeyAdded, type Service } from './ConnectionKeys';
import { CopyButton } from './DevicesSettings';
import { GrokCliRow, GrokNoLoginNote, grokBlocked, grokLoginNote, useGrokCli } from './GrokCli';
import { OpenCodeAccountsCard } from './ProviderInfoCards';
import { Button, SettingsPage } from './primitives';
import { ConfirmBand, EmptyBox, LoadError, Mark, RowActions, RowNote, SettingRow, Skeleton, Tag } from './rows';
import { serviceName } from './serviceName';
import { useSettingDelegates } from './SkillConfirm';
import { UsageRefreshControl } from './ProviderUsageBars';
import { boardReadAt, buildPools, refreshView } from '../../lib/allUsage';
import { countedOf, findPool, PoolWhy, RemoteRows, type CountedAccount, type UsageBoard } from './usageBoard';
import { UsageConfirmed, UsageNotice, UsageProgress } from './UsageNotice';
import { DeviceChips, PoolAvailable, StatusCounts, UsageColumns } from './UsageRows';
import { useAllUsage } from './useAllUsage';
import { useKeyUsage } from './useKeyUsage';
import { deviceNames, usePoolDevices, type PoolDeviceIndex } from './usePoolDevices';

/** 원격 로그인 명령(`account login`)이 다루는 서비스. 명령에 서비스 칸이 없다. */
const REMOTE_LOGIN_HARNESS = 'claude-code';
const KEYS = 'key';
const LOCAL = 'local';

type Panel = { kind: 'login' } | { kind: 'key'; central: boolean; service?: Service } | { kind: 'device'; pool?: string } | { kind: 'sides' } | null;

export function ProviderAccountsSettings({ onOpenAgent, onOpenDevices }: { onOpenAgent?: (agentId: string) => void; /** 설정 › 실행 기기를 연다. */ onOpenDevices?: () => void } = {}) {
  const t = useT();
  // 등록부는 오퍼레이터가 정본이다. 답이 오기 전·옛 오퍼레이터면 claude·codex 둘을 그린다.
  const [registry, setHarnesses] = useState<readonly HarnessSpec[]>(FALLBACK_HARNESSES);
  useEffect(() => {
    if (!hasHarnessAccountsSurface()) return;
    let dead = false;
    void listHarnesses().then((rows) => { if (!dead) setHarnesses(rows); });
    return () => { dead = true; };
  }, []);
  const extraOn = useExtraHarnesses();
  const harnesses = registry.filter((h) => harnessOpen(h.runnerHarness, extraOn));
  // 등록부가 OpenCode 를 안 주는 옛 오퍼레이터에서는 「여기서 다루지 않는다」는 안내만 선다.
  const openCodeInfo = harnessOpen('opencode', extraOn) && !harnesses.some((h) => h.harness === 'opencode');
  const local = hasClaudeAccountsSurface();

  const devices = usePoolDevices();
  const { state: keys, reload: readKeys, refresh: refreshKeys } = useExecKeys();
  // 키를 넣거나 주소를 바꾸면 자격 줄의 표시도 달라진다.
  const reloadKeys = async () => { devices.reload(); await readKeys(); };
  const [sums, setSums] = useState<Record<string, AccountsSummary>>({});
  const onSummary = useCallback((harness: string, next: AccountsSummary) => setSums((cur) => ({ ...cur, [harness]: next })), []);
  const [slot, setSlot] = useState<HTMLElement | null>(null);
  const [request, setRequest] = useState<AccountsPage['request']>(null);
  const [panel, setPanel] = useState<Panel>(null);
  const [filter, setFilter] = useState<string | null>(null);
  const [added, setAdded] = useState<KeyAdded | null>(null);
  // 지우기를 보낸 키 — 다시 읽은 목록에 없으면 지워진 것이다. 줄이 말없이 사라지지 않게 목록 위에 적고 포커스를 거기로 옮긴다.
  const deleting = useRef<{ id: string; title: string } | null>(null);
  const [deleted, setDeleted] = useState<string | null>(null);
  const deletedRef = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    const d = deleting.current;
    if (!d || keys.kind !== 'ready' || keys.keys.some((k) => k.id === d.id)) return;
    deleting.current = null;
    setAdded(null);
    setDeleted(d.title);
  }, [keys]);
  useEffect(() => { if (deleted !== null) deletedRef.current?.focus(); }, [deleted]);
  const [sidesSaved, setSidesSaved] = useState(false);
  const savedRef = useRef<HTMLParagraphElement>(null);
  useEffect(() => { if (sidesSaved) savedRef.current?.focus(); }, [sidesSaved]);
  const addRef = useRef<HTMLDivElement>(null);
  const open = (next: Panel) => { setAdded(null); setDeleted(null); setSidesSaved(false); setPanel(next); };

  // 이 기기의 목록을 읽기 전·못 읽었을 때는 「다른 기기에만 있다」고 말할 수 없다.
  const remote = (devices.rows ?? []).filter((row) => {
    const h = row.harnesses.find((x) => harnessOpen(x, extraOn));
    if (!h || !row.poolName) return false;
    const spec = harnesses.find((x) => x.runnerHarness === h);
    if (!local || !spec) return true;
    const pools = sums[spec.harness]?.pools;
    return !!pools && !pools.includes(row.poolName);
  });
  const keyRows = keys.kind === 'ready' ? keys.keys : [];
  const keyUsage = useKeyUsage(keys.kind === 'ready' ? keyRows.map((k) => k.id).join(' ') : null);
  // 살아 있는 키가 없어도 최근에 쓴 지운 키가 있으면 칸을 세운다.
  const showKeys = keyRows.length > 0 || (keys.kind === 'ready' && keyUsage.recentDeleted);
  // 회사·개인 표시는 설정 변경 기능이 켜진 서버에서만. 못 읽었으면 내지 않는다.
  const sidesOn = useSettingDelegates(true)?.enabled === true;
  // 다른 기기에서 로그인하거나 앱 밖에서 바뀌면 서버가 표시를 지운다 — 옛 표시를 보고 고르지 않게 다시 읽는다.
  // 키도 함께 읽는다: 주소가 바뀌어 지워진 줄을 옛 주소로 부르지 않게.
  const rereadAll = () => { devices.reload(); void refreshKeys(); };
  const reread = useRef(rereadAll);
  useEffect(() => { reread.current = rereadAll; });
  useEffect(() => {
    if (!sidesOn) return;
    const back = () => reread.current();
    window.addEventListener('focus', back);
    return () => window.removeEventListener('focus', back);
  }, [sidesOn]);
  const panelKind = panel?.kind;
  useEffect(() => {
    if (!sidesOn) return;
    if (panelKind === 'sides') reread.current();
    if (panelKind === 'device') return () => reread.current();
  }, [sidesOn, panelKind]);
  const titles = keyTitles(keyRows, t);
  const sides = sidesOn ? sideLines(devices, keyRows.map((k, i) => ({ id: k.id, title: titles[i]! })), (h) => harnessOpen(h, extraOn), t) : null;
  const tagOf = (id: string | undefined) => {
    const line = sides?.find((l) => l.row.id === id);
    return line && <SideTag row={line.row} name={line.name} devices={devices} />;
  };
  const poolTag = (harness: string, pool: string) => tagOf(sides?.find((l) => l.group === 'pool' && l.name === pool && l.row.harnesses.includes(harness))?.row.id);
  const locals = sides?.filter((l) => l.group === 'local').length ?? 0;
  const marking = panel?.kind === 'sides' && sides !== null;
  const counts = new Map<string, number>();
  for (const h of harnesses) counts.set(h.runnerHarness, sums[h.harness]?.pools?.length ?? 0);
  for (const row of remote) for (const h of row.harnesses) if (harnessOpen(h, extraOn)) counts.set(h, (counts.get(h) ?? 0) + 1);
  const chips = [...counts].filter(([, n]) => n > 0).map(([id, n]) => ({ id, label: serviceName(id), n }));
  if (keyRows.length > 0) chips.push({ id: KEYS, label: t('credKind.key'), n: keyRows.length });
  if (locals > 0) chips.push({ id: LOCAL, label: t('credKind.local'), n: locals });
  const total = chips.reduce((n, c) => n + c.n, 0);
  // 고른 것이 사라졌으면(마지막 키를 지움) 전체로 돌아간다.
  const only = filter !== null && chips.some((c) => c.id === filter) ? filter : null;
  const shows = (id: string) => only === null || only === id;

  const settled = (!local || harnesses.every((h) => !!sums[h.harness]?.pools)) && keys.kind !== 'loading' && keys.kind !== 'error';
  const empty = settled && total === 0 && !openCodeInfo;

  const usages = harnesses.map((h) => sums[h.harness]?.usage).filter((u) => !!u);
  const readAt = usages.flatMap((u) => (u.updatedAtMs === null ? [] : [u.updatedAtMs]));

  // ── 내 모든 기기의 사용량(시안 v6) ─────────────────────────────────────────
  const all = useAllUsage();
  const [asked, setAsked] = useState(false);
  const hasLocal = local && usages.length > 0 && total > keyRows.length + remote.length + locals;
  // 구독 연결이 하나도 없으면 올릴 것이 없다 — 안내도 판도 세우지 않는다.
  const data = hasLocal || remote.length > 0 || harnesses.some((h) => (sums[h.harness]?.pools?.length ?? 0) > 0) ? all.usage : null;
  const localAt = readAt.length > 0 ? Math.min(...readAt) : null;
  const localBusy = usages.some((u) => u.refreshing);
  const localRead = { id: devices.thisDeviceId, reading: localBusy, failed: usages.some((u) => u.error), has: hasLocal, asked };
  const view = data && !data.needsNotice ? refreshView(data, localRead) : null;
  const poolViews = data ? buildPools(data, all.now) : [];
  const board: UsageBoard | null = data && {
    usage: data, pools: poolViews, here: devices.thisDeviceId, now: all.now,
    failed: new Set(view?.bands.filter((b) => b.kind !== 'accounts').map((b) => b.device.id)),
    order: [], onOpenDevices,
  };
  const remoteView = (row: ExecCredentialRow) => (board ? findPool(board, row.id, row.harnesses[0] ?? '', row.poolName ?? '') : null);
  if (board) board.order = [
    ...harnesses.flatMap((h) => (sums[h.harness]?.pools ?? []).flatMap((p) => findPool(board, null, h.runnerHarness, p)?.id ?? [])),
    ...remote.map((row) => remoteView(row)?.id ?? row.id),
  ];
  const accounts = new Map<string, CountedAccount>();
  const seen = board ? [...harnesses.flatMap((h) => sums[h.harness]?.counted ?? []), ...remote.flatMap((row) => remoteView(row)?.rows.map(countedOf) ?? [])] : [];
  // 이 기기의 계정이 이미 대신 세는 구독은 다른 연결에 있어도 다시 세지 않는다.
  const twins = new Set(seen.filter((c) => c.twin).map((c) => c.key));
  for (const c of seen) if (!twins.has(c.key) && !accounts.has(c.key)) accounts.set(c.key, c);
  // 모델이 여럿이면 칸 하나에 이름을 붙일 수 없다 — 이름은 줄의 말풍선에 선다.
  const models = new Set(seen.flatMap((a) => a.models));
  const gotValue = !!data?.devices.some((d) => d.pools.some((p) => p.accounts.some((a) => a.readAt !== null)));
  // 쓸 수 있는 값이 하나도 없는, 모두 꺼 둔 연결은 맨 아래로.
  const allOff = (row: ExecCredentialRow) => { const v = remoteView(row); return !!v && v.devices.length > 0 && v.devices.every((d) => !d.upload); };
  const remoteSorted = board ? [...remote].sort((a, b) => Number(allOff(a)) - Number(allOff(b))) : remote;
  const refreshAll = () => {
    if (hasLocal) { setAsked(true); for (const u of usages) u.refresh(); }
    void all.refresh(hasLocal);
    keyUsage.reload();
  };

  const canKeys = keys.kind === 'ready' || keys.kind === 'old';
  const items = [
    ...(local ? [{ label: t('aiConn.add.login'), detail: t(harnesses.some((h) => h.harness === 'grok') ? 'aiConn.add.loginNoteGrok' : 'aiConn.add.loginNote'), onSelect: () => open({ kind: 'login' }) }] : []),
    ...(canKeys ? [{ label: t('aiConn.add.key'), detail: t('aiConn.add.keyNote'), onSelect: () => open({ kind: 'key', central: keys.kind === 'ready' }) }] : []),
    { label: t('aiConn.add.device'), detail: t('aiConn.add.deviceNote'), onSelect: () => open({ kind: 'device' }) },
  ];

  return (
    <SettingsPage section="claude-accounts" description={t('aiConn.subtitle')} layout="page" action={(
      <div className="flex flex-wrap items-start justify-end gap-2">
        {(hasLocal || (data?.canRefresh && !data.needsNotice)) && (
          <UsageRefreshControl
            testId="ai-usage-refresh"
            refreshing={localBusy || !!view?.reading}
            // 가장 오래된 것을 적는다 — 하나라도 낡았으면 그 시각이 정직하다.
            updatedAtMs={data ? boardReadAt(data, { id: devices.thisDeviceId, readAt: localAt }, view?.bands ?? []) : localAt}
            error={usages.find((u) => u.error)?.error ?? null}
            onRefresh={refreshAll}
          />
        )}
        <div ref={addRef} className="relative">
          <Menu placement="bottom" className="right-0" items={items} renderTrigger={(p) => (
            <button {...p} type="button" data-testid="ai-add" className="rounded-row border border-fg bg-fg px-3 py-1.5 font-medium text-surface hover:opacity-90">+ {t('aiConn.add')}</button>
          )} />
        </div>
      </div>
    )}>
      {panel?.kind === 'login' && (
        <LoginChooser harnesses={harnesses} sums={sums} onClose={() => setPanel(null)}
          onKey={canKeys ? () => open({ kind: 'key', central: keys.kind === 'ready', service: 'xai' }) : undefined}
          onStart={(harness, pool, create) => { setRequest((cur) => ({ harness, pool, create, n: (cur?.n ?? 0) + 1 })); setFilter(null); setPanel(null); }} />
      )}
      {/* 넣던 중 목록 읽기가 실패해도 칸은 남긴다 — 저장됐는지 모른다는 말이 여기 서 있다. */}
      {panel?.kind === 'key' && (canKeys || keys.kind === 'error') && (
        <AddKeyPanel central={panel.central} initial={panel.service} onClose={() => setPanel(null)} onUnsure={() => void reloadKeys()}
          // 거르던 중이면 풀어 새 키가 보이게 한다.
          onAdded={(done) => { setPanel(null); setAdded(done); setFilter(null); void reloadKeys(); }} />
      )}
      {panel?.kind === 'device' && <OtherDevicePanel key={panel.pool ?? ''} pool={panel.pool} marked={(pool) => !!sides?.some((l) => l.group === 'pool' && l.name === pool && l.row.harnesses.includes(REMOTE_LOGIN_HARNESS) && l.row.accountSide)} onClose={() => { setPanel(null); addRef.current?.querySelector('button')?.focus(); }} />}
      {added && <Added done={added} onOpenAgent={onOpenAgent} />}
      <div ref={setSlot} />
      {marking && <SidePanel lines={sides} devices={devices} onClose={(saved) => { setPanel(null); setSidesSaved(saved); }} />}
      {sidesSaved && <p ref={savedRef} tabIndex={-1} role="status" data-testid="ai-side-saved" className="mb-4 outline-none"><Mark kind="ok">{t('aiSide.saved')}</Mark></p>}
      {!marking && sides && <SideBand lines={sides} devices={devices} onOpen={() => open({ kind: 'sides' })} />}
      {/* 표시하는 동안 목록은 가리기만 한다 — 떼면 로그인 진행과 읽은 값이 사라진다. */}
      <div hidden={marking}>
      {data?.needsNotice && <UsageNotice state={all} usage={data} here={devices.thisDeviceId} onOpenDevices={onOpenDevices} />}
      {/* 첫 값이 오면 그 값이 답이다 — 줄은 물러난다. */}
      {data && !data.needsNotice && all.confirmed && !gotValue && <UsageConfirmed />}
      {(view || all.failed) && <UsageProgress view={view ?? { total: 0, done: 0, reading: false, bands: [], outdated: [] }} state={all} here={devices.thisDeviceId} onReread={(id) => void all.refresh(false, [id])} onRetry={refreshAll} />}
      {board && <StatusCounts statuses={[...accounts.values()].map((a) => a.status)} />}

      {chips.length > 1 && (
        <div role="group" aria-label={t('aiConn.filter')} className="mb-4 flex flex-wrap gap-2">
          {[{ id: null, label: t('aiConn.all'), n: total }, ...chips].map((c) => (
            <button key={c.id ?? 'all'} type="button" aria-pressed={only === c.id} data-testid={`ai-filter-${c.id ?? 'all'}`} onClick={() => setFilter(c.id)}
              className={`rounded-full border px-3 py-1 text-meta ${only === c.id ? 'border-state-active bg-state-active-surface font-semibold text-state-active' : 'border-border text-fg-muted hover:bg-surface-hover'}`}>
              {only === c.id && <span aria-hidden="true">✓ </span>}{c.label} {c.n}
            </button>
          ))}
        </div>
      )}

      {!local && <p className="mb-4 break-keep text-meta text-fg-muted" data-testid="ai-no-local">{t('aiConn.noLocal')}</p>}
      {board && accounts.size > 0 && only !== KEYS && only !== LOCAL && <UsageColumns model={models.size === 1 ? [...models][0]! : null} />}
      {harnesses.map((h) => (
        <HarnessAccountsSection key={h.harness} spec={h} page={{ loginSlot: slot, request, hidden: !shows(h.runnerHarness), devices, onSummary, poolTag, board }} />
      ))}
      {remoteSorted.filter((r) => only === null || r.harnesses.includes(only)).map((row) => (
        <RemotePool key={row.id} row={row} tag={tagOf(row.id)} devices={devices} board={board} onLogin={() => open({ kind: 'device', pool: row.poolName ?? undefined })} />
      ))}

      {keys.kind === 'loading' && <Skeleton label={t('aiKeys.loading')} rows={1} />}
      {keys.kind === 'error' && <LoadError testId="ai-keys-error" title={t('aiKeys.loadFailed')} note={t('aiConn.loadFailedNote')} onRetry={() => void reloadKeys()} />}
      {keys.kind === 'old' && <p className="mb-4 break-keep text-meta text-fg-muted" data-testid="ai-keys-old">{t('aiKeys.oldServer')}</p>}
      {deleted !== null && (
        <p ref={deletedRef} tabIndex={-1} role="status" data-testid="ai-key-deleted" className="mb-4 outline-none [overflow-wrap:anywhere]">
          <Mark kind="ok">{t('aiKeys.delete.done', { name: deleted })}</Mark>
        </p>
      )}
      {showKeys && shows(KEYS) && <KeyLines keys={keyRows} usage={keyUsage.off ? null : keyUsage} tagOf={tagOf} marked={(id) => !!sides?.find((l) => l.row.id === id)?.row.accountSide} onChanged={reloadKeys} onDeleting={(id, title) => {
        if (title === null) { if (deleting.current?.id === id) deleting.current = null; return; }
        setDeleted(null); deleting.current = { id, title };
      }} />}
      {sides && shows(LOCAL) && <DeviceLogins lines={sides} devices={devices} />}
      {openCodeInfo && only === null && <OpenCodeAccountsCard />}

      {empty && (
        <EmptyBox testId="ai-empty" title={t('aiConn.empty')} note={t('aiConn.emptyNote')}>
          <div className="flex flex-wrap justify-center gap-2">
            {items.slice(0, 2).map((i, n) => <Button key={i.label} variant={n === 0 ? 'solid' : 'secondary'} onClick={i.onSelect}>{i.label}</Button>)}
          </div>
        </EmptyBox>
      )}
      <p className="mt-2 break-keep px-0.5 text-meta text-fg-muted">{t('aiConn.applies')} {t('aiConn.perAgent')}{sides && sides.length > 0 && ` ${t('aiSide.footnote')}`}</p>
      </div>
    </SettingsPage>
  );
}

function Added({ done, onOpenAgent }: { done: KeyAdded; onOpenAgent?: (agentId: string) => void }) {
  const t = useT();
  const nameOf = useNames();
  const noDevice = done.noDevice ?? [];
  // 기기를 골라야 하는 에이전트는 바로 그 설정으로 갈 수 있게 한다.
  const links = done.agentId ? [done.agentId] : noDevice;
  return (
    <div className="mb-4 space-y-1.5">
    <p role="status" data-testid="ai-key-added" className="flex flex-wrap items-center gap-2">
      <Mark kind="ok">{done.agents > 0 ? t('aiKeys.added.given', { name: done.title, count: done.agents }) : t('aiKeys.added.only', { name: done.title })}</Mark>
      {done.modelMissed && <Mark kind="attention">{t('lineModel.addPartial', { names: done.modelMissed })}</Mark>}
      {done.suspended > 0 && <Mark kind="attention">{t('aiKeys.added.stopped', { count: done.suspended })}</Mark>}
      {onOpenAgent && links.map((id) => (
        <button key={id} type="button" className="rounded-row text-meta text-link hover:underline" onClick={() => onOpenAgent(`${id}#run`)}>{t('aiKeys.added.open', { name: nameOf(id) })}</button>
      ))}
    </p>
    {noDevice.length > 0 && <NoDeviceNote agentIds={noDevice} />}
    </div>
  );
}

const field = 'w-full min-h-9 min-w-0 rounded-row border border-border-strong bg-field px-2.5 py-1.5 text-body text-fg placeholder:text-fg-subtle';

function PanelBox({ title, testId, onClose, onSubmit, actions, children }: {
  title: string; testId: string; onClose(): void; onSubmit?(e: FormEvent): void; actions: ReactNode; children: ReactNode;
}) {
  const root = useRef<HTMLFormElement>(null);
  useEffect(() => {
    root.current?.scrollIntoView?.({ block: 'nearest' });
    root.current?.querySelector<HTMLElement>('select, input')?.focus({ preventScroll: true });
  }, []);
  return (
    <form ref={root} aria-label={title} data-testid={testId} onSubmit={(e) => { e.preventDefault(); onSubmit?.(e); }}
      onKeyDown={(e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onClose(); } }}
      className="mb-6 divide-y divide-border break-keep rounded-card border border-border bg-surface-raised">
      <h3 className="px-3.5 py-3 font-semibold text-fg">{title}</h3>
      {children}
      <div className="flex flex-wrap items-center justify-end gap-2 px-3.5 py-3">{actions}</div>
    </form>
  );
}

function Line({ label, htmlFor, note, children }: { label: string; htmlFor: string; note?: ReactNode; children: ReactNode }) {
  return (
    <div className="grid gap-x-4 gap-y-1 px-3.5 py-3 sm:grid-cols-[9rem_minmax(0,1fr)]">
      <label htmlFor={htmlFor} className="font-medium text-fg">{label}</label>
      <div className="min-w-0">{children}{note && <p className="mt-1 text-meta text-fg-muted">{note}</p>}</div>
    </div>
  );
}

/** `grok`, 있으면 `grok-2`… — 아직 안 쓰는 첫 이름. */
function freeName(base: string, taken: readonly string[]): string {
  for (let n = 1; ; n += 1) {
    const name = n === 1 ? base : `${base}-${n}`;
    if (!taken.includes(name)) return name;
  }
}

/** 어느 서비스의 어느 연결에 넣을지. 고른 뒤의 로그인은 그 묶음이 한다. */
function LoginChooser({ harnesses, sums, onKey, onStart, onClose }: {
  harnesses: readonly HarnessSpec[]; sums: Record<string, AccountsSummary>; /** 구독 대신 키를 넣으러 간다. 키를 다룰 수 없으면 없다. */ onKey?(): void; onStart(harness: string, pool: string, create: boolean): void; onClose(): void;
}) {
  const t = useT();
  const id = useId();
  const [harness, setHarness] = useState(harnesses[0]!.harness);
  const pools = sums[harness]?.pools ?? null;
  const named = (pools ?? []).filter((p) => p !== '');
  const [picked, setPicked] = useState<string | null>(null);
  const [typed, setName] = useState<string | null>(null);
  // 연결 하나에 계정 하나인 서비스는 늘 새 연결이다 — 넣을 연결을 고르지 않고 이름을 지어 준다.
  const one = oneAccountHarness(harnesses.find((h) => h.harness === harness)!);
  const grok = useGrokCli(harness === 'grok');
  const pool = picked !== null && named.includes(picked) ? picked : named[0] ?? '';
  const isNew = one || picked === '' || named.length === 0;
  const name = typed ?? (one ? freeName(harness, named) : '');
  const taken = named.includes(name);
  const ok = pools !== null && (isNew ? CLAUDE_POOL_NAME_PATTERN.test(name) && !taken : pool !== '') && !(harness === 'grok' && grokBlocked(grok));
  return (
    <PanelBox title={t('aiConn.add.login')} testId="ai-login-chooser" onClose={onClose}
      onSubmit={() => { if (ok) onStart(harness, isNew ? name : pool, isNew); }}
      actions={<>
        <Button onClick={onClose}>{t('claudeAccounts.cancel')}</Button>
        <Button type="submit" variant="solid" disabled={!ok}>{t('aiConn.startLogin')}</Button>
      </>}>
      <Line label={t('aiKeys.service')} htmlFor={`${id}-s`}
        note={harness === 'grok' && onKey && <>{t('grok.orKey')} <button type="button" data-testid="grok-use-key" className="rounded-row text-link hover:underline" onClick={onKey}>{t('aiConn.add.key')}</button></>}>
        <select id={`${id}-s`} className={field} value={harness} onChange={(e) => { setHarness(e.target.value); setPicked(null); setName(null); }}>
          {harnesses.map((h) => <option key={h.harness} value={h.harness}>{serviceName(h.runnerHarness)}</option>)}
        </select>
      </Line>
      {harness === 'grok' && (grokLoginNote(grok) ? <GrokNoLoginNote /> : <GrokCliRow cli={grok} />)}
      {!one && <Line label={t('aiConn.intoPool')} htmlFor={`${id}-p`} note={t('aiConn.intoPoolNote')}>
        <select id={`${id}-p`} className={field} value={isNew ? '' : pool} disabled={pools === null} onChange={(e) => setPicked(e.target.value)}>
          {named.map((p) => <option key={p} value={p}>{p}</option>)}
          <option value="">{t(pools === null ? 'aiConn.loadingPools' : 'aiConn.newPool')}</option>
        </select>
      </Line>}
      {isNew && pools !== null && (
        <Line label={t(one ? 'aiConn.device.pool' : 'aiConn.newPoolName')} htmlFor={`${id}-n`}
          note={taken ? <span className="text-danger">{t('aiConn.poolTaken')}</span> : one && CLAUDE_POOL_NAME_PATTERN.test(name) ? t('grok.oneAccount') : t('claudeAccounts.nameHint')}>
          <input id={`${id}-n`} className={field} value={name} placeholder="work" autoComplete="off" spellCheck={false} onChange={(e) => setName(e.target.value)} />
        </Line>
      )}
    </PanelBox>
  );
}

function OtherDevicePanel({ pool: given, marked, onClose }: { pool?: string; /** 회사·개인 표시가 있는 연결인가 — 새 기기가 붙으면 서버가 표시를 지운다. */ marked(pool: string): boolean; onClose(): void }) {
  const t = useT();
  const id = useId();
  const [pool, setPool] = useState(given ?? '');
  // 계정 이름은 그 기기에서 폴더를 가리키는 표일 뿐이다 — 사람에게 묻지 않고 지어 준다.
  const [account] = useState(() => newClaudeAccountId([]));
  const ok = CLAUDE_POOL_NAME_PATTERN.test(pool);
  const command = `harkroom-operator account login ${pool} ${account} --base-url ${shellQuote(getController().api?.baseUrl ?? '<server>')}`;
  return (
    <PanelBox title={t('aiConn.add.device')} testId="ai-other-device" onClose={onClose} actions={<>
      <Button onClick={onClose}>{t('devices.close')}</Button>
      {ok && <CopyButton key={command} text={command} label={t('aiConn.device.copy')} />}
    </>}>
      <Line label={t('aiConn.device.pool')} htmlFor={`${id}-p`} note={ok ? t('aiConn.device.poolNote') : t('claudeAccounts.nameHint')}>
        <input id={`${id}-p`} className={field} value={pool} placeholder="work" autoComplete="off" spellCheck={false} onChange={(e) => setPool(e.target.value)} />
      </Line>
      <div className="px-3.5 py-3">
        <p className="text-fg">{t('aiConn.device.how')}</p>
        {ok && <code data-testid="ai-device-command" className="mt-2 block break-all rounded-row bg-surface-sunken px-2.5 py-2 font-mono text-meta text-fg">{command}</code>}
        {marked(pool) && <p data-testid="ai-device-side" className="mt-2 text-meta text-fg"><span aria-hidden="true">! </span>{t('aiSide.deviceClears')}</p>}
        <p className="mt-2 text-meta text-fg-muted">{t('aiConn.device.claudeOnly')}</p>
      </div>
    </PanelBox>
  );
}

function RemotePool({ row, tag, devices, board, onLogin }: { row: ExecCredentialRow; tag?: ReactNode; devices: PoolDeviceIndex; board: UsageBoard | null; onLogin(): void }) {
  const t = useT();
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = row.poolName ?? row.name;
  const on = devices.devicesOfRow(row);
  // 가진 기기마다 쓸 계정이 없다 — 이 연결로는 아무도 일하지 못한다.
  const needsLogin = !!on && on.length > 0 && on.every((d) => d.state === 'loggedOut');
  const remove = async () => {
    setBusy(true); setError(null);
    try { await getController().api.deleteExecCredential(row.id); devices.reload(); }
    catch (e) { setError(errorText(e, t, t('devices.lines.removeFailed'))); setBusy(false); }
  };
  const below = asking || error ? (
    <div className="space-y-2">
      {asking && (
        <ConfirmBand label={t('devices.lines.confirmTitle', { name })} actions={<>
          <Button disabled={busy} onClick={() => setAsking(false)}>{t('devices.keep')}</Button>
          <Button variant="danger" disabled={busy} ariaBusy={busy} onClick={() => void remove()}>{t('devices.remove')}</Button>
        </>}><b>{t('devices.lines.confirmTitle', { name })}</b> {t('devices.lines.confirmBody')}</ConfirmBand>
      )}
      {error && <RowNote>{error}</RowNote>}
    </div>
  ) : undefined;
  const canLogin = row.harnesses.includes(REMOTE_LOGIN_HARNESS);
  if (board) {
    const pool = findPool(board, row.id, row.harnesses[0] ?? '', name);
    const where = pool ? pool.devices.map((d) => d.name || t('aiConn.unnamedDevice')).join(', ') : on ? deviceNames(on, devices.thisDeviceId, t) : '';
    return (
      <section data-testid={`ai-remote-${row.id}`} aria-label={name} className="mb-4 divide-y divide-border rounded-card border border-border bg-surface-raised">
        <SettingRow
          label={<span className="flex flex-wrap items-center gap-1.5"><span>{name}</span>{tag}<Tag>{t('aiConn.subscription', { service: row.harnesses.map(serviceName).join(', ') })}</Tag>
            {pool && <DeviceChips devices={pool.devices} here={board.here} now={board.now} failed={board.failed} uploads={board.usage.enabled !== false} />}</span>}
          note={!pool ? t('aiConn.remoteNone') : undefined} below={below}>
          <RowActions>
            {pool && pool.rows.length > 0 && <PoolAvailable statuses={pool.rows.map((r) => r.status)} />}
            {needsLogin && <Mark kind="attention">{t('aiConn.needsLogin')}</Mark>}
            {needsLogin && canLogin && <Button variant="solid" ariaLabel={`${name} — ${t('aiConn.add.device')}`} onClick={onLogin}>{t('aiConn.add.device')}</Button>}
            <div className="relative">
              <Menu placement="bottom" className="right-0" items={[
                ...(canLogin ? [{ label: t('aiConn.add.device'), ...(where ? { detail: t('allUsage.manageOn', { device: where }) } : {}), onSelect: onLogin }] : []),
                { label: t('devices.lines.removeAction', { name }), tone: 'danger' as const, separatorBefore: canLogin, onSelect: () => { setError(null); setAsking(true); } },
              ]} renderTrigger={(p) => (
                <button {...p} type="button" aria-label={t('claudeAccounts.pool.actionsAria', { pool: name })} className="rounded-row border border-border px-2.5 py-1.5 font-medium text-fg hover:bg-surface-hover">⋯</button>
              )} />
            </div>
          </RowActions>
        </SettingRow>
        {pool && pool.rows.length > 0 ? <RemoteRows board={board} pool={pool} rows={pool.rows} />
          : <PoolWhy board={board} pool={pool} openDevices={board.onOpenDevices && <Button onClick={board.onOpenDevices}>{t('allUsage.openDevices')}</Button>} />}
      </section>
    );
  }
  return (
    <div className="mb-4 rounded-card border border-border bg-surface-raised">
      <SettingRow testId={`ai-remote-${row.id}`}
        label={<span className="flex flex-wrap items-center gap-1.5"><span>{name}</span>{tag}<Tag>{t('aiConn.subscription', { service: row.harnesses.map(serviceName).join(', ') })}</Tag></span>}
        note={on?.length === 0 ? t('aiConn.remoteNone') : <>{t('aiConn.remote')}{on && ` ${t('aiConn.devices', { names: deviceNames(on, devices.thisDeviceId, t) })}`}</>}
        below={below}>
        <RowActions>
          {needsLogin && <Mark kind="attention">{t('aiConn.needsLogin')}</Mark>}
          {canLogin && <Button variant={needsLogin ? 'solid' : 'secondary'} ariaLabel={`${name} — ${t('aiConn.add.device')}`} onClick={onLogin}>{t('aiConn.add.device')}</Button>}
          <Button variant="danger" ariaLabel={t('devices.lines.removeAction', { name })} onClick={() => { setError(null); setAsking(true); }}>{t('aiConn.removeLine')}</Button>
        </RowActions>
      </SettingRow>
    </div>
  );
}

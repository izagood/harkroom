/**
 * 서버가 맡는 로그인 한 줄(slack·jira) — 설정 › 외부 도구. 상태는 한 번에 하나다:
 * 연결 안 함 · 로그인 기다리는 중 · 연결됨 · 다시 로그인 필요 · 확인 못 함(다시 로그인하라고 하지 않는다).
 *
 * 취소를 「됐다」고 단정하지 않는다 — 요청했다는 것과, 실패하면 언제까지 통할 수 있는지만 말한다.
 */
import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react';
import type { OperatorView } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useActiveStore, useCommunityRegistry } from '../../state/communities';
import {
  McpLoginError, devicesLeft, readMcpLogins, startServerLogin, type LoginPhase, type LoginRun, type McpLoginsView, type ServerLoginTool,
} from '../../lib/mcpServerLogin';
import { ApiError } from '../../lib/api';
import { en } from '../../i18n/en';
import { shortStampLabel, stampLabel } from '../../lib/day';
import { errorText } from '../../lib/errorText';
import { operatorDisplayName } from '../../lib/operatorName';
import { ConfirmDialog } from '../ConfirmDialog';
import { Menu, type MenuItem } from '../Menu';
import type { AgentView } from '@harkroom/shared';
import { McpLoginAgents } from './McpLoginAgents';
import { Mark, Tag } from './rows';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey, Translate } from '../../i18n';

const POLL_MS = 10_000;

/** 로그인이 끝난 까닭을 앱 언어로 — 사전에 없는 서버의 영어 원문은 보이지 않는다. */
function loginErrorText(e: unknown, tool: string, t: Translate): string {
  const code = e instanceof McpLoginError || e instanceof ApiError ? e.code : '';
  const key = `mcpLogin.error.${code}`;
  if (/^[a-z_]{1,64}$/.test(code) && Object.hasOwn(en, key)) return t(key as MessageKey, { tool });
  const said = errorText(e, t);
  return e instanceof Error && said === e.message ? t('mcpLogin.error.failed') : t('mcpLogin.failed', { reason: said });
}

/**
 * `view` 가 `null` 이고 `known` 이면 이 서버는 서버 로그인을 하지 않는다(지금 화면 그대로). `stale` = 마지막 읽기가 실패했다.
 * `known` = 마지막 읽기가 답을 받았다 — 첫 답이 오기 전과 못 읽는 동안은 아니다.
 */
export interface McpLogins { view: McpLoginsView | null; stale: boolean; known: boolean; reload: () => void }

const SharedLogins = createContext<McpLogins | null>(null);
/** 이 안의 [`useMcpLogins`] 는 따로 묻지 않고 `value` 를 함께 쓴다. */
export const SharedMcpLogins = SharedLogins.Provider;

export function useMcpLogins(): McpLogins {
  const shared = useContext(SharedLogins);
  const own = usePolledMcpLogins(shared === null);
  // 이미 읽어 둔 것이 있으면 화면을 열 때 한 번 새로 읽는다.
  const refresh = useRef(shared && (shared.known || shared.stale) ? shared.reload : null);
  useEffect(() => { refresh.current?.(); refresh.current = null; }, []);
  return shared ?? own;
}

function usePolledMcpLogins(on: boolean): McpLogins {
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const activeKey = useCommunityRegistry((r) => r.activeId);
  const [view, setView] = useState<McpLoginsView | null>(null);
  const [last, setLast] = useState<'none' | 'ok' | 'failed'>('none');
  const seq = useRef(0);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const reload = useCallback(() => {
    const mine = (seq.current += 1);
    clearTimeout(timer.current);
    // 켜 둔 화면에서 기기 정리·취소가 끝나는 것이 보이게 다시 묻는다. 못 읽었으면 읽힐 때까지 묻는다.
    // 간격은 답이 끝난 때부터 잰다 — 답이 간격보다 늦어도 새 물음이 앞 답을 버리지 않는다.
    const again = () => { timer.current = setTimeout(reload, POLL_MS); };
    void Promise.resolve().then(() => readMcpLogins(getController().api)).then(
      (v) => {
        if (seq.current !== mine) return;
        setView(v); setLast('ok');
        if (v) again(); // 서버 로그인이 없는 서버에는 다시 묻지 않는다.
      },
      () => { if (seq.current === mine) { setLast('failed'); again(); } },
    );
  }, []);
  useEffect(() => {
    setView(null); setLast('none');
    if (on && meId) reload();
    return () => { seq.current += 1; clearTimeout(timer.current); };
  }, [on, meId, activeKey, reload]);
  return { view, stale: last === 'failed', known: last === 'ok', reload };
}

/** 연결을 끊기 전에 묻는 창 — 외부 도구와 「지운 기기」가 같은 것을 연다. */
export function DisconnectLogin({ tool, until, onClose, onDone }: { tool: ServerLoginTool; until?: string | null; onClose(): void; onDone(): void }) {
  const t = useT();
  const untilLabel = useUntilLabel();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const confirm = async () => {
    setBusy(true); setError(null);
    try { await getController().api.disconnectMcpLogin(tool); onClose(); onDone(); }
    catch (e) { setError(errorText(e, t)); setBusy(false); }
  };
  return (
    <ConfirmDialog
      title={t('mcpLogin.disconnectTitle', { tool })}
      detail={until ? t('mcpLogin.disconnectBody', { tool, until: untilLabel(until) }) : t('mcpLogin.disconnectBodyNoTime', { tool })}
      detailKind="note"
      confirmLabel={t('mcpLogin.disconnect')}
      cancelLabel={t('mcpServers.cancel')}
      danger
      busy={busy}
      error={error}
      onConfirm={() => void confirm()}
      onCancel={onClose}
    />
  );
}

/** 오늘이면 시각만, 내일이면 「내일 …」, 그 뒤는 날짜까지. */
export function useUntilLabel(): (iso: string) => string {
  const t = useT();
  const locale = useLocale();
  return (iso) => {
    const at = new Date(iso);
    const time = stampLabel(iso, locale, at);
    const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
    const now = new Date();
    if (day(at) === day(now)) return time;
    if (day(at) === new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime()) return t('mcpLogin.tomorrow', { time });
    return stampLabel(iso, locale);
  };
}

const BTN = 'shrink-0 rounded-row border border-border px-2 py-0.5 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50';
const BTN_PRI = 'shrink-0 rounded-row border border-fg bg-fg px-2 py-0.5 text-meta font-medium text-surface hover:opacity-90 disabled:opacity-50';

export function McpServerLogin({ tool, logins, view, devices, localOperatorId, agents, headItems, onEnded, migrates = null, personal = true, pickable = [], onAgentsChanged }: {
  tool: ServerLoginTool;
  logins: McpLogins;
  view: McpLoginsView;
  /** 내 기기 전부. `null` = 아직 모른다 — 어느 기기에 옛 로그인이 남았는지 몰라 시작하지 않는다. */
  devices: OperatorView[] | null;
  /** 이 기기의 오퍼레이터 — 안내에서도 아래 칸과 같은 이름(「이 맥」)으로 부른다. */
  localOperatorId: string | null;
  /** 이 도구를 켠 **내** 에이전트 — 토큰은 책임자가 나인 에이전트에만 간다. `null` = 모른다. */
  agents: { id: string; name: string }[] | null;
  headItems: MenuItem[];
  /** 로그인이 어떻게든 끝났다 — 그 사이 이 기기의 옛 로그인이 지워졌을 수 있다. */
  onEnded?: () => void;
  /** 이 도구를 기기에서 쓰고 있나 — 그러면 처음 연결이 아니라 옮겨 오기다. `null` = 모른다: 기기 로그인이 지워진다는 말을 뺄 수 없다. */
  migrates?: boolean | null;
  personal?: boolean;
  /** 처음 연결한 뒤 켬·끔을 고를 내 에이전트. 바꿀 권한이 없으면 비어 있다. */
  pickable?: AgentView[];
  onAgentsChanged?: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const untilLabel = useUntilLabel();
  const { stale, reload } = logins;
  const [phase, setPhase] = useState<LoginPhase | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 방금 그만둔 로그인이 「서버 로그인 사용」을 되돌렸다 — 그 사이 지워진 기기를 알린다. */
  const [undone, setUndone] = useState(false);
  /** 되돌리지 못했다 — 할 일은 메뉴에서 끄는 것 하나라, 연결하라는 말을 함께 하지 않는다. */
  const [undoFailed, setUndoFailed] = useState(false);
  /** 방금 처음 연결했다 — 쓸 에이전트를 고르게 한다. */
  const [picking, setPicking] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const run = useRef<LoginRun | null>(null);
  const browser = useRef(false);
  // 화면을 떠나면 브라우저를 열기 전 흐름은 그만둔다 — 나중에 갑자기 열리지 않게. 연 뒤면 끝까지 받는다.
  useEffect(() => () => { if (!browser.current) run.current?.cancel(); }, []);

  const connect = () => {
    if (run.current || !devices) return;
    setError(null); setUndone(false); setUndoFailed(false); setStarting(true); browser.current = false;
    let seen = false;
    // 옮겨 오기·다시 로그인이면 켬·끔은 그대로라 묻지 않는다.
    const first = !login && migrates !== true;
    setPicking(false);
    const r = startServerLogin(getController().api, tool, devices, (p) => {
      browser.current = p.kind === 'browser'; setPhase(p);
      if (!seen) { seen = true; reload(); }
    });
    run.current = r;
    r.done.then(() => { if (first) setPicking(true); }).catch((e: unknown) => {
      const back = r.undone();
      setUndone(back === 'off'); setUndoFailed(back === 'failed');
      if (back === 'failed') setError(t('mcpLogin.undoFailed', { tool }));
      else if (!(e instanceof McpLoginError && e.code === 'cancelled')) setError(loginErrorText(e, tool, t));
    }).finally(() => { run.current = null; setPhase(null); setStarting(false); reload(); onEnded?.(); });
  };

  const [asking, setAsking] = useState<'disconnect' | 'stop' | null>(null);
  const [busy, setBusy] = useState(false);
  const [askError, setAskError] = useState<string | null>(null);
  const confirm = async () => {
    setBusy(true); setAskError(null);
    try {
      await getController().api.useMcpLogin(tool, false);
      if (undoFailed) { setUndoFailed(false); setError(null); }
      setAsking(null); reload();
    } catch (e) { setAskError(errorText(e, t)); }
    finally { setBusy(false); }
  };

  const login = view.logins.find((l) => l.provider === tool);
  const used = view.uses.includes(tool);
  const left = devices && used ? devicesLeft(view, tool, devices) : null;
  const leftAll = left ? [...left.online, ...left.offline] : [];
  /** 옛 로그인을 이미 지웠는데 새 연결이 없다 — 지금은 아무 기기에서도 못 쓴다. */
  const cleared = !used || login ? null
    : !left || left.online.length > 0 || !view.cleared.some((c) => c.provider === tool) ? 'mcpLogin.clearedNote.off' as const
      : left.offline.length > 0 ? 'mcpLogin.clearedNote.online' as const : 'mcpLogin.clearedNote.all' as const;
  const again = (view.reenable ?? []).filter((r) => r.provider === tool);
  const againNames = again.map((r) => agents?.find((a) => a.id === r.agentId)?.name).filter((n) => n !== undefined);
  /** 그만두기 전에(또는 그 직후에) 옛 로그인을 지운 기기. 지울 것이 없던 기기(`null`)는 뺀다. */
  const erased = devices && undone && !used ? devices.filter((d) => view.cleared.some((c) => c.provider === tool && c.operatorId === d.id && c.accepted !== null)) : [];
  const unrevoked = devices && (used || undone) ? devices.filter((d) => view.cleared.some((c) => c.provider === tool && c.operatorId === d.id && c.accepted === false)) : [];
  const nameOf = (d: OperatorView) => (d.id === localOperatorId ? t('mcpServers.cell.thisMac') : operatorDisplayName(d));
  const names = (d: OperatorView[]) => d.map(nameOf).join(' · ');
  /** 오래된 일이 방금 일처럼 읽히지 않게 날짜를 붙인다. */
  const datedNames = (d: OperatorView[]) => d.map((x) => {
    const at = view.cleared.find((c) => c.provider === tool && c.operatorId === x.id)?.at;
    return at ? t('mcpLogin.dated', { name: nameOf(x), date: shortStampLabel(at, locale) }) : nameOf(x);
  }).join(' · ');
  // 연결을 끊은 뒤의 취소만 본다 — 새로 연결했으면 앞 연결의 일은 끝난 이야기다.
  const revokes = login ? [] : view.revokes.filter((r) => r.provider === tool && r.reason === 'disconnect' && r.what === 'access' && r.state === 'wait');
  const failing = revokes.filter((r) => r.tries > 0);
  const latest = (xs: { until: string }[]) => xs.reduce((a, r) => (r.until > a ? r.until : a), xs[0]!.until);

  const state = phase || starting ? 'waiting' : stale ? 'unknown' : login?.state === 'relogin' ? 'relogin' : login ? (used ? 'ok' : 'unused') : 'none';
  /** 서버 로그인을 쓰지 않는다 — 아래 기기 칸으로 잘 쓰고 있을 수 있어 「아직 연결 안 함」이라 하지 않는다. */
  const off = state === 'none' && !used;
  const mark = { waiting: '…', unknown: '?', unused: '◌', none: '◌' };
  /** 기기 로그인으로 쓰고 있고 아직 안 옮겼다. */
  const moving = off && migrates === true;
  // 어느 기기에도 정의가 없으면 아래 칸으로 쓰고 있을 수도 없다.
  const word = t(moving ? 'mcpLogin.state.perDevice' : off && migrates !== false ? 'mcpLogin.state.off' : `mcpLogin.state.${state}`);
  /** 고를 것이 있을 때만 — 켤 권한이 없거나 에이전트가 없으면 안내 한 줄이 대신 선다. */
  const choosing = picking && state === 'ok' && pickable.length > 0;
  const showAgents = !cleared && (!off || moving) && state !== 'unused' && agents !== null;

  const items: MenuItem[] = [];
  if (state === 'ok') items.push({ label: t('mcpLogin.again'), onSelect: connect });
  if (login && state !== 'waiting') items.push({ label: t('mcpLogin.disconnect'), tone: 'danger', onSelect: () => { setAskError(null); setAsking('disconnect'); } });
  if (used && state !== 'waiting') items.push({ label: t('mcpLogin.stop'), onSelect: () => { setAskError(null); setAsking('stop'); } });
  const menu = [...items, ...headItems.map((x, i) => (i === 0 && items.length > 0 ? { ...x, separatorBefore: true } : x))];

  return (
    // 좁은 화면에서는 이름과 버튼만 한 줄이고 설명은 그 아래 전체 폭이다.
    <div ref={rootRef} tabIndex={-1} className="flex items-start gap-3 text-meta max-sm:grid max-sm:grid-cols-[minmax(0,1fr)_auto] max-sm:gap-y-1" data-testid={`mcp-login-${tool}`} data-state={state}>
      <div className="flex min-w-0 flex-1 flex-col gap-1 break-keep max-sm:contents max-sm:[&>*:not(:first-child)]:col-span-full">
        <span className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-0.5 break-keep">
          <span className="text-body font-medium text-fg">{tool}</span>
          <span role="status">
            {state === 'ok' ? <Mark kind="ok">{word}</Mark> : state === 'relogin' ? <Mark kind="off">{word}</Mark>
              : <span className="font-medium text-fg-muted"><span aria-hidden="true">{mark[state]} </span>{word}</span>}
          </span>
        </span>
        {login && state !== 'waiting' && <span className="text-fg-muted">{t('mcpLogin.connectedAt', { time: stampLabel(login.connectedAt, locale) })}</span>}
        {state === 'relogin' && <span className="text-fg">{t('mcpLogin.reloginNote', { tool })}</span>}
        {showAgents && !choosing && agents.length > 0 && (
          <span className="flex flex-wrap items-center gap-1" data-testid={`mcp-login-agents-${tool}`}>
            <span className="mr-1 text-fg-muted">{t('mcpLogin.agents', { count: agents.length })}</span>
            {agents.map((a) => <Tag key={a.id} wrap>{a.name}</Tag>)}
          </span>
        )}
        {state === 'ok' && agents?.length === 0 && !choosing && <span className="text-fg-muted" data-testid={`mcp-login-no-agents-${tool}`}>{t('mcpLogin.noAgents')}</span>}
        {error && <span role="alert" className="text-danger">{error}</span>}
        {state === 'ok' && again.length > 0 && (
          <span className="text-fg" data-testid={`mcp-login-reenable-${tool}`}><span aria-hidden="true">! </span>
            {againNames.length === again.length ? t('mcpLogin.reenable', { n: again.length, names: againNames.join(', ') }) : t('mcpLogin.reenableCount', { n: again.length })}</span>
        )}
        {state === 'none' && cleared && !undoFailed && <span className="text-fg" data-testid={`mcp-login-cleared-${tool}`}>{t(cleared, { tool })}</span>}
        {!phase && erased.length > 0 && <span className="text-fg" data-testid={`mcp-login-erased-${tool}`}>{t('mcpLogin.erased', { devices: names(erased), tool })}</span>}
        {phase?.kind === 'clearing' && <span className="text-fg-muted">{t('mcpLogin.clearing', { devices: names(phase.devices) })}</span>}
        {phase?.kind === 'stuck' && <span className="text-fg-muted" data-testid={`mcp-login-stuck-${tool}`}>{t('mcpLogin.stuck', { devices: names(phase.devices), tool })}</span>}
        {phase?.kind === 'browser' && <span className="text-fg-muted">{t('mcpLogin.browser')}</span>}
        {state === 'unknown' && <span className="text-fg-muted">{t('mcpLogin.unknownNote')}</span>}
        {(state === 'none' || state === 'unused') && !used && <span className="text-fg-muted">{t(migrates === false ? 'mcpLogin.firstNote' : 'mcpLogin.beforeNote', { tool })}</span>}
        {tool === 'slack' && state === 'none' && <span className="text-fg-muted">{t('mcpLogin.slackRemoved')}</span>}
        {!phase && leftAll.length > 0 && <span className="text-fg-muted" data-testid={`mcp-login-left-${tool}`}>{t('mcpLogin.left', { devices: names(leftAll) })}</span>}
        {!phase && unrevoked.length > 0 && <span className="text-fg-muted" data-testid={`mcp-login-unrevoked-${tool}`}>{t('mcpLogin.unrevoked', { devices: datedNames(unrevoked) })}</span>}
        {failing.length > 0 ? (
          <span data-testid={`mcp-login-revoke-${tool}`}>
            <span className="text-danger"><span aria-hidden="true">✕ </span>{t('mcpLogin.revokeFailed')}</span>{' '}
            <span className="text-fg-muted">{t('mcpLogin.revokeFailedNote', { tool, until: untilLabel(latest(failing)) })}</span>
          </span>
        ) : revokes.length > 0 && <span className="text-fg-muted" data-testid={`mcp-login-revoke-${tool}`}>{t('mcpLogin.revoking')}</span>}
        {choosing && (
          <McpLoginAgents tool={tool} personal={personal} agents={pickable} onClose={() => { rootRef.current?.focus(); setPicking(false); }} onSaved={() => { onAgentsChanged?.(); reload(); }} />
        )}
      </div>
      <span className="flex shrink-0 items-center gap-1 max-sm:col-start-2 max-sm:row-start-1 max-sm:self-start">
        {state === 'waiting' ? (
          <>
            {phase?.kind === 'stuck' && <button type="button" className={BTN} data-testid={`mcp-login-goon-${tool}`} onClick={() => run.current?.goOn()}>{t('mcpLogin.goOn')}</button>}
            <button type="button" className={BTN} data-testid={`mcp-login-cancel-${tool}`} onClick={() => run.current?.cancel()}>{t('mcpServers.cancel')}</button>
          </>
        ) : state !== 'ok' && state !== 'unknown' && (
          <button type="button" className={state === 'relogin' || moving ? BTN_PRI : BTN} disabled={!devices} data-testid={`mcp-login-connect-${tool}`} onClick={connect}>
            {t(state === 'relogin' ? 'mcpLogin.again' : moving ? 'mcpLogin.migrate' : 'mcpLogin.connect')}
          </button>
        )}
        {menu.length > 0 && (
          <span className="relative flex shrink-0">
            <Menu placement="bottom" className="right-0" items={menu} renderTrigger={(props) => (
              <button type="button" {...props} aria-label={t('mcpServers.cell.menu', { name: tool })} data-testid={`mcp-login-menu-${tool}`}
                className="shrink-0 rounded-row px-1.5 py-0.5 text-meta text-fg-muted hover:bg-surface-sunken">⋯</button>
            )} />
          </span>
        )}
      </span>
      {asking === 'disconnect' && <DisconnectLogin tool={tool} until={login?.until} onClose={() => setAsking(null)} onDone={reload} />}
      {asking === 'stop' && (
        <ConfirmDialog
          title={t('mcpLogin.stopTitle', { tool })}
          detail={t('mcpLogin.stopBody', { tool })}
          detailKind="note"
          confirmLabel={t('mcpLogin.stop')}
          cancelLabel={t('mcpServers.cancel')}
          busy={busy}
          error={askError}
          onConfirm={() => void confirm()}
          onCancel={() => setAsking(null)}
        />
      )}
    </div>
  );
}

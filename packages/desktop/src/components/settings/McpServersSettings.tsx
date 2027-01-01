/**
 * MCP 서버 — 설정 › 연동(UX ⑥b-4). 스펙 2026-09-20 §6 + MCP 설정 시안 v2(operator 단위, 2026-10-21).
 *
 * 한 줄이 두 단위를 함께 보인다:
 * - **머리(커뮤니티)**: 이름과 자격증명 종류. 서버 레지스트리의 것이고, 넣고 빼는 것은 `agent.privileged` 뿐이다.
 * - **operator 칸**: 그 operator 의 정의(URL·Client ID)와 OAuth 인증. 토큰은 그 operator 가 들고, 그 operator 의
 *   모든 에이전트가(계정 풀의 어느 계정이든) 같이 쓴다. 인증·정의는 **내 기계**의 일이라 권한과 무관하다.
 *
 * 지금 데스크톱이 고칠 수 있는 operator 는 이 맥 하나다. 내가 주인인 원격 operator(시안 D8)는 박동 `status.mcp`
 * 로 **상태만** 보이는 칸이 된다(PR5) — 편집·인증은 P3b·P6 뒤. 칸이 하나뿐이면 칸 상자를 그리지 않고 두 줄로
 * 접는다(시안 D9).
 *
 * 지우기는 두 갈래다(시안 D2): 「이 맥에서 지우기」(칸의 ⋯, 이 맥의 정의와 토큰)와 「커뮤니티에서 삭제」(머리의 ⋯,
 * 모든 멤버의 모든 operator 에서 이름이 빠진다). 자리가 범위를 말한다.
 */
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import type { AgentView, McpServerRow, OperatorView } from '@harkroom/shared';
import type { OperatorMcpEntry } from '@harkroom/shared/daemonProtocol';
import { hasOperatorLocalSurface, listLocalMcpServers, removeLocalMcpServer } from '../../lib/operatorLocal';
import { useMcpSignIn } from './McpLocalAuth';
import { McpServerLogin, useMcpLogins } from './McpServerLogin';
import { isServerLoginTool } from '../../lib/mcpServerLogin';
import { Button } from './primitives';
import { Mark, Tag } from './rows';
import { McpServerDialog, clientIdTail, type McpDialogMode } from './McpServerDialog';
import { presetForName } from '../../lib/mcpPresets';
import { localNeedsLogin, remoteNeedsLogin, remoteNeedsSignIn, signInLocked, signInUnknown } from '../../lib/mcpSignIn';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { hasCapability } from '../../lib/capabilities';
import { selectAccountNames } from '../../lib/accountNames';
import { stampLabel } from '../../lib/day';
import { ConfirmDialog } from '../ConfirmDialog';
import { Menu, type MenuItem } from '../Menu';
import { useLocale, useT } from '../../i18n/useT';
import type { Translate } from '../../i18n';
import { errorText } from '../../lib/errorText';
import { useLocalOperatorId } from '../../lib/useLocalOperatorId';
import { agentDeviceIds } from '../../lib/agentDevices';
import { takeMcpFocus } from '../../lib/mcpFocus';
import { clientIdFingerprint, remoteMcpState, useActiveBaseUrl, useOwnedOperators, type RemoteMcpState } from '../../lib/mcpRemote';
import { operatorDisplayName } from '../../lib/operatorName';

/** operator 칸 하나. 이 맥(`local`)은 고치고 인증한다. 원격은 박동 상태만 보인다. */
export interface McpOperatorCell {
  key: string;
  label: string;
  /** 이 맥이면 칸에서 고치고 인증한다. */
  local: boolean;
  /** 원격 칸의 operator(박동 상태의 출처). */
  op?: OperatorView;
  /** 그 operator 의 정의. 없으면 「정의 없음」. */
  entry: OperatorMcpEntry | undefined;
  /** 그 operator 에서 돌고(기본 기기·더한 기기) 이 서버를 켠 에이전트 이름. `null` = 모른다(목록을 못 읽음). */
  agents: string[] | null;
}

/** 목록에 보일 명령줄. 공백이 든 인자는 따옴표로 감싸 인자 경계가 보이게 한다 — 표시만 바꾸고 실행과는 무관하다. */
export function formatMcpCommand(command: string, args: readonly string[]): string {
  return [command, ...args].map((part) => (/\s/.test(part) ? `"${part.replace(/"/g, '\\"')}"` : part)).join(' ');
}

/** 인증이 사람 손을 기다리나 — 그때만 칸의 주 버튼이 [인증]/[다시 인증] 이고 색을 쓴다. */
function needsSignIn(entry: OperatorMcpEntry): boolean {
  const st = entry.auth;
  if (!st || entry.transport === 'stdio') return false;
  return st.state === 'expired' || st.state === 'rejected' || st.state === 'error' || (st.state === 'none' && localNeedsLogin(entry));
}

/** 이 화면에서 정의를 고칠 수 있나. `~/.claude.json` 출처와 헤더가 있는 정의(값을 모른다)는 못 고친다. */
function editable(entry: OperatorMcpEntry): boolean {
  return entry.source === 'operator' && entry.headerKeys.length === 0;
}

const BTN = 'shrink-0 rounded-row border border-border px-2 py-0.5 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50';
const BTN_PRI = 'shrink-0 rounded-row border border-fg bg-fg px-2 py-0.5 text-meta font-medium text-surface hover:opacity-90 disabled:opacity-50';
const BTN_LOCKED = 'shrink-0 cursor-not-allowed rounded-row border border-fg bg-fg px-2 py-0.5 text-meta font-medium text-surface opacity-50';
/** 막힌 까닭을 글자로 보이기까지 기다리는 시간. */
const LOCK_NOTE_MS = 1_000;

/** 로그인 상태의 모양 — 색을 가려도 갈린다. 아직 안 한 것(`need`)과 잘못된 것(`bad`)의 모양은 에이전트 화면과 같다. */
const AUTH_SHAPE = { ok: '✓', wait: '…', need: '!', bad: '✕', unknown: '?' } as const;

function MenuButton({ items, label, testid }: { items: MenuItem[]; label: string; testid: string }) {
  if (items.length === 0) return null;
  return (
    // Menu 는 가장 가까운 positioned 조상에 붙는다 — relative 가 없으면 설정 화면 전체를 기준으로 떠서 ⋯ 와 멀어진다.
    <span className="relative flex shrink-0">
      <Menu placement="bottom" className="right-0" items={items} renderTrigger={(props) => (
        <button type="button" {...props} aria-label={label} data-testid={testid}
          className="shrink-0 rounded-row px-1.5 py-0.5 text-meta text-fg-muted hover:bg-surface-sunken">⋯</button>
      )} />
    </span>
  );
}

/** 접힌 줄(칸 하나)의 머리 항목을 칸 ⋯ 끝에 붙인다 — ⋯ 가 위아래로 둘이면 어느 쪽이 위험한지 모양으로 못 가른다(designer #1453-1). */
function withTail(items: MenuItem[], tail: MenuItem[]): MenuItem[] {
  if (!tail.length) return items;
  return [...items, ...tail.map((x, i) => (i === 0 && items.length > 0 ? { ...x, separatorBefore: true } : x))];
}

/** D11 재료 — 내 다른 operator 하나와 그 operator 의 이 이름 상태. */
interface SlotPeer { label: string; state: RemoteMcpState; agents: string[] | null }

function LocalCell({ row, entry, loginUnknown, loginLock, lockChecking, collapsed, agentsOn, slotPeers, baseUrl, tailItems, onDefine, onEdit, onRemove, onChanged }: {
  row: McpServerRow;
  /**
   * 토큰 칸 상한이 있는 프리셋(`tokenSlots`)일 때만 — 내 다른 operator 들의 이 이름 상태. 같은 지문으로 인증돼 있으면
   * [인증] 전에 묻는다(시안 v2 D11). 상한이 없는 서버는 빈 목록.
   */
  slotPeers: SlotPeer[];
  baseUrl: string | null;
  entry: OperatorMcpEntry | undefined;
  /** 서버 로그인 상태를 읽지 못했다([`signInUnknown`]) — 로그인하라고 하지 않는다. */
  loginUnknown: boolean;
  /** 지금 이 기기에서 로그인을 시작하면 안 된다([`signInLocked`]) — 그 까닭. 시작해도 되면 `null`. */
  loginLock: string | null;
  /** 잠긴 까닭이 첫 답을 기다리는 것인가 — 못 읽은 것이면 `false`. */
  lockChecking: boolean;
  collapsed: boolean;
  /** 이 operator 에서 이 서버를 켠 에이전트 — 정의가 없는데 켠 에이전트가 있으면 [이 맥에 추가] 를 채운 색으로(시안 v2 §2). */
  agentsOn: string[] | null;
  /** 접힌 줄이면 머리 ⋯ 대신 여기 끝에 붙는 항목(커뮤니티에서 삭제). */
  tailItems: MenuItem[];
  onDefine: () => void;
  onEdit: (entry: OperatorMcpEntry) => void;
  onRemove: (entry: OperatorMcpEntry) => void;
  onChanged: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const names = useActiveStore(selectAccountNames);
  /** 로그인·해제가 실패한 까닭 — 누른 칸 안에 보인다. 상태가 바뀌면 지난 이야기라 지운다. */
  const [authError, setAuthError] = useState<string | null>(null);
  const authState = entry?.auth?.state;
  useEffect(() => { setAuthError(null); }, [authState]);
  const { waiting, signIn: rawSignIn, signOut } = useMcpSignIn(row.name, onChanged, setAuthError);
  const defLabel = entry?.transport === 'stdio' ? t('mcpServers.cell.command') : collapsed ? t('mcpServers.cell.defHere') : t('mcpServers.cell.def');

  // D11: 이 맥 정의의 Client ID 지문(오퍼레이터와 같은 식). 지문이 같은 다른 operator 가 인증돼 있으면 묻고 연다.
  const clientId = entry?.oauthClientId ?? (entry ? presetForName(entry.name)?.definition.oauth?.clientId : undefined);
  const [fp, setFp] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    setFp(null);
    if (!clientId || !baseUrl || slotPeers.length === 0) return;
    void clientIdFingerprint(baseUrl, clientId).then((v) => { if (live) setFp(v); }).catch(() => { if (live) setFp(null); });
    return () => { live = false; };
  }, [clientId, baseUrl, slotPeers.length]);
  const clashing = fp ? slotPeers.filter((p) => p.state.kind === 'defined' && p.state.entry.clientIdFp === fp
    && (p.state.entry.auth === 'ok' || p.state.entry.auth === 'expired')) : [];
  // 지문을 모르는 다른 operator(박동 전·오프라인·옛 판) — 창 대신 회색 한 줄(시안 §6 표).
  const unknownPeers = slotPeers.filter((p) => p.state.kind === 'unknown' || p.state.kind === 'offline'
    || (p.state.kind === 'defined' && !p.state.entry.clientIdFp));
  const [askClash, setAskClash] = useState(false);
  const locked = loginLock !== null;
  const signIn = () => { if (locked) return; if (clashing.length > 0) setAskClash(true); else rawSignIn(); };
  // 물어보는 사이에 상태를 못 읽게 됐으면 창을 닫는다 — 열어 두면 [그래도] 로 시작할 수 있다.
  useEffect(() => { if (locked) setAskClash(false); }, [locked]);
  // 막힌 까닭은 답이 늦을 때만 글자로 보인다 — 보통은 곧 풀려, 바로 보이면 줄이 깜박인다.
  const lockNoteId = useId();
  const [lockSlow, setLockSlow] = useState(false);
  useEffect(() => {
    setLockSlow(false);
    if (!locked) return;
    const timer = setTimeout(() => setLockSlow(true), LOCK_NOTE_MS);
    return () => clearTimeout(timer);
  }, [locked]);
  // 초점이 있던 버튼이 사라지면(고칠 수 없는 정의는 [편집] 으로 바뀌지 않는다) 칸이 초점을 받는다 — 화면 맨 앞으로 빠지지 않게.
  const cellRef = useRef<HTMLDivElement>(null);
  const buttonsFocused = useRef(false);
  useLayoutEffect(() => {
    const cell = cellRef.current;
    if (!buttonsFocused.current || !cell || cell.contains(cell.ownerDocument.activeElement)) return;
    buttonsFocused.current = false;
    if (cell.ownerDocument.activeElement === cell.ownerDocument.body) cell.focus();
  });

  if (!entry) {
    return (
      <div className="flex items-start gap-3" data-testid={`mcp-server-local-${row.name}`}>
        <div className="min-w-0 flex-1 text-meta">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="min-w-16 text-fg-muted">{defLabel}</span>
            {agentsOn && agentsOn.length > 0
              ? <span className="text-warning" data-testid={`mcp-cell-missing-on-${row.name}`}><span aria-hidden="true">△ </span>{t('mcpServers.cell.noneOn', { agents: agentsOn.join(' · ') })}</span>
              : <span className="text-fg-subtle">{t('mcpServers.cell.none')}</span>}
          </div>
        </div>
        <span className="flex shrink-0 items-center gap-1">
          <button type="button" className={agentsOn && agentsOn.length > 0 ? BTN_PRI : BTN} data-testid={`mcp-cell-primary-${row.name}`} onClick={onDefine}>{t('mcpServers.cell.addHere')}</button>
          <MenuButton items={tailItems} label={t('mcpServers.cell.menu', { name: row.name })} testid={`mcp-cell-menu-${row.name}`} />
        </span>
      </div>
    );
  }

  const remote = entry.transport !== 'stdio';
  const st = waiting ? { state: 'pending' as const } : entry.auth;
  const presetId = presetForName(entry.name)?.definition.oauth?.clientId;
  const ownApp = entry.oauthClientId && entry.oauthClientId !== presetId;
  /** 이 기기로는 로그인이 필요해 보이지만 서버 로그인으로 쓰는 중일 수 있다. */
  const unsure = loginUnknown && !waiting && needsSignIn(entry);
  const authText = (() => {
    if (!remote || !st) return null;
    if (unsure) return { tone: 'text-fg-muted', dot: 'unknown' as const, text: t('agents.mcp.stateUnknown') };
    // 받은 때를 같이 적는다(designer #1453 n3). 옛 오퍼레이터는 `at` 을 안 실어 낱말만 보인다.
    if (st.state === 'ok') {
      return { tone: 'text-fg-muted', dot: 'ok' as const, text: typeof st.at === 'number'
        ? t('mcpServers.cell.okAt', { time: stampLabel(new Date(st.at).toISOString(), locale) })
        : t('agents.mcp.auth.ok') };
    }
    if (st.state === 'pending') return { tone: 'text-fg-subtle', dot: 'wait' as const, text: t('agents.mcp.auth.pending') };
    if (st.state === 'rejected') {
      const agent = st.agentId ? names[st.agentId] : undefined;
      const time = stampLabel(new Date(st.at).toISOString(), locale);
      return {
        tone: 'text-danger', dot: 'bad' as const,
        text: agent ? t('mcpServers.cell.rejected', { time, agent: agent.displayName || agent.handle }) : t('mcpServers.cell.rejectedNoAgent', { time }),
      };
    }
    if (st.state === 'expired') return { tone: 'text-danger', dot: 'bad' as const, text: t('mcpServers.cell.expired') };
    if (st.state === 'error') return { tone: 'text-danger', dot: 'bad' as const, text: t('agents.mcp.auth.error', { reason: st.reason }) };
    return localNeedsLogin(entry) ? { tone: 'text-warning', dot: 'need' as const, text: t('mcpServers.cell.needed') } : null;
  })();

  const signInNeeded = needsSignIn(entry) && !waiting && !unsure;
  /** 못 읽는 동안의 까닭은 바로 위 서버 로그인 줄이 말한다 — 첫 답을 기다리는 동안만 여기에 적는다. */
  const showLockNote = signInNeeded && lockSlow && lockChecking;
  const canEditHere = editable(entry);
  const items: MenuItem[] = [];
  if (remote && st && st.state !== 'pending' && !signInNeeded && !unsure) items.push({ label: st.state === 'none' ? t('agents.mcp.auth.start') : t('agents.mcp.auth.again'), onSelect: signIn, disabled: locked, detail: loginLock ?? undefined });
  if (remote && st?.state === 'ok') items.push({ label: t('mcpServers.cell.signOut'), onSelect: signOut });
  if (canEditHere && signInNeeded) items.push({ label: t('mcpServers.cell.edit'), onSelect: () => onEdit(entry) });
  if (entry.source === 'operator') items.push({ label: t('mcpServers.cell.removeHere'), onSelect: () => onRemove(entry), separatorBefore: items.length > 0 });

  return (
    <div ref={cellRef} tabIndex={-1} className="flex items-start gap-3" data-testid={`mcp-server-local-${row.name}`}>
      <div className="min-w-0 flex-1 text-meta">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="min-w-16 text-fg-muted">{defLabel}</span>
          {remote
            ? <span className="min-w-0 break-all text-fg">{entry.target.replace(/^https?:\/\//, '')}</span>
            : <span className="block min-w-0 max-w-full truncate font-mono text-fg" title={formatMcpCommand(entry.target, entry.args)} data-testid={`mcp-cell-command-${row.name}`}>{formatMcpCommand(entry.target, entry.args)}</span>}
          {!remote && <span className="rounded-row border border-border px-1.5 text-fg-muted" data-testid={`mcp-cell-stdio-${row.name}`}>stdio</span>}
          {!remote && entry.envKeys.length > 0 && (
            <span className="rounded-row border border-border px-1.5 font-mono text-fg-muted" data-testid={`mcp-cell-env-${row.name}`}>{entry.envKeys.join(' · ')}</span>
          )}
          {ownApp && <span className="rounded-row bg-accent-surface px-1.5 text-accent-text" data-testid={`mcp-cell-own-app-${row.name}`}>
            {t('mcpServers.cell.ownApp', { tail: clientIdTail(entry.oauthClientId!) })}</span>}
          {entry.source === 'claude' && <span className="rounded-row border border-border px-1.5 text-fg-muted">{t('mcpServers.cell.claudeJson')}</span>}
          {entry.source === 'operator' && entry.headerKeys.length > 0 && <span className="rounded-row border border-border px-1.5 text-fg-muted">{t('mcpServers.cell.headers')}</span>}
        </div>
        {entry.oauth && unknownPeers.length > 0 && (
          <div className="mt-1 break-keep text-fg-subtle" data-testid={`mcp-cell-slot-note-${row.name}`}>
            {t('mcpServers.slots.unknownNote', { hosts: unknownPeers.map((p) => p.label).join(' · '), name: row.name })}
          </div>
        )}
        {authText && (
          <div className="mt-1 flex flex-wrap items-center gap-1.5" data-testid={`agent-mcp-auth-${row.name}`}
            title={unsure ? t('mcpLogin.unknownNote') : st?.state === 'rejected' ? t('agents.mcp.auth.rejectedNote') : t('agents.mcp.auth.note')}>
            <span className="min-w-16 text-fg-muted">{t('mcpServers.cell.auth')}</span>
            <span className={`inline-flex min-w-0 items-baseline gap-1.5 ${authText.tone}`}>
              <span aria-hidden className="font-semibold">{AUTH_SHAPE[authText.dot]}</span>
              <span className="min-w-0">{authText.text}</span>
            </span>
          </div>
        )}
        {showLockNote && <p id={lockNoteId} className="mt-1 break-keep text-fg-muted" data-testid={`mcp-cell-lock-${row.name}`}>{loginLock}</p>}
        {authError && (
          <p role="alert" className="mt-1 break-keep text-danger [overflow-wrap:anywhere]" data-testid={`mcp-cell-auth-error-${row.name}`}>
            <span aria-hidden="true" className="font-semibold">✕ </span><span>{authError}</span>
          </p>
        )}
      </div>
      <span className="flex shrink-0 items-center gap-1" onFocus={() => { buttonsFocused.current = true; }} onBlur={() => { buttonsFocused.current = false; }}>
        {signInNeeded
          ? <button type="button" className={locked ? BTN_LOCKED : BTN_PRI} data-testid={`agent-mcp-auth-start-${row.name}`}
              // `disabled` 는 초점을 빼앗는다 — 누름은 `signIn` 이 막는다.
              aria-disabled={locked || undefined} aria-describedby={showLockNote ? lockNoteId : undefined} title={loginLock ?? undefined} onClick={signIn}>
              {st?.state === 'none' ? t('agents.mcp.auth.start') : t('agents.mcp.auth.again')}</button>
          : canEditHere && <button type="button" className={BTN} data-testid={`mcp-cell-primary-${row.name}`} onClick={() => onEdit(entry)}>{t('mcpServers.cell.edit')}</button>}
        <MenuButton items={withTail(items, tailItems)} label={t('mcpServers.cell.menu', { name: row.name })} testid={`mcp-cell-menu-${row.name}`} />
      </span>
      {askClash && !locked && clashing.length > 0 && (
        <ConfirmDialog
          title={t('mcpServers.slots.title', { name: row.name, host: clashing[0]!.label })}
          detail={(
            <span className="flex flex-col gap-2" data-testid={`mcp-slot-clash-${row.name}`}>
              <span>{t('mcpServers.slots.why', { tail: clientId ? clientIdTail(clientId) : '' })}</span>
              {clashing.map((p) => (
                <span key={p.label} className="rounded-row border border-warning-border bg-warning-surface px-2 py-1 text-warning">
                  {t('mcpServers.slots.peer', {
                    host: p.label,
                    state: p.state.kind === 'defined' && p.state.entry.auth === 'expired' ? t('mcpServers.cell.expired') : t('agents.mcp.auth.ok'),
                    agents: p.agents && p.agents.length > 0 ? p.agents.join(' · ') : '—',
                  })}
                </span>
              ))}
              <span className="text-fg-subtle">{t('mcpServers.slots.hintOtherApp')}</span>
              <span className="text-fg-subtle">{t('mcpServers.slots.hintSignOut', { host: clashing[0]!.label })}</span>
              {editable(entry) && (
                <button type="button" className="self-start text-accent-text hover:underline" data-testid={`mcp-slot-edit-${row.name}`}
                  onClick={() => { setAskClash(false); onEdit(entry); }}>{t('mcpServers.slots.otherClientId')}</button>
              )}
            </span>
          )}
          confirmLabel={t('mcpServers.slots.anyway')}
          cancelLabel={t('mcpServers.cancel')}
          detailKind="note"
          onConfirm={() => { setAskClash(false); rawSignIn(); }}
          onCancel={() => setAskClash(false)}
        />
      )}
    </div>
  );
}

function SilentDevices({ testId, devices, agentsOn }: { testId: string; devices: OperatorView[]; agentsOn: (op: OperatorView) => number }) {
  const t = useT();
  const names = devices.map((op) => {
    const n = agentsOn(op);
    const notes = [...(op.online ? [] : [t('mcpServers.remote.offline')]), ...(n > 0 ? [t('mcpServers.remote.silentAgents', { count: n })] : [])];
    return notes.length > 0 ? `${operatorDisplayName(op)} (${notes.join(', ')})` : operatorDisplayName(op);
  });
  return <p className="text-meta text-fg-subtle" data-testid={testId}>{t('mcpServers.remote.silent', { devices: names.join(' · ') })}</p>;
}

/**
 * 원격 operator 칸 — 박동 상태만 보인다(시안 v2 §2, D10). 버튼은 없고 「보기만」 칩. 정의가 없는데 그 operator 에서
 * 켠 에이전트가 있으면 빨강(그 에이전트는 배정이 거절돼 멈춰 있다).
 */
function RemoteCell({ row, state, agentsOn, loginUnknown }: { row: McpServerRow; state: RemoteMcpState; agentsOn: string[] | null; loginUnknown: boolean }) {
  const t = useT();
  const locale = useLocale();
  const testid = `mcp-remote-state-${row.name}`;
  const line = (() => {
    if (state.kind === 'offline') {
      return <span className="text-fg-subtle" data-testid={testid}>{state.lastSeenAt
        ? t('mcpServers.remote.offlineAt', { time: stampLabel(state.lastSeenAt, locale) }) : t('mcpServers.remote.offline')}</span>;
    }
    if (state.kind === 'unknown') return <span className="text-fg-muted" data-testid={testid}>{t('mcpServers.remote.unknown')}</span>;
    if (state.kind === 'missing') {
      return agentsOn && agentsOn.length > 0
        ? <span className="text-warning" data-testid={testid}><span aria-hidden="true">△ </span>{t('mcpServers.remote.missingOn', { agents: agentsOn.join(' · ') })}</span>
        : <span className="text-fg-subtle" data-testid={testid}>{t('mcpServers.cell.none')}</span>;
    }
    return null;
  })();
  const entry = state.kind === 'defined' ? state.entry : null;
  const auth = (() => {
    if (!entry || entry.transport === 'stdio' || !entry.auth) return null;
    if (loginUnknown && remoteNeedsSignIn(entry)) return { tone: 'text-fg-muted', dot: 'unknown' as const, text: t('agents.mcp.stateUnknown'), note: t('mcpLogin.unknownNote') };
    const time = entry.authAt ? stampLabel(entry.authAt, locale) : null;
    switch (entry.auth) {
      case 'ok': return { tone: 'text-fg-muted', dot: 'ok' as const, text: time ? t('mcpServers.cell.okAt', { time }) : t('agents.mcp.auth.ok') };
      case 'rejected': return { tone: 'text-danger', dot: 'bad' as const, text: time ? t('mcpServers.cell.rejectedNoAgent', { time }) : t('agents.mcp.authWord.rejected') };
      case 'expired': return { tone: 'text-danger', dot: 'bad' as const, text: t('mcpServers.cell.expired') };
      case 'error': return { tone: 'text-danger', dot: 'bad' as const, text: t('agents.mcp.authWord.error') };
      case 'pending': return { tone: 'text-fg-subtle', dot: 'wait' as const, text: t('agents.mcp.auth.pending') };
      default: return remoteNeedsLogin(entry) ? { tone: 'text-warning', dot: 'need' as const, text: t('mcpServers.cell.needed') } : null;
    }
  })();
  return (
    <div className="flex items-start gap-3">
      <div className="min-w-0 flex-1 text-meta">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="min-w-16 text-fg-muted">{t(entry?.transport === 'stdio' ? 'mcpServers.cell.command' : 'mcpServers.cell.def')}</span>
          {line ?? (
            <span className="text-fg-muted" data-testid={testid}>
              {entry!.source === 'claude' ? t('mcpServers.remote.definedClaude') : t('mcpServers.remote.defined')}
            </span>
          )}
        </div>
        {auth && (
          <div className="mt-1 flex flex-wrap items-center gap-1.5" data-testid={`mcp-remote-auth-${row.name}`} title={'note' in auth ? auth.note : undefined}>
            <span className="min-w-16 text-fg-muted">{t('mcpServers.cell.auth')}</span>
            <span className={`inline-flex min-w-0 items-baseline gap-1.5 ${auth.tone}`}>
              <span aria-hidden className="font-semibold">{AUTH_SHAPE[auth.dot]}</span>
              <span className="min-w-0">{auth.text}</span>
            </span>
          </div>
        )}
      </div>
      <span className="shrink-0 px-1.5 text-meta text-fg-subtle" title={t('mcpServers.remote.viewOnlyNote')}>
        {t('mcpServers.remote.viewOnly')}
      </span>
    </div>
  );
}

/** 손볼 까닭과 모양 — 모양은 펼친 칸과 같다: 아직 안 한 것은 `need`, 잘못된 것은 `bad`. */
interface Trouble { why: string; dot: 'need' | 'bad' }

/** 접어 두어도 보여야 하는 까닭 — 로그인이 필요하거나 오류이거나, 켠 에이전트가 있는데 설정이 없다. 없으면 `null`. */
function remoteTrouble(state: RemoteMcpState, agentsOn: string[] | null, loginUnknown: boolean, t: Translate): Trouble | null {
  if (state.kind === 'missing') return agentsOn?.length ? { why: t('mcpServers.others.missing'), dot: 'need' } : null;
  if (state.kind !== 'defined' || state.entry.transport === 'stdio' || loginUnknown) return null;
  switch (state.entry.auth) {
    case 'rejected': return { why: t('agents.mcp.authWord.rejected'), dot: 'bad' };
    case 'expired': return { why: t('mcpServers.cell.expired'), dot: 'bad' };
    case 'error': return { why: t('agents.mcp.authWord.error'), dot: 'bad' };
    case 'none': return remoteNeedsLogin(state.entry) ? { why: t('mcpServers.cell.needed'), dot: 'need' } : null;
    default: return null;
  }
}

/** 이 기기가 아닌 기기들 — 접어 두고, 손볼 기기는 접힌 줄에 이름과 까닭을 적는다. */
function OtherDevices({ name, count, troubles, forceOpen, children }: {
  name: string; count: number; troubles: (Trouble & { key: string; label: string })[]; forceOpen: boolean; children: ReactNode;
}) {
  const t = useT();
  const [open, setOpen] = useState(forceOpen);
  useEffect(() => { if (forceOpen) setOpen(true); }, [forceOpen]);
  return (
    <div className="flex flex-col gap-2">
      <button type="button" aria-expanded={open} data-testid={`mcp-others-${name}`} onClick={() => setOpen((v) => !v)}
        className="flex w-full min-w-0 items-baseline gap-1.5 rounded-row px-1 py-0.5 text-left text-meta text-fg-muted hover:bg-surface-hover">
        <span aria-hidden="true" className="shrink-0">{open ? '⌄' : '›'}</span>
        <span className="flex min-w-0 flex-wrap gap-x-2 break-keep [overflow-wrap:anywhere]">
          <span>{t('mcpServers.others', { n: count })}</span>
          {troubles.map((x) => (
            <span key={x.key} data-testid={`mcp-others-trouble-${name}`} className={`font-semibold ${x.dot === 'bad' ? 'text-danger' : 'text-warning'}`}>
              <span aria-hidden="true">{AUTH_SHAPE[x.dot]} </span>{x.label}: {x.why}
            </span>
          ))}
        </span>
      </button>
      {open && children}
    </div>
  );
}

type DeviceLogin = 'ok' | 'relogin' | 'none' | 'unknown';

/** 기기마다 로그인하는 도구의 상태 하나. `here` 는 문장 안에서 이 기기를 부르는 이름이다. 손볼 기기가 있으면 그것이 먼저다. 로그인이 없는 도구(명령·정의 없음)면 `null`. */
export function deviceLoginSummary(cells: McpOperatorCell[], name: string, here: string): { state: DeviceLogin; ok: string[]; relogin: string[] } | null {
  const seen = cells.flatMap((c): { label: string; state: DeviceLogin }[] => {
    const label = c.local ? here : c.label;
    if (c.local) {
      const auth = c.entry?.auth?.state;
      if (!c.entry || c.entry.transport === 'stdio' || !auth) return [];
      if (auth === 'ok') return [{ label, state: 'ok' }];
      if (auth === 'rejected' || auth === 'expired' || auth === 'error') return [{ label, state: 'relogin' }];
      return localNeedsLogin(c.entry) || auth === 'pending' ? [{ label, state: 'none' }] : [];
    }
    const st = remoteMcpState(c.op!, name);
    if (st.kind !== 'defined') return st.kind === 'missing' ? [] : [{ label, state: 'unknown' }];
    const { transport, auth } = st.entry;
    if (transport === 'stdio' || !auth) return [];
    if (auth === 'ok') return [{ label, state: 'ok' }];
    if (auth === 'rejected' || auth === 'expired' || auth === 'error') return [{ label, state: 'relogin' }];
    return remoteNeedsLogin(st.entry) || auth === 'pending' ? [{ label, state: 'none' }] : [];
  });
  // 상태를 모르는 기기만 있으면 로그인이 있는 도구인지도 모른다.
  if (!seen.some((s) => s.state !== 'unknown')) return null;
  const state = (['relogin', 'ok', 'none'] as const).find((k) => seen.some((s) => s.state === k)) ?? 'unknown';
  const at = (k: DeviceLogin) => seen.filter((s) => s.state === k).map((s) => s.label);
  return { state, ok: at('ok'), relogin: at('relogin') };
}

function DeviceLoginState({ summary: { state, ok, relogin } }: { summary: NonNullable<ReturnType<typeof deviceLoginSummary>> }) {
  const t = useT();
  // 로그인된 기기가 남아 있으면 어느 기기 이야기인지 말한다 — 아니면 괜찮은 이 기기까지 풀린 것으로 읽힌다.
  const word = state !== 'relogin' || ok.length === 0 ? t(`mcpLogin.state.${state}`)
    : relogin.length === 1 ? t('mcpLogin.state.reloginOn', { device: relogin[0]! }) : t('mcpLogin.state.reloginOnMany', { n: relogin.length });
  return state === 'ok' ? <Mark kind="ok">{word}</Mark> : state === 'relogin' ? <Mark kind="off">{word}</Mark>
    : <span className="text-meta font-medium text-fg-muted"><span aria-hidden="true">{state === 'none' ? '◌' : '?'} </span>{word}</span>;
}

export function McpServersSection() {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const canEdit = hasCapability(me, 'agent.privileged');
  const [rows, setRows] = useState<McpServerRow[] | 'error' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [dialog, setDialog] = useState<McpDialogMode | null>(null);

  /** 이 머신의 정의. `null` = 모른다(Tauri 표면 없음·읽기 실패) — 그때는 칸을 그리지 않는다. */
  const [local, setLocal] = useState<OperatorMcpEntry[] | null>(null);
  const reloadLocal = useCallback(() => {
    if (!hasOperatorLocalSurface()) return;
    void listLocalMcpServers().then((r) => setLocal(r.servers)).catch(() => setLocal(null));
  }, []);
  const reload = useCallback(() => {
    void getController().mcpServers().then(setRows).catch(() => setRows('error'));
    reloadLocal();
  }, [reloadLocal]);
  useEffect(() => { reload(); }, [reload]);

  /**
   * 이 맥 operator 에 배정된 에이전트 — 칸의 「에이전트 n」, [이 맥에 추가] 의 색, 지우기 확인창의 「영향받는 에이전트」
   * 재료다. 이 맥 operator 를 모르거나 목록을 못 읽으면 `null`(그 표시만 빠진다).
   */
  const localOperatorId = useLocalOperatorId();
  const [agents, setAgents] = useState<AgentView[] | null>(null);
  const [agentsTick, setAgentsTick] = useState(0);
  useEffect(() => {
    let live = true;
    void Promise.resolve().then(() => getController().listAgents())
      .then((rows) => { if (live) setAgents(rows); }).catch(() => { if (live) setAgents(null); });
    return () => { live = false; };
  }, [agentsTick]);
  const onAt = (operatorId: string, name: string): string[] | null => {
    if (!agents) return null;
    return agents
      .filter((a) => agentDeviceIds(a).includes(operatorId) && (a.mcpServers ?? []).includes(name))
      .map((a) => a.displayName || a.handle);
  };
  const onHere = (name: string): string[] | null => (typeof localOperatorId === 'string' ? onAt(localOperatorId, name) : null);

  /** 내가 주인인 원격 operator(시안 D8). 이 기기 operator 를 아직 모르면 가를 수 없어 그리지 않는다. */
  const owned = useOwnedOperators();
  const baseUrl = useActiveBaseUrl();
  const remotes: OperatorView[] = owned && localOperatorId !== 'unknown' ? owned.filter((o) => o.id !== localOperatorId) : [];
  /** 서버가 맡는 로그인(slack·jira) — 이 서버가 하지 않으면 `view` 가 없고 화면은 기기 칸 그대로다. */
  const logins = useMcpLogins();
  // 이 기기의 옛 로그인은 화면이 열린 뒤에 지워진다(늦으면 그만둔 뒤에). 지웠다는 기록이나 쓰는 도구가 바뀌면 칸을 다시 읽는다.
  const loginKey = logins.view ? JSON.stringify([logins.view.uses, logins.view.cleared.map((c) => [c.provider, c.operatorId, c.at])]) : null;
  const seenKey = useRef<string | null>(null);
  useEffect(() => {
    if (seenKey.current !== null && loginKey !== null && seenKey.current !== loginKey) reloadLocal();
    seenKey.current = loginKey;
  }, [loginKey, reloadLocal]);
  /** 내가 책임자인 것만 — 서버 로그인 토큰은 그 에이전트에만 간다. */
  const mineOn = (name: string) =>
    agents ? agents.filter((a) => a.ownerAccountId === me?.id && (a.mcpServers ?? []).includes(name)).map((a) => ({ id: a.id, name: a.displayName || a.handle })) : null;
  /** 처음 연결한 뒤 켬·끔을 고를 내 에이전트. 바꿀 권한이 없으면 고르게 하지 않는다. */
  const myAgents = canEdit && agents ? agents.filter((a) => a.ownerAccountId === me?.id) : [];
  /** 이름을 켠 에이전트 전부(어느 operator 든) — 커뮤니티 삭제는 모든 operator 에서 이름이 빠진다. */
  const onAnywhere = (name: string): string[] | null =>
    agents ? agents.filter((a) => (a.mcpServers ?? []).includes(name)).map((a) => a.displayName || a.handle) : null;

  /**
   * 에이전트 화면의 「연동에서 … →」 로 왔으면 그 줄로 스크롤하고 잠깐(2초) 강조한다(`mcpFocus`). 목록이 그려진 뒤 한 번.
   */
  const [flash, setFlash] = useState<string | null>(null);
  const [flashOp, setFlashOp] = useState<string | null>(null);
  const focusTaken = useRef(false);
  useEffect(() => {
    if (focusTaken.current || !Array.isArray(rows)) return;
    focusTaken.current = true;
    const focus = takeMcpFocus();
    if (!focus) return;
    const { name, operatorId } = focus;
    setFlash(name);
    setFlashOp(operatorId ?? null);
    // 이름은 레지스트리 문법([a-z0-9-])이라 선택자에 그대로 넣어도 된다 — 그래도 문법을 벗어나면 찾지 않는다.
    // 원격 칸으로 가는 링크면(designer #1455 n3) 그 칸을, 칸이 아직 없으면 줄을 보인다.
    if (/^[a-z0-9-]{1,32}$/.test(name)) {
      const cell = operatorId && /^[A-Za-z0-9-]{1,64}$/.test(operatorId)
        ? document.querySelector(`[data-testid="mcp-cell-${name}-${operatorId}"]`) : null;
      (cell ?? document.querySelector(`[data-testid="mcp-server-${name}"]`))?.scrollIntoView?.({ block: 'center' });
    }
    const timer = setTimeout(() => { setFlash(null); setFlashOp(null); }, 2000);
    return () => clearTimeout(timer);
  }, [rows]);

  /** 「커뮤니티에서 삭제」 — 한 번 묻고(UX ④c), 이 맥의 정의·토큰도 함께 지울지 고른다(기본 끔). */
  const [confirming, setConfirming] = useState<McpServerRow | null>(null);
  // 기본은 끈다 — 이 맥의 정의는 이 맥의 **모든 커뮤니티**가 같이 쓴다. 한 커뮤니티에서 이름을 지운다고
  // 다른 커뮤니티 에이전트가 쓰던 정의·토큰까지 지우면 그쪽이 이 MCP 없이 돌게 된다(security #1453 n3).
  const [alsoLocal, setAlsoLocal] = useState(false);
  const [removing, setRemoving] = useState(false);
  const localEntry = (name: string) => local?.find((d) => d.name === name);
  const remove = async (row: McpServerRow) => {
    setError(null);
    setRemoving(true);
    try {
      await getController().deleteMcpServer(row.name);
      if (alsoLocal && localEntry(row.name)?.source === 'operator') await removeLocalMcpServer(row.name);
      setConfirming(null);
      reload();
    } catch (e) { setError(t('mcpServers.deleteFailed', { reason: errorText(e, t) })); }
    finally { setRemoving(false); }
  };

  /** 「이 맥에서 지우기」 — 정의와 토큰(오퍼레이터의 `remove` 가 토큰도 버린다). 커뮤니티 이름은 그대로. */
  const [removingLocal, setRemovingLocal] = useState<OperatorMcpEntry | null>(null);
  const [localBusy, setLocalBusy] = useState(false);
  const removeLocal = async (entry: OperatorMcpEntry) => {
    setError(null);
    setLocalBusy(true);
    try { await removeLocalMcpServer(entry.name); setRemovingLocal(null); reloadLocal(); }
    catch (e) { setError(t('mcpServers.removeHereFailed', { reason: errorText(e, t) })); }
    finally { setLocalBusy(false); }
  };

  const registry = Array.isArray(rows) ? rows : [];
  /** 앱에서만 로그인을 받을 수 있다. */
  const loginView = hasOperatorLocalSurface() ? logins.view : null;
  /** 서버 로그인을 쓰기로 한 도구. 아직 안 쓰는 slack·jira 는 기기 칸을 그대로 두고 「연결」 줄을 더한다. */
  const byServer = (name: string) => isServerLoginTool(name) && loginView?.uses.includes(name) === true;
  /** 기기 칸을 세우는 도구. */
  const onDevices = registry.filter((row) => !byServer(row.name));
  const cellsOf = (row: McpServerRow): McpOperatorCell[] => [
    ...(local ? [{ key: 'local', label: t('mcpServers.cell.thisMac'), local: true, entry: localEntry(row.name), agents: onHere(row.name) }] : []),
    ...remotes.map((op) => ({ key: op.id, label: operatorDisplayName(op), local: false, op, entry: undefined, agents: onAt(op.id, row.name) })),
  ];
  /** D11 재료 — 토큰 칸 상한이 있는 프리셋일 때만 내 다른 operator 들의 상태. */
  const slotPeersOf = (row: McpServerRow): SlotPeer[] => (presetForName(row.name)?.tokenSlots
    ? remotes.map((op) => ({ label: operatorDisplayName(op), state: remoteMcpState(op, row.name), agents: onAt(op.id, row.name) }))
    : []);
  /** 이 도구가 정의된 기기가 있나. 상태를 모르는 기기가 있으면 `null` — 없다고 하지 않는다. */
  const onSomeDevice = (cells: McpOperatorCell[], name: string): boolean | null => {
    const kinds = cells.map((c) => (c.local ? (c.entry ? 'defined' : 'missing') : remoteMcpState(c.op!, name).kind));
    if (kinds.includes('defined')) return true;
    return local !== null && owned !== null && kinds.every((k) => k === 'missing') ? false : null;
  };
  /** 원격 칸 안내는 원격 칸이 처음 나오는 줄에 한 번만(시안 D10). */
  const isSilent = (op: OperatorView, name: string) => ['unknown', 'offline'].includes(remoteMcpState(op, name).kind);
  /** 어느 도구의 상태도 모르는 기기 — 도구마다 되풀이하지 않고 목록 아래에 한 번만 적는다. */
  const allSilent = onDevices.length > 0 ? remotes.filter((op) => onDevices.every((row) => isSilent(op, row.name))) : [];
  const firstRemoteRow = onDevices.find((row) => remotes.some((op) => !isSilent(op, row.name)))?.name;
  /** 옮겨 오기 안내 — 기기에서 쓰고 있는 서버 로그인 도구가 하나라도 남았을 때만 선다. */
  const serverTools = loginView ? registry.map((r) => r.name).filter(isServerLoginTool) : [];
  const moved = serverTools.filter((n) => byServer(n) && loginView!.logins.some((l) => l.provider === n));
  const toMove = serverTools.filter((n) => !byServer(n) && onSomeDevice(registry.filter((r) => r.name === n).flatMap(cellsOf), n) === true);
  const canAdd = canEdit || (hasOperatorLocalSurface() && registry.length > 0);

  return (
    <>
      <section className="mb-8">
        <div className="mb-1 flex flex-wrap items-center justify-between gap-2">
          <h3 className="text-body font-semibold text-fg">{t('integrations.mcp')}{Array.isArray(rows) && <span className="font-normal text-fg-muted"> {registry.length}</span>}</h3>
          {canAdd && (
            <Button testId="mcp-server-add-open" onClick={() => { setError(null); setDialog({ kind: 'add' }); }}>{t('mcpServers.addOpen')}</Button>
          )}
        </div>
        <p className="mb-2 break-keep text-meta text-fg-muted" data-testid="mcp-servers-description">{registry.some((r) => byServer(r.name)) ? t(onDevices.length > 0 ? 'mcpLogin.descriptionMixed' : 'mcpLogin.description') : remotes.length > 0 ? t('mcpServers.descriptionOperators') : t('mcpServers.descriptionHere')}</p>
        {toMove.length > 0 && (
          <div className="mb-3 break-keep rounded-card border border-border bg-state-active-surface px-4 py-3" data-testid="mcp-login-move">
            <p className="font-semibold text-fg">{moved.length > 0 ? t('mcpLogin.move.some', { n: moved.length, all: moved.length + toMove.length }) : t('mcpLogin.move.none')}</p>
            <p className="text-meta text-fg-muted">{moved.length > 0 ? t('mcpLogin.move.someNote', { tools: toMove.join(' · ') }) : t('mcpLogin.move.noneNote')}</p>
          </div>
        )}
        <div className="divide-y divide-border rounded-card border border-border bg-surface-raised">
          {rows === null && <p className="px-4 py-3 text-meta text-fg-muted">{t('mcpServers.loading')}</p>}
          {rows === 'error' && <p role="alert" className="px-4 py-3 text-meta text-danger">{t('mcpServers.listFailed')}</p>}
          {Array.isArray(rows) && rows.length === 0 && <p className="px-4 py-3 text-meta text-fg-subtle">{t('mcpServers.none')}</p>}
          {registry.map((row) => {
            const tool = loginView && isServerLoginTool(row.name) ? row.name : null;
            const all = byServer(row.name) ? [] : cellsOf(row);
            /** 기기에서 로그인하는 도구 — 서버 로그인이 있는 서버에서만 그 차이를 말한다. */
            const summary = loginView && !isServerLoginTool(row.name) ? deviceLoginSummary(all, row.name, t('mcpLogin.onDevice.here')) : null;
            const users = summary ? onAnywhere(row.name) ?? [] : [];
            // 상태를 모르는 기기는 칸을 세우지 않는다. 링크로 찾아온 칸은 그대로 세운다.
            const hidden = all.filter((c) => c.op && !(flash === row.name && flashOp === c.key) && isSilent(c.op, row.name));
            const cells = all.filter((c) => !hidden.includes(c));
            const silent = hidden.filter((c) => !allSilent.includes(c.op!));
            // operator 칸으로 왔으면 칸만 칠한다 — 줄까지 칠하면 칸 강조가 줄 바탕에 묻힌다.
            const rowLit = flash === row.name && (!flashOp || byServer(row.name));
            const collapsed = !tool && cells.length === 1 && cells[0]!.local;
            const headItems: MenuItem[] = canEdit
              ? [{ label: t('mcpServers.removeCommunity'), tone: 'danger', onSelect: () => { setError(null); setAlsoLocal(false); setConfirming(row); } }]
              : [];
            return (
              <div key={row.name} className={`flex flex-col gap-2 px-4 py-3 transition-colors ${rowLit ? 'bg-accent-surface' : ''}`}
                data-testid={`mcp-server-${row.name}`} data-flash={rowLit ? 'true' : undefined}>
                {!tool && <div className="flex items-center justify-between gap-2">
                  <span className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-0.5">
                    <span className="font-medium text-fg">{row.name}</span>
                    {summary ? <DeviceLoginState summary={summary} /> : <Tag>{t(`mcpServers.kind.${row.credentialKind}`)}</Tag>}
                    {summary && <Tag>{t('mcpLogin.onDevice.tag')}</Tag>}
                  </span>
                  {!collapsed && <MenuButton items={headItems} label={t('mcpServers.removeAction', { name: row.name })} testid={`mcp-server-menu-${row.name}`} />}
                </div>}
                {summary && (
                  <div className="flex flex-col gap-1 break-keep text-meta" data-testid={`mcp-device-login-${row.name}`}>
                    <span className="text-fg-muted">{summary.ok.length > 0 ? t('mcpLogin.onDevice.where', { devices: summary.ok.join(' · '), tool: row.name }) : t('mcpLogin.onDevice.nowhere')}</span>
                    {users.length > 0 && (
                      <span className="flex flex-wrap items-center gap-1">
                        <span className="mr-1 text-fg-muted">{t('mcpLogin.agents', { count: users.length })}</span>
                        {users.map((name, i) => <Tag key={`${i}:${name}`} wrap>{name}</Tag>)}
                      </span>
                    )}
                  </div>
                )}
                {tool && loginView && <McpServerLogin tool={tool} logins={logins} view={loginView} devices={owned}
                  localOperatorId={localOperatorId === 'unknown' ? null : localOperatorId} agents={mineOn(tool)} headItems={headItems} onEnded={reloadLocal}
                  migrates={onSomeDevice(all, tool)}
                  personal={row.credentialKind === 'personal'} pickable={myAgents} onAgentsChanged={() => setAgentsTick((n) => n + 1)} />}
                {(() => {
                const drawCell = (cell: McpOperatorCell) => {
                  const body = !cell.local ? (
                    <RemoteCell row={row} state={remoteMcpState(cell.op!, row.name)} agentsOn={cell.agents} loginUnknown={signInUnknown(row.name, logins)} />
                  ) : (
                    <LocalCell row={row} entry={cell.entry} loginUnknown={signInUnknown(row.name, logins)}
                      loginLock={signInLocked(row.name, logins) ? t(logins.stale ? 'mcpLogin.unknownNote' : 'mcpLogin.checkingNote') : null} lockChecking={!logins.stale} collapsed={collapsed} agentsOn={cell.agents} slotPeers={slotPeersOf(row)} baseUrl={baseUrl}
                      tailItems={collapsed ? headItems : []}
                      onDefine={() => { setError(null); setDialog({ kind: 'define', row }); }}
                      onEdit={(entry) => { setError(null); setDialog({ kind: 'edit', row, entry }); }}
                      onRemove={(entry) => { setError(null); setRemovingLocal(entry); }}
                      onChanged={reloadLocal} />
                  );
                  const lit = flash === row.name && flashOp === cell.key;
                  // 접힌 모양도 자식 자리(이름 칸, 본문)를 같게 둔다 — 다른 기기가 오프라인이 되어 접혀도 도는 로그인 확인이 끊기지 않는다.
                  return collapsed ? <div key={cell.key}>{null}{body}</div> : (
                    <div key={cell.key} data-testid={`mcp-cell-${row.name}-${cell.key}`} data-flash={lit ? 'true' : undefined}
                      className={`grid grid-cols-1 gap-2 rounded-row border px-2.5 py-2 min-[900px]:grid-cols-[8.5rem_1fr] ${cell.local ? 'border-border' : 'border-dashed border-border'} ${lit ? 'bg-accent-surface' : cell.local ? 'bg-surface' : 'bg-transparent'}`}>
                      <span className="flex min-w-0 flex-col text-meta font-semibold text-fg">
                        <span className="flex min-w-0 items-center gap-1">
                          <span className="truncate" title={cell.label}>{cell.label}</span>
                          {!cell.local && <span className="shrink-0 rounded-row border border-border px-1 font-normal text-fg-subtle">{t('agents.mcp.where.remoteTag')}</span>}
                        </span>
                        {cell.agents && (
                          <span className="font-normal text-fg-subtle" title={cell.agents.join(', ')} data-testid={`mcp-cell-agents-${row.name}`}>
                            {t('mcpServers.cell.agentCount', { count: cell.agents.length })}
                          </span>
                        )}
                      </span>
                      {body}
                    </div>
                  );
                };
                const others = cells.filter((c) => !c.local);
                // 앞에 남길 「이 기기」 줄이 없으면(브라우저 등) 접지 않는다 — 접으면 볼 것이 없다.
                const fold = others.length > 0 && others.length < cells.length;
                const rest = (<>
                {others.map(drawCell)}
                {silent.length > 0 && <SilentDevices testId={`mcp-silent-${row.name}`} devices={silent.map((c) => c.op!)} agentsOn={(op) => onAt(op.id, row.name)?.length ?? 0} />}
                {row.name === firstRemoteRow && (
                  <p className="text-meta text-fg-subtle" data-testid="mcp-remote-hint">{t('mcpServers.remote.viewOnlyNote')}</p>
                )}
                </>);
                return (<>
                  {cells.filter((c) => c.local).map(drawCell)}
                  {fold
                    ? <OtherDevices name={row.name} count={others.length + silent.length} forceOpen={flash === row.name && others.some((c) => c.key === flashOp)}
                        troubles={others.flatMap((c) => { const trouble = remoteTrouble(remoteMcpState(c.op!, row.name), c.agents, signInUnknown(row.name, logins), t); return trouble ? [{ key: c.key, label: c.label, ...trouble }] : []; })}>{rest}</OtherDevices>
                    : rest}
                </>);
                })()}
              </div>
            );
          })}
          {allSilent.length > 0 && <div className="px-4 py-3"><SilentDevices testId="mcp-silent" devices={allSilent} agentsOn={(op) => agents?.filter((a) => agentDeviceIds(a).includes(op.id) && onDevices.some((r) => (a.mcpServers ?? []).includes(r.name))).length ?? 0} /></div>}
        </div>
      </section>

      {confirming && (
        <ConfirmDialog
          title={t('mcpServers.confirmTitle', { name: confirming.name })}
          detail={(
            <span className="flex flex-col gap-2">
              <span>{t('mcpServers.confirmDetailCommunity')}</span>
              {(() => {
                const hit = onAnywhere(confirming.name);
                return hit && hit.length > 0 && (
                  <span className="text-danger" data-testid="mcp-confirm-affected">{t('mcpServers.confirmAffected', { n: hit.length, agents: hit.join(' · ') })}</span>
                );
              })()}
              {localEntry(confirming.name)?.source === 'operator' && (
                <span className="flex flex-col gap-0.5">
                  <label className="flex items-center gap-1.5 text-fg">
                    <input type="checkbox" checked={alsoLocal} disabled={removing} data-testid="mcp-confirm-also-local"
                      onChange={(e) => setAlsoLocal(e.target.checked)} />
                    {t('mcpServers.confirmAlsoLocal')}
                  </label>
                  <span className="text-fg-subtle" data-testid="mcp-confirm-also-local-note">{t('mcpServers.confirmAlsoLocalNote')}</span>
                </span>
              )}
            </span>
          )}
          confirmLabel={t('mcpServers.removeCommunity')}
          cancelLabel={t('mcpServers.cancel')}
          detailKind="note"
          danger
          busy={removing}
          error={error}
          onConfirm={() => void remove(confirming)}
          onCancel={() => { setConfirming(null); setError(null); }}
        />
      )}
      {removingLocal && (
        <ConfirmDialog
          title={t('mcpServers.removeHereTitle', { name: removingLocal.name })}
          detail={(
            <span className="flex flex-col gap-2">
              <span data-testid="mcp-remove-here-detail">{removingLocal.transport === 'stdio' ? t('mcpServers.stdio.removeHereDetail') : t('mcpServers.removeHereDetail')}</span>
              {(() => {
                const hit = onHere(removingLocal.name);
                return hit && hit.length > 0 && (
                  <span className="text-warning" data-testid="mcp-remove-here-affected">{t('mcpServers.removeHereAffected', { n: hit.length, agents: hit.join(' · ') })}</span>
                );
              })()}
            </span>
          )}
          confirmLabel={t('mcpServers.cell.removeHere')}
          cancelLabel={t('mcpServers.cancel')}
          detailKind="note"
          busy={localBusy}
          error={error}
          onConfirm={() => void removeLocal(removingLocal)}
          onCancel={() => { setRemovingLocal(null); setError(null); }}
        />
      )}
      {dialog && (
        // 행마다 새로 연다 — 입력칸 상태가 앞 행에 남으면 제목과 내용이 다른 항목을 가리킨다.
        <McpServerDialog key={dialog.kind === 'add' ? 'add' : `${dialog.kind}:${dialog.row.name}`} mode={dialog} registry={registry} canEdit={canEdit}
          onDone={() => { setDialog(null); reload(); }} onCancel={() => setDialog(null)} />
      )}
      {error && !confirming && !removingLocal && (
        <div className="mb-4 rounded-row border border-danger-border bg-danger-surface p-3">
          <p role="alert" className="text-meta text-danger">{error}</p>
        </div>
      )}
    </>
  );
}

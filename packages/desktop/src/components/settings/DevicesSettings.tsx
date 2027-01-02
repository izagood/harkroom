import { useCallback, useEffect, useState, type ReactNode, useRef } from 'react';
import type { AgentView, OperatorCapabilities, OperatorView } from '@harkroom/shared';
import { normalizeOperatorLabel } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useAgo, useLocale, useT } from '../../i18n/useT';
import { dateTimeText } from '../../lib/localeText';
import { hasCapability } from '../../lib/capabilities';
import { hasOperatorLocalSurface, listLocalAgents, operatorCliPath, registerLocalOperator } from '../../lib/operatorLocal';
import { operatorRegisterCommand, shellQuote } from '../../lib/operatorRegisterCommand';
import { OPERATOR_LABEL_MAX, operatorDisplayName, operatorFullName } from '../../lib/operatorName';
import { errorText } from '../../lib/errorText';
import { harnessOpen, useExtraHarnesses } from '../../lib/extraHarnesses';
import { operatorDisk } from '../../lib/operatorDisk';
import { DEVICES_POLL_MS, operatorWait } from '../../lib/operatorWait';
import { sandboxMix } from '../../lib/sandboxMix';
import { formatBytes } from '../../lib/workspaceCleanupView';
import type { ExecCredentialRow } from '../../lib/api';
import { ConfirmDialog } from '../ConfirmDialog';
import { initialOf } from '../CommunitySwitcher';
import { Menu, type MenuItem } from '../Menu';
import { serviceName } from './serviceName';
import { Button, SettingsPage } from './primitives';
import { ChevronGlyph, ChoiceSeg, Mark, SettingBox, SettingRow, Tag } from './rows';
import { navKey, type DevicesTab, type SectionId } from './sections';
import { useMcpLogins } from './McpServerLogin';
import { RemovedDevices } from './RemovedDevices';
import { UploadSwitch } from './UploadSwitch';
import { expandUsageNotice, useAllUsage } from './useAllUsage';
import { DeviceWaitNote } from './DeviceWaitNote';
import { SandboxMixDetail, SandboxMixNote } from './SandboxMixNote';
import { ThisDeviceRows } from './ThisDeviceRows';
import { WorkspaceCleanupPanel, useCleanupWarnCount } from './WorkspaceCleanupSettings';

/**
 * 설정 › **실행 기기**(설정 10판). 오퍼레이터 목록 · 이 머신의 오퍼레이터 · 작업 폴더 정리, 세 화면을 한 장으로 합쳤다.
 *
 * 앱은 러너를 띄우지 않는다. 러너를 띄우는 것은 기기에 상주하는 오퍼레이터이고, 사람이 여기서 하는 일은 기기를
 * **등록**하고, 이름을 붙이고, 더 안 쓰는 것을 지우는 것이다. 에이전트를 어느 기기에서 돌릴지는 에이전트 상세가 정한다.
 */
export function DevicesSettings({ onOpenSection, onGoToThread, initialTab = 'devices' }: {
  /** 같은 설정 화면 안의 다른 줄로 간다. 없으면 그 단추를 그리지 않는다. */
  onOpenSection?: (id: SectionId) => void;
  onGoToThread?: (channelId: string, threadRootId: string) => void;
  initialTab?: DevicesTab;
} = {}) {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const [tab, setTab] = useState<DevicesTab>(initialTab);
  const [count, setCount] = useState<number | null>(null);
  const [adding, setAdding] = useState(false);
  // 처음 수는 한 번 읽고, 폴더 정리를 연 뒤로는 그 칸이 지금 그린 수를 알려 준다.
  const readWarn = useCleanupWarnCount();
  const [shownWarn, setShownWarn] = useState<number | null>(null);
  const warn = shownWarn ?? readWarn;
  const canRegister = hasCapability(me, 'operator.register');

  return (
    <SettingsPage
      section="operators"
      description={t('devices.description')}
      layout="page"
      action={tab === 'devices' && canRegister ? (
        <Button variant="solid" testId="device-add" onClick={() => setAdding((v) => !v)}>+ {t('devices.add')}</Button>
      ) : undefined}
    >
      <div className="mb-5">
        <ChoiceSeg<DevicesTab>
          label={t('settings.nav.operators')}
          value={tab}
          options={[
            { value: 'devices', label: count === null ? t('devices.tab.devices') : `${t('devices.tab.devices')} ${count}` },
            { value: 'cleanup', label: warn > 0 ? `${t('devices.tab.cleanup')} · ! ${t('devices.tab.stuck', { n: warn })}` : t('devices.tab.cleanup') },
          ]}
          onChange={setTab}
        />
      </div>
      {tab === 'devices'
        ? <DevicesPanel onOpenSection={onOpenSection} onCount={setCount} adding={adding && canRegister} onCloseAdd={() => setAdding(false)} canRegister={canRegister} />
        : <WorkspaceCleanupPanel onGoToThread={onGoToThread} onWarnCount={setShownWarn} />}
    </SettingsPage>
  );
}

/**
 * 이 컴퓨터가 **지금 등록돼 있는가**. 근거는 오퍼레이터 로컬 설정에서 지금 서버 주소에 해당하는 칸이다.
 * 기기는 거기 적힌 **id 로** 고른다 — 같은 이름의 기기가 둘일 수 있다. 모르면 모른다고 말한다.
 */
type LocalStatus =
  | { kind: 'checking' }
  | { kind: 'unknown'; reason: string | null }
  | { kind: 'none' }
  | { kind: 'registered'; operatorId: string | null };

/** 다시 등록했는데 서버가 앞 등록을 바꾸지 않았다 — 앞 등록이 지금 어떤가. 확인하지 못하면 남아 있다고도 지워졌다고도 하지 않는다. */
async function earlierRegistration(id: string | null): Promise<'gone' | 'kept' | 'unsure'> {
  if (!id) return 'unsure';
  try {
    const state = await getController().api.operatorState(id);
    if (state === 'revoked') return 'gone';
    if (state === 'active') return 'kept';
    // `null` 은 상태를 말하지 않는 옛 서버다 — 목록에는 살아 있는 등록만 있다.
    if (state === null && (await getController().operators()).some((o) => o.id === id)) return 'kept';
  } catch { /* 등록은 이미 됐다 — 확인만 못 했다 */ }
  return 'unsure';
}

function DevicesPanel({ onOpenSection, onCount, adding, onCloseAdd, canRegister }: {
  onOpenSection?: (id: SectionId) => void;
  onCount(n: number | null): void;
  adding: boolean;
  onCloseAdd(): void;
  canRegister: boolean;
}) {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const logins = useMcpLogins();
  // 앱 기동 때 오퍼레이터를 못 세웠거나 등록하지 못한 사유(`controller.ts::ensureOperatorAndRegister`).
  const startupIssue = useActiveStore((s) => s.operatorStartupIssue);
  const operatorsRevision = useActiveStore((s) => s.operatorsRevision);
  const localAvailable = hasOperatorLocalSurface();
  const all = useAllUsage();
  /**
   * 등록 전의 두 줄. 기능이 켜진 서버에서만 낸다 — 꺼진 서버에서 올린다고 말하면 거짓말이 된다. 켜졌는지 알려 주지 않는 옛 서버에서는
   * 안내를 확인하지 않은 사람에게만 낸다(안내가 필요하다는 답은 켜진 서버만 한다).
   */
  const uploadsAfterRegister = all.usage?.enabled === true || all.usage?.needsNotice === true;
  /** 모든 기기를 보는 사람인가 — 목록은 서버가 이미 걸렀고, 여기서는 제목과 안내만 가른다. */
  const seesAll = hasCapability(me, 'operator.manage');

  const [operators, setOperators] = useState<OperatorView[] | 'error' | null>(null);
  /** 붙어 있는 기기의 능력. 서버가 저장하지 않으므로 끊긴 것은 "모른다". */
  const [caps, setCaps] = useState<Record<string, OperatorCapabilities>>({});
  const [agents, setAgents] = useState<AgentView[] | null>(null);
  const [lines, setLines] = useState<ExecCredentialRow[] | null>(null);
  const [local, setLocal] = useState<LocalStatus>({ kind: 'checking' });

  /** `quiet` = 기기가 붙거나 끊겨 다시 읽는 것 — 못 읽으면 있던 목록을 둔다. 늦게 온 옛 답은 버린다. */
  const reloadSeq = useRef(0);
  const reload = useCallback((quiet = false) => {
    reloadSeq.current += 1;
    const seq = reloadSeq.current;
    void getController().operators().then((list) => {
      if (seq !== reloadSeq.current) return;
      setOperators(list);
      for (const op of list) {
        if (!op.online) continue;
        void getController().operatorCapabilities(op.id)
          .then((c) => setCaps((prev) => ({ ...prev, [op.id]: c })))
          // 읽는 사이에 끊겼을 수 있다 — 로그인 줄 하나가 비는 것이지 목록의 실패가 아니다.
          .catch(() => undefined);
      }
    }).catch(() => { if (seq === reloadSeq.current) setOperators((prev) => (quiet && Array.isArray(prev) ? prev : 'error')); });
  }, []);
  /**
   * 기기에 적는 에이전트 수는 **거기에 배정된 에이전트**다(`assignment.operatorId`). 기기의 로컬 설정에 등록된
   * 수(`capabilities.agentIds`)는 "돌릴 수 있는" 것이라 다르다. 못 읽으면 수를 적지 않는다.
   */
  const reloadAgents = useCallback(() => {
    void Promise.resolve().then(() => getController().listAgents()).then(setAgents).catch(() => setAgents(null));
  }, []);
  /** 기기에 묶인 연결 줄. 못 읽으면(옛 서버·실패) 그 칸만 빠진다. */
  const reloadLines = useCallback(() => {
    const api = getController().api;
    if (!api || typeof api.execCredentials !== 'function') { setLines(null); return; }
    void api.execCredentials().then(setLines).catch(() => setLines(null));
  }, []);
  const loadLocal = useCallback(async (): Promise<void> => {
    const baseUrl = getController().api?.baseUrl ?? null;
    if (!baseUrl) { setLocal({ kind: 'unknown', reason: null }); return; }
    try {
      const mine = (await listLocalAgents()).communities.find((c) => c.baseUrl === baseUrl);
      setLocal(mine?.registered ? { kind: 'registered', operatorId: mine.operatorId ?? null } : { kind: 'none' });
    } catch (e) {
      // 사유를 버리지 않는다 — 「알 수 없다」만으로는 사람이 할 일이 없다.
      setLocal({ kind: 'unknown', reason: errorText(e, t) });
    }
  }, [t]);
  useEffect(() => { reload(); reloadAgents(); reloadLines(); }, [reload, reloadAgents, reloadLines]);
  const seenRevision = useRef(operatorsRevision);
  useEffect(() => {
    if (seenRevision.current === operatorsRevision) return;
    seenRevision.current = operatorsRevision;
    reload(true);
  }, [operatorsRevision, reload]);
  // 새 일이 왜 기다리는지는 박동으로만 바뀌고 `operator.changed` 가 오지 않는다 — 보이는 동안 목록만 다시 읽는다.
  useEffect(() => {
    let reading = false;
    const poll = async () => {
      if (document.hidden || reading) return;
      reading = true;
      const seq = reloadSeq.current;
      try {
        const next = await getController().operators();
        // 그사이 다시 읽었거나 이름을 바꿨으면 이 답이 더 옛것이다.
        if (seq === reloadSeq.current) setOperators(next);
      } catch { /* 있던 목록을 둔다 — 다음 차례가 다시 읽는다 */ } finally { reading = false; }
    };
    const timer = setInterval(() => void poll(), DEVICES_POLL_MS);
    const onVisible = () => void poll();
    document.addEventListener('visibilitychange', onVisible);
    return () => { clearInterval(timer); document.removeEventListener('visibilitychange', onVisible); };
  }, []);
  useEffect(() => { if (localAvailable) void loadLocal(); }, [localAvailable, loadLocal]);

  const list = Array.isArray(operators) ? operators : null;
  const total = list?.length ?? null;
  useEffect(() => { onCount(total); }, [onCount, total]);

  // ── 이 기기 등록 ────────────────────────────────────────────────────────
  const [busy, setBusy] = useState(false);
  const [registerError, setRegisterError] = useState<string | null>(null);
  /**
   * 등록의 결과. `replaced` 면 서버가 앞 등록을 없애고 배정을 옮겼다. 아니면 앞 등록이 어떻게 됐는지 서버에 물어 가른다:
   * `gone` 이미 지워져 있었다(배정은 옮겨지지 않는다) · `kept` 접속 권한째 남아 있어 직접 지우라고 말한다 · `unsure` 모른다.
   */
  const [done, setDone] = useState<{ kind: 'new' | 'gone' | 'kept' | 'unsure'; name: string } | { kind: 'replaced'; moved: number } | null>(null);
  const [confirmingAgain, setConfirmingAgain] = useState(false);
  const isRegistered = local.kind === 'registered';
  // 오퍼레이터가 **아예 안 떴다** — 등록은 그 뒤의 일이다. 등록 대신 다시 시작을 권한다.
  const startFailed = startupIssue?.kind === 'start' && !isRegistered;

  const registerHere = async () => {
    const before = local;
    setRegisterError(null); setDone(null); setBusy(true);
    try {
      const minted = await getController().operatorRegisterCode();
      const baseUrl = getController().api?.baseUrl;
      if (!baseUrl) throw new Error(t('devices.noServer'));
      const out = await registerLocalOperator(baseUrl, minted.code);
      setDone(out.replaced ? { kind: 'replaced', moved: out.replaced.movedAssignments }
        : { kind: before.kind === 'registered' ? await earlierRegistration(before.operatorId) : 'new', name: out.name });
      void loadLocal(); reload(); reloadAgents();
    } catch (e) {
      setRegisterError(errorText(e, t));
    } finally {
      setBusy(false); setConfirmingAgain(false);
    }
  };
  const retryStart = async () => {
    setRegisterError(null); setBusy(true);
    try {
      await getController().ensureOperatorAndRegister();
      void loadLocal(); reload();
    } finally {
      setBusy(false);
    }
  };

  // ── 지우기 — 기기와 그 기기의 연결 줄. 둘 다 먼저 묻는다. ──────────────────
  const [removing, setRemoving] = useState<{ op: OperatorView } | { line: ExecCredentialRow } | null>(null);
  /** 방금 지운 내 기기 — 「지운 기기」에 서면 그리로 내린다. */
  const [justRemoved, setJustRemoved] = useState<string | null>(null);
  const clearJustRemoved = useCallback(() => setJustRemoved(null), []);
  const [removeBusy, setRemoveBusy] = useState(false);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const askRemove = (next: { op: OperatorView } | { line: ExecCredentialRow }) => { setRemoveError(null); setRemoving(next); };
  const remove = async () => {
    if (!removing) return;
    setRemoveError(null); setRemoveBusy(true);
    try {
      if ('op' in removing) { await getController().revokeOperator(removing.op.id); setJustRemoved(removing.op.id); reload(); reloadAgents(); logins.reload(); }
      else { await getController().api.deleteExecCredential(removing.line.id); reloadLines(); }
      setRemoving(null);
    } catch (e) {
      // 권한은 서버가 가른다 — 거절도 서버의 글을 그대로 보인다.
      setRemoveError(errorText(e, t, t('op' in removing ? 'devices.removeFailed' : 'devices.lines.removeFailed')));
    } finally {
      setRemoveBusy(false);
    }
  };

  /** 응답을 그대로 앉힌다. online 은 목록을 읽은 때의 값을 지킨다 — 다시 읽지 않아도 새 이름이 선다. */
  const renamed = (id: string, updated: OperatorView) => {
    reloadSeq.current += 1;
    setOperators((prev) => (Array.isArray(prev)
      ? prev.map((x) => (x.id === id ? { ...x, ...updated, label: updated.label ?? null, online: x.online } : x))
      : prev));
  };

  /** 이 기기에 토큰을 줬을 수 있는 서버 로그인 — 토큰은 주인의 기기에만 간다. */
  const loginTools = (op: OperatorView) => (op.ownerAccountId === me?.id ? (logins.view?.logins ?? []).map((l) => l.provider) : []);

  /** 상태를 못 읽어 어느 도구인지 모른다 — 지우기는 막지 않고 다시 로그인할 수 있다고만 말한다. */
  const loginsUnknown = (op: OperatorView) => op.ownerAccountId === me?.id && logins.stale && !logins.view;

  const hereId = local.kind === 'registered' ? local.operatorId : null;
  const here = list?.find((o) => o.id === hereId) ?? null;
  const others = list?.filter((o) => o.id !== here?.id) ?? [];
  // 어느 것이 이 기기인지 아직 모르면 목록을 세우지 않고, 끝내 모르면 「다른 기기」라고 부르지 않는다 — 자기 기기를
  // 남의 것으로 알고 지울 수 있다.
  const hereChecking = localAvailable && local.kind === 'checking';
  const hereUnknown = localAvailable && (local.kind === 'unknown' || (local.kind === 'registered' && local.operatorId === null));
  /** 목록 상자의 제목. 안내가 앞의 등록을 찾을 곳을 말할 때도 이 이름을 쓴다. */
  const listName = t(hereUnknown ? 'devices.registeredList' : seesAll ? 'devices.others' : 'devices.myOthers');
  /** 등록된 적 없는 것이 확실할 때만 묻지 않고 등록한다. 아니면 앞 등록이 바뀔 수 있어 먼저 묻는다. */
  const askOrRegister = () => { if (local.kind === 'none') void registerHere(); else setConfirmingAgain(true); };
  const registerFailed = !startFailed && (registerError !== null || (startupIssue?.kind === 'register' && !isRegistered));
  const assigned = (id: string) => agents?.filter((a) => !a.deleted && a.assignment?.operatorId === id) ?? null;

  const rowProps = (op: OperatorView) => ({
    op, caps: caps[op.id] ?? null, agents: assigned(op.id), seesAll,
    siblings: list ?? [], onRenamed: (u: OperatorView) => renamed(op.id, u), onOpenSection,
    lines: lines && deviceLines(lines, op.id),
    onRemoveLine: (line: ExecCredentialRow) => askRemove({ line }),
    upload: (() => {
      // 관리자가 보는 남의 기기에는 스위치가 없다.
      const device = op.ownerAccountId === me?.id ? all.usage?.devices.find((d) => d.id === op.id) : undefined;
      // 꺼진 서버의 기기는 스위치가 켜져 있어도 올리지 않는다 — 「켜짐」이라고 하지 않게 스위치를 세우지 않는다.
      return device && all.usage && all.usage.enabled !== false ? (
        <UploadSwitch device={device} needsNotice={all.usage.needsNotice} onChange={(on) => all.setUpload(op.id, on)}
          onShowNotice={onOpenSection && (() => { expandUsageNotice(me?.id); onOpenSection('claude-accounts'); })} />
      ) : null;
    })(),
  });
  const againItem: MenuItem = { label: t('devices.again.open'), detail: t('devices.again.detail'), onSelect: () => setConfirmingAgain(true) };

  return (
    <>
      {startFailed && startupIssue && (
        <ErrorBand testId="device-start-failed" title={t('devices.startFailed')} note={`${t('devices.startFailedNote')} ${startupIssue.reason}`}>
          <Button testId="device-retry-start" disabled={busy} onClick={() => void retryStart()}>{t(busy ? 'devices.restarting' : 'devices.restart')}</Button>
        </ErrorBand>
      )}
      {registerFailed && (
        <ErrorBand testId="device-register-failed" title={t('devices.registerFailed')} note={registerError ?? startupIssue?.reason ?? ''}>
          {canRegister && <Button testId="device-register-retry" disabled={busy || hereChecking} onClick={askOrRegister}>{t(busy ? 'devices.registering' : 'devices.retry')}</Button>}
        </ErrorBand>
      )}
      {(done?.kind === 'replaced' || done?.kind === 'new') && (
        <p role="status" data-testid="device-registered" className="mb-3.5 text-fg">
          <Mark kind="ok">{done.kind === 'replaced' ? t('devices.replaced', { count: done.moved }) : t('devices.registered', { name: done.name })}</Mark>
        </p>
      )}
      {done?.kind === 'kept' && <ErrorBand testId="device-kept" title={t('devices.kept')} note={t('devices.keptNote', { list: listName })} />}
      {(done?.kind === 'gone' || done?.kind === 'unsure') && (
        <div role="status" data-testid={`device-${done.kind}`} className="mb-3.5 break-keep text-fg">
          <Mark kind="ok">{t('devices.registered', { name: done.name })}</Mark>
          <p className="text-meta text-fg-muted">{done.kind === 'gone' ? t('devices.goneNote')
            // 모든 기기를 보는 사람의 목록에 없으면 물어볼 곳이 없다.
            : [t('devices.unsureNote', { list: listName }), seesAll ? null : t('devices.unsureAsk')].filter(Boolean).join(' ')}</p>
        </div>
      )}

      {adding && <AddDevicePanel onClose={onCloseAdd} uploads={uploadsAfterRegister} />}

      <SettingBox title={t('devices.here')}>
        <div data-testid="this-device" data-state={!localAvailable ? 'unavailable' : local.kind}>
          {!localAvailable ? <SettingRow label={t('devices.unavailable')} note={t('devices.unavailableNote')} />
            : here ? (
              <DeviceRow key={here.id} {...rowProps(here)} isHere extraItems={canRegister ? [againItem] : []} />
            ) : local.kind === 'registered' ? (
              // 등록 기록은 있는데 목록에 없다 — 이름을 지어내지 않는다. 목록을 못 읽은 것이면 빠졌다고 말하지도, 다시 등록을 권하지도 않는다.
              <SettingRow label={t('devices.registeredUnknown')} note={t(operators === null ? 'devices.loading' : operators === 'error' ? 'devices.registeredUnread' : hereId === null ? 'devices.registeredNoId' : 'devices.registeredUnknownNote')}>
                {canRegister && list && <Button testId="device-register-again" disabled={busy} onClick={() => setConfirmingAgain(true)}>{t('devices.again.open')}</Button>}
              </SettingRow>
            ) : local.kind === 'checking' ? <SettingRow label={t('devices.checking')} />
              : (
                <SettingRow
                  label={t(local.kind === 'none' ? 'devices.notRegistered' : 'devices.unknown')}
                  note={(() => {
                    const lead = [
                    local.kind === 'unknown' ? local.reason : null,
                    canRegister ? (startFailed || registerFailed || local.kind !== 'none' ? null : t('devices.notRegisteredNote')) : me?.role === 'guest' ? t('devices.guestNote') : t('devices.noCapNote'),
                  ].filter(Boolean).join(' · ') || undefined;
                    return canRegister && uploadsAfterRegister && local.kind === 'none'
                      ? <>{lead}<span data-testid="usage-before-here" className="mt-1 block">{t('usageUpload.registerHere')}</span></> : lead;
                  })()}
                >
                  {/* 시작·등록이 실패했으면 위 띠의 단추만 둔다 — 같은 일을 하는 단추가 둘이 되지 않게. */}
                  {canRegister && !startFailed && !registerFailed && (
                    <Button variant="solid" testId="device-register" disabled={busy} onClick={askOrRegister}>
                      {t(busy ? 'devices.registering' : 'devices.register')}
                    </Button>
                  )}
                </SettingRow>
              )}
        </div>
        <ThisDeviceRows />
      </SettingBox>

      {(operators === null || (list && hereChecking)) && <p className="text-fg-muted" data-testid="devices-loading">{t('devices.loading')}</p>}
      {operators === 'error' && (
        <ErrorBand testId="devices-failed" title={t('devices.listFailed')} note={t('devices.listFailedNote')}>
          <Button onClick={() => { setOperators(null); reload(); }}>{t('devices.retry')}</Button>
        </ErrorBand>
      )}
      {list && !hereChecking && (
        <SettingBox
          title={others.length > 0 ? `${listName} ${others.length}` : undefined}
          hint={`${t('devices.hint')} ${t(seesAll ? 'devices.hintAll' : 'devices.hintMine')}`}
        >
          {hereUnknown && others.length > 0 && <p data-testid="devices-maybe-here" className="px-3.5 py-3 text-fg">{t('devices.maybeHere')}</p>}
          {others.length === 0
            ? <p className="px-3.5 py-3 text-fg-muted" data-testid="devices-none">{t('devices.none')}</p>
            : others.map((op) => <DeviceRow key={op.id} {...rowProps(op)} onRemove={() => askRemove({ op })} />)}
        </SettingBox>
      )}

      <RemovedDevices view={logins.view} justRemoved={justRemoved} onShown={clearJustRemoved} onChanged={logins.reload} />

      {confirmingAgain && (
        <ConfirmDialog
          title={t(isRegistered ? 'devices.again.title' : 'devices.register.title')}
          detail={(() => {
            if (!isRegistered) return t('devices.register.body');
            // 앞의 등록이 살아 있는 것을 볼 때만 옮겨진다고 말한다 — 이미 지워졌으면 서버가 옮기지 않는다.
            if (!here) return t('devices.again.bodyUnseen');
            const n = assigned(here.id)?.length;
            return n === undefined ? t('devices.again.body') : t('devices.again.bodyCount', { count: n });
          })()}
          detailKind="note"
          confirmLabel={t(busy ? 'devices.registering' : isRegistered ? 'devices.again' : 'devices.register')}
          cancelLabel={t('devices.cancel')}
          busy={busy}
          onConfirm={() => void registerHere()}
          onCancel={() => setConfirmingAgain(false)}
        />
      )}
      {removing && (
        <ConfirmDialog
          title={'op' in removing ? t('devices.remove.title', { name: operatorFullName(removing.op) }) : t('devices.lines.confirmTitle', { name: deviceLineLabel(removing.line, t) })}
          detail={!('op' in removing) ? t('devices.lines.confirmBody') : (
            <span className="flex flex-col gap-2">
              <span>{t('devices.remove.body')}</span>
              {loginTools(removing.op).length > 0 && <span data-testid="device-remove-logins">{t('mcpLogin.deviceRemove', { tools: loginTools(removing.op).join(' · ') })}</span>}
              {loginsUnknown(removing.op) && <span data-testid="device-remove-logins">{t('mcpLogin.deviceRemoveUnknown')}</span>}
              {removing.op.ownerAccountId === me?.id && (logins.view || logins.stale) && <span data-testid="device-remove-own-logins">{t('mcpLogin.deviceRemoveOwn')}</span>}
            </span>
          )}
          detailKind="note"
          confirmLabel={t('devices.remove')}
          cancelLabel={t('devices.keep')}
          danger
          busy={removeBusy}
          error={removeError}
          onConfirm={() => void remove()}
          onCancel={() => { setRemoving(null); setRemoveError(null); }}
        />
      )}
    </>
  );
}

/** 잘못된 것 한 가지와, 그것을 고치는 단추. */
function ErrorBand({ title, note, testId, children }: { title: string; note: string; testId?: string; children?: ReactNode }) {
  return (
    <div role="alert" data-testid={testId} className="mb-3.5 flex flex-wrap items-center gap-3 rounded-card border border-accent bg-surface-raised px-3.5 py-3">
      <div className="min-w-0 flex-[1_1_260px] break-keep [overflow-wrap:anywhere]">
        <div className="font-medium text-fg"><span aria-hidden="true" className="mr-1.5 text-accent">✕</span>{title}</div>
        <div className="text-meta text-fg-muted">{note}</div>
      </div>
      {children}
    </div>
  );
}

/**
 * 다른 컴퓨터를 등록하는 칸. 코드는 서버가 메모리에만 5분 들고 있고 한 번 쓰면 사라진다 — 그래서 지금만 보인다고 적는다.
 * 명령도 글자로 보인다: 복사가 막힌 곳에서도 옮겨 적을 수 있어야 한다.
 */
function AddDevicePanel({ onClose, uploads }: { onClose(): void; /** 등록하면 사용량을 올리게 되는가. */ uploads: boolean }) {
  const t = useT();
  const [code, setCode] = useState<{ code: string; expiresAt: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 이 앱의 실행 파일 경로 — 등록 명령의 머리. 모르면 null(기본 설치 경로로 물러선다). */
  const [cliPath, setCliPath] = useState<string | null>(null);
  useEffect(() => {
    if (!hasOperatorLocalSurface()) return;
    let live = true;
    operatorCliPath().then((p) => { if (live) setCliPath(p); }).catch(() => {});
    return () => { live = false; };
  }, []);
  const issue = async () => {
    setError(null); setBusy(true);
    try { setCode(await getController().operatorRegisterCode()); }
    catch (e) { setError(errorText(e, t, t('devices.code.failed'))); }
    finally { setBusy(false); }
  };
  const command = code ? operatorRegisterCommand(cliPath, getController().api?.baseUrl ?? '<server>', code.code) : '';
  return (
    <SettingBox>
      <SettingRow
        testId="device-add-panel"
        label={t('devices.otherComputer')}
        note={uploads ? <>{t('devices.otherComputerNote')}<span data-testid="usage-before-other" className="mt-1 block">{t('usageUpload.registerOther')}</span></> : t('devices.otherComputerNote')}
        below={(code || error) ? (
          <div className="space-y-2">
            {error && <p role="alert" className="text-danger">{error}</p>}
            {code && (
              <>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="break-all rounded-row bg-surface-sunken px-2.5 py-1.5 font-mono text-fg" data-testid="device-code">{code.code}</code>
                  <CopyButton text={code.code} label={t('devices.code.copy')} />
                  <CopyButton text={command} label={t('devices.code.copyCommand')} />
                </div>
                <pre data-testid="operator-register-command" className="whitespace-pre-wrap break-all rounded-row bg-surface-sunken px-2.5 py-1.5 font-mono text-meta text-fg">{command}</pre>
                <p className="text-meta text-fg-muted"><Mark kind="attention">{t('devices.code.once')}</Mark> · {t('devices.code.next')}</p>
              </>
            )}
          </div>
        ) : undefined}
      >
        <Button disabled={busy} onClick={() => void issue()}>{t(busy ? 'devices.code.busy' : code ? 'devices.code.again' : 'devices.code.get')}</Button>
        <Button onClick={onClose}>{t('devices.close')}</Button>
      </SettingRow>
    </SettingBox>
  );
}

export function CopyButton({ text, label }: { text: string; label: string }) {
  const t = useT();
  const [state, setState] = useState<'idle' | 'done' | 'failed'>('idle');
  const copy = async () => {
    try { await navigator.clipboard.writeText(text); setState('done'); } catch { setState('failed'); }
  };
  return <Button onClick={() => void copy()}>{state === 'done' ? `✓ ${t('devices.copied')}` : state === 'failed' ? t('devices.copyFailed') : label}</Button>;
}

/** 기기 한 줄 — 이름·배정된 에이전트 수·디스크·연결, ⋯ 메뉴, 펼친 칸. */
function DeviceRow({ op, caps, agents, seesAll, siblings, isHere = false, lines, upload, extraItems = [], onRenamed, onRemove, onRemoveLine, onOpenSection }: {
  op: OperatorView;
  caps: OperatorCapabilities | null;
  /** 여기에 배정된 에이전트. 못 읽었으면 null — 수를 적지 않는다. */
  agents: AgentView[] | null;
  seesAll: boolean;
  siblings: OperatorView[];
  isHere?: boolean;
  lines: ExecCredentialRow[] | null;
  /** 「사용량 올리기」 칸. 내 기기에만 있다. */
  upload?: ReactNode;
  extraItems?: MenuItem[];
  onRenamed(updated: OperatorView): void;
  onRemove?(): void;
  onRemoveLine(row: ExecCredentialRow): void;
  onOpenSection?: (id: SectionId) => void;
}) {
  const t = useT();
  const ago = useAgo();
  const locale = useLocale();
  const myId = useActiveStore((s) => s.me?.id);
  const owner = useActiveStore((s) => s.accounts[op.ownerAccountId]);
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<string | null>(null);
  const name = operatorDisplayName(op);
  const serverVersion = useActiveStore((s) => s.serverVersion?.version ?? null);
  const disk = op.online ? operatorDisk(op.status) : null;
  const wait = operatorWait(op, serverVersion);
  const mix = sandboxMix(op);
  // 디스크 때문에 기다린다고 아래에 적으면 여기서는 숫자만 둔다 — 같은 할 일을 두 번 적지 않는다.
  const diskPlain = disk?.level === 'ok' || (wait?.kind === 'waiting' && wait.reasons.includes('disk'));
  const diskText = disk && t('devices.disk', { free: formatBytes(disk.freeBytes), total: formatBytes(disk.totalBytes) });
  return (
    <div data-testid={`device-${op.id}`} className="flex items-start gap-x-2.5 px-3.5 py-3">
      <button
        type="button"
        data-testid={`device-toggle-${op.id}`}
        aria-expanded={open}
        aria-label={t(open ? 'devices.collapse' : 'devices.expand', { name })}
        className="mt-1.5 size-6 shrink-0 rounded-row text-fg-muted hover:bg-surface-hover"
        onClick={() => setOpen((v) => !v)}
      >
        <ChevronGlyph open={open} />
      </button>
      <span aria-hidden="true" className="flex size-9 shrink-0 items-center justify-center rounded-card bg-surface-hover font-semibold text-fg">{initialOf(name)}</span>
      <div className="flex min-h-9 min-w-0 flex-1 flex-wrap items-center gap-x-2.5 gap-y-2">
        <div className="min-w-0 flex-[1_1_200px] break-keep [overflow-wrap:anywhere]">
          <div className="flex flex-wrap items-center gap-x-2 font-medium text-fg">
            <span data-testid={`operator-name-${op.id}`}>{name}</span>
            {isHere && <Tag tone="now">{t('devices.here')}</Tag>}
            {/* 주인의 이름을 모르면(지워진 계정·아직 못 읽음) 이름을 지어내지 않고 남의 것이라고만 적는다. */}
            {myId && op.ownerAccountId !== myId && (
              <Tag>{owner ? t('devices.ownedBy', { name: owner.displayName || owner.handle }) : t('devices.ownedByOther')}</Tag>
            )}
          </div>
          <div className="text-meta text-fg-muted" data-testid={`device-note-${op.id}`}>
            {agents && t(isHere ? 'devices.assignedHere' : 'devices.assigned', { count: agents.length })}
            {agents && disk && ' · '}
            {disk && (diskPlain ? diskText : (
              <span data-testid={`operator-disk-${op.id}`} data-level={disk.level}>
                <Mark kind="attention">{diskText}</Mark> {t(disk.level === 'low' ? 'devices.diskLow' : 'devices.diskTight')} {t(isHere ? 'devices.diskFreeHere' : 'devices.diskFreeThere')}
              </span>
            ))}
          </div>
          {wait && <DeviceWaitNote testId={`device-wait-${op.id}`} wait={wait} isHere={isHere} />}
          {mix && <SandboxMixNote testId={`device-sandbox-${op.id}`} mix={mix} />}
          {!op.online && (
            <div className="text-meta text-fg-muted" data-testid={`device-offline-${op.id}`}>
              {op.lastSeenAt && <span title={dateTimeText(op.lastSeenAt, locale)}>{t('devices.lastSeen', { at: ago(new Date(op.lastSeenAt).getTime()) })} · </span>}
              {agents && agents.length > 0 && `${t('devices.offlineAgents', { count: agents.length })} `}
              {t('devices.offlineNote')}
            </div>
          )}
        </div>
        <div className="flex items-center gap-x-2.5">
          <Mark kind={op.online ? 'ok' : 'off'} testId={`operator-online-${op.id}`}>{t(op.online ? 'operators.online' : 'operators.offline')}</Mark>
          <div className="relative">
            <Menu
              placement="bottom"
              className="right-0"
              items={[
                { label: t('devices.rename'), onSelect: () => setDraft(name) },
                ...extraItems,
                ...(onRemove ? [{ label: t('devices.remove.open'), onSelect: onRemove, tone: 'danger' as const, separatorBefore: true }] : []),
              ]}
              renderTrigger={(p) => (
                <button {...p} type="button" data-testid={`device-more-${op.id}`} aria-label={t('devices.more', { name: operatorFullName(op) })}
                  className="rounded-row border border-border px-2.5 py-1.5 font-medium text-fg hover:bg-surface-hover">
                  ⋯
                </button>
              )}
            />
          </div>
        </div>
        {draft !== null && <RenameForm op={op} siblings={siblings} draft={draft} onDraft={setDraft} onRenamed={onRenamed} onClose={() => setDraft(null)} />}
        {open && (
          <DeviceDetail op={op} caps={caps} agents={agents} seesAll={seesAll} isHere={isHere} lines={lines} upload={upload} onRemoveLine={onRemoveLine} onOpenSection={onOpenSection} />
        )}
      </div>
    </div>
  );
}

/**
 * 이름 바꾸기. Enter = 저장, Esc = 취소. 비우고 저장하면 컴퓨터 이름으로 돌아간다. 같은 이름은 알리기만 하고 막지
 * 않는다(배정은 id 로 고른다).
 */
function RenameForm({ op, siblings, draft, onDraft, onRenamed, onClose }: {
  op: OperatorView; siblings: OperatorView[]; draft: string;
  onDraft(next: string): void; onRenamed(updated: OperatorView): void; onClose(): void;
}) {
  const t = useT();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // 서버와 같은 정리를 먼저 한다 — 그래야 "바뀐 것 없음" 판정이 서버가 저장할 값과 맞는다.
  const tidy = normalizeOperatorLabel(draft);
  const duplicate = !!tidy && siblings.some((o) => o.id !== op.id && operatorDisplayName(o) === tidy);
  const save = async () => {
    if (saving) return;
    const label = tidy && tidy !== op.name ? tidy : null;
    if (label === (op.label ?? null)) { onClose(); return; }
    setSaving(true); setError(null);
    try {
      onRenamed(await getController().renameOperator(op.id, label));
      onClose();
    } catch (e) {
      // 입력은 그대로 둔다 — 실패했다고 사람이 친 글자를 버리지 않는다.
      setError(t('devices.renameFailed', { reason: errorText(e, t) }));
      setSaving(false);
    }
  };
  return (
    <div className="min-w-0 basis-full">
      <div className="flex flex-wrap items-center gap-2">
        <input
          autoFocus
          data-testid={`operator-name-input-${op.id}`}
          aria-label={t('devices.nameLabel')}
          aria-invalid={error ? true : undefined}
          className="w-60 max-w-full rounded-row border border-border-strong bg-field px-2.5 py-1.5"
          maxLength={OPERATOR_LABEL_MAX}
          value={draft}
          disabled={saving}
          onFocus={(e) => e.currentTarget.select()}
          onChange={(e) => { setError(null); onDraft(e.target.value); }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return; // 한글 조합 중 Enter 는 글자 확정이다
            if (e.key === 'Enter') { e.preventDefault(); void save(); }
            // 설정 화면의 Esc 까지 가지 않게 여기서 멈춘다.
            if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onClose(); }
          }}
        />
        <Button disabled={saving} onClick={onClose}>{t('devices.cancel')}</Button>
        <Button variant="solid" disabled={saving} onClick={() => void save()}>{t(saving ? 'devices.saving' : 'devices.save')}</Button>
        <span className="text-meta text-fg-muted">{t('devices.renameNote')}</span>
      </div>
      {duplicate && <p className="mt-1 text-meta text-accent" data-testid={`operator-name-dup-${op.id}`}>! {t('devices.duplicateName')}</p>}
      {error && <p role="alert" className="mt-1 text-danger">{error}</p>}
    </div>
  );
}

const NAMES_SHOWN = 3;

function DeviceDetail({ op, caps, agents, seesAll, isHere, lines, upload, onRemoveLine, onOpenSection }: {
  op: OperatorView; caps: OperatorCapabilities | null; agents: AgentView[] | null; seesAll: boolean; isHere: boolean;
  lines: ExecCredentialRow[] | null;
  upload?: ReactNode;
  onRemoveLine(row: ExecCredentialRow): void;
  onOpenSection?: (id: SectionId) => void;
}) {
  const t = useT();
  const extraOn = useExtraHarnesses();
  const services = caps && Object.entries(caps.harnesses).filter(([h, s]) => s.installed && harnessOpen(h, extraOn));
  // 이 서버가 닫아 둔 도구의 줄은 세우지 않는다(위 로그인 줄과 같은 규칙).
  const shownLines = lines?.filter((r) => r.harnesses.length === 0 || r.harnesses.some((h) => harnessOpen(h, extraOn)));
  const head = 'mb-1 mt-3 text-meta font-semibold text-fg-muted first:mt-0';
  const link = 'rounded-row px-1 text-link hover:bg-surface-hover';
  const agentName = (a: AgentView) => a.displayName || a.handle;
  const mix = sandboxMix(op);
  return (
    <div className="min-w-0 basis-full break-keep border-t border-border pt-3 [overflow-wrap:anywhere]" data-testid={`device-detail-${op.id}`}>
      {upload}
      {mix && <SandboxMixDetail mix={mix} head={head} testId={`device-sandbox-detail-${op.id}`} />}
      <h4 className={head}>{t('devices.services')}</h4>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1" data-testid={`operator-caps-${op.id}`}>
        {services === null ? <span className="text-meta text-fg-muted">{t(op.online ? 'devices.servicesUnknown' : 'devices.servicesOffline')}</span>
          : services.length === 0 ? <span className="text-meta text-fg-muted">{t('devices.servicesNone')}</span>
            : services.map(([h, s]) => (
              <span key={h} className="whitespace-nowrap">
                <Mark kind={s.loggedIn ? 'ok' : 'attention'}>{serviceName(h)} · {t(s.loggedIn ? 'devices.loggedIn' : 'devices.notLoggedIn')}</Mark>
              </span>
            ))}
        {isHere && onOpenSection && (
          <button type="button" data-testid="device-open-accounts" className={link} onClick={() => onOpenSection('claude-accounts')}>
            {t('devices.openSection', { name: t(navKey('claude-accounts')) })}
          </button>
        )}
      </div>

      {shownLines && shownLines.length > 0 && (
        <>
          <h4 className={head}>{t('devices.lines')}</h4>
          <ul data-testid={`operator-lines-${op.id}`}>
            {shownLines.map((row) => {
              const label = deviceLineLabel(row, t);
              return (
                <li key={row.id} data-testid={`operator-line-${row.id}`} className="flex min-h-7 items-center justify-between gap-2">
                  <span className="min-w-0">{label}</span>
                  {/* 서버는 풀 줄만 지운다 — 기기 로그인 줄에는 단추를 두지 않는다. */}
                  {row.kind === 'pool' && (
                    <button type="button" className="shrink-0 rounded-row px-1.5 py-0.5 text-meta text-fg-muted hover:bg-surface-hover hover:text-danger"
                      aria-label={t('devices.lines.removeAction', { name: label })} onClick={() => onRemoveLine(row)}>
                      {t('devices.remove.open')}
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}
      {!isHere && (
        <div className="mt-2 text-meta text-fg-muted" data-testid={`device-login-hint-${op.id}`}>
          {t('devices.loginHint')}
          {/* 셸에 그대로 들어가는 값이라 번역하지 않는다. 서버 주소를 채워 복붙하면 바로 되게 한다. */}
          <code className="mt-1 block break-all rounded-row bg-surface-sunken px-2 py-1 font-mono text-fg">
            {t('devices.loginCommand', { baseUrl: shellQuote(getController().api?.baseUrl ?? '<server>') })}
          </code>
        </div>
      )}

      {agents && (
        <>
          <h4 className={head}>{t('devices.assignedTitle')} {agents.length}</h4>
          <div data-testid={`device-agents-${op.id}`}>
            {agents.length > NAMES_SHOWN
              ? t('devices.agentsMore', { names: agents.slice(0, NAMES_SHOWN).map(agentName).join(', '), n: agents.length - NAMES_SHOWN })
              : agents.map(agentName).join(', ')}
            {onOpenSection && <> <button type="button" className={link} onClick={() => onOpenSection('agents')}>{t('devices.openAgents')}</button></>}
          </div>
          <p className="text-meta text-fg-muted">{t('devices.assignedNote')}{!seesAll && ` ${t('devices.assignedMine')}`}</p>
        </>
      )}
      <h4 className={head}>{t('devices.hostname')}</h4>
      <p className="text-fg-muted"><span data-testid={`operator-hostname-${op.id}`}>{op.name}</span> — {t('devices.hostnameNote')}</p>
      {isHere && <p className="mt-2 text-meta text-fg-muted" data-testid="device-remove-elsewhere">{t('devices.removeElsewhere')}</p>}
    </div>
  );
}

/** 기기에 묶인 줄만 — 풀 줄과 그 기기의 로그인 줄. 풀 먼저, 서비스·풀 이름 순. */
export function deviceLines(rows: ExecCredentialRow[], operatorId: string): ExecCredentialRow[] {
  const rank = (r: ExecCredentialRow) => (r.kind === 'pool' ? 0 : 1);
  return rows
    .filter((r) => (r.kind === 'pool' || r.kind === 'local') && r.operatorId === operatorId)
    .sort((a, b) => rank(a) - rank(b)
      || (a.harnesses.join(',')).localeCompare(b.harnesses.join(','))
      || (a.poolName ?? a.name).localeCompare(b.poolName ?? b.name));
}

/** 줄 이름 — 「서비스 · 풀」 또는 「서비스 · 이 컴퓨터의 로그인」. 로그인 줄의 name 은 기기 id 를 품은 내부 값이라 쓰지 않는다. */
function deviceLineLabel(row: ExecCredentialRow, t: ReturnType<typeof useT>): string {
  const service = row.harnesses.map(serviceName).join(', ');
  const tail = row.kind === 'pool' ? row.poolName ?? row.name : t('devices.lines.local');
  return service ? `${service} · ${tail}` : tail;
}

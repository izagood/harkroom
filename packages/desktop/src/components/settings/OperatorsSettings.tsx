import { useCallback, useEffect, useState } from 'react';
import type { OperatorCapabilities, OperatorView } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useAgo, useLocale, useT } from '../../i18n/useT';
import { dateTimeText } from '../../lib/localeText';
import { ConfirmDialog } from '../ConfirmDialog';
import { hasCapability } from '../../lib/capabilities';
import { hasOperatorLocalSurface, operatorCliPath } from '../../lib/operatorLocal';
import { operatorRegisterCommand, shellQuote } from '../../lib/operatorRegisterCommand';
import { SettingsColumns, SettingsGrid, SettingsGroup, SettingsPage } from './primitives';
import { OPERATOR_LABEL_MAX, operatorDisplayName, operatorFullName } from '../../lib/operatorName';
import { normalizeOperatorLabel } from '@harkroom/shared';
import { errorText } from '../../lib/errorText';
import { harnessOpen, useExtraHarnesses } from '../../lib/extraHarnesses';
import { operatorDisk } from '../../lib/operatorDisk';
import { formatBytes } from '../../lib/workspaceCleanupView';
import type { ExecCredentialRow } from '../../lib/api';

/**
 * 설정 › Operators — 스펙 2026-09-20 §3.
 *
 * 앱은 러너를 띄우지 않는다. 러너를 띄우는 것은 어느 머신에 상주하는 **오퍼레이터**이고,
 * 사람이 앱에서 하는 일은 그것을 **등록**(1회용 코드 → 그 머신의 `harkroom-operator
 * register`)하고, 등록된 것을 보고, 더 안 쓰는 것을 폐기하는 것뿐이다. 에이전트를 어느
 * 오퍼레이터에서 돌릴지는 에이전트 상세의 배정이 정한다 — 이 화면은 그 목록의 출처다.
 *
 * ## 코드는 한 번만 보인다
 *
 * 등록 코드는 서버가 메모리에만 5분 들고 있고 한 번 쓰면 사라진다. 그래서 초대 토큰과
 * 같은 규율로 그린다(`InviteSettings`): 지금 안 옮기면 다시 못 본다는 말을 코드 옆에 둔다.
 */
export function OperatorsSettings({ onOpenSection }: {
  /** 이 머신 등록 자리(이 기기 › 이 머신의 오퍼레이터)로 간다(UX ⑥b-2 후속). 없으면 글로만 안내한다. */
  onOpenSection?: (id: import('./sections').SectionId) => void;
} = {}) {
  const t = useT();
  const extraOn = useExtraHarnesses();
  const locale = useLocale();
  const me = useActiveStore((s) => s.me);
  const canRegister = hasCapability(me, 'operator.register');
  const [operators, setOperators] = useState<OperatorView[] | 'error' | null>(null);
  /** 오퍼레이터별 능력(스펙 §3). 붙어 있는 것만 읽는다 — 서버가 저장하지 않으므로 끊긴 것은 "모른다". */
  const [caps, setCaps] = useState<Record<string, OperatorCapabilities>>({});
  const [code, setCode] = useState<{ code: string; expiresAt: string } | null>(null);
  /** 이 앱의 오퍼레이터 실행 파일 경로 — 등록 명령의 머리. 모르면 null(기본 설치 경로로 물러선다). */
  const [cliPath, setCliPath] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** 이 머신에 오퍼레이터가 있는 빌드(Tauri)인가 — 있으면 코드를 사람이 옮길 필요가 없다. */
  const localAvailable = hasOperatorLocalSurface();
  const reload = useCallback(() => {
    void getController().operators().then((list) => {
      setOperators(list);
      for (const op of list) {
        if (!op.online) continue;
        void getController().operatorCapabilities(op.id)
          .then((c) => setCaps((prev) => ({ ...prev, [op.id]: c })))
          // 읽는 사이에 끊겼을 수 있다 — 능력 줄 하나가 비는 것이지 목록의 실패가 아니다.
          .catch(() => undefined);
      }
    }).catch(() => setOperators('error'));
  }, []);
  /**
   * 기기별 자격 줄(P5) — 워크스페이스 자격 표 하나를 읽어 기기마다 나눠 그린다. 기기에 묶인 줄만 보인다:
   * 풀 줄(기기가 30초마다 알린 풀 이름으로 서버가 세운다 — 기기에서 풀을 지워도 서버 줄은 남는다)과
   * 그 기기의 로컬 줄. 키 줄·워크스페이스 로컬 줄(기기 없음)은 기기의 것이 아니라 여기 안 선다.
   * 못 읽으면(옛 서버·실패) 그 칸만 빠진다 — 오퍼레이터 목록은 그대로 선다.
   */
  const [lines, setLines] = useState<ExecCredentialRow[] | null>(null);
  const reloadLines = useCallback(() => {
    const api = getController().api;
    if (!api || typeof api.execCredentials !== 'function') { setLines(null); return; }
    void api.execCredentials().then(setLines).catch(() => setLines(null));
  }, []);
  useEffect(() => { reload(); reloadLines(); }, [reload, reloadLines]);
  const [confirmingLine, setConfirmingLine] = useState<ExecCredentialRow | null>(null);
  const [deletingLine, setDeletingLine] = useState(false);
  const [deleteLineError, setDeleteLineError] = useState<string | null>(null);
  const deleteLine = async (row: ExecCredentialRow) => {
    setDeleteLineError(null);
    setDeletingLine(true);
    try {
      await getController().api.deleteExecCredential(row.id);
      setConfirmingLine(null);
      reloadLines();
    } catch (e) {
      // 권한은 서버가 가른다(풀 = 그 오퍼레이터의 주인·관리자) — 403 도 서버의 글을 그대로 보인다.
      setDeleteLineError(errorText(e, t, t('operators.lines.deleteFailed')));
    } finally {
      setDeletingLine(false);
    }
  };
  // 실행 파일 경로는 앱 번들에서 온다(Tauri). 웹·시험에는 없고, 그때는 기본 설치 경로를 보인다.
  useEffect(() => {
    if (!localAvailable) return;
    let live = true;
    operatorCliPath().then((p) => { if (live) setCliPath(p); }).catch(() => {});
    return () => { live = false; };
  }, [localAvailable]);

  const issue = async () => {
    setError(null);
    setBusy(true);
    try {
      setCode(await getController().operatorRegisterCode());
    } catch (e) {
      setError(errorText(e, t, t('operators.registerFailed')));
    } finally {
      setBusy(false);
    }
  };

  /** 지우기 전에 한 번 묻는다(UX ④c) — `McpServersSettings` 와 같은 모양이다. */
  const [confirming, setConfirming] = useState<OperatorView | null>(null);
  const [revoking, setRevoking] = useState(false);
  const [revokeError, setRevokeError] = useState<string | null>(null);
  const revoke = async (op: OperatorView) => {
    setRevokeError(null);
    setRevoking(true);
    try {
      await getController().revokeOperator(op.id);
      setConfirming(null);
      reload();
    } catch (e) {
      setRevokeError(errorText(e, t, t('operators.revokeFailed')));
    } finally {
      setRevoking(false);
    }
  };
  const ago = useAgo();

  /**
   * 이름 바꾸기(스레드 e12e6780, designer 시안) — 이름 옆 연필이나 이름 글자를 누르면 그 자리가 입력칸이
   * 된다. Enter·칸 밖 = 저장, Esc = 취소. 편집 중에는 Delete 자리에 Cancel·Save 가 선다(잘못 누르지 않게).
   * 비우고 저장하면 호스트명으로 돌아간다. 같은 이름은 경고만 하고 막지 않는다(배정은 id 로 고른다).
   * 권한은 Delete 와 같다 — 이 목록은 서버가 "소유자 또는 operator.manage" 로 이미 걸렀다.
   */
  const [editing, setEditing] = useState<{ id: string; draft: string } | null>(null);
  const [savingName, setSavingName] = useState(false);
  const [renameError, setRenameError] = useState<string | null>(null);
  const startRename = (op: OperatorView) => { setRenameError(null); setEditing({ id: op.id, draft: operatorDisplayName(op) }); };
  const cancelRename = () => { setEditing(null); setRenameError(null); };
  const saveRename = async (op: OperatorView, raw: string) => {
    if (savingName) return;
    // 서버와 같은 정리를 먼저 한다 — 그래야 "바뀐 것 없음" 판정이 서버가 저장할 값과 맞는다.
    const tidy = normalizeOperatorLabel(raw);
    const label = tidy && tidy !== op.name ? tidy : null;
    // 바뀐 것이 없으면 요청 없이 닫는다 — 칸 밖을 누를 때마다 감사가 쌓이지 않게.
    if (label === (op.label ?? null)) { cancelRename(); return; }
    setSavingName(true);
    setRenameError(null);
    try {
      const updated = await getController().renameOperator(op.id, label);
      // 응답을 그대로 앉힌다(online 은 목록을 읽은 때의 값을 지킨다) — 다시 읽지 않아도 새 이름이 선다.
      setOperators((prev) => (Array.isArray(prev)
        ? prev.map((x) => (x.id === op.id ? { ...x, ...updated, label: updated.label ?? null, online: x.online } : x))
        : prev));
      setEditing(null);
    } catch (e) {
      // 입력은 그대로 둔다 — 실패했다고 사람이 친 글자를 버리지 않는다.
      setRenameError(t('operators.renameFailed', { reason: errorText(e, t) }));
    } finally {
      setSavingName(false);
    }
  };

  return (
    <SettingsPage section="operators" description={t('operators.description')} layout="list">
      {/* 오퍼레이터 하나가 카드 하나 — 넓은 창에서 2·3단 격자로 선다(시안 v1 list). 등록은 곁 칸. */}
      <SettingsColumns
        testId="operators-columns"
        main={(
      <>
      <SettingsGrid testId="operators-grid">
        {operators === null && <p className="rounded-compose border border-border bg-surface-raised px-4 py-3 text-meta text-fg-muted">{t('operators.loading')}</p>}
        {operators === 'error' && <p role="alert" className="rounded-compose border border-border bg-surface-raised px-4 py-3 text-meta text-danger">{t('operators.listFailed')}</p>}
        {Array.isArray(operators) && operators.length === 0 && (
          <p className="rounded-compose border border-border bg-surface-raised px-4 py-3 text-meta text-fg-subtle">{t('operators.none')}</p>
        )}
        {Array.isArray(operators) && operators.map((op) => (
          <div key={op.id} className="rounded-compose border border-border bg-surface-raised px-4 py-3">
          <div className="flex items-center justify-between gap-4">
            <span className="min-w-0 flex-1">
              {editing?.id === op.id ? (
                <span className="block">
                  <input
                    autoFocus
                    data-testid={`operator-name-input-${op.id}`}
                    aria-label={t('operators.nameLabel')}
                    aria-invalid={renameError ? true : undefined}
                    className="w-full max-w-sm rounded-row border border-accent bg-surface px-2 py-1 font-medium text-fg"
                    maxLength={OPERATOR_LABEL_MAX}
                    value={editing.draft}
                    disabled={savingName}
                    onFocus={(e) => e.currentTarget.select()}
                    onChange={(e) => { setRenameError(null); setEditing({ id: op.id, draft: e.target.value }); }}
                    onKeyDown={(e) => {
                      if (e.nativeEvent.isComposing) return; // 한글 조합 중 Enter 는 글자 확정이다
                      if (e.key === 'Enter') { e.preventDefault(); void saveRename(op, editing.draft); }
                      if (e.key === 'Escape') { e.preventDefault(); cancelRename(); }
                    }}
                    // 실패한 뒤의 blur 는 다시 저장하지 않는다 — 빨간 줄을 읽는 사이 같은 요청이 되풀이된다.
                    onBlur={() => { if (!renameError) void saveRename(op, editing.draft); }}
                  />
                  {(() => {
                    const shown = normalizeOperatorLabel(editing.draft) ?? '';
                    const dup = shown !== '' && operators.some((o) => o.id !== op.id && operatorDisplayName(o) === shown);
                    return dup ? <span className="mt-1 block text-meta text-warning" data-testid={`operator-name-dup-${op.id}`}>{t('operators.duplicateName')}</span> : null;
                  })()}
                  {op.label && (
                    <button
                      type="button"
                      data-testid={`operator-use-hostname-${op.id}`}
                      className="mt-1 block text-meta text-fg-muted hover:underline"
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => void saveRename(op, '')}
                    >
                      {t('operators.useHostname', { name: op.name })}
                    </button>
                  )}
                  {renameError && <span role="alert" className="mt-1 block text-meta text-danger">{renameError}</span>}
                </span>
              ) : (
                <span className="group flex min-w-0 items-center gap-1">
                  <button
                    type="button"
                    data-testid={`operator-name-${op.id}`}
                    // 키보드는 연필에서만 멈춘다 — 같은 일을 하는 버튼 둘에 Tab 이 두 번 서지 않게(마우스로는 이름도 눌린다).
                    tabIndex={-1}
                    className="min-w-0 truncate text-left font-medium text-fg"
                    onClick={() => startRename(op)}
                  >
                    {operatorDisplayName(op)}
                  </button>
                  <button
                    type="button"
                    aria-label={t('operators.renameAction', { name: operatorDisplayName(op) })}
                    title={t('operators.renameAction', { name: operatorDisplayName(op) })}
                    className="shrink-0 rounded-row p-0.5 text-fg-subtle opacity-60 hover:bg-surface-sunken hover:opacity-100"
                    onClick={() => startRename(op)}
                  >
                    <svg aria-hidden width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M11.5 2.5l2 2L6 12H4v-2z" />
                    </svg>
                  </button>
                </span>
              )}
              <span className="mt-0.5 block text-meta text-fg-subtle" data-testid={`operator-online-${op.id}`}>
                {/* 이름을 바꾼 줄만 원래 호스트명을 앞에 둔다(designer) — 안 바꾼 줄은 이름이 곧 호스트명이다. */}
                {op.label && (
                  <span className="font-mono" title={t('operators.hostname')} data-testid={`operator-hostname-${op.id}`}>{`${op.name} · `}</span>
                )}
                {/* 연결은 **지금의 사실**이다(허브가 든다) — 저장된 값이 아니라 목록을 읽은
                    순간의 값이고, 끊긴 오퍼레이터의 배정은 서버가 오프라인으로 그린다. */}
                <span className={`mr-1 inline-block h-2 w-2 rounded-full ${op.online ? 'bg-success' : 'bg-fg-subtle'}`} />
                {op.online ? t('operators.online') : t('operators.offline')}
                {/* 디스크 여유(#2522 박동) — 붙어 있을 때만. 모자라면 무엇이 일어나는지를 같은 줄에 적는다(턴이 줄거나 실패한다). */}
                {op.online && (() => {
                  const disk = operatorDisk(op.status);
                  if (!disk) return null;
                  const tone = disk.level === 'low' ? 'text-danger' : disk.level === 'tight' ? 'text-warning' : '';
                  return (
                    <span className={`whitespace-nowrap ${tone}`} title={t('operators.diskTitle')} data-testid={`operator-disk-${op.id}`} data-level={disk.level}>
                      {` · ${t('operators.disk', { free: formatBytes(disk.freeBytes), total: formatBytes(disk.totalBytes) })}`}
                      {disk.level !== 'ok' && ` · ${t(disk.level === 'low' ? 'operators.diskLow' : 'operators.diskTight')}`}
                    </span>
                  );
                })()}
                {/* 상대 시각으로(UX ④c) — 초까지 찍은 절대 시각은 읽기 느리다. 전체 시각은 `title` 에. */}
                {op.lastSeenAt && !op.online && (
                  <span title={dateTimeText(op.lastSeenAt, locale)}>
                    {` · ${t('operators.lastSeen', { at: ago(new Date(op.lastSeenAt).getTime()) })}`}
                  </span>
                )}
              </span>
              {/* 능력(스펙 §3): 이 머신이 돌릴 수 있는 에이전트 수와 하네스. 배정이 409 로 거절되는
                  두 이유(로컬 설정에 없다·하네스가 없다)를 사람이 여기서 미리 본다. */}
              {caps[op.id] && (
                // 항목 단위로만 접는다 — 「로그인 안 / 됨」처럼 낱말 가운데서 줄이 바뀌지 않게.
                <span className="mt-0.5 flex flex-wrap gap-x-2 text-meta text-fg-subtle" data-testid={`operator-caps-${op.id}`}>
                  <span className="whitespace-nowrap">{t('operators.capsAgents', { count: caps[op.id]!.agentIds.length })}</span>
                  {Object.entries(caps[op.id]!.harnesses).filter(([name]) => harnessOpen(name, extraOn)).map(([name, h]) => (
                    <span key={name} className="whitespace-nowrap">
                      {name}: {h.installed ? (h.loggedIn ? t('operators.harnessReady') : t('operators.harnessNotLoggedIn')) : t('operators.harnessMissing')}
                    </span>
                  ))}
                </span>
              )}
            </span>
            {/* 오른쪽 칸은 취소·저장 폭을 늘 비워 둔다 — 편집에 들어갈 때 왼쪽 글이 좁아져 다시 접히지 않게. */}
            <span className="flex min-w-[7.5rem] shrink-0 justify-end gap-2">
            {editing?.id === op.id ? (
              <>
                {/* mousedown 을 막아 입력칸이 blur(=저장)되기 전에 이 버튼이 눌리게 한다. */}
                <button
                  type="button"
                  className="rounded-row border border-border px-2 py-1 text-meta text-fg hover:bg-surface-sunken"
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={cancelRename}
                >
                  {t('operators.cancel')}
                </button>
                <button
                  type="button"
                  className="rounded-row bg-accent px-2 py-1 text-meta font-medium text-fg-on-strong disabled:opacity-50"
                  disabled={savingName}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => void saveRename(op, editing.draft)}
                >
                  {t('operators.save')}
                </button>
              </>
            ) : (
              <button
                className="shrink-0 rounded-row border border-border px-2 py-1 text-meta text-fg hover:bg-surface-sunken"
                aria-label={t('operators.revokeAction', { name: operatorFullName(op) })}
                onClick={() => { setRevokeError(null); setConfirming(op); }}
              >
                {t('operators.revoke')}
              </button>
            )}
            </span>
          </div>
          {lines && (
            <OperatorDeviceLines
              operatorId={op.id}
              rows={lines}
              extraOn={extraOn}
              onDelete={(row) => { setDeleteLineError(null); setConfirmingLine(row); }}
            />
          )}
          </div>
        ))}
      </SettingsGrid>
      {/* 풀 만드는 법은 목록 아래 한 번만(designer #2) — 기기 카드마다 되풀이하면 기기 수만큼 같은 글이 선다. */}
      {lines && Array.isArray(operators) && operators.length > 0 && (
        <DeviceLinesHint onOpenAccounts={localAvailable && onOpenSection ? () => onOpenSection('claude-accounts') : undefined} />
      )}
      </>
        )}
        /* 곁 칸은 할 것이 있을 때만 세운다 — 등록 권한이 없으면 빈 380px 칸이 오른쪽에 남는다(격자가 그 폭을 쓴다). */
        side={canRegister || error ? (
          <>

      {error && (
        <div className="mb-4 rounded-row border border-danger-border bg-danger-surface p-3">
          <p role="alert" className="text-meta text-danger">{error}</p>
        </div>
      )}

      {canRegister && (
        <SettingsGroup>
          <div className="px-4 py-3">
            <p className="mb-3 text-meta text-fg-muted">{t(localAvailable ? 'operators.registerElsewhereNote' : 'operators.registerNote')}</p>
            {localAvailable && onOpenSection && (
              <button
                data-testid="operators-open-this-operator"
                className="mb-3 rounded-row px-2 py-1 text-meta text-accent hover:bg-surface-sunken"
                onClick={() => onOpenSection('this-operator')}
              >
                {t('operators.openThisOperator')}
              </button>
            )}
            {code && (
              <div className="mb-3 rounded-row border border-warning-border bg-warning-surface p-3">
                <div className="font-semibold text-warning">{t('operators.codeWarning')}</div>
                <code className="mt-1 block break-all rounded-row bg-surface-raised p-2 text-meta">{code.code}</code>
                {/* 다음에 할 일이 화면에 있어야 한다 — 코드만 주고 어디에 넣는지 말하지 않으면
                    사람은 문서를 찾으러 간다. 명령은 셸에 그대로 들어가는 값이라 번역하지 않는다. */}
                {/* 앞이 가로 스크롤에 가려지지 않게 줄을 바꾼다 — 명령 머리(실행 파일 경로)가 가장 중요하다. */}
                <pre
                  data-testid="operator-register-command"
                  className="mt-2 whitespace-pre-wrap break-all rounded-row bg-surface-raised p-2 font-mono text-meta text-fg"
                >
                  {operatorRegisterCommand(cliPath, getController().api?.baseUrl ?? '<server>', code.code)}
                </pre>
                <div className="mt-2 text-meta text-warning">{t('operators.codeNextStep')}</div>
              </div>
            )}
            <button
              className="rounded-row bg-accent px-4 py-2 font-medium text-fg-on-strong disabled:opacity-50"
              disabled={busy}
              onClick={() => void issue()}
            >
              {busy ? t('operators.registerBusy') : code ? t('operators.registerAgain') : t('operators.register')}
            </button>
          </div>
        </SettingsGroup>
      )}
          </>
        ) : undefined}
      />
      {confirming && (
        <ConfirmDialog
          title={t('operators.confirmTitle', { name: operatorFullName(confirming) })}
          detail={t('operators.confirmDetail')}
          confirmLabel={t('operators.revoke')}
          cancelLabel={t('operators.cancel')}
          detailKind="note"
          danger
          busy={revoking}
          error={revokeError}
          onConfirm={() => void revoke(confirming)}
          onCancel={() => { setConfirming(null); setRevokeError(null); }}
        />
      )}
      {confirmingLine && (
        <ConfirmDialog
          title={t('operators.lines.confirmTitle', { name: deviceLineLabel(confirmingLine, t) })}
          detail={t('operators.lines.confirmDetailPool')}
          confirmLabel={t('operators.revoke')}
          cancelLabel={t('operators.cancel')}
          detailKind="note"
          danger
          busy={deletingLine}
          error={deleteLineError}
          onConfirm={() => void deleteLine(confirmingLine)}
          onCancel={() => { setConfirmingLine(null); setDeleteLineError(null); }}
        />
      )}
    </SettingsPage>
  );
}

/** 기기에 묶인 줄만 — 풀 줄과 그 기기의 로컬 줄. 풀 먼저, 하네스·풀 이름 순. */
export function deviceLines(rows: ExecCredentialRow[], operatorId: string): ExecCredentialRow[] {
  const rank = (r: ExecCredentialRow) => (r.kind === 'pool' ? 0 : 1);
  return rows
    .filter((r) => (r.kind === 'pool' || r.kind === 'local') && r.operatorId === operatorId)
    .sort((a, b) => rank(a) - rank(b)
      || (a.harnesses.join(',')).localeCompare(b.harnesses.join(','))
      || (a.poolName ?? a.name).localeCompare(b.poolName ?? b.name));
}

/** 줄 이름 — 풀은 「하네스 · 풀」, 로컬은 「로컬 · 하네스」. 하네스·풀 이름은 값이라 번역하지 않는다. */
function deviceLineLabel(row: ExecCredentialRow, t: ReturnType<typeof useT>): string {
  const harness = row.harnesses.join(', ');
  if (row.kind === 'pool') return harness ? `${harness} · ${row.poolName ?? row.name}` : (row.poolName ?? row.name);
  return harness ? `${t('execCred.kind.local')} · ${harness}` : t('execCred.kind.local');
}

/** 오퍼레이터 카드 아래 칸 — 그 기기의 풀·로그인 줄과 [삭제], 풀 만드는 법 한 줄. */
function OperatorDeviceLines({ operatorId, rows, extraOn, onDelete }: {
  operatorId: string;
  rows: ExecCredentialRow[];
  /** 이 서버가 덜 쓰는 하네스를 열어 두었는가 — 꺼졌으면 그 하네스의 줄은 세우지 않는다(위 능력 줄과 같은 규칙). */
  extraOn: boolean;
  onDelete: (row: ExecCredentialRow) => void;
}) {
  const t = useT();
  const mine = deviceLines(rows, operatorId)
    .filter((r) => r.harnesses.length === 0 || r.harnesses.some((h) => harnessOpen(h, extraOn)));
  return (
    <div className="mt-2 border-t border-border pt-2" data-testid={`operator-lines-${operatorId}`}>
      <div className="text-meta font-medium text-fg-muted">{t('operators.lines.heading')}</div>
      {mine.length === 0 ? (
        <p className="mt-1 text-meta text-fg-subtle" data-testid={`operator-lines-empty-${operatorId}`}>{t('operators.lines.empty')}</p>
      ) : (
        <ul className="mt-1 space-y-1">
          {mine.map((row) => {
            const label = deviceLineLabel(row, t);
            return (
              <li key={row.id} className="flex items-center justify-between gap-2" data-testid={`operator-line-${row.id}`}>
                {/* 툴팁도 화면 글과 같게 — 로컬 줄의 name 은 기기 id 를 품은 내부 값이다(designer #3). */}
                <span className="min-w-0 truncate text-meta text-fg" title={label}>{label}</span>
                {/* 서버는 풀 줄만 지운다(로컬 줄 지우기는 아직 없다) — 로컬 줄에는 단추를 두지 않는다. */}
                {/* 기기 [삭제](테두리)보다 한 단계 낮춘 글자 단추 — 한 카드 안의 두 [삭제]가 무엇을 지우는지 갈리게(designer #1). */}
                {row.kind === 'pool' && (
                <button
                  type="button"
                  className="shrink-0 rounded-row px-1.5 py-0.5 text-meta text-fg-muted hover:bg-surface-sunken hover:text-danger"
                  aria-label={t('operators.lines.deleteAction', { name: label })}
                  onClick={() => onDelete(row)}
                >
                  {t('operators.revoke')}
                </button>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

/** 풀 만드는 법 — 목록 아래 한 번. 이 머신은 설정 › 제공업체 계정으로 가는 글자 단추, 다른 기기는 명령을 따로 뗀다. */
function DeviceLinesHint({ onOpenAccounts }: { onOpenAccounts?: () => void }) {
  const t = useT();
  return (
    <div className="mt-3 space-y-1 text-meta text-fg-subtle" data-testid="operator-lines-hint">
      <div className="font-medium text-fg-muted">{t('operators.lines.hintTitle')}</div>
      <div>
        {t('operators.lines.hintThisMachine')}{' '}
        {onOpenAccounts ? (
          <button
            type="button"
            data-testid="operator-lines-open-accounts"
            className="rounded-row px-1 text-meta text-accent hover:bg-surface-sunken"
            onClick={onOpenAccounts}
          >
            {t('operators.lines.hintAccounts')}
          </button>
        ) : (
          <span className="text-fg-muted">{t('operators.lines.hintAccounts')}</span>
        )}
      </div>
      <div>{t('operators.lines.hintOtherDevice')}</div>
      {/* 명령은 셸에 그대로 들어가는 값 — 좁은 폭에서도 낱말 가운데가 아니라 글자 단위로 접히게 따로 뗀다.
          다른 기기에는 install.sh 가 PATH(~/.local/bin)에 깐 `harkroom-operator` 가 있다(`-rs` 는 실제 파일 이름).
          CLI 는 --base-url 없이는 못 쓰므로 앱이 붙은 지금 서버 주소를 채워 복붙하면 바로 되게 한다. */}
      <code className="block break-all rounded-row bg-surface-sunken px-2 py-1 font-mono text-fg" data-testid="operator-lines-hint-command">
        {t('operators.lines.hintCommand', { baseUrl: shellQuote(getController().api?.baseUrl ?? '<server>') })}
      </code>
      <div>{t('operators.lines.hintAccountLabel')}</div>
    </div>
  );
}

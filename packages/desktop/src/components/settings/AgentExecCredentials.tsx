/**
 * 에이전트 상세 「실행」 탭 › 쓸 자격(CR7, designer 시안 v1 A·B).
 *
 * - 자격 줄(API 키 연결 · 구독 풀 · 배정 기기 로컬) 가운데 이 에이전트가 쓸 것을 체크하고 기본 하나를 고른다.
 * - 빈 상태는 둘이고 뜻이 반대다: 한 번도 설정 안 함(`configured: false`) = 로컬로 돈다(설명) ·
 *   설정했는데 비었음 = 막힘(빨강 + 「배정 기기 로컬로 돌리기」 한 버튼 = 로컬 체크 + 기본).
 * - 못 쓰는 줄은 목록에서 빼지 않는다 — 「쓸 수 없음」으로 남긴다. 이 에이전트의 하네스로 못 쓰는 줄은 흐리게 + 까닭.
 * - 쓰기는 누를 때마다 바로 서버에 간다(저장 바와 따로다). 고칠 수 있는 사람은 그 에이전트의 소유자뿐이다.
 * - 풀 줄 이름 바꾸기(N14e, 서버 s308 ①): 그 오퍼레이터의 **주인**에게만 연필이 선다. `poolName` 은 관리자에게도
 *   오므로 그것으로 가르지 않고 `GET /operators` 의 `ownerAccountId` 로 가른다(관리자는 서버가 403). 편집은 Operators
 *   이름 바꾸기와 같은 인라인 꼴이다 — Enter·칸 밖 = 저장, Esc = 취소, 비우면 그대로. 이름은 글자로만 그린다.
 */
import { useCallback, useEffect, useState } from 'react';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { ApiError, type ExecCredentialRow, type ExecKeyLinkRow } from '../../lib/api';
import { useT } from '../../i18n/useT';

const KEY_HARNESSES = ['claude-code', 'codex', 'opencode', 'kilo', 'pi', 'omp'] as const;
const KINDS = ['key', 'pool', 'local'] as const;
type Kind = (typeof KINDS)[number];

type Loaded = { all: ExecCredentialRow[]; allowed: ExecCredentialRow[]; configured: boolean; myOperators: ReadonlySet<string> };

/** 서버의 이름 규칙(`label(n, 64)`)과 같은 길이 — 앞뒤 공백은 서버도 깎는다. */
const CRED_NAME_MAX = 64;

/** 이 하네스로 쓸 수 있는 줄인가 — `harnesses` 가 비면(로컬) 어느 하네스든 된다. */
export function credentialFitsHarness(row: Pick<ExecCredentialRow, 'harnesses'>, harness: string): boolean {
  return row.harnesses.length === 0 || row.harnesses.includes(harness);
}

export function AgentExecCredentials({ agentId, harness, canEdit }: { agentId: string; harness: string; canEdit: boolean }) {
  const t = useT();
  const [data, setData] = useState<Loaded | 'error' | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [creating, setCreating] = useState(false);

  const myId = useActiveStore((s) => s.me?.id ?? null);
  const load = useCallback(async () => {
    try {
      const api = getController().api;
      // 오퍼레이터 목록은 연필을 세울지 정하는 데만 쓴다 — 못 읽으면 연필만 빠지고 자격 칸은 그대로 선다.
      const [all, mine, ops] = await Promise.all([
        api.execCredentials(),
        api.agentExecCredentials(agentId),
        api.operators().catch(() => []),
      ]);
      const myOperators = new Set(myId ? ops.filter((o) => o.ownerAccountId === myId).map((o) => o.id) : []);
      setData({ all, allowed: mine.credentials, configured: mine.configured, myOperators });
    } catch {
      setData('error');
    }
  }, [agentId, myId]);
  useEffect(() => { setData(null); void load(); }, [load]);

  const run = async (fn: (api: ReturnType<typeof getController>['api']) => Promise<void>) => {
    setBusy(true);
    setFailed(false);
    try { await fn(getController().api); } catch { setFailed(true); }
    await load();
    setBusy(false);
  };

  const kindLabel = (k: Kind) => (k === 'key' ? t('execCred.kind.key') : k === 'pool' ? t('execCred.kind.pool') : t('execCred.kind.local'));
  const groupLabel = (k: Kind) => (k === 'key' ? t('execCred.group.key') : k === 'pool' ? t('execCred.group.pool') : t('execCred.group.local'));

  return (
    <section data-testid="exec-credentials" className="space-y-2">
      <div className="flex flex-wrap items-baseline gap-3">
        <h3 className="min-w-0 flex-1 text-body font-semibold text-fg-muted">{t('execCred.title')}</h3>
        {canEdit && data !== null && data !== 'error' && !creating && (
          <button type="button" className="text-meta text-link hover:underline" onClick={() => setCreating(true)}>
            {t('execCred.create.open')}
          </button>
        )}
      </div>
      <p className="text-meta text-fg-subtle">{t('execCred.desc')}</p>
      {!canEdit && <p className="text-meta text-fg-subtle">{t('execCred.readOnly')}</p>}
      {data === null && <p className="text-meta text-fg-muted">{t('execCred.loading')}</p>}
      {data === 'error' && <p role="note" data-testid="exec-credentials-error" className="text-meta text-fg-muted">{t('execCred.loadFailed')}</p>}
      {failed && <p role="alert" className="text-meta text-danger">{t('execCred.saveFailed')}</p>}
      {data !== null && data !== 'error' && (() => {
        const allowedById = new Map(data.allowed.map((r) => [r.id, r]));
        const local = data.all.find((r) => r.kind === 'local');
        const blocked = data.configured && data.allowed.length === 0;
        const noDefault = data.allowed.length > 0 && !data.allowed.some((r) => r.isDefault);
        return (
          <>
            {!data.configured && (
              <div role="note" data-testid="exec-credentials-unset" className="rounded-row border border-border bg-surface-sunken px-3 py-2 text-meta text-fg-muted">
                <b>{t('execCred.note.unset.title')}</b>
                <br />
                {t('execCred.note.unset.body')}
              </div>
            )}
            {blocked && (
              <div role="alert" data-testid="exec-credentials-blocked" className="flex flex-wrap items-start gap-3 rounded-row border border-danger-border bg-danger-surface px-3 py-2 text-meta text-danger">
                <div className="min-w-0 flex-1">
                  <b>{t('execCred.note.blocked.title')}</b>
                  <br />
                  {t('execCred.note.blocked.body')}
                </div>
                {canEdit && local && (
                  <button
                    type="button"
                    disabled={busy}
                    data-testid="exec-credentials-run-local"
                    className="rounded-row bg-accent px-3 py-1 text-meta font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50"
                    onClick={() => void run(async (api) => {
                      await api.allowAgentExecCredential(agentId, local.id);
                      await api.setAgentExecCredentialDefault(agentId, local.id);
                    })}
                  >
                    {t('execCred.note.blocked.action')}
                  </button>
                )}
              </div>
            )}
            {noDefault && (
              <p role="note" data-testid="exec-credentials-no-default" className="rounded-row border border-warning-border bg-warning-surface px-3 py-2 text-meta text-warning">
                {t('execCred.note.noDefault')}
              </p>
            )}
            <div className="rounded-row border border-border bg-surface-raised">
              {KINDS.map((kind) => {
                const rows = data.all.filter((r) => r.kind === kind);
                return (
                  <div key={kind} data-testid={`exec-credentials-group-${kind}`} className="border-t border-border first:border-t-0">
                    <div className="flex items-center gap-2 px-4 pb-1 pt-2 text-meta font-semibold text-fg-muted">
                      {groupLabel(kind)} <span className="font-normal text-fg-subtle">{rows.length}</span>
                    </div>
                    {rows.length === 0 && kind !== 'local' && (
                      <p data-testid={`exec-credentials-empty-${kind}`} className="px-4 pb-2 text-meta text-fg-subtle">
                        {kind === 'key' ? t('execCred.empty.key') : t('execCred.empty.pool')}
                      </p>
                    )}
                    {rows.map((row) => {
                      const allowed = allowedById.get(row.id);
                      const checked = allowed !== undefined;
                      const fits = credentialFitsHarness(row, harness);
                      const name = row.kind === 'local' ? t('execCred.localName') : row.name;
                      const dim = !fits && !checked;
                      return (
                        <div key={row.id} data-testid={`exec-credential-${row.id}`} data-dim={dim ? 'true' : 'false'}
                          className="grid grid-cols-[22px_1fr_auto] items-start gap-x-3 gap-y-1 border-t border-border px-4 py-2 first:border-t-0">
                          <input
                            type="checkbox"
                            className="mt-1 h-4 w-4 accent-accent"
                            aria-label={name}
                            checked={checked}
                            disabled={!canEdit || busy || (!checked && (!fits || !row.usable))}
                            onChange={() => void run((api) => (checked
                              ? api.disallowAgentExecCredential(agentId, row.id)
                              : api.allowAgentExecCredential(agentId, row.id)))}
                          />
                          <div className={`flex flex-wrap items-baseline gap-1.5 text-body font-medium ${dim ? 'opacity-50' : ''}`}>
                            {row.kind === 'pool' && row.operatorId !== null && data.myOperators.has(row.operatorId)
                              ? <PoolRowName row={row} onSaved={load} />
                              : name}
                            <span className="rounded-row border border-border px-1.5 text-meta font-normal text-fg-muted">{kindLabel(row.kind)}</span>
                            {!row.usable && (
                              <span className="rounded-row border border-danger-border bg-danger-surface px-1.5 text-meta font-normal text-danger">{t('execCred.unusable')}</span>
                            )}
                            {row.kind === 'local' && !data.configured && (
                              <span className="rounded-row border border-dashed border-border px-1.5 text-meta font-normal text-fg-subtle">{t('execCred.runsNow')}</span>
                            )}
                          </div>
                          <div className="row-span-2 flex items-center gap-1.5 whitespace-nowrap pt-0.5 text-meta text-fg-muted">
                            {checked && !row.usable && canEdit ? (
                              <button type="button" disabled={busy} className="text-link hover:underline"
                                onClick={() => void run((api) => api.disallowAgentExecCredential(agentId, row.id))}>
                                {t('execCred.remove')}
                              </button>
                            ) : (
                              <label className="inline-flex items-center gap-1">
                                <input
                                  type="radio"
                                  name={`exec-credential-default-${agentId}`}
                                  className="accent-accent"
                                  aria-label={t('execCred.defaultAria', { name })}
                                  checked={allowed?.isDefault === true}
                                  disabled={!canEdit || busy || !checked || !row.usable || !fits}
                                  onChange={() => void run((api) => api.setAgentExecCredentialDefault(agentId, row.id))}
                                />
                                <span className={allowed?.isDefault ? 'rounded-row bg-accent-surface px-1.5 font-semibold text-accent-text' : ''}>{t('execCred.default')}</span>
                              </label>
                            )}
                          </div>
                          <div className={`col-start-2 flex flex-wrap gap-x-2 text-meta text-fg-muted ${dim ? 'opacity-50' : ''}`}>
                            {row.kind === 'local' && <span>{t('execCred.localMeta', { harness })}</span>}
                            {row.kind !== 'local' && row.harnesses.length > 0 && <span>{t('execCred.harnesses', { list: row.harnesses.join(' · ') })}</span>}
                            {row.kind === 'pool' && (row.poolName
                              ? <span>{t('execCred.poolMeta', { pool: row.poolName })}</span>
                              : <span>{t('execCred.poolHidden')}</span>)}
                            {!row.usable && <span>{row.kind === 'key' ? t('execCred.unusable.key') : t('execCred.unusable.pool')}</span>}
                          </div>
                          {!fits && (
                            <div data-testid={`exec-credential-reason-${row.id}`} className="col-start-2 text-meta text-fg-muted">
                              {t('execCred.harnessMismatch', { harness })}
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            </div>
            {creating && <CreateKeyCredential harness={harness} onDone={(made) => { setCreating(false); if (made) void load(); }} />}
          </>
        );
      })()}
    </section>
  );
}

/** 키 자격 줄 만들기 — 이름은 채널·스레드의 시스템 줄에 그대로 나온다. 그래서 이름 칸 아래에 그렇다고 적는다(security 권고). */
function CreateKeyCredential({ harness, onDone }: { harness: string; onDone: (made: boolean) => void }) {
  const t = useT();
  const [links, setLinks] = useState<ExecKeyLinkRow[] | null>(null);
  const [name, setName] = useState('');
  const [linkId, setLinkId] = useState('');
  const [harnesses, setHarnesses] = useState<string[]>((KEY_HARNESSES as readonly string[]).includes(harness) ? [harness] : []);
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    (async () => {
      try {
        const rows = await getController().api.execKeyLinks();
        if (live) { setLinks(rows); setLinkId(rows[0]?.id ?? ''); }
      } catch {
        if (live) setLinks([]);
      }
    })();
    return () => { live = false; };
  }, []);
  const ready = name.trim() !== '' && linkId !== '' && harnesses.length > 0 && !busy;
  const field = 'w-full min-w-0 rounded-row border border-border-strong bg-field px-2.5 py-1.5 text-body';
  return (
    <form
      data-testid="exec-credential-create"
      className="space-y-3 rounded-row border border-border bg-surface-raised px-4 py-3"
      onSubmit={(e) => {
        e.preventDefault();
        if (!ready) return;
        setBusy(true);
        setFailed(false);
        void (async () => {
          try {
            await getController().api.createExecKeyCredential(name.trim(), linkId, harnesses);
            onDone(true);
          } catch {
            setFailed(true);
            setBusy(false);
          }
        })();
      }}
    >
      <div className="text-body font-semibold">{t('execCred.create.title')}</div>
      <label className="block text-meta text-fg-muted">
        {t('execCred.create.name')}
        <input className={`mt-1 ${field}`} value={name} maxLength={80} onChange={(e) => setName(e.target.value)} aria-describedby="exec-credential-name-hint" />
        <span id="exec-credential-name-hint" data-testid="exec-credential-name-hint" className="mt-1 block text-meta text-fg-subtle">
          {t('execCred.create.nameHint')} — {t('execCred.create.nameHint2')}
        </span>
      </label>
      <label className="block text-meta text-fg-muted">
        {t('execCred.create.keyLink')}
        {links !== null && links.length === 0
          ? <span className="mt-1 block text-meta text-fg-subtle">{t('execCred.create.noKeyLinks')}</span>
          : (
            <select className={`mt-1 ${field}`} value={linkId} onChange={(e) => setLinkId(e.target.value)}>
              {(links ?? []).map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
            </select>
          )}
      </label>
      <fieldset className="text-meta text-fg-muted">
        <legend>{t('execCred.create.harnesses')}</legend>
        <div className="mt-1 flex flex-wrap gap-3">
          {KEY_HARNESSES.map((h) => (
            <label key={h} className="inline-flex items-center gap-1">
              <input type="checkbox" className="accent-accent" checked={harnesses.includes(h)}
                onChange={() => setHarnesses((p) => (p.includes(h) ? p.filter((x) => x !== h) : [...p, h]))} />
              {h}
            </label>
          ))}
        </div>
      </fieldset>
      {failed && <p role="alert" className="text-meta text-danger">{t('execCred.create.failed')}</p>}
      <div className="flex justify-end gap-2">
        <button type="button" className="rounded-row border border-border-strong px-3 py-1 text-meta" onClick={() => onDone(false)}>{t('execCred.create.cancel')}</button>
        <button type="submit" disabled={!ready} className="rounded-row bg-accent px-3 py-1 text-meta font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50">{t('execCred.create.submit')}</button>
      </div>
    </form>
  );
}

/**
 * 풀 줄 이름 — 오퍼레이터 주인에게만 연필이 선다(Operators 이름 바꾸기와 같은 꼴). 저장하면 목록을 다시 읽는다.
 * 편집 칸은 줄 안에서 늘어나기만 한다(`flex-1`·`max-w-sm`) — `w-full` 이면 뒤의 「풀」 태그가 아랫줄로 밀린다.
 * 실패해도 친 글자는 그대로 둔다(테두리는 danger). 409 는 「같은 이름이 있다」, 그 밖(403·405·네트워크)은 한 줄로 알린다.
 */
function PoolRowName({ row, onSaved }: { row: ExecCredentialRow; onSaved: () => Promise<void> }) {
  const t = useT();
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const cancel = () => { setDraft(null); setError(null); };
  const save = async (raw: string) => {
    if (saving) return;
    const name = raw.trim();
    // 비었거나 바뀐 것이 없으면 요청 없이 닫는다 — 칸 밖을 누를 때마다 감사가 쌓이지 않게.
    if (name === '' || name === row.name) { cancel(); return; }
    setSaving(true);
    setError(null);
    try {
      await getController().api.renameExecCredential(row.id, name);
      await onSaved();
      setDraft(null);
    } catch (e) {
      setError(e instanceof ApiError && e.status === 409 ? t('execCred.rename.duplicate') : t('execCred.rename.failed'));
    } finally {
      setSaving(false);
    }
  };
  if (draft === null) {
    return (
      <span className="group inline-flex min-w-0 items-center gap-1">
        <span className="min-w-0 truncate">{row.name}</span>
        <button
          type="button"
          data-testid={`exec-credential-rename-${row.id}`}
          aria-label={t('execCred.rename.action', { name: row.name })}
          title={t('execCred.rename.action', { name: row.name })}
          className="shrink-0 rounded-row p-0.5 text-fg-subtle opacity-60 hover:bg-surface-sunken hover:opacity-100"
          onClick={() => { setError(null); setDraft(row.name); }}
        >
          <svg aria-hidden width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
            <path d="M11.5 2.5l2 2L6 12H4v-2z" />
          </svg>
        </button>
      </span>
    );
  }
  const hintId = `exec-credential-rename-hint-${row.id}`;
  return (
    <span className="flex min-w-0 max-w-sm flex-1 basis-48 flex-col font-normal">
      <input
        autoFocus
        data-testid={`exec-credential-rename-input-${row.id}`}
        aria-label={t('execCred.rename.label')}
        aria-describedby={hintId}
        aria-invalid={error ? true : undefined}
        className={`w-full rounded-row border bg-surface px-2 py-1 font-medium text-fg ${error ? 'border-danger' : 'border-accent'}`}
        maxLength={CRED_NAME_MAX}
        value={draft}
        disabled={saving}
        onFocus={(e) => e.currentTarget.select()}
        onChange={(e) => { setError(null); setDraft(e.target.value); }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return; // 한글 조합 중 Enter 는 글자 확정이다
          if (e.key === 'Enter') { e.preventDefault(); void save(draft); }
          if (e.key === 'Escape') { e.preventDefault(); cancel(); }
        }}
        // 실패한 뒤의 blur 는 다시 저장하지 않는다 — 빨간 줄을 읽는 사이 같은 요청이 되풀이된다.
        onBlur={() => { if (!error) void save(draft); }}
      />
      <span id={hintId} className="mt-1 block text-meta text-fg-subtle">{t('execCred.rename.hint')}</span>
      {error && <span role="alert" data-testid={`exec-credential-rename-error-${row.id}`} className="mt-1 block text-meta text-danger">{error}</span>}
    </span>
  );
}

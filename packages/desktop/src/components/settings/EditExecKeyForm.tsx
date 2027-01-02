/**
 * 넣은 API 키 고치기 — 「AI 연결」과 에이전트별 연결 목록이 같이 쓴다. 지우고 다시 넣지 않고 주소·모델·추가 설정·키를 고친다.
 *
 * - 열 때 서버에서 지금 설정을 읽어 채운다(`GET /exec/keys/{id}/settings`). 그 길이 없는 서버(null)에서는 키만 바꾼다(`replaceOnly`).
 * - 키는 다시 보여 주지 않는다. 비워 두면 지금 키 그대로다. 주소를 바꾸거나 [`KEYLESS_ENV`] 밖의 추가 설정을 적을 때만 키를 다시
 *   넣어야 한다. 주소를 바꿀 때 그 밖의 추가 설정은 값도 새로 적는다(서버도 같은 것을 거절한다).
 * - 추가 설정은 이름만 온다. 값 자리에 [`ENV_MASK`] 를 적어 두고, 그대로 두면 저장된 값을 쓴다(`null` 로 보낸다). 가려진 점이
 *   일부만 남은 값은 막는다 — 보내면 점까지 값으로 저장되고, 값을 다시 볼 수 없어 알아채지 못한다.
 * - 서버가 `commandRules` 를 준 키에는 claude 명령 부분(`KeyCommandPart`)도 선다. auto 를 새로 켤 때는 키를 다시 넣는다.
 * - 실패하면 적은 것을 지우지 않는다. 키도 가려진 칸에 남아 고친 칸만 다시 보내면 된다. 닫으면 사라진다.
 */
import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';

import { useT } from '../../i18n/useT';
import { ApiError, type ExecKeyEdit, type ExecKeySettings } from '../../lib/api';
import { commandOf, envConflicts, isolationOn, parseArgLines, sameCommand } from '../../lib/execKeyCommand';
import { KEYLESS_ENV, keyValueOk, modelOk, parseEnvLines } from '../../lib/execKeyEnv';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import { BadMark, customUrlOk, EnvNote, field, KeyInput, keyFailReason, providerLabel } from './ExecKeyForms';
import { commandCodeText, envConflictText, KeyCommandPart } from './KeyCommandPart';
import { Button } from './primitives';
import { LockGlyph } from '../ui/glyphs';
import { RowNote } from './rows';

/** 저장된 추가 설정 값의 자리 — 값은 서버가 주지 않는다. */
export const ENV_MASK = '••••••';
const MASK_DOT = '•';

type Loaded = { kind: 'loading' } | { kind: 'error' } | { kind: 'ready'; now: ExecKeySettings | null };

export function EditExecKeyForm({ credentialId, title, marked = false, agentCount, replaceOnly, onClose, onSaved, onUnsure, onDirty }: {
  credentialId: string; title: string;
  /** 회사·개인 표시가 있다 — 주소를 바꾸면 서버가 지운다. */
  marked?: boolean;
  /** 이 키를 쓰는 에이전트 수. 모르면 비운다. */
  agentCount?: number;
  /** 설정 길이 없는 서버에서 값만 바꾸는 길. */
  replaceOnly(value: string): Promise<unknown>;
  onClose(): void; onSaved(): void;
  /** 답을 못 받았다 — 고쳐졌는지 모르니 목록을 다시 읽게 한다. */
  onUnsure?(): void;
  /** 저장하지 않은 내용이 있나 — 있으면 부르는 화면이 이 칸을 말없이 닫지 않는다. */
  onDirty?: (dirty: boolean) => void;
}) {
  const t = useT();
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const [loaded, setLoaded] = useState<Loaded>({ kind: 'loading' });
  const [baseUrl, setBaseUrl] = useState('');
  const [model, setModel] = useState('');
  const [envText, setEnvText] = useState('');
  const [value, setValue] = useState('');
  const [auto, setAuto] = useState(false);
  const [argText, setArgText] = useState('');
  const [wasReset, setWasReset] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const root = useRef<HTMLFormElement>(null);
  const live = useRef(true);
  const id = (part: string) => `key-edit-${part}-${credentialId}`;

  const fill = useCallback((now: ExecKeySettings | null) => {
    setBaseUrl(now?.baseUrl ?? ''); setModel(now?.model ?? '');
    setEnvText((now?.envNames ?? []).map((n) => `${n}=${ENV_MASK}`).join('\n'));
    setAuto(now?.command?.permissionMode === 'auto'); setArgText((now?.command?.args ?? []).join('\n'));
    setLoaded({ kind: 'ready', now });
  }, []);
  const load = useCallback(async () => {
    setLoaded({ kind: 'loading' });
    try {
      const now = await getController().api.execKeySettings(credentialId);
      if (!live.current) return;
      fill(now);
    } catch {
      if (live.current) setLoaded({ kind: 'error' });
    }
  }, [credentialId, fill]);
  useEffect(() => { live.current = true; void load(); return () => { live.current = false; }; }, [load]);
  useEffect(() => {
    root.current?.scrollIntoView?.({ block: 'nearest' });
    (root.current?.querySelector<HTMLElement>('input') ?? root.current)?.focus({ preventScroll: true });
  }, [loaded.kind]);

  const now = loaded.kind === 'ready' ? loaded.now : null;
  const custom = now?.custom === true && isAdmin;
  const { env: typed, problems } = parseEnvLines(custom ? envText : '');
  const stored = now?.envNames ?? [];
  // 가려진 값은 저장된 이름에서만 뜻이 있다 — 이름을 바꾸면 값을 새로 적어야 한다.
  const orphan = Object.keys(typed).find((n) => typed[n] === ENV_MASK && !stored.includes(n));
  const partial = Object.keys(typed).find((n) => typed[n] !== ENV_MASK && typed[n]!.includes(MASK_DOT));
  const env = Object.fromEntries(Object.entries(typed).map(([n, v]) => [n, v === ENV_MASK ? null : v]));
  const envChanged = Object.keys(env).length !== stored.length || Object.values(env).some((v) => v !== null);
  const urlChanged = custom && baseUrl.trim() !== now.baseUrl;
  // 새 서버에서는 모델을 에이전트의 연결 줄에서 고른다 — 키에는 모델 칸이 없다.
  const keyModel = custom && now.lineModels !== true;
  const modelChanged = keyModel && model.trim() !== (now.model ?? '');
  const urlBad = custom && !customUrlOk(baseUrl);
  const modelBad = keyModel && !modelOk(model);
  const free = (n: string) => !KEYLESS_ENV.includes(n);
  const stale = urlChanged ? Object.keys(env).find((n) => env[n] === null && free(n)) : undefined;
  const rules = custom ? now.commandRules ?? null : null;
  const command = rules ? parseArgLines(argText, rules) : { args: [], problems: [] };
  const conflicts = rules ? envConflicts(env, auto, now?.keyIsolation !== false) : [];
  // 지우라고 한 줄을 두고 키도 넣으라고 하지 않는다.
  const envNeedsKey = Object.keys(env).find((n) => env[n] !== null && free(n) && !conflicts.some((c) => c.name === n));
  const nextCommand = commandOf(auto, command.args);
  const saved = now?.command ?? null;
  const problem = now?.commandProblem ?? null;
  // 저장된 명령을 읽지 못하면 서버는 명령을 기본값으로 주고 까닭을 따로 준다. 까닭이 환경변수면 그 줄을 지워야 풀린다.
  const problemInEnv = problem?.code === 'command_bypass_refused' && !!problem.name && !problem.name.startsWith('-');
  const broken = rules !== null && saved === null && problem !== null && !problemInEnv;
  const commandChanged = rules !== null && (command.problems.length > 0 || !sameCommand(nextCommand, saved));
  const autoNew = rules !== null && auto && saved?.permissionMode !== 'auto';
  const envBad = conflicts.length > 0 || problems.length > 0 || partial !== undefined || orphan !== undefined || stale !== undefined;
  const keyBad = !keyValueOk(value);
  // 라벨은 키를 적은 뒤에도 그대로 둔다 — 적는 순간 「선택」으로 돌아가면 지워도 되는 줄 안다.
  const keyNeeded = urlChanged || envNeedsKey !== undefined || autoNew;
  const keyMissing = ((urlChanged && !urlBad) || (envNeedsKey !== undefined && !envBad) || autoNew) && value.trim() === '';
  const keyMissingText = urlChanged ? t('execKey.edit.keyMissing')
    : autoNew || envNeedsKey === undefined ? t('execKey.command.keyForAuto') : t('execKey.edit.keyForEnv', { name: envNeedsKey });
  const changed = urlChanged || modelChanged || (custom && envChanged) || commandChanged || value.trim() !== '';
  useEffect(() => { onDirty?.(changed); return () => onDirty?.(false); }, [changed, onDirty]);
  const ready = loaded.kind === 'ready' && !busy && changed && !urlBad && !modelBad && !envBad && command.problems.length === 0 && !keyBad && !keyMissing;

  const fail = (err: unknown) => {
    const refused = err instanceof ApiError && err.status < 500;
    if (!refused) { setFailed(t('execKey.edit.unsure')); onUnsure?.(); return; }
    const reason = err.code === 'key_required' ? t('execKey.edit.keyRequired')
      : err.code === 'env_required' ? t('execKey.edit.envRequired')
      : err.status === 403 ? t('execKey.edit.forbidden') : commandCodeText(err.code, t) ?? keyFailReason(err, t);
    setFailed(t('execKey.edit.failed', { reason }));
  };

  /** 기본값으로 되돌린다 — 칸은 열어 두고 지금 설정을 다시 읽어 보인다. */
  const reset = async (wipeEnv: boolean): Promise<boolean> => {
    setBusy(true); setFailed(null); setWasReset(false);
    try {
      await getController().api.editExecKey(credentialId, { command: null, ...(wipeEnv && { env: {} }) });
    } catch (err) {
      if (live.current) { fail(err); setBusy(false); }
      return false;
    }
    if (!live.current) return true;
    setWasReset(true);
    try {
      const next = await getController().api.execKeySettings(credentialId);
      if (live.current) { fill(next); root.current?.focus({ preventScroll: true }); }
    } catch {
      if (live.current) setLoaded({ kind: 'error' });
    }
    if (live.current) setBusy(false);
    return true;
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    const sent = value.trim();
    setBusy(true); setFailed(null); setWasReset(false);
    const edit: ExecKeyEdit = {
      ...(urlChanged && { baseUrl: baseUrl.trim() }),
      ...(modelChanged && { model: model.trim() || null }),
      ...(custom && envChanged && { env }),
      // 읽지 못하는 명령이 저장돼 있으면 같이 보내야 다른 칸도 저장된다.
      ...((commandChanged || broken) && { command: nextCommand }),
      ...(sent !== '' && { value: sent }),
    };
    try {
      if (now) await getController().api.editExecKey(credentialId, edit);
      else await replaceOnly(sent);
      onSaved();
    } catch (err) {
      fail(err);
      setBusy(false);
    }
  };

  const note = (bad: boolean) => `mt-1 break-keep text-meta ${bad ? 'text-danger' : 'text-fg-muted'}`;
  const label = 'font-medium text-fg';
  return (
    <form ref={root} tabIndex={-1} aria-label={t('execKey.edit.title', { name: title })} data-testid={`key-edit-${credentialId}`} onSubmit={(e) => void submit(e)}
      onKeyDown={(e) => { if (e.key === 'Escape' && !busy) { e.preventDefault(); e.stopPropagation(); onClose(); } }}
      className="basis-full space-y-3 rounded-row bg-surface-sunken px-3 py-2.5 outline-none">
      <div className="font-semibold text-fg [overflow-wrap:anywhere]">{t('execKey.edit.title', { name: title })}</div>
      {loaded.kind === 'loading' && <p role="status" className="text-meta text-fg-muted">{t('execKey.edit.loading')}</p>}
      {loaded.kind === 'error' && (
        <div role="alert" className="flex flex-wrap items-center gap-2 text-meta text-danger">
          <span><BadMark />{t('execKey.edit.loadFailed')}</span><Button onClick={() => void load()}>{t('common.retry')}</Button>
        </div>
      )}
      {loaded.kind === 'ready' && (
        <>
          {/* 서비스는 고치지 않는다 — 도는 AI 도구가 달라져 쓰던 연결이 깨진다. */}
          {now && (
            <div>
              <span className={label}>{t('aiKeys.service')}</span>
              <div className="mt-1 text-fg">{now.custom ? t('aiKeys.custom') : providerLabel(now.provider === 'openai' || now.provider === 'xai' ? now.provider : 'anthropic', t)}</div>
              <p className={note(false)}>{t(now.custom && !isAdmin ? 'execKey.edit.adminOnly' : 'execKey.edit.serviceFixed')}</p>
            </div>
          )}
          {now?.commandRules && !isAdmin && (
            <p data-testid="key-command-admin" className="flex items-center gap-1.5 break-keep text-meta text-fg-muted"><span aria-hidden="true"><LockGlyph size={12} /></span>{t('execKey.command.adminOnly')}</p>
          )}
          {problem && (
            <p role="alert" data-testid="key-command-problem" className="break-keep text-meta text-danger [overflow-wrap:anywhere]">
              <BadMark />{t(problemInEnv ? 'execKey.command.stopped' : 'execKey.command.stoppedReset', { reason: problemInEnv ? envConflictText({ kind: 'refused', name: problem.name! }, t) : `${problem.name ? `${problem.name} — ` : ''}${commandCodeText(problem.code, t) ?? t('execKey.command.code.invalid')}` })}
            </p>
          )}
          {!now && <p className="text-meta text-fg-muted">{t('execKey.edit.oldServer')}</p>}
          {custom && (
            <>
              <div>
                <label htmlFor={id('url')} className={label}>{t('execKey.custom.baseUrl')}</label>
                <input id={id('url')} type="url" className={`mt-1 ${field}`} value={baseUrl} disabled={busy} autoComplete="off" spellCheck={false}
                  aria-invalid={urlBad} aria-describedby={id('url-note')} onChange={(e) => setBaseUrl(e.target.value)} />
                <p id={id('url-note')} className={note(urlBad)}>{urlBad && <BadMark />}{t(urlBad ? 'execKey.custom.baseUrlBad' : 'execKey.edit.urlNote')}</p>
                {marked && urlChanged && <p role="status" data-testid="key-edit-side" className="mt-1 break-keep text-meta text-fg"><span aria-hidden="true">! </span>{t('aiSide.urlClears')}</p>}
              </div>
              {keyModel && <div>
                <label htmlFor={id('model')} className={label}>{t('execKey.custom.model')}</label>
                <input id={id('model')} className={`mt-1 ${field}`} value={model} disabled={busy} autoComplete="off" spellCheck={false}
                  aria-invalid={modelBad} aria-describedby={id('model-note')} onChange={(e) => setModel(e.target.value)} />
                <p id={id('model-note')} className={note(modelBad)}>{modelBad && <BadMark />}{t(modelBad ? 'execKey.custom.modelBad' : 'execKey.edit.modelNote')}</p>
              </div>}
              {rules && (
                <KeyCommandPart id={id} rules={rules} saved={saved} broken={broken} stopped={problem !== null} editing={changed} disabled={busy} agentCount={agentCount}
                  baseUrl={baseUrl.trim()} model={keyModel ? model.trim() || null : null} envNames={Object.keys(env)} conflicts={conflicts}
                  isolated={isolationOn(env, auto, now.keyIsolation !== false)} auto={auto} onAuto={setAuto} argText={argText} onArgText={setArgText}
                  args={command.args} problems={command.problems} envCount={stored.length} onReset={reset} />
              )}
              <div>
                <label htmlFor={id('env')} className={label}>{t(rules ? 'execKey.command.envLabel' : 'execKey.custom.env')}</label>
                <textarea id={id('env')} rows={Math.min(8, Math.max(3, stored.length + 1))} className={`mt-1 font-mono ${field}`} value={envText} disabled={busy} placeholder={t('aiKeys.envPlaceholder')} spellCheck={false}
                  aria-invalid={envBad} aria-describedby={id('env-note')} onChange={(e) => setEnvText(e.target.value)} />
                {partial !== undefined && <p className={note(true)}><BadMark />{t('execKey.edit.envPartial', { name: partial })}</p>}
                {partial === undefined && orphan !== undefined && <p className={note(true)}><BadMark />{t('execKey.edit.envMasked', { name: orphan })}</p>}
                {partial === undefined && orphan === undefined && stale !== undefined && <p className={note(true)}><BadMark />{t('execKey.edit.envStale', { name: stale })}</p>}
                {conflicts.map((c) => <p key={`${c.kind}-${c.name}`} className={note(true)}><BadMark />{envConflictText(c, t)}</p>)}
                <EnvNote id={id('env-note')} problems={problems} hint={t(stored.length > 0 && stale === undefined ? 'execKey.edit.envNote' : 'aiKeys.envNote')} hintClass="text-fg-muted" />
              </div>
            </>
          )}
          <div>
            <label htmlFor={id('value')} className={label}>{t(now ? (keyNeeded ? 'execKey.edit.keyNew' : 'execKey.edit.key') : 'execKey.replace.label')}</label>
            <KeyInput id={id('value')} value={value} onChange={setValue} disabled={busy} invalid={keyBad || keyMissing} describedBy={id('value-note')} />
            <p id={id('value-note')} className={note(keyBad || keyMissing)}>
              {(keyBad || keyMissing) && <BadMark />}
              {keyBad ? t('execKey.keyBad') : keyNeeded ? keyMissingText : t(now ? 'execKey.edit.keyNote' : 'aiKeys.replace.note')}
            </p>
          </div>
          <p className="break-keep text-meta text-fg-muted">{t('execKey.edit.applies')}</p>
        </>
      )}
      {wasReset && !changed && <RowNote ok testId="key-command-reset-done"><span aria-hidden="true" className="text-state-active">✓ </span>{t('execKey.command.reset.done')}</RowNote>}
      {failed && <RowNote testId="key-edit-failed">{failed}</RowNote>}
      <div className="flex justify-end gap-2">
        <Button disabled={busy} onClick={onClose}>{t('execKey.cancel')}</Button>
        <Button type="submit" variant="solid" ariaBusy={busy} disabled={!ready} testId="key-edit-save">{t('execKey.edit.save')}</Button>
      </div>
    </form>
  );
}

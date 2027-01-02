/**
 * 설정 › 에이전트의 **외부 봇** — 바깥 서비스가 돌리는 봇을 잇는 여섯 단계(만들기 · 봇 토큰 · 웹훅 · 연결 확인 · 채널 · 켜기).
 * 기기·모델·기억·비밀·호출 범위는 이 봇에 뜻이 없어 보통 에이전트의 상세를 쓰지 않는다.
 *
 * - 토큰과 웹훅 키는 이 컴포넌트의 상태에만 있다(store·로그 밖). 토큰은 만든 직후 한 번만 보인다.
 * - 상태는 색이 아니라 표식과 글자로 가른다.
 * - 기능이 꺼진 서버(404)와 권한이 없는 사람(403)에게는 아무것도 그리지 않는다.
 */
import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n';
import { ApiError, RequestFailure } from '../../lib/api';
import { copyText } from '../../lib/clipboard';
import { errorText } from '../../lib/errorText';
import { externalWhy } from '../../lib/externalCall';
import { daysLeft, MAX_EXTERNAL_TOKENS, missingToTurnOn, safeBotUrl, testRunning, type ExternalAgentView } from '../../lib/externalAgents';
import { dateTimeText } from '../../lib/localeText';
import { ConfirmDialog } from '../ConfirmDialog';
import { ExternalTag } from '../ExternalTag';
import { Button, DangerZone } from './primitives';
import { LoadError, Mark, RowActions, RowNote, SettingBox, SettingRow } from './rows';

const POLL_MS = 2000;
const INPUT = 'w-full min-h-9 rounded-row border border-border-strong bg-field px-2.5 py-1.5 text-body text-fg';

function StateMark({ value }: { value: ExternalAgentView }) {
  const t = useT();
  if (value.state === 'on') return <Mark kind="ok" testId="external-state">{t('external.state.on')}</Mark>;
  if (value.state === 'paused') {
    return <Mark kind="attention" testId="external-state">{t(value.pausedReason === 'key_rejected' ? 'external.state.pausedKey' : 'external.state.pausedFailures')}</Mark>;
  }
  return <span data-testid="external-state" className="text-meta font-medium text-fg-muted"><span aria-hidden="true">○ </span>{t('external.state.off')}</span>;
}

/** 목록 아래의 외부 봇 묶음. 누르면 `onOpen` 으로 상세를 연다. */
export function ExternalAgentsSection({ onOpen }: { onOpen(id: string): void }) {
  const t = useT();
  const [list, setList] = useState<ExternalAgentView[] | 'hidden' | 'failed' | null>(null);
  const [creating, setCreating] = useState(false);
  const load = useCallback(async () => {
    setList(null);
    try { setList(await getController().externalAgents().listExternalAgents()); } catch (e) {
      // 닿지 못했거나 서버가 탈이 났을 때만 실패를 말한다. 꺼진 기능·없는 권한은 없는 것과 같다.
      setList(e instanceof RequestFailure || (e instanceof ApiError && e.status >= 500) ? 'failed' : 'hidden');
    }
  }, []);
  useEffect(() => { void load(); }, [load]);
  if (list === null || list === 'hidden') return null;
  if (list === 'failed') return <LoadError title={t('external.loadFailed')} onRetry={() => void load()} testId="external-load-failed" />;
  return (
    <section data-testid="external-agents">
      <SettingBox title={t('external.section')} hint={t('external.sectionHint')}>
        {list.map((a) => (
          <SettingRow key={a.id} testId={`external-row-${a.handle}`}
            label={<span className="inline-flex items-center gap-1.5">{a.displayName || a.handle} <ExternalTag account={{ external: true }} /></span>}
            note={a.channel ? `@${a.handle} · #${a.channel.name}` : `@${a.handle} · ${t('external.channelNone')}`}>
            <RowActions><StateMark value={a} /><Button ariaLabel={t('external.openLabel', { handle: a.handle })} onClick={() => onOpen(a.id)}>{t('external.open')}</Button></RowActions>
          </SettingRow>
        ))}
        {creating
          ? <CreateForm onCancel={() => setCreating(false)} onCreated={(v) => onOpen(v.id)} />
          : (
            <SettingRow label={t('external.create')} note={t('external.createNote')}>
              <RowActions><Button testId="external-create" onClick={() => setCreating(true)}>+ {t('external.createButton')}</Button></RowActions>
            </SettingRow>
          )}
      </SettingBox>
    </section>
  );
}

/** 누른 일 하나 — 도는 동안 잠그고, 실패는 누른 자리에 적는다. */
function useRun() {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (work: () => Promise<void>) => {
    if (busy) return;
    setBusy(true); setError(null);
    try { await work(); } catch (e) { setError(errorText(e, t)); } finally { setBusy(false); }
  };
  return { busy, error, run };
}

function CreateForm({ onCreated, onCancel }: { onCreated(v: ExternalAgentView): void; onCancel(): void }) {
  const t = useT();
  const id = useId();
  const [handle, setHandle] = useState('');
  const [name, setName] = useState('');
  const { busy, error, run } = useRun();
  const submit = () => run(async () => {
    onCreated(await getController().externalAgents().createExternalAgent({ handle: handle.trim(), displayName: name.trim() || handle.trim() }));
  });
  return (
    <form className="space-y-3 px-3.5 py-3" data-testid="external-create-form" onSubmit={(e) => { e.preventDefault(); void submit(); }}>
      <Labeled id={`${id}-h`} label={t('external.handle')}><input id={`${id}-h`} className={INPUT} value={handle} onChange={(e) => setHandle(e.target.value)} autoFocus /></Labeled>
      <Labeled id={`${id}-n`} label={t('external.displayName')}><input id={`${id}-n`} className={INPUT} value={name} onChange={(e) => setName(e.target.value)} /></Labeled>
      <p className="text-meta text-fg-muted">{t('external.createOwner')}</p>
      {error && <RowNote>{error}</RowNote>}
      <RowActions>
        <Button onClick={onCancel}>{t('external.cancel')}</Button>
        <Button type="submit" variant="solid" disabled={!handle.trim() || busy} ariaBusy={busy}>{t('external.createSubmit')}</Button>
      </RowActions>
    </form>
  );
}

function Labeled({ id, label, children }: { id: string; label: string; children: ReactNode }) {
  return <div><label htmlFor={id} className="mb-1 block font-medium text-fg">{label}</label>{children}</div>;
}

function Step({ n, title, done, note, children }: { n: number; title: string; done: boolean; note?: ReactNode; children?: ReactNode }) {
  const t = useT();
  return (
    <section data-testid={`external-step-${n}`} data-done={done} className="rounded-compose border border-border bg-surface-raised px-4 py-3.5">
      <div className="flex flex-wrap items-center gap-2">
        <span aria-hidden="true" className={`grid size-6 shrink-0 place-items-center rounded-full border text-meta font-semibold ${done ? 'border-fg bg-fg text-surface' : 'border-border-strong text-fg'}`}>{done ? '✓' : n}</span>
        <h3 className="font-semibold text-fg">{n}. {title}</h3>
        <span className="text-meta text-fg-muted">{t(done ? 'external.stepDone' : 'external.stepTodo')}</span>
      </div>
      {note && <p className="mt-1.5 break-keep text-meta text-fg-muted">{note}</p>}
      {children && <div className="mt-3 space-y-3">{children}</div>}
    </section>
  );
}

/** 외부 봇 하나의 상세 — 여섯 단계를 한 화면에 차례로 세운다. */
export function ExternalAgentDetail({ agentId, onBack, onDeleted }: { agentId: string; onBack(): void; onDeleted(id: string): void }) {
  const t = useT();
  const locale = useLocale();
  const [view, setView] = useState<ExternalAgentView | 'missing' | 'failed' | null>(null);
  const [deleting, setDeleting] = useState(false);
  const del = useRun();
  const live = useRef(true);
  useEffect(() => { live.current = true; return () => { live.current = false; }; }, []);
  const load = useCallback(async (quiet = false) => {
    try {
      const next = await getController().externalAgents().externalAgent(agentId);
      if (live.current) setView(next);
    } catch (e) {
      if (live.current && !quiet) setView(e instanceof ApiError && e.status < 500 ? 'missing' : 'failed');
    }
  }, [agentId]);
  useEffect(() => { setView(null); void load(); }, [load]);
  const running = view !== null && typeof view === 'object' && testRunning(view.test?.status);
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => void load(true), POLL_MS);
    return () => clearInterval(timer);
  }, [running, load]);

  const back = <button type="button" data-testid="external-back" className="text-meta text-fg-muted hover:text-fg" onClick={onBack}>← {t('agents.list.title')}</button>;
  if (view === null || typeof view === 'string') {
    return (
      <div className="h-full overflow-y-auto bg-surface-raised"><div className="mx-auto w-full max-w-[720px] space-y-4 px-6 py-5">
        {back}
        {view === 'failed' && <LoadError title={t('external.loadFailed')} onRetry={() => void load()} />}
        {view === 'missing' && <p role="status" className="text-fg-muted">{t('external.missing')}</p>}
      </div></div>
    );
  }
  const props = { view, onView: setView as (v: ExternalAgentView) => void, reload: () => load(true) };
  return (
    <div className="h-full overflow-y-auto bg-surface-raised" data-testid="external-detail">
      <div className="mx-auto w-full max-w-[720px] space-y-4 px-6 py-5">
        {back}
        <header className="flex flex-wrap items-center gap-2">
          <h2 className="text-title font-semibold text-fg">{view.displayName || view.handle}</h2>
          <ExternalTag account={{ external: true }} />
          <span className="text-meta text-fg-muted">@{view.handle}</span>
          <span className="ml-auto"><StateMark value={view} /></span>
        </header>
        <p className="break-keep text-meta text-fg-muted" data-testid="external-last">
          {view.lastSuccessAt ? t('external.lastSuccess', { at: dateTimeText(view.lastSuccessAt, locale) }) : t('external.lastSuccessNone')}
          {' · '}
          {view.lastFailureAt
            ? t('external.lastFailure', { at: dateTimeText(view.lastFailureAt, locale), why: externalWhy(view.lastFailureReason ?? '', t) })
            : t('external.lastFailureNone')}
        </p>
        {!view.canManage && <p role="note" className="rounded-row bg-surface-sunken px-3 py-2 text-meta text-fg-muted">{t('external.notOwner')}</p>}
        <Step n={1} title={t('external.step.create')} done />
        <TokenStep {...props} />
        <WebhookStep {...props} />
        <TestStep {...props} />
        <ChannelStep {...props} />
        <PowerStep {...props} />
        {view.canManage && (
          <DangerZone testId="external-danger">
            <div className="flex flex-wrap items-center gap-3">
              <p className="min-w-0 flex-1 break-keep text-meta text-fg">{t('external.deleteNote')}</p>
              <Button variant="danger" onClick={() => setDeleting(true)}>{t('external.delete')}</Button>
            </div>
          </DangerZone>
        )}
        {deleting && (
          <ConfirmDialog title={t('external.deleteTitle', { handle: view.handle })} detail={t('external.deleteNote')} detailKind="note" danger
            confirmLabel={t('external.delete')} cancelLabel={t('external.cancel')} busy={del.busy} error={del.error}
            onCancel={() => setDeleting(false)}
            onConfirm={() => void del.run(async () => { await getController().deleteAgent(view.id); onDeleted(view.id); })} />
        )}
      </div>
    </div>
  );
}

interface StepProps { view: ExternalAgentView; onView(v: ExternalAgentView): void; reload(): Promise<void> }

function TokenStep({ view, onView, reload }: StepProps) {
  const t = useT();
  const locale = useLocale();
  const [fresh, setFresh] = useState<{ id: string; token: string } | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  const code = useRef<HTMLElement>(null);
  const urlCode = useRef<HTMLElement>(null);
  const { busy, error, run } = useRun();
  const url = safeBotUrl(view.botUrl);
  const copy = async (what: string, text: string, el: HTMLElement | null) => {
    const r = await copyText(text, el);
    setCopied(r === 'copied' ? what : null);
  };
  return (
    <Step n={2} title={t('external.step.token')} done={view.tokens.length > 0} note={t('external.tokenNote')}>
      {url ? (
        <div className="flex flex-wrap items-center gap-2" data-testid="external-bot-url">
          <span className="text-meta font-medium text-fg">{t('external.botUrl')}</span>
          <code ref={urlCode} className="min-w-0 break-all rounded-sm bg-surface-sunken px-1.5 py-0.5 text-meta">{url}</code>
          <Button onClick={() => void copy('url', url, urlCode.current)}>{t(copied === 'url' ? 'external.copied' : 'external.copyUrl')}</Button>
        </div>
      ) : <p role="note" data-testid="external-bot-url-hidden" className="text-meta text-fg">! {t('external.botUrlHidden')}</p>}
      {view.tokens.map((k) => (
        <div key={k.id} data-testid="external-token" className="flex flex-wrap items-center gap-2 text-meta text-fg-muted">
          <span>{t('external.tokenRow', { at: dateTimeText(k.createdAt, locale), days: daysLeft(k.expiresAt, Date.now()) })}
            {' · '}{k.lastUsedAt ? t('external.tokenUsed', { at: dateTimeText(k.lastUsedAt, locale) }) : t('external.tokenUnused')}</span>
          <RowActions>
            {confirming === k.id ? (<>
              <Button onClick={() => setConfirming(null)}>{t('external.cancel')}</Button>
              <Button variant="danger" disabled={busy} onClick={() => void run(async () => {
                onView(await getController().externalAgents().revokeExternalToken(view.id, k.id));
                setConfirming(null);
                if (fresh?.id === k.id) setFresh(null);
              })}>{t('external.tokenRevokeConfirm')}</Button>
            </>) : <Button onClick={() => setConfirming(k.id)}>{t('external.tokenRevoke')}</Button>}
          </RowActions>
        </div>
      ))}
      {fresh && (
        <div data-testid="external-token-once" className="space-y-2 rounded-row border border-border-strong px-3 py-2.5">
          <p className="font-medium text-fg">{t('external.tokenOnce')}</p>
          <code ref={code} className="block break-all font-mono text-meta text-fg">{fresh.token}</code>
          <RowActions>
            <Button onClick={() => void copy('token', fresh.token, code.current)}>{t(copied === 'token' ? 'external.copied' : 'external.copyToken')}</Button>
            <Button variant="solid" onClick={() => { setFresh(null); setCopied(null); }}>{t('external.tokenSaved')}</Button>
          </RowActions>
        </div>
      )}
      {error && <RowNote>{error}</RowNote>}
      {view.canManage && !fresh && (view.tokens.length >= MAX_EXTERNAL_TOKENS
        ? <p className="text-meta text-fg-muted">{t('external.tokenMax')}</p>
        : (
          <RowActions><Button testId="external-token-create" disabled={busy} ariaBusy={busy} onClick={() => void run(async () => {
            const made = await getController().externalAgents().createExternalToken(view.id);
            setFresh({ id: made.id, token: made.token });
            await reload();
          })}>{t(view.tokens.length ? 'external.tokenAnother' : 'external.tokenCreate')}</Button></RowActions>
        ))}
    </Step>
  );
}

function WebhookStep({ view, onView }: StepProps) {
  const t = useT();
  const id = useId();
  const [editing, setEditing] = useState(false);
  const [url, setUrl] = useState('');
  const [key, setKey] = useState('');
  const { busy, error, run } = useRun();
  const open = view.canManage && (editing || view.webhookHost === null);
  const badUrl = url.trim() !== '' && !/^https:\/\/[^/\s]/i.test(url.trim());
  const save = () => run(async () => {
    onView(await getController().externalAgents().setExternalWebhook(view.id, { url: url.trim(), key: key.trim() }));
    setUrl(''); setKey(''); setEditing(false);
  });
  return (
    <Step n={3} title={t('external.step.webhook')} done={view.webhookHost !== null} note={t('external.webhookNote')}>
      {view.webhookHost !== null && !editing && (
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-meta text-fg">{t('external.webhookHost', { host: view.webhookHost })}</span>
          {view.canManage && <RowActions><Button onClick={() => setEditing(true)}>{t('external.webhookChange')}</Button></RowActions>}
        </div>
      )}
      {open && (
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); void save(); }}>
          <Labeled id={`${id}-u`} label={t('external.webhookUrl')}><input id={`${id}-u`} className={INPUT} type="text" inputMode="url" autoComplete="off" spellCheck={false} value={url} aria-invalid={badUrl || undefined} onChange={(e) => setUrl(e.target.value)} /></Labeled>
          {badUrl && <p role="alert" className="text-meta text-danger">! {t('external.webhookHttps')}</p>}
          <Labeled id={`${id}-k`} label={t('external.webhookKey')}><input id={`${id}-k`} className={INPUT} type="password" autoComplete="off" value={key} onChange={(e) => setKey(e.target.value)} /></Labeled>
          {error && <RowNote>{error}</RowNote>}
          <RowActions>
            {view.webhookHost !== null && <Button onClick={() => { setEditing(false); setUrl(''); setKey(''); }}>{t('external.cancel')}</Button>}
            <Button type="submit" variant="solid" disabled={busy || badUrl || !url.trim() || !key.trim()} ariaBusy={busy}>{t('external.webhookSave')}</Button>
          </RowActions>
        </form>
      )}
    </Step>
  );
}

const TEST_TEXT: Record<string, MessageKey> = {
  answered: 'external.test.answered', no_answer: 'external.test.noAnswer', failed: 'external.test.failed', canceled: 'external.test.canceled',
};

function TestStep({ view, reload }: StepProps) {
  const t = useT();
  const { busy, error, run } = useRun();
  const s = view.test;
  const running = testRunning(s?.status);
  const ready = view.webhookHost !== null && view.tokens.length > 0;
  return (
    <Step n={4} title={t('external.step.test')} done={s?.status === 'answered'} note={t('external.testNote')}>
      {s && (
        <p role="status" data-testid="external-test-status" data-status={s.status} className="text-meta text-fg">
          <span aria-hidden="true">{running ? '… ' : s.status === 'answered' ? '✓ ' : '! '}</span>
          {running ? t('external.test.running') : t(TEST_TEXT[s.status] ?? 'external.test.failed', { why: externalWhy(s.reason ?? '', t) })}
        </p>
      )}
      {error && <RowNote>{error}</RowNote>}
      {view.canManage && (
        <RowActions>
          {!ready && <span className="text-meta text-fg-muted">{t('external.testNeeds')}</span>}
          <Button testId="external-test" disabled={!ready || busy || running} ariaBusy={running} onClick={() => void run(async () => {
            await getController().externalAgents().testExternalAgent(view.id);
            await reload();
          })}>{t(s ? 'external.testAgain' : 'external.testStart')}</Button>
        </RowActions>
      )}
    </Step>
  );
}

function ChannelStep({ view, onView }: StepProps) {
  const t = useT();
  const id = useId();
  const channels = useActiveStore((s) => s.channels);
  const [picked, setPicked] = useState('');
  const [typed, setTyped] = useState('');
  const [confirming, setConfirming] = useState(false);
  const { busy, error, run } = useRun();
  const options = channels.filter((c) => c.kind === 'standard' && !c.archivedAt && c.name);
  const name = options.find((c) => c.id === picked)?.name ?? null;
  return (
    <Step n={5} title={t('external.step.channel')} done={view.channel !== null} note={t('external.channelNote')}>
      {view.channel ? (
        <div className="flex flex-wrap items-center gap-2">
          <span className="font-medium text-fg">#{view.channel.name}</span>
          <RowActions>
            {confirming ? (<>
              <span className="text-meta text-fg">{t('external.channelEndNote')}</span>
              <Button onClick={() => setConfirming(false)}>{t('external.cancel')}</Button>
              <Button variant="danger" disabled={busy} onClick={() => void run(async () => {
                onView(await getController().externalAgents().endExternalChannel(view.id)); setConfirming(false);
              })}>{t('external.channelEndConfirm')}</Button>
            </>) : <Button testId="external-channel-end" onClick={() => setConfirming(true)}>{t('external.channelEnd')}</Button>}
          </RowActions>
        </div>
      ) : view.canManage && (
        <form className="space-y-3" onSubmit={(e) => {
          e.preventDefault();
          if (!name || typed !== name) return;
          void run(async () => {
            onView(await getController().externalAgents().allowExternalChannel(view.id, { channelId: picked, confirmName: typed }));
            setPicked(''); setTyped('');
          });
        }}>
          <Labeled id={`${id}-c`} label={t('external.channelPick')}>
            <select id={`${id}-c`} className={INPUT} value={picked} onChange={(e) => { setPicked(e.target.value); setTyped(''); }}>
              <option value="">{t('external.channelPickNone')}</option>
              {options.map((c) => <option key={c.id} value={c.id}>#{c.name}</option>)}
            </select>
          </Labeled>
          {name && (<>
            <p role="note" data-testid="external-channel-warning" className="break-keep rounded-row border border-border-strong px-3 py-2 text-fg">
              <b>! {t('external.warnTitle')}</b> {t('external.warnBody', { handle: view.handle })}
            </p>
            <Labeled id={`${id}-t`} label={t('external.channelType', { name })}><input id={`${id}-t`} className={INPUT} autoComplete="off" value={typed} onChange={(e) => setTyped(e.target.value)} /></Labeled>
          </>)}
          <RowActions><Button type="submit" variant="solid" testId="external-channel-allow" disabled={busy || !name || typed !== name} ariaBusy={busy}>{t('external.channelAllow')}</Button></RowActions>
        </form>
      )}
      {error && <RowNote>{error}</RowNote>}
    </Step>
  );
}

const MISSING: Record<'token' | 'webhook' | 'channel', MessageKey> = {
  token: 'external.step.token', webhook: 'external.step.webhook', channel: 'external.step.channel',
};

function PowerStep({ view, onView }: StepProps) {
  const t = useT();
  const { busy, error, run } = useRun();
  const missing = missingToTurnOn(view);
  const flip = (on: boolean) => run(async () => { onView(await getController().externalAgents().switchExternalAgent(view.id, on)); });
  return (
    <Step n={6} title={t('external.step.on')} done={view.state === 'on'} note={t('external.onNote')}>
      <StateMark value={view} />
      {view.state !== 'on' && view.canManage && missing.length > 0 && (
        <p data-testid="external-on-missing" className="text-meta text-fg">{t('external.onMissing', { steps: missing.map((m) => t(MISSING[m])).join(', ') })}</p>
      )}
      {view.state !== 'on' && view.canManage && missing.length === 0 && view.test?.status !== 'answered' && (
        <p className="text-meta text-fg">! {t('external.onUntested')}</p>
      )}
      {error && <RowNote>{error}</RowNote>}
      <RowActions>
        {view.state !== 'off' && <Button testId="external-off" disabled={busy} onClick={() => void flip(false)}>{t('external.off')}</Button>}
        {view.state !== 'on' && view.canManage && <Button variant="solid" testId="external-on" disabled={busy || missing.length > 0} onClick={() => void flip(true)}>{t('external.on')}</Button>}
      </RowActions>
    </Step>
  );
}

/**
 * 「AI 연결」의 API 키(설정 10판) — 한곳에서 넣고, 쓸 에이전트를 고르고, 바꾸고, 지운다.
 *
 * - 서버 길은 `/exec/keys*`(0.5.616~)다. 그 길이 없는 서버(`execKeys()` 가 null)에서는 에이전트 하나를 골라 에이전트마다 넣는 옛 길로
 *   넣고, 넣은 키의 목록은 그 에이전트의 설정에 있다고 말한다.
 * - 저장된 키는 주인만 다룬다 — 서버가 내 것만 준다. 남의 키는 관리자에게도 오지 않는다.
 * - 값: 칸은 `password` 이고 보내는 순간 비운다. 끝 글자도 그리지 않는다. 오류 글에 서버 문장이나 값을 싣지 않는다.
 * - 처음 쓰는 서비스의 키를 주면 그 에이전트가 받은 비밀 허락이 멈춘다. 몇 개인지 먼저 서버에 묻고, 그 답이 없으면 줄 수 없다.
 */
import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode, type RefObject } from 'react';

import type { AgentView } from '@harkroom/shared';
import type { Translate } from '../../i18n';
import { useT } from '../../i18n/useT';
import { ApiError, type ExecKeyCustom, type ExecKeyImpact, type ExecKeyRow } from '../../lib/api';
import { keyValueOk, modelOk, parseEnvLines } from '../../lib/execKeyEnv';
import { lacksKeyDevice, useKeyDevice, useKeyDeviceChoice } from '../../lib/useKeyDevice';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import { useNames } from './accountNames';
import { effortOk, FetchModels, LineModelFields, useKeyModels } from './LineModel';
import { EditExecKeyForm } from './EditExecKeyForm';
import { useExtraHarnesses } from '../../lib/extraHarnesses';
import { GrokCliRow, useGrokCli } from './GrokCli';
import { BadMark, CUSTOM_KEY_HARNESSES, customUrlOk, EnvNote, KeyInput, keyAddFailed, keyFailReason, openProviders, providerLabel, providersFor } from './ExecKeyForms';
import { DeletedKeys, KeyUsageCard, KeyUsageFoot, KeyUsageHead } from './KeyUsage';
import { Menu } from '../Menu';
import { Button } from './primitives';
import { ChoiceSeg, ConfirmBand, Mark, RowActions, RowNote, SettingRow, Tag } from './rows';
import type { KeyUsageState } from './useKeyUsage';

export type KeysState =
  | { kind: 'loading' } | { kind: 'error' }
  /** 손님처럼 키를 둘 수 없는 사람 — 넣기도 목록도 그리지 않는다. */
  | { kind: 'denied' }
  /** 한곳에서 다루는 길이 없는 서버. */
  | { kind: 'old' }
  | { kind: 'ready'; keys: ExecKeyRow[] };

export function useExecKeys(): { state: KeysState; reload(): Promise<void>; /** 뒤에서 다시 읽기 — 못 읽으면 보이던 목록을 그대로 둔다. */ refresh(): Promise<void> } {
  const [state, setState] = useState<KeysState>({ kind: 'loading' });
  const seq = useRef(0);
  const read = useCallback(async (quiet: boolean) => {
    const mine = ++seq.current;
    let next: KeysState;
    try {
      const keys = await getController().api.execKeys();
      next = keys === null ? { kind: 'old' } : { kind: 'ready', keys };
    } catch (e) {
      next = { kind: e instanceof ApiError && e.status === 403 ? 'denied' : 'error' };
    }
    if (mine === seq.current) setState((prev) => (quiet && prev.kind === 'ready' && next.kind === 'error' ? prev : next));
  }, []);
  const reload = useCallback(() => read(false), [read]);
  const refresh = useCallback(() => read(true), [read]);
  useEffect(() => { void reload(); return () => { seq.current += 1; }; }, [reload]);
  return { state, reload, refresh };
}

/** 줄 이름 — 회사 키는 회사 이름, 직접 정한 주소는 그 호스트. */
export function keyTitle(k: Pick<ExecKeyRow, 'provider' | 'baseUrl' | 'name'>, t: Translate): string {
  if (k.provider === 'anthropic' || k.provider === 'openai' || k.provider === 'xai') return t('aiKeys.titleProvider', { provider: providerLabel(k.provider, t) });
  try { return t('aiKeys.titleHost', { host: new URL(k.baseUrl).host }); } catch { return k.name; }
}

/** 서버가 지은 이름(`API key · … · 1a2b3c4d`)의 끝 글자 — 비밀 id 에서 온 것이라 키 값과 무관하다. */
const keyTag = (k: Pick<ExecKeyRow, 'id' | 'name'>): string => / · ([0-9a-f]{8})$/.exec(k.name)?.[1] ?? k.id.slice(0, 8);

/** 목록 안에서 서로 다른 이름. 같은 제목이 둘 이상일 때만 이름표를 붙인다 — 지우기는 되돌릴 수 없어 어느 키인지 갈려야 한다. */
export function keyTitles(keys: readonly ExecKeyRow[], t: Translate): string[] {
  const plain = keys.map((k) => keyTitle(k, t));
  return keys.map((k, i) => (plain.filter((x) => x === plain[i]).length > 1 ? t('aiKeys.titleTagged', { title: plain[i]!, tag: keyTag(k) }) : plain[i]!));
}

/** 거절 → 까닭. 한곳에서 다루는 길에서만 나오는 것을 먼저 보고 나머지는 있던 말을 쓴다. */
function centralFail(err: unknown, t: Translate): string {
  if (err instanceof ApiError) {
    if (err.code === 'too_many_saved_keys') return t('aiKeys.fail.savedFull');
    if (err.code === 'device_gate_off') return t('aiKeys.fail.gateOff');
    if (err.status === 403) return t('aiKeys.fail.forbidden');
    if (err.status === 409 && err.code !== 'too_many_keys') return t('aiKeys.fail.changed');
  }
  return keyFailReason(err, t);
}

/** 서버 답을 못 받았거나 서버 안에서 깨졌다 — 일이 됐는지 안 됐는지 모른다. */
const unsure = (err: unknown): boolean => !(err instanceof ApiError) || err.status >= 500;

type Impact = { kind: 'loading' } | { kind: 'error' } | { kind: 'ready'; rows: ExecKeyImpact[] };

/** `ask` 가 바뀔 때마다 다시 묻는다. 늦게 온 앞 답은 버린다 — 다른 서비스의 수를 보고 고르게 하지 않는다. */
function useImpact(key: string, ask: () => Promise<ExecKeyImpact[]>): { impact: Impact; retry(): void } {
  const [got, setGot] = useState<{ key: string; impact: Impact }>({ key, impact: { kind: 'loading' } });
  const [again, setAgain] = useState(0);
  const askRef = useRef(ask);
  askRef.current = ask;
  useEffect(() => {
    let live = true;
    setGot({ key, impact: { kind: 'loading' } });
    askRef.current().then(
      (rows) => { if (live) setGot({ key, impact: { kind: 'ready', rows } }); },
      () => { if (live) setGot({ key, impact: { kind: 'error' } }); },
    );
    return () => { live = false; };
  }, [key, again]);
  return { impact: got.key === key ? got.impact : { kind: 'loading' }, retry: () => setAgain((n) => n + 1) };
}

/** 에이전트마다 고른 모델·effort. */
type LinePick = { model: string; effort: string };
type LinePicks = Readonly<Record<string, LinePick>>;
const NO_PICK: LinePick = { model: '', effort: '' };
const pickOk = (p: LinePick) => p.model.trim() !== '' && modelOk(p.model) && effortOk(p.effort);
/** 연결마다 모델을 고르는 서버인가. 에이전트가 없으면 알 수 없고, 고를 것도 없다. */
const lineModelsOf = (impact: Impact) => impact.kind === 'ready' && impact.rows.some((r) => r.lineModels === true);

/** 넣은 키를 쓸 에이전트마다 모델을 적는다. 못 적은 에이전트를 돌려준다 — 키는 이미 저장됐고, 그 줄은 모델을 고를 때까지 건너뛴다. */
async function saveLineModels(credentialId: string, agentIds: readonly string[], picks: LinePicks): Promise<string[]> {
  const missed: string[] = [];
  for (const id of agentIds) {
    const p = picks[id] ?? NO_PICK;
    try { await getController().api.setLineModel(id, credentialId, p.model.trim(), p.effort.trim() || null); } catch { missed.push(id); }
  }
  return missed;
}

/** 쓸 에이전트 고르기. 처음 쓰는 서비스면 멈출 비밀 수를 줄마다 적고, 고르면 아래에 풀어 쓴다. */
function AgentChecks({ impact, picked, onToggle, onRetry, disabled, label, current = [], models }: {
  impact: Impact; picked: ReadonlySet<string>; onToggle(id: string): void; onRetry(): void; disabled: boolean; label: string;
  /** 지금 쓰는 에이전트 — 생길 일을 못 읽었을 때도 여기서 빼기는 할 수 있다. */
  current?: readonly string[];
  /** 고른 에이전트마다 모델 칸을 연다 — 직접 정한 주소의 키를 새로 줄 때. `list` 는 받은 모델 이름이다. */
  models?: { list: string[] | undefined; picks: LinePicks; onPick(id: string, next: LinePick): void };
}) {
  const t = useT();
  const nameOf = useNames();
  if (impact.kind === 'loading') return <p role="status" className="text-meta text-fg-muted">{t('aiKeys.agents.loading')}</p>;
  if (impact.kind === 'error') {
    return (
      <>
        <div role="alert" data-testid="ai-key-impact-error" className="flex flex-wrap items-center gap-2 text-meta text-danger">
          <span>{t(current.length > 0 ? 'aiKeys.agents.failedEdit' : 'aiKeys.agents.failed')}</span><Button onClick={onRetry}>{t('common.retry')}</Button>
        </div>
        {current.length > 0 && (
          <div role="group" aria-label={label} className="mt-2 max-h-64 divide-y divide-border overflow-y-auto rounded-row border border-border">
            {[...current].sort((a, b) => nameOf(a).localeCompare(nameOf(b))).map((id) => (
              <label key={id} data-testid={`ai-key-agent-${id}`} className="flex cursor-pointer items-center gap-2.5 px-3 py-2">
                <input type="checkbox" className="size-4 shrink-0 accent-fg" checked={picked.has(id)} disabled={disabled} onChange={() => onToggle(id)} />
                <span className="min-w-0 font-medium text-fg [overflow-wrap:anywhere]">{nameOf(id)}</span>
              </label>
            ))}
          </div>
        )}
      </>
    );
  }
  if (impact.rows.length === 0) return <p className="text-meta text-fg-muted">{t('aiKeys.agents.none')}</p>;
  const rows = [...impact.rows].sort((a, b) => nameOf(a.agentId).localeCompare(nameOf(b.agentId)));
  const fresh = rows.filter((r) => r.newHarness !== null && !r.has && picked.has(r.agentId));
  const stops = fresh.filter((r) => r.secretsToSuspend > 0);
  return (
    <>
      <div role="group" aria-label={label} className="max-h-64 divide-y divide-border overflow-y-auto rounded-row border border-border">
        {rows.map((r) => (
          <div key={r.agentId}>
          <label data-testid={`ai-key-agent-${r.agentId}`} className="flex cursor-pointer flex-wrap items-center gap-x-2.5 gap-y-0.5 px-3 py-2">
            <input type="checkbox" className="size-4 shrink-0 accent-fg" checked={picked.has(r.agentId)} disabled={disabled} onChange={() => onToggle(r.agentId)} />
            <span className="min-w-0 font-medium text-fg [overflow-wrap:anywhere]">{nameOf(r.agentId)}</span>
            {r.newHarness !== null && !r.has && r.secretsToSuspend > 0
              ? <Mark kind="attention">{t('aiKeys.agents.stops', { count: r.secretsToSuspend })}</Mark>
              : <span className="text-meta text-fg-muted">{t(r.has ? 'aiKeys.agents.has' : r.newHarness === null ? 'aiKeys.agents.already' : 'aiKeys.agents.first')}</span>}
          </label>
          {models && !r.has && picked.has(r.agentId) && (() => {
            const pick = models.picks[r.agentId] ?? NO_PICK;
            return (
              <div data-testid={`ai-key-agent-model-${r.agentId}`} className="space-y-1 px-3 pb-2.5 pl-9">
                <LineModelFields name={nameOf(r.agentId)} model={pick.model} effort={pick.effort} disabled={disabled}
                  models={models.list?.map((id) => ({ id }))}
                  onModel={(model) => models.onPick(r.agentId, { ...pick, model })} onEffort={(effort) => models.onPick(r.agentId, { ...pick, effort })} />
                {pick.model.trim() === '' && <p className="text-meta font-medium text-warning">! {t('lineModel.needs')}</p>}
              </div>
            );
          })()}
          </div>
        ))}
      </div>
      {stops.length > 0 && (
        <div role="status" data-testid="ai-key-stops" className="mt-2 break-keep rounded-row bg-surface-sunken px-3 py-2">
          <div className="font-medium text-fg [overflow-wrap:anywhere]">{t('aiKeys.agents.stopsTitle', { names: stops.map((r) => nameOf(r.agentId)).join(', ') })}</div>
          <div className="text-meta text-fg-muted">{t('aiKeys.agents.stopsNote')}</div>
        </div>
      )}
    </>
  );
}

const field = 'mt-1 w-full min-h-9 min-w-0 rounded-row border border-border-strong bg-field px-2.5 py-1.5 text-body text-fg placeholder:text-fg-subtle aria-invalid:border-danger';

function FormRow({ label, htmlFor, children }: { label: string; htmlFor?: string; children: ReactNode }) {
  return (
    <div className="grid gap-x-4 gap-y-1 px-3.5 py-3 sm:grid-cols-[9rem_minmax(0,1fr)]">
      {htmlFor ? <label htmlFor={htmlFor} className="font-medium text-fg">{label}</label> : <span className="font-medium text-fg">{label}</span>}
      <div className="min-w-0 break-keep">{children}</div>
    </div>
  );
}

export type Service = 'anthropic' | 'openai' | 'xai' | 'custom';

/** 넣은 결과 — 부모가 목록 위에 한 줄로 세운다. */
export interface KeyAdded { title: string; agents: number; suspended: number; agentId?: string; /** 줬지만 쓸 기기가 안 적힌 에이전트 */ noDevice?: string[]; /** 모델을 적지 못한 에이전트 이름. */ modelMissed?: string }

export function AddKeyPanel({ central, initial = 'anthropic', onClose, onUnsure, onAdded }: { central: boolean; /** 열 때 골라 둘 서비스. */ initial?: Service; onClose(): void; /** 저장됐는지 모른다 — 목록을 다시 읽어 보게 한다. */ onUnsure(): void; onAdded(done: KeyAdded): void }) {
  const t = useT();
  const nameOf = useNames();
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const meId = useActiveStore((s) => s.me?.id);
  const device = useKeyDevice();
  const canChoose = useKeyDeviceChoice();
  const [service, setService] = useState<Service>(initial);
  const extraOn = useExtraHarnesses();
  const grok = useGrokCli(service === 'xai');
  const [baseUrl, setBaseUrl] = useState('');
  const [model, setModel] = useState('');
  const [envText, setEnvText] = useState('');
  const [value, setValue] = useState('');
  const [picks, setPicks] = useState<LinePicks>({});
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const root = useRef<HTMLFormElement>(null);
  useEffect(() => {
    root.current?.scrollIntoView?.({ block: 'nearest' });
    root.current?.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]')?.focus({ preventScroll: true });
  }, []);

  const { impact, retry } = useImpact(central ? service : 'old', () => (central ? getController().api.execKeyImpactOfProvider(service) : Promise.resolve([])));

  // 옛 서버: 에이전트 하나를 고르고, 그 에이전트의 하네스로 쓸 수 있는 서비스만 받는다.
  const [agents, setAgents] = useState<AgentView[] | null | 'error'>(null);
  const loadAgents = useCallback(() => {
    setAgents(null);
    Promise.resolve().then(() => getController().listAgents()).then(
      (all) => setAgents(all.filter((a) => a.ownerAccountId === meId && !a.deleted)),
      () => setAgents('error'),
    );
  }, [meId]);
  useEffect(() => { if (!central) loadAgents(); }, [central, loadAgents]);
  const fits = Array.isArray(agents)
    ? agents.filter((a) => (service === 'custom' ? CUSTOM_KEY_HARNESSES.includes(a.harness) : providersFor(a.harness).some((p) => p.id === service)))
      .sort((a, b) => nameOf(a.id).localeCompare(nameOf(b.id)))
    : [];
  const [oneAgent, setOneAgent] = useState('');
  const target = fits.some((a) => a.id === oneAgent) ? oneAgent : '';

  const custom = service === 'custom';
  const { env, problems: envProblems } = parseEnvLines(custom ? envText : '');
  const envBad = envProblems.length > 0;
  // 새 서버는 키가 아니라 에이전트의 연결 줄에 모델을 적는다. 옛 서버에서는 지금처럼 키에 적는다.
  const lineModels = custom && central && lineModelsOf(impact);
  const keyModel = custom && !lineModels && !(central && impact.kind !== 'ready');
  const modelBad = keyModel && !modelOk(model);
  const keyBad = !keyValueOk(value);
  const urlBad = custom && baseUrl.trim() !== '' && !customUrlOk(baseUrl);
  // 고른 뒤 서비스를 바꾸면 영향이 달라진다 — 새 답이 올 때까지 줄 수 없다.
  const chosen = impact.kind === 'ready' ? impact.rows.filter((r) => picked.has(r.agentId)).map((r) => r.agentId) : [];
  const waiting = central && picked.size > 0 && impact.kind !== 'ready';
  const needModel = lineModels && impact.kind === 'ready' ? impact.rows.filter((r) => !r.has && picked.has(r.agentId)).map((r) => r.agentId) : [];
  const linesOk = needModel.every((id) => pickOk(picks[id] ?? NO_PICK));
  const { got, fetch: fetchModels } = useKeyModels(custom ? baseUrl : '', custom ? value : '');
  const [kept, setKept] = useState<string[] | undefined>(undefined);
  // 보내면 키 칸이 비어 받은 목록도 버려진다 — 실패해 다시 고를 때를 위해 이름만 남긴다.
  useEffect(() => { if (got.kind === 'ready') setKept(got.models); }, [got]);
  useEffect(() => { setKept(undefined); }, [baseUrl, service]);
  const ready = !busy && value.trim() !== '' && !keyBad && (!custom || (isAdmin && customUrlOk(baseUrl) && !modelBad && !envBad)) && !waiting && linesOk && (central || target !== '');

  const toggle = (id: string) => setPicked((cur) => { const next = new Set(cur); if (!next.delete(id)) next.add(id); return next; });
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    const sent = value.trim();
    // 보내는 순간 칸을 비운다 — 되든 안 되든 값이 화면에 남지 않는다.
    const list = got.kind === 'ready' ? got : null;
    setValue(''); setBusy(true); setFailed(null);
    const to: string | ExecKeyCustom = custom ? { baseUrl: baseUrl.trim(), model: keyModel ? model.trim() || undefined : undefined, env } : service;
    const title = keyTitle({ provider: service, baseUrl: baseUrl.trim(), name: '' }, t);
    try {
      const api = getController().api;
      if (central) {
        const made = await api.enterExecKey(to, sent, chosen, device);
        // 목록 적기는 곁들이다 — 못 적으면 다음 턴에 오퍼레이터가 받는다.
        if (list) await api.saveExecKeyModels(made.id, list.baseUrl, list.models).catch(() => false);
        const missed = await saveLineModels(made.id, needModel, picks);
        onAdded({ title, agents: made.agents.length, suspended: made.agents.reduce((n, g) => n + g.grantsSuspended, 0),
          noDevice: canChoose ? made.agents.filter(lacksKeyDevice).map((g) => g.agentId) : [],
          ...(missed.length > 0 && { modelMissed: missed.map(nameOf).join(', ') }) });
      } else {
        const made = await api.enterAgentExecKey(target, to, sent, undefined, device);
        onAdded({ title, agents: 1, suspended: 0, agentId: target, noDevice: canChoose && lacksKeyDevice(made) ? [target] : [] });
      }
    } catch (err) {
      if (unsure(err)) { setFailed(t(central ? 'aiKeys.add.unsure' : 'aiKeys.add.unsureOld')); onUnsure(); }
      else setFailed(keyAddFailed(err, central ? centralFail(err, t) : keyFailReason(err, t), t));
      setBusy(false);
    }
  };

  return (
    <form ref={root} data-testid="ai-key-add" onSubmit={(e) => void submit(e)}
      onKeyDown={(e) => { if (e.key === 'Escape' && !busy) { e.preventDefault(); e.stopPropagation(); onClose(); } }}
      className="mb-6 divide-y divide-border rounded-card border border-border bg-surface-raised">
      <h3 className="px-3.5 py-3 font-semibold text-fg">{t('aiKeys.add.title')}</h3>
      <FormRow label={t('aiKeys.service')}>
        <ChoiceSeg<Service> label={t('aiKeys.service')} value={service} onChange={(v) => { if (busy || v === service) return; setService(v); setFailed(null);
          // 가려진 칸이라 앞 서비스의 키가 남은 줄 모른다 — 다른 회사로 보내지 않게 비운다.
          setValue(''); }}
          options={[
            ...openProviders(extraOn).map((p) => ({ value: p.id as Service, label: providerLabel(p.id, t) })),
            // 직접 정한 주소는 관리자만 — 서버도 거절한다. 못 고르는 단추를 두지 않고 아래에 말로 적는다.
            ...(isAdmin ? [{ value: 'custom' as Service, label: t('aiKeys.custom') }] : []),
          ]} />
        <p className="mt-1.5 text-meta text-fg-muted">{t(custom ? 'aiKeys.customNote' : isAdmin ? 'aiKeys.serviceNote' : 'aiKeys.serviceNoteMember')}</p>
        {service === 'xai' && <p className="mt-1 text-meta text-fg-muted">{t('grok.keyNote')}</p>}
      </FormRow>
      {service === 'xai' && <GrokCliRow cli={grok} quiet />}
      {custom && (
        <>
          <FormRow label={t('execKey.custom.baseUrl')} htmlFor="ai-key-url">
            <input id="ai-key-url" type="url" className={field} value={baseUrl} disabled={busy} placeholder="https://" autoComplete="off" spellCheck={false}
              aria-invalid={urlBad} aria-describedby="ai-key-url-note" onChange={(e) => setBaseUrl(e.target.value)} />
            <p id="ai-key-url-note" className={`mt-1 text-meta ${urlBad ? 'text-danger' : 'text-fg-muted'}`}>{urlBad && <BadMark />}{t(urlBad ? 'execKey.custom.baseUrlBad' : 'aiKeys.customUrlNote')}</p>
          </FormRow>
          {keyModel && <FormRow label={t('execKey.custom.model')} htmlFor="ai-key-model">
            <input id="ai-key-model" className={field} value={model} disabled={busy} autoComplete="off" spellCheck={false}
              aria-invalid={modelBad} aria-describedby="ai-key-model-note" onChange={(e) => setModel(e.target.value)} />
            <p id="ai-key-model-note" className={`mt-1 text-meta ${modelBad ? 'text-danger' : 'text-fg-muted'}`}>{modelBad && <BadMark />}{t(modelBad ? 'execKey.custom.modelBad' : 'execKey.custom.modelHint')}</p>
          </FormRow>}
          <FormRow label={t('execKey.custom.env')} htmlFor="ai-key-env">
            <textarea id="ai-key-env" rows={3} className={`font-mono ${field}`} value={envText} disabled={busy} placeholder={t('aiKeys.envPlaceholder')} spellCheck={false}
              aria-invalid={envBad} aria-describedby="ai-key-env-note" onChange={(e) => setEnvText(e.target.value)} />
            <EnvNote id="ai-key-env-note" problems={envProblems} hint={t('aiKeys.envNote')} hintClass="text-fg-muted" />
          </FormRow>
        </>
      )}
      <FormRow label={t('execKey.key')} htmlFor="ai-key-value">
        <KeyInput id="ai-key-value" value={value} onChange={setValue} disabled={busy} invalid={keyBad} describedBy="ai-key-value-note" />
        <p id="ai-key-value-note" className={`mt-1 text-meta ${keyBad ? 'text-danger' : 'text-fg-muted'}`}>{keyBad && <BadMark />}{t(keyBad ? 'execKey.keyBad' : 'aiKeys.valueNote')}</p>
      </FormRow>
      {central ? (
        <FormRow label={t('aiKeys.agents')}>
          {lineModels && (
            <div className="mb-2 space-y-1">
              <p className="text-meta text-fg-muted">{t('lineModel.agentsNote')}</p>
              <FetchModels got={got} onFetch={fetchModels} disabled={busy || !customUrlOk(baseUrl) || value.trim() === '' || keyBad} />
            </div>
          )}
          <AgentChecks impact={impact} picked={picked} onToggle={toggle} onRetry={retry} disabled={busy} label={t('aiKeys.agents')}
            models={lineModels ? { list: got.kind === 'ready' ? got.models : kept, picks, onPick: (id, next) => setPicks((cur) => ({ ...cur, [id]: next })) } : undefined} />
          <p className="mt-1.5 text-meta text-fg-muted">{t(picked.size > 0 ? 'aiKeys.agents.note' : 'aiKeys.agents.noneNote')}</p>
        </FormRow>
      ) : (
        <FormRow label={t('aiKeys.oneAgent')} htmlFor="ai-key-one-agent">
          {agents === 'error'
            ? <div role="alert" className="flex items-center gap-2 text-meta text-danger">{t('aiKeys.agents.failed')} <Button onClick={loadAgents}>{t('common.retry')}</Button></div>
            : (
              <select id="ai-key-one-agent" className={field} value={target} disabled={busy || agents === null} onChange={(e) => setOneAgent(e.target.value)}>
                <option value="">{t(agents === null ? 'aiKeys.agents.loading' : fits.length === 0 ? 'aiKeys.oneAgentNone' : 'aiKeys.oneAgentPick')}</option>
                {fits.map((a) => <option key={a.id} value={a.id}>{nameOf(a.id)}</option>)}
              </select>
            )}
          <p className="mt-1 text-meta text-fg-muted">{t('aiKeys.oneAgentNote')}</p>
        </FormRow>
      )}
      <div className="flex flex-wrap items-center justify-end gap-2 px-3.5 py-3">
        {failed && <RowNote testId="ai-key-add-failed" className="mr-auto min-w-0 flex-[1_1_260px]">{failed}</RowNote>}
        <Button disabled={busy} onClick={onClose}>{t('execKey.cancel')}</Button>
        <Button type="submit" variant="solid" disabled={!ready} ariaBusy={busy} testId="ai-key-submit">
          {!central ? t('execKey.add.submit') : picked.size > 0 ? t('aiKeys.add.give', { count: picked.size }) : t('aiKeys.add.onlyKey')}
        </Button>
      </div>
    </form>
  );
}

/** 줬지만 쓸 기기가 안 적혔다 — 기기 id 가 없는 곳(브라우저·폰)에서 주면 이렇게 된다. */
export function NoDeviceNote({ agentIds }: { agentIds: readonly string[] }) {
  const t = useT();
  const nameOf = useNames();
  return <p role="status" data-testid="ai-key-no-device" className="break-keep [overflow-wrap:anywhere]"><Mark kind="attention">{t('aiKeys.noDevice', { names: agentIds.map(nameOf).join(', ') })}</Mark></p>;
}

/** 에이전트 설정의 「쓰는 차례」로 가는 링크들. 여는 길이 없는 화면이면 그리지 않는다. */
export function AgentLinks({ ids, onOpenAgent }: { ids: readonly string[]; onOpenAgent?: (agentId: string) => void }) {
  const t = useT();
  const nameOf = useNames();
  return onOpenAgent ? ids.map((id) => (
    <button key={id} type="button" className="rounded-row text-meta text-link hover:underline" onClick={() => onOpenAgent(`${id}#run`)}>{t('aiKeys.added.open', { name: nameOf(id) })}</button>
  )) : null;
}

/** 저장된 키 한 줄. */
function KeyLine({ k, title, tag, marked, usage, onChanged, onDeleting, onOpenAgent }: { onOpenAgent?: (agentId: string) => void; k: ExecKeyRow; title: string; tag?: ReactNode; marked: boolean; usage: KeyUsageState | null; onChanged(): Promise<void>; onDeleting(id: string, title: string | null): void }) {
  const t = useT();
  const nameOf = useNames();
  const [open, setOpen] = useState<'agents' | 'edit' | 'delete' | null>(null);
  const [note, setNote] = useState<{ ok: boolean; text: string; noDevice?: string[] } | null>(null);
  const [busy, setBusy] = useState(false);
  const show = (next: typeof open) => { setNote(null); setOpen((cur) => (cur === next ? null : next)); };
  const actions = useRef<HTMLSpanElement>(null);
  /** 닫으면 포커스를 연 버튼으로 돌려준다. */
  const close = () => {
    if (open) (actions.current?.querySelector<HTMLElement>(`[data-opens="${open}"] button`) ?? actions.current?.querySelector<HTMLElement>('button'))?.focus();
    setOpen(null);
  };
  const users = k.agentIds.map(nameOf).sort((a, b) => a.localeCompare(b));
  const remove = async () => {
    setBusy(true); setNote(null);
    onDeleting(k.id, title);
    try { await getController().api.deleteExecKey(k.id); await onChanged(); }
    catch (e) {
      const unknown = unsure(e);
      setNote({ ok: false, text: unknown ? t('aiKeys.delete.unsure') : t('aiKeys.delete.failed', { reason: centralFail(e, t) }) });
      // 지워졌으면 다시 읽은 목록에서 이 줄이 사라진다.
      if (unknown) await onChanged();
      else onDeleting(k.id, null);
      setBusy(false);
    }
  };
  const below = open || note ? (
    <div className="space-y-2">
      {open === 'agents' && <EditAgents k={k} title={title} onClose={close} onDone={(text, ok, noDevice) => { setNote({ ok, text, noDevice }); if (ok) close(); return onChanged(); }} />}
      {open === 'edit' && <EditExecKeyForm credentialId={k.id} marked={marked} title={title} replaceOnly={(v) => getController().api.replaceExecKey(k.id, v)} onClose={close}
        onUnsure={() => void onChanged()} onSaved={() => { close(); setNote({ ok: true, text: t('execKey.edit.done') }); void onChanged(); }} />}
      {open === 'delete' && (
        <ConfirmBand label={t('aiKeys.delete.title', { name: title })} testId={`ai-key-delete-${k.id}`} actions={<>
          <Button disabled={busy} onClick={() => setOpen(null)}>{t('claudeAccounts.removeDialog.keep')}</Button>
          <Button variant="danger" disabled={busy} ariaBusy={busy} onClick={() => void remove()}>{t('aiKeys.delete')}</Button>
        </>}>
          <b>{t('aiKeys.delete.title', { name: title })}</b>{' '}
          {users.length > 0 ? t('aiKeys.delete.used', { names: users.join(', ') }) : t('aiKeys.delete.unused')}
        </ConfirmBand>
      )}
      {note && <RowNote ok={note.ok} testId={`ai-key-note-${k.id}`}>{note.text}</RowNote>}
      {note?.noDevice && note.noDevice.length > 0 && (
        <div className="space-y-1">
          <NoDeviceNote agentIds={note.noDevice} />
          <div className="flex flex-wrap gap-x-3 gap-y-1"><AgentLinks ids={note.noDevice} onOpenAgent={onOpenAgent} /></div>
        </div>
      )}
    </div>
  ) : undefined;
  if (usage) {
    return (
      <KeyUsageCard testId={`ai-key-${k.id}`} title={title} tags={<>{tag}<Tag>{t('credKind.key')}</Tag></>} users={users}
        row={usage.usage?.keys.find((x) => !x.deleted && x.credentialId === k.id) ?? null} loading={!usage.usage && !usage.failed} now={usage.usage?.now ?? 0}
        menu={<span ref={actions} className="relative block"><Menu placement="bottom" className="right-0" items={[
          { label: t('aiKeys.edit'), onSelect: () => show('agents') },
          { label: t('execKey.edit.open'), onSelect: () => show('edit') },
          { label: t('keyUsage.delete'), tone: 'danger', separatorBefore: true, onSelect: () => show('delete') },
        ]} renderTrigger={(p) => (
          <button {...p} type="button" aria-label={t('keyUsage.actions', { name: title })} className="rounded-row border border-border px-2.5 py-1 font-medium text-fg hover:bg-surface-hover">⋯</button>
        )} /></span>}>
        {users.length === 0 || below ? <>
          {users.length === 0 && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2 pl-6.5">
              <Mark kind="attention">{t('aiKeys.unused')}</Mark>
              <Button ariaLabel={`${title} — ${t('aiKeys.give')}`} onClick={() => show('agents')}>{t('aiKeys.give')}</Button>
            </div>
          )}
          {below}
        </> : undefined}
      </KeyUsageCard>
    );
  }
  return (
    <SettingRow testId={`ai-key-${k.id}`} below={below}
      label={<span className="flex flex-wrap items-center gap-1.5"><span>{title}</span>{tag}<Tag>{t('credKind.key')}</Tag></span>}
      note={users.length > 0 ? t('aiKeys.usedBy', { names: users.join(', ') }) : t('aiKeys.unusedNote')}>
      <RowActions>
        {users.length === 0 && <Mark kind="attention">{t('aiKeys.unused')}</Mark>}
        <span ref={actions} className="contents">
        <span data-opens="agents" className="contents"><Button variant={users.length === 0 ? 'solid' : 'secondary'} ariaLabel={`${title} — ${t(users.length === 0 ? 'aiKeys.give' : 'aiKeys.edit')}`} onClick={() => show('agents')}>
          {t(users.length === 0 ? 'aiKeys.give' : 'aiKeys.edit')}
        </Button></span>
        <span data-opens="edit" className="contents"><Button ariaLabel={t('execKey.edit.title', { name: title })} onClick={() => show('edit')}>{t('execKey.edit.open')}</Button></span>
        </span>
        <Button variant="danger" ariaLabel={`${title} — ${t('aiKeys.delete')}`} onClick={() => show('delete')}>{t('aiKeys.delete')}</Button>
      </RowActions>
    </SettingRow>
  );
}

/** 칸이 열리면 포커스를 그 칸으로 — 첫 입력이 있으면 그것, 아직 없으면 칸 자체. */
function useFocusIn<T extends HTMLElement = HTMLDivElement>(): RefObject<T | null> {
  const el = useRef<T>(null);
  useEffect(() => { (el.current?.querySelector<HTMLElement>('input') ?? el.current)?.focus(); }, []);
  return el;
}

function EditAgents({ k, title, onClose, onDone }: { k: ExecKeyRow; title: string; onClose(): void; onDone(text: string, ok: boolean, noDevice: string[]): Promise<void> }) {
  const t = useT();
  const nameOf = useNames();
  const device = useKeyDevice();
  const canChoose = useKeyDeviceChoice();
  const { impact, retry } = useImpact(k.id, () => getController().api.execKeyImpactOfKey(k.id));
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set(k.agentIds));
  const [picks, setPicks] = useState<LinePicks>({});
  const [busy, setBusy] = useState(false);
  const toggle = (id: string) => setPicked((cur) => { const next = new Set(cur); if (!next.delete(id)) next.add(id); return next; });
  const add = [...picked].filter((id) => !k.agentIds.includes(id));
  const drop = k.agentIds.filter((id) => !picked.has(id));
  const lineModels = k.provider === 'custom' && lineModelsOf(impact);
  const [list, setList] = useState<string[] | undefined>(undefined);
  // 저장된 목록을 읽을 뿐 제공사를 부르지 않는다. 못 읽으면 직접 적는다.
  useEffect(() => {
    if (!lineModels) return;
    let live = true;
    Promise.resolve().then(() => getController().api.execKeyModels(k.id)).then((m) => { if (live && m && m.models.length > 0) setList(m.models); }, () => undefined);
    return () => { live = false; };
  }, [lineModels, k.id]);
  // 에이전트마다 넣은 키는 마지막 에이전트에서 빼면 서버가 키까지 지운다.
  // 생길 일을 모르면 새로 줄 수 없다. 빼기만 하는 것은 된다.
  const canSave = add.length + drop.length > 0 && (impact.kind === 'ready' || (impact.kind === 'error' && add.length === 0))
    && (!lineModels || add.every((id) => pickOk(picks[id] ?? NO_PICK)));
  const root = useFocusIn();
  const losesKey = !k.kept && k.agentIds.length > 0 && picked.size === 0;
  const save = async () => {
    setBusy(true);
    const api = getController().api;
    let suspended = 0;
    let missed: string[] = [];
    let at = '';
    const noDevice: string[] = [];
    try {
      // 주기를 먼저 한다 — 빼기를 먼저 하면 옮기는 사이 쓰는 에이전트가 없어져 키가 지워질 수 있다.
      for (const id of add) {
        at = id;
        const given = await api.giveExecKey(k.id, id, device);
        suspended += given.grantsSuspended;
        if (canChoose && lacksKeyDevice(given)) noDevice.push(id);
        if (lineModels) missed = [...missed, ...await saveLineModels(k.id, [id], picks)];
      }
      for (const id of drop) { at = id; await api.disallowAgentExecCredential(id, k.id); }
    } catch (e) {
      await onDone(t('aiKeys.agents.saveFailed', { name: nameOf(at), reason: centralFail(e, t) }), false, noDevice);
      setBusy(false);
      return;
    }
    if (missed.length > 0) { await onDone(t('lineModel.addPartial', { names: missed.map(nameOf).join(', ') }), false, noDevice); setBusy(false); return; }
    await onDone(suspended > 0 ? t('aiKeys.agents.savedStopped', { count: suspended }) : t('aiKeys.agents.saved'), true, noDevice);
  };
  return (
    <div ref={root} tabIndex={-1} role="group" aria-label={t('aiKeys.agents.editTitle', { name: title })} data-testid={`ai-key-agents-${k.id}`}
      onKeyDown={(e) => { if (e.key === 'Escape' && !busy) { e.preventDefault(); e.stopPropagation(); onClose(); } }} className="outline-none rounded-row bg-surface-sunken px-3 py-2.5">
      <div className="mb-2 break-keep text-fg"><b>{t('aiKeys.agents.editTitle', { name: title })}</b> {t(k.agentIds.length > 0 ? 'aiKeys.agents.editNote' : 'aiKeys.agents.giveNote')}</div>
      <div className="bg-surface-raised"><AgentChecks impact={impact} picked={picked} onToggle={toggle} onRetry={retry} disabled={busy} current={k.agentIds} label={t('aiKeys.agents')}
        models={lineModels ? { list, picks, onPick: (id, next) => setPicks((cur) => ({ ...cur, [id]: next })) } : undefined} /></div>
      {losesKey && <p role="status" data-testid="ai-key-loses" className="mt-2"><Mark kind="attention">{t('aiKeys.agents.losesKey')}</Mark></p>}
      <div className="mt-2.5 flex justify-end gap-2">
        <Button disabled={busy} onClick={onClose}>{t('execKey.cancel')}</Button>
        <Button variant={losesKey ? 'danger' : 'solid'} ariaBusy={busy} disabled={busy || !canSave} onClick={() => void save()}>
          {t(losesKey ? 'aiKeys.agents.saveAndDelete' : 'aiKeys.agents.save')}
        </Button>
      </div>
    </div>
  );
}

/** `usage` 가 있으면 「API 키 사용량」 칸(시안 v2)으로, 없으면(기능이 없거나 꺼진 서버) 앞 모습의 줄로 선다. */
export function KeyLines({ keys, tagOf, marked, usage = null, onChanged, onDeleting, onOpenAgent }: { /** 에이전트 설정을 연다 — 쓸 기기를 골라야 할 때의 링크. */ onOpenAgent?: (agentId: string) => void; keys: ExecKeyRow[]; /** 이름 옆의 회사·개인 표시 */ tagOf?(id: string): ReactNode; /** 그 표시가 있나 */ marked?(id: string): boolean; usage?: KeyUsageState | null; onChanged(): Promise<void>; /** 지우기를 보냈다 — 그 줄이 목록에서 사라지면 부모가 지워졌다고 말한다. title 이 null 이면 못 지운 것이라 기다림을 거둔다. */ onDeleting(id: string, title: string | null): void }) {
  const t = useT();
  const titles = keyTitles(keys, t);
  const lines = keys.map((k, i) => <KeyLine key={k.id} k={k} title={titles[i]!} tag={tagOf?.(k.id)} marked={marked?.(k.id) === true} usage={usage} onChanged={onChanged} onDeleting={onDeleting} onOpenAgent={onOpenAgent} />);
  if (!usage) return <div data-testid="ai-keys" className="mb-4 divide-y divide-border rounded-card border border-border bg-surface-raised">{lines}</div>;
  // 살아 있는 키 없이 지운 키의 기록만 있고, 고른 기간에는 그것도 없다.
  const nothing = keys.length === 0 && usage.usage !== null && !usage.usage.keys.some((k) => k.deleted);
  return (
    <section data-testid="ai-keys" aria-label={t('keyUsage.title')} className="@container mt-6">
      <KeyUsageHead state={usage} />
      {lines}
      {usage.usage && <DeletedKeys usage={usage.usage} />}
      {nothing && <p data-testid="key-usage-empty" className="mb-2.5 rounded-card border border-border px-3.5 py-3 text-meta text-fg-muted">{t('keyUsage.none')}</p>}
      <KeyUsageFoot />
    </section>
  );
}

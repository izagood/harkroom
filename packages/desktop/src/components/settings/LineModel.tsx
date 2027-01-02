/**
 * 연결(에이전트 × 연결)마다 고르는 모델 — 연결 목록의 줄과 키 등록 폼이 같이 쓴다.
 *
 * - 목록은 고르는 것을 도울 뿐이다. 목록이 없거나 못 받아도 이름을 직접 적을 수 있다.
 * - 제공사에 목록을 청하는 것은 사람이 [모델 목록 받기]를 누를 때뿐이다(`useKeyModels`). 받는 동안 버튼을 잠근다.
 * - 직접 정한 주소의 키는 모델을 비울 수 없다. 다른 연결용 모델 이름이 그 주소로 나가기 때문이다(서버도 거절한다).
 * - 상태는 색만으로 가르지 않는다. 기호와 글자를 같이 둔다.
 */
import { useEffect, useRef, useState } from 'react';
import type { AgentModelOptions, HarnessModel } from '@harkroom/shared';
import type { Translate } from '../../i18n';
import { useLocale, useT } from '../../i18n/useT';
import { ApiError, type ExecCredentialRow, type ExecKeyModels } from '../../lib/api';
import { modelOk } from '../../lib/execKeyEnv';
import { fetchKeyModels } from '../../lib/operatorLocal';
import { getController } from '../../state/controller';
import { clock } from './AgentPoolChain';
import { ModelPicker } from './ModelPicker';
import { Button } from './primitives';

const FIELD = 'w-full min-w-0 rounded-row border border-border-strong bg-field px-2 py-1 text-body text-fg placeholder:text-fg-subtle aria-invalid:border-danger';

const EFFORT_MAX = 32;
/** effort 이름 — 모델과 같은 꼴이다(서버 `axis_valid`). */
export const effortOk = (raw: string): boolean => modelOk(raw) && raw.trim().length <= EFFORT_MAX;

/** 목록을 못 받은 까닭 → 짧은 한 줄. 모르는 까닭은 「목록을 못 받음」으로만 적는다. */
export function modelsFailText(code: string, t: Translate): string {
  switch (code) {
    case 'unauthorized': return t('lineModel.fail.unauthorized');
    case 'no_route': return t('lineModel.fail.noRoute');
    case 'timeout': case 'unreachable': return t('lineModel.fail.unreachable');
    case 'unsupported': return t('lineModel.fail.unsupported');
    default: return t('lineModel.fail.other');
  }
}

export type FetchedModels =
  | { kind: 'none' } | { kind: 'loading' } | { kind: 'failed'; code: string }
  | { kind: 'ready'; models: string[]; baseUrl: string; at: number };

/** 방금 적은 키로 그 주소의 목록을 받는다. 주소나 키를 고치면 앞서 받은 것은 버린다 — 다른 주소의 목록을 보고 고르게 하지 않는다. */
export function useKeyModels(baseUrl: string, key: string): { got: FetchedModels; fetch(): void } {
  const [got, setGot] = useState<FetchedModels>({ kind: 'none' });
  const turn = useRef(0);
  useEffect(() => { turn.current += 1; setGot({ kind: 'none' }); }, [baseUrl, key]);
  useEffect(() => () => { turn.current += 1; }, []);
  const fetch = () => {
    turn.current += 1;
    const mine = turn.current;
    setGot({ kind: 'loading' });
    fetchKeyModels(baseUrl.trim(), key.trim()).then(
      (r) => { if (turn.current === mine) setGot('models' in r ? { kind: 'ready', models: r.models, baseUrl: baseUrl.trim(), at: Date.now() } : { kind: 'failed', code: r.failed }); },
      () => { if (turn.current === mine) setGot({ kind: 'failed', code: 'other' }); },
    );
  };
  return { got, fetch };
}

/** [모델 목록 받기]와 그 결과 한 줄. */
export function FetchModels({ got, onFetch, disabled }: { got: FetchedModels; onFetch(): void; disabled: boolean }) {
  const t = useT();
  const locale = useLocale();
  const loading = got.kind === 'loading';
  return (
    <div className="flex flex-wrap items-center gap-2 text-meta">
      <Button testId="key-models-fetch" disabled={disabled || loading} ariaBusy={loading} onClick={onFetch}>
        {t(loading ? 'lineModel.fetching' : got.kind === 'ready' ? 'lineModel.refetch' : got.kind === 'failed' ? 'common.retry' : 'lineModel.fetch')}
      </Button>
      <span role="status" data-testid="key-models-state" data-state={got.kind} className={got.kind === 'failed' ? 'text-warning' : 'text-fg-muted'}>
        {got.kind === 'ready' ? `✓ ${t('lineModel.fetched', { count: got.models.length, time: clock(got.at, locale) })}`
          : got.kind === 'failed' ? `✕ ${modelsFailText(got.code, t)} · ${t('lineModel.typeInstead')}`
            : got.kind === 'none' ? t('lineModel.fetchNote') : ''}
      </span>
    </div>
  );
}

/** 모델 칸 하나(+ effort). */
export function LineModelFields({ name, model, effort, onModel, onEffort, models, emptyLabel, disabled }: {
  /** 화면 읽기가 줄을 가르는 이름. */
  name: string;
  model: string; effort: string; onModel(v: string): void; onEffort(v: string): void;
  /** `undefined` = 모름(직접 입력), `null` = 읽는 중. */
  models: HarnessModel[] | undefined | null;
  /** 비운 값의 이름. 없으면 「모델을 고른다」. */
  emptyLabel?: string; disabled?: boolean;
}) {
  const t = useT();
  const efforts = Array.isArray(models) ? models.find((m) => m.id === model)?.efforts : undefined;
  const effortName = `${name} · ${t('threadModel.picker.effort')}`;
  const bad = !modelOk(model);
  return (
    <div className="space-y-1">
      <div className="flex flex-wrap items-start gap-2">
        <div className="flex min-w-0 flex-[2_1_12rem] flex-col gap-1">
          <ModelPicker value={model} models={models} onChange={onModel} className={FIELD} disabled={disabled}
            ariaLabel={`${name} · ${t('agents.run.model')}`} emptyLabel={emptyLabel ?? t('lineModel.pick')} hideUnknown />
        </div>
        {efforts ? (
          <select className={`${FIELD} app-select max-w-40 flex-[1_1_7rem] dark:[color-scheme:dark]`} aria-label={effortName} value={effort} disabled={disabled} onChange={(e) => onEffort(e.target.value)}>
            <option value="">{t('lineModel.effortDefault')}</option>
            {[...new Set([...efforts, ...(effort ? [effort] : [])])].map((v) => <option key={v} value={v}>{v}</option>)}
          </select>
        ) : (
          <input className={`${FIELD} max-w-40 flex-[1_1_7rem]`} aria-label={effortName} value={effort} disabled={disabled} placeholder={t('lineModel.effortDefault')}
            autoComplete="off" spellCheck={false} aria-invalid={!effortOk(effort)} onChange={(e) => onEffort(e.target.value)} />
        )}
      </div>
      {bad && <p className="text-meta text-danger">✕ {t('execKey.custom.modelBad')}</p>}
      {!bad && !effortOk(effort) && <p className="text-meta text-danger">✕ {t('lineModel.effortBad')}</p>}
    </div>
  );
}

/** 서버의 거절 → 까닭. 모르는 코드는 뭉뚱그린다. */
export function lineModelFail(err: unknown, t: Translate): string {
  if (err instanceof ApiError) {
    switch (err.code) {
      case 'model_required': return t('lineModel.save.required');
      case 'model_not_offered': return t('lineModel.save.notOffered');
      case 'effort_not_offered': return t('lineModel.save.effortNotOffered');
      case 'bad_model_value': return t('execKey.custom.modelBad');
    }
    if (err.status === 403) return t('lineModel.save.forbidden');
    if (err.status === 404 || err.status === 405) return t('execKey.fail.oldServer');
    if (err.status < 500) return t('execKey.fail.refused');
  }
  return t('lineModel.save.unsure');
}

/** 그 줄이 도는 AI 도구의 모델 목록. 기본 도구 밖이면 `harnesses` 에서 찾는다. */
export function modelsOfHarness(o: AgentModelOptions | null | 'unknown', harness: string): HarnessModel[] | undefined | null {
  if (o === null) return null;
  if (o === 'unknown') return undefined;
  return o.harness === harness ? o.models : o.harnesses?.find((h) => h.harness === harness)?.models;
}

/** 연결 줄 아래의 모델 칸. 고치면 [저장]이 서고, 저장해야 바뀐다. */
export function LineModelRow({ agentId, row, name, harness, options, agentDefault, canEdit, inCard = false, onSaved }: {
  agentId: string; row: ExecCredentialRow; name: string;
  /** 이 줄이 도는 AI 도구. */
  harness: string;
  options: AgentModelOptions | null | 'unknown';
  /** 에이전트 기본 모델의 이름 — 정하지 않았으면 null. */
  agentDefault: string | null;
  canEdit: boolean;
  /** 연결 카드 안에 그린다 — 여백은 카드가 둔다. */
  inCard?: boolean;
  onSaved(): Promise<unknown>;
}) {
  const t = useT();
  const locale = useLocale();
  const [model, setModel] = useState(row.model ?? '');
  const [effort, setEffort] = useState(row.effort ?? '');
  const [saving, setSaving] = useState(false);
  const [note, setNote] = useState<{ ok: boolean; text: string } | null>(null);
  const [keyModels, setKeyModels] = useState<ExecKeyModels | null | 'unknown'>(row.kind === 'key' ? null : 'unknown');
  useEffect(() => { setModel(row.model ?? ''); setEffort(row.effort ?? ''); }, [row.model, row.effort]);
  // 서버에 저장된 목록을 읽을 뿐 제공사를 부르지 않는다. 키 주인이 아니면 못 읽고, 그때는 직접 적는다.
  useEffect(() => {
    if (row.kind !== 'key' || !canEdit) return;
    let live = true;
    Promise.resolve().then(() => getController().api.execKeyModels(row.id)).then(
      (m) => { if (live) setKeyModels(m ?? 'unknown'); }, () => { if (live) setKeyModels('unknown'); });
    return () => { live = false; };
  }, [row.id, row.kind, canEdit]);

  const empty = agentDefault ? t('lineModel.agentDefault', { model: agentDefault }) : t('lineModel.agentDefaultUnset');
  const shown = [row.model ?? empty, row.effort].filter(Boolean).join(' · ');
  const custom = keyModels !== null && keyModels !== 'unknown' && keyModels.custom;
  const required = custom || row.needsModel === true;
  const needs = row.needsModel === true && !row.model;
  // 옮겨 온 빈 줄은 지금 에이전트 기본 모델로 돈다 — 다시 비워 저장할 수 없을 뿐이다.
  const unset = !required || (!row.model && !row.needsModel);
  const stored = keyModels !== null && keyModels !== 'unknown' && keyModels.custom ? keyModels : null;
  const models = row.kind === 'key' && keyModels === null ? null
    : stored ? (stored.models.length > 0 ? stored.models.map((id) => ({ id })) : undefined)
      : row.needsModel ? undefined : modelsOfHarness(options, harness);
  const missing = needs && <p data-testid={`line-model-needs-${row.id}`} className="text-meta font-medium text-warning">! {t('lineModel.needs')}</p>;
  if (!canEdit) {
    return (
      <div data-testid={`line-model-${row.id}`} className={`basis-full text-meta text-fg-muted ${inCard ? '' : 'px-3 pb-2'}`}>
        {needs ? missing : <>{t('agents.run.model')}: <span className="text-fg">{shown}</span></>}
      </div>
    );
  }
  const changed = model.trim() !== (row.model ?? '') || effort.trim() !== (row.effort ?? '');
  const ready = changed && !saving && modelOk(model) && effortOk(effort) && !(required && model.trim() === '');
  const save = async () => {
    setSaving(true); setNote(null);
    try {
      await getController().api.setLineModel(agentId, row.id, model.trim() || null, effort.trim() || null);
      setNote({ ok: true, text: t('lineModel.saved') });
      await onSaved();
    } catch (e) {
      setNote({ ok: false, text: t('lineModel.save.failed', { reason: lineModelFail(e, t) }) });
    }
    setSaving(false);
  };
  return (
    <div data-testid={`line-model-${row.id}`} role="group" aria-label={t('lineModel.group', { name })}
      className={`basis-full space-y-1 rounded-row bg-surface-sunken px-3 py-2 ${inCard ? 'not-first:mt-2' : ''}`}>
      {missing}
      <LineModelFields name={name} model={model} effort={effort} models={models} emptyLabel={unset ? empty : undefined} disabled={saving}
        onModel={(v) => { setModel(v); setNote(null); }} onEffort={(v) => { setEffort(v); setNote(null); }} />
      {stored && (
        <p data-testid={`line-model-list-${row.id}`} className={`text-meta ${stored.failed ? 'text-warning' : 'text-fg-muted'}`}>
          {stored.failed ? `✕ ${modelsFailText(stored.failed, t)} · ${t('lineModel.typeInstead')}`
            : stored.models.length > 0 && stored.fetchedAt ? `✓ ${t('lineModel.fetched', { count: stored.models.length, time: clock(Date.parse(stored.fetchedAt), locale, Date.now()) })}`
              : `– ${t('lineModel.noList')}`}
        </p>
      )}
      {(changed || note) && (
        <div className="flex flex-wrap items-center justify-end gap-2">
          {note && <span role={note.ok ? 'status' : 'alert'} className={`mr-auto text-meta ${note.ok ? 'text-fg-muted' : 'text-danger'}`}>{note.ok ? '✓' : '✕'} {note.text}</span>}
          {changed && (
            <>
              <Button disabled={saving} onClick={() => { setModel(row.model ?? ''); setEffort(row.effort ?? ''); setNote(null); }}>{t('execKey.cancel')}</Button>
              <Button variant="solid" testId={`line-model-save-${row.id}`} disabled={!ready} ariaBusy={saving} onClick={() => void save()}>{t('lineModel.saveAction')}</Button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

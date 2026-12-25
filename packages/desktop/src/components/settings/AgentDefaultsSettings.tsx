import { useCallback, useEffect, useState } from 'react';
import type { AgentDefaults, OperatorCapabilities } from '@harkroom/shared';
import { useExtraHarnesses } from '../../lib/extraHarnesses';
import { modelServiceName, modelServices } from '../../lib/modelServices';
import { hasOperatorLocalSurface, listLocalAgents } from '../../lib/operatorLocal';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useT } from '../../i18n/useT';
import { Button, SaveStatus, SettingsPage, type SaveState } from './primitives';
import { LoadError, Mark, SettingBox, SettingRow, Skeleton } from './rows';

const EFFORTS = ['low', 'medium', 'high'] as const;
/** 모델을 「기본값」으로 되돌릴 때 함께 적는 하네스. 서버 칸은 비울 수 없다. */
const FALLBACK_HARNESS = 'claude-code';
const FIELD = 'rounded-row border border-border bg-field px-3 py-1.5 text-fg';

/**
 * **새 에이전트 기본값**(#171, 설정 10판). 에이전트 목록에서 연다.
 *
 * 여기서 정한 값은 다음에 만들 에이전트에 **복사된다** — 이미 있는 에이전트는 바뀌지 않는다.
 *
 * 하네스 칸은 없다(소유자 결정). 대신 **모델과 하네스를 한 번에 저장한다** — ChatGPT 모델을 고르고 하네스가
 * 그대로면 새 에이전트가 그 모델로 일을 시작하지 못한다. 생각 깊이만 바꿀 때는 하네스를 보내지 않는다.
 */
export function AgentDefaultsSettings({ onBack }: { onBack?(): void } = {}) {
  const t = useT();
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const [defaults, setDefaults] = useState<AgentDefaults | 'error' | null>(null);
  const [picking, setPicking] = useState(false);
  const [state, setState] = useState<SaveState>('idle');

  const load = useCallback(() => {
    setDefaults(null);
    void getController().agentDefaults().then(setDefaults).catch(() => setDefaults('error'));
  }, []);
  useEffect(() => { if (isAdmin) load(); }, [isAdmin, load]);

  /** 바꾸면 바로 저장한다(UX ⑤ M1). 화면은 서버가 돌려준 값만 그린다. */
  const commit = async (patch: Partial<AgentDefaults>): Promise<boolean> => {
    setState('saving');
    try {
      setDefaults(await getController().updateAgentDefaults(patch));
      setState('saved');
      return true;
    } catch {
      setState('failed');
      return false;
    }
  };
  const pickModel = (harness: string, model: string | null): void => {
    void commit({ harness, model }).then((ok) => { if (ok) setPicking(false); });
  };
  const saving = state === 'saving';

  return (
    <>
      {onBack && (
        <div className="mx-auto -mb-6 w-full max-w-[760px] px-6 pt-6">
          <button type="button" data-testid="agent-defaults-back" className="rounded-row text-body text-fg-muted hover:text-fg" onClick={onBack}>
            {t('agents.detail.back')}
          </button>
        </div>
      )}
      <SettingsPage section="agent-defaults" description={t('defaults.field.subtitle')} layout="narrow">
        {!isAdmin && (
          <div data-testid="agent-defaults-readonly" className="rounded-card border border-border bg-surface-sunken px-3.5 py-3">
            <div className="font-medium text-fg">{t('defaults.field.notAdmin')}</div>
          </div>
        )}
        {isAdmin && defaults === null && <Skeleton label={t('defaults.field.loading')} rows={2} />}
        {isAdmin && defaults === 'error' && (
          <LoadError title={t('defaults.field.loadFailed')} note={t('defaults.field.loadFailedNote')} onRetry={load} />
        )}
        {isAdmin && defaults !== null && defaults !== 'error' && (
          <>
            <SettingBox hint={t('defaults.field.perAgent')}>
              <SettingRow
                label={t('defaults.field.model')}
                note={t('defaults.field.modelNote')}
                below={picking ? <ModelPanel current={defaults} saving={saving} onPick={pickModel} /> : undefined}
              >
                <button type="button" data-testid="default-model-open" aria-expanded={picking}
                  aria-label={`${t('defaults.field.model')}: ${modelText(defaults, t('defaults.field.byDefault'))}`}
                  className={`${FIELD} max-w-full break-all text-left hover:bg-surface-hover`}
                  onClick={() => setPicking((v) => !v)}>
                  {modelText(defaults, t('defaults.field.byDefault'))} <span aria-hidden>{picking ? '▴' : '▾'}</span>
                </button>
              </SettingRow>
              <SettingRow label={t('defaults.field.effort')} note={t('defaults.field.effortNote')}>
                <select className={FIELD} aria-label={t('defaults.field.effort')} disabled={saving} value={defaults.effort ?? ''}
                  onChange={(e) => void commit({ effort: e.target.value || null })}>
                  <option value="">{t('defaults.field.byDefault')}</option>
                  {EFFORTS.map((e) => <option key={e} value={e}>{t(EFFORT_LABEL[e])}</option>)}
                  {/* 목록 밖의 저장된 값은 그대로 보인다 — 첫 줄을 고른 척하지 않는다. */}
                  {defaults.effort && !(EFFORTS as readonly string[]).includes(defaults.effort) && <option value={defaults.effort}>{defaults.effort}</option>}
                </select>
              </SettingRow>
            </SettingBox>
            <SaveStatus state={state} failedLabel={t('defaults.field.saveFailed')} />
          </>
        )}
      </SettingsPage>
    </>
  );
}

const EFFORT_LABEL = {
  low: 'defaults.effort.low', medium: 'defaults.effort.medium', high: 'defaults.effort.high',
} as const;

function modelText(d: AgentDefaults, byDefault: string): string {
  return d.model ? `${d.model} (${modelServiceName(d.harness)})` : byDefault;
}

type Caps = OperatorCapabilities['harnesses'];

/** 이 기기의 오퍼레이터가 알려 준 모델 목록. 못 읽으면(웹·꺼짐·권한 없음) 'error' — 「없다」로 그리지 않는다. */
function useLocalModels(): { caps: Caps | 'error' | null; reload(): void } {
  const [caps, setCaps] = useState<Caps | 'error' | null>(null);
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    let live = true;
    setCaps(null);
    void (async () => {
      const baseUrl = getController().api?.baseUrl ?? null;
      if (!hasOperatorLocalSurface() || !baseUrl) throw new Error('no_local_operator');
      const mine = (await listLocalAgents()).communities.find((c) => c.baseUrl === baseUrl);
      if (!mine?.registered || !mine.operatorId) throw new Error('not_registered');
      return (await getController().operatorCapabilities(mine.operatorId)).harnesses;
    })().then((c) => { if (live) setCaps(c); }).catch(() => { if (live) setCaps('error'); });
    return () => { live = false; };
  }, [turn]);
  return { caps, reload: () => setTurn((n) => n + 1) };
}

function ModelPanel({ current, saving, onPick }: {
  current: AgentDefaults; saving: boolean; onPick(harness: string, model: string | null): void;
}) {
  const t = useT();
  const services = modelServices(useExtraHarnesses());
  const { caps, reload } = useLocalModels();
  const [typed, setTyped] = useState('');
  const [service, setService] = useState(services.some((s) => s.harness === current.harness) ? current.harness : FALLBACK_HARNESS);
  const listed = caps && caps !== 'error'
    ? services.map((s) => ({ ...s, models: caps[s.harness]?.models ?? [] })).filter((s) => s.models.length > 0)
    : [];
  const failed = caps === 'error' || (caps !== null && listed.length === 0);

  const option = (key: string, on: boolean, text: string, note: string | null, pick: () => void) => (
    <button key={key} type="button" aria-pressed={on} disabled={saving} onClick={pick}
      className={`flex w-full items-baseline gap-2 px-3 py-2 text-left hover:bg-surface-hover disabled:opacity-50 ${on ? 'font-semibold' : ''}`}>
      <span aria-hidden className="w-4 shrink-0 text-state-active">{on ? '✓' : ''}</span>
      <span className="min-w-0 break-all text-fg">{text}</span>
      {note && <span className="text-meta font-normal text-fg-muted">{note}</span>}
    </button>
  );
  const box = 'divide-y divide-border overflow-hidden rounded-row border border-border';

  return (
    <div data-testid="default-model-panel" className="space-y-3 rounded-row bg-surface-sunken p-3">
      <div className={`${box} bg-surface-raised`}>
        {option('default', current.model === null, t('defaults.field.byDefault'), t('defaults.model.byDefaultNote'), () => onPick(FALLBACK_HARNESS, null))}
      </div>
      {caps === null && <p role="status" className="text-meta text-fg-muted">{t('defaults.model.loading')}</p>}
      {failed && (
        <div data-testid="default-model-unread" className="space-y-1">
          <div className="flex flex-wrap items-center gap-3">
            <Mark kind="attention">{t('defaults.model.unread')}</Mark>
            <Button onClick={reload}>{t('defaults.model.reread')}</Button>
          </div>
          <p className="break-keep text-meta text-fg-muted">{t('defaults.model.unreadNote')}</p>
        </div>
      )}
      {listed.map((s) => (
        <div key={s.harness} role="group" aria-label={s.name}>
          <div className="mb-1 text-meta font-semibold text-fg-muted">{s.name}</div>
          <div className={`${box} bg-surface-raised`}>
            {s.models.map((m) => option(m.id, current.model === m.id && current.harness === s.harness,
              m.label ?? m.id, m.label && m.label !== m.id ? m.id : null, () => onPick(s.harness, m.id)))}
          </div>
        </div>
      ))}
      <div>
        <div className="mb-1 text-meta font-semibold text-fg-muted">{t('defaults.model.typeHeading')}</div>
        <div className="flex flex-wrap items-center gap-2">
          <input className={`${FIELD} min-w-0 flex-[0_1_280px]`} value={typed} onChange={(e) => setTyped(e.target.value)}
            aria-label={t('defaults.model.typeLabel')} placeholder={t('defaults.model.typePlaceholder')} />
          <select className={FIELD} aria-label={t('defaults.model.service')} value={service} onChange={(e) => setService(e.target.value)}>
            {services.map((s) => <option key={s.harness} value={s.harness}>{s.name}</option>)}
          </select>
          <Button disabled={saving || typed.trim() === ''} onClick={() => onPick(service, typed.trim())}>{t('defaults.model.typeApply')}</Button>
        </div>
        <p className="mt-2 break-keep text-meta text-fg-muted">
          {listed.length > 0 && <>{t('defaults.model.listNote')} </>}{t('defaults.model.typeNote')}
        </p>
      </div>
    </div>
  );
}

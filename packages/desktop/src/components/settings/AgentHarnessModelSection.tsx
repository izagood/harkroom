/**
 * 에이전트 상세의 **「하네스별 기본 모델」** 절(H8, H0 D4 — 서버 `agent_harness.model·effort`).
 *
 * 에이전트는 하네스 여럿으로 돈다 — 어느 하네스로 돌지는 풀·키 줄이 정하고(H1 D1), 그 집합도 줄을 넣으면 저절로 맞춰진다(D3).
 * 그래서 예전의 「더 돌릴 수 있는 하네스」 체크 칸은 없앴다. 대신 집합의 하네스마다 **그 하네스로 돌 때의 기본 모델·effort** 를 고른다
 * (모델 이름이 하네스마다 다르다 — claude 모델을 codex 턴에 실을 수 없다).
 *
 * - **소유자에게만 그린다**(서버 문이 사람·소유자 `owner_only`).
 * - 기본 하네스 줄은 바꾸지 않는다 — 위 「모델」 칸(`agent_config.model`)이 그 줄이다(서버도 409 `primary_via_agent`).
 *   같은 값을 두 곳에 두면 어느 쪽이 이기는지 헷갈린다. 그 줄은 **지금 값**(저장된 모델·effort)만 보이고 위에서 바꾼다고 적는다
 *   (designer #3038 block 2 — 「하네스 기본값 쓰기」면 위 칸이 숨어 가리킬 곳이 없으니 값을 보인다).
 * - 집합이 기본 하네스 하나뿐이면 절을 그리지 않는다(고칠 줄이 없다).
 * - 읽기가 실패하면(옛 서버·권한 없음 404) **절을 그리지 않는다**.
 * - 모델 목록은 배정 기기의 능력(`caps[harness].models`)이다. 모르면 직접 입력으로 물러선다(`ModelPicker`).
 */
import { useEffect, useRef, useState } from 'react';
import type { AgentView, HarnessModel, OperatorCapabilities } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useT } from '../../i18n/useT';
import { errorText } from '../../lib/errorText';
import type { AgentHarnessModelRow } from '../../lib/api';
import { ModelPicker } from './ModelPicker';

const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'] as const;
const FIELD = 'w-full rounded-row border border-border bg-surface px-2 py-1 text-meta';

type Caps = OperatorCapabilities['harnesses'] | 'unknown' | null;

/**
 * 위 칸의 **저장 전** 값(designer m2). 주면 기본 하네스 줄이 저장된 값 대신 이것을 보인다 — 위에서 바꾸고 아직 저장하지 않아도
 * 두 곳이 어긋나지 않는다. 하네스를 바꿨으면 그 하네스가 기본 하네스 줄이 된다.
 */
export interface HarnessModelDraft { harness?: string; model?: string | null; effort?: string | null }

export function AgentHarnessModelSection({ agent, caps, disabled, draft }: {
  agent: AgentView; caps: Caps; disabled?: boolean; draft?: HarnessModelDraft;
}) {
  const t = useT();
  /** null = 읽는 중, 'gone' = 못 읽음(절을 그리지 않는다). */
  const [rows, setRows] = useState<AgentHarnessModelRow[] | null | 'gone'>(null);
  const [primary, setPrimary] = useState<string>(agent.harness);

  useEffect(() => {
    let alive = true;
    setRows(null);
    Promise.resolve().then(() => getController().agentHarnessModels(agent.id))
      .then((r) => { if (alive) { setPrimary(r.primary); setRows(r.harnesses); } })
      .catch(() => { if (alive) setRows('gone'); });
    return () => { alive = false; };
    // 기본 하네스를 저장하면 서버 자리 1 이 바뀌므로 다시 읽는다.
  }, [agent.id, agent.harness]);

  if (rows === null || rows === 'gone') return null;
  const shownPrimary = draft?.harness || primary;
  const others = rows.filter((r) => r.harness !== shownPrimary);
  if (others.length === 0) return null;
  const pModel = (draft && 'model' in draft ? draft.model : agent.model) || null;
  const pEffort = (draft && 'effort' in draft ? draft.effort : agent.effort) || null;
  const modelsOf = (h: string): HarnessModel[] | undefined | null =>
    (caps === null ? null : caps === 'unknown' ? undefined : (caps as Record<string, { models?: HarnessModel[] } | undefined>)[h]?.models);

  return (
    <div className="rounded-row border border-border p-3" data-testid="agent-harness-models">
      <div className="text-meta font-medium text-fg-muted">{t('agents.harnessModels.heading')}</div>
      <p className="mt-1 text-meta text-fg-subtle">{t('agents.harnessModels.note')}</p>
      <ul className="mt-2 flex flex-col gap-2">
        <li className="flex flex-wrap items-center gap-2 text-meta" data-testid="harness-model-primary">
          {/* designer m3 — 역할 없는 span 의 aria-label 은 읽지 않는 스크린리더가 많다. 칩 앞에 숨은 글로 둔다. */}
          <span className="sr-only">{t('agents.harnessModels.primaryAria')}</span>
          <span className="rounded-row bg-surface-sunken px-1.5 py-0.5 font-mono text-fg">{shownPrimary}</span>
          <span className="text-fg-subtle">
            {/* designer m1 — 둘 다 비면 「하네스 기본」을 한 번만. */}
            {!pModel && !pEffort ? t('agents.harnessModels.primaryDefault') : t('agents.harnessModels.primary', {
              model: pModel || t('agents.harnessModels.harnessDefault'),
              effort: pEffort || t('agents.harnessModels.harnessDefault'),
            })}
          </span>
        </li>
        {others.map((r) => (
          <HarnessModelLine
            key={r.harness}
            agentId={agent.id}
            row={r}
            models={modelsOf(r.harness)}
            disabled={disabled}
            onSaved={(next) => setRows((prev) => (Array.isArray(prev) ? prev.map((x) => (x.harness === next.harness ? next : x)) : prev))}
          />
        ))}
      </ul>
    </div>
  );
}

function HarnessModelLine({ agentId, row, models, disabled, onSaved }: {
  agentId: string; row: AgentHarnessModelRow; models: HarnessModel[] | undefined | null;
  disabled?: boolean; onSaved: (r: AgentHarnessModelRow) => void;
}) {
  const t = useT();
  const [model, setModel] = useState(row.model ?? '');
  const [effort, setEffort] = useState(row.effort ?? '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 저장이 됐다는 표시를 2초 보인다(designer n3 — 전에는 단추가 꺼지는 것뿐이었다). */
  const [saved, setSaved] = useState(false);
  const savedTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (savedTimer.current) clearTimeout(savedTimer.current); }, []);
  useEffect(() => { setModel(row.model ?? ''); setEffort(row.effort ?? ''); }, [row.model, row.effort]);
  const dirty = (model.trim() || null) !== row.model || (effort || null) !== row.effort;
  const off = busy || disabled;

  const save = async () => {
    setBusy(true); setError(null); setSaved(false);
    try {
      onSaved(await getController().setAgentHarnessModel(agentId, row.harness, model.trim() || null, effort || null));
      setSaved(true);
      if (savedTimer.current) clearTimeout(savedTimer.current);
      savedTimer.current = setTimeout(() => setSaved(false), 2000);
    } catch (err) {
      setError(t('agents.harnessModels.saveFailed', { reason: errorText(err, t) }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <li className="flex flex-col gap-1" data-testid={`harness-model-${row.harness}`}>
      <div className="grid grid-cols-[auto_minmax(0,1fr)_8rem_auto] items-center gap-2">
        <span className="rounded-row bg-surface-sunken px-1.5 py-0.5 font-mono text-meta text-fg">{row.harness}</span>
        <label className="min-w-0">
          <span className="sr-only">{t('agents.harnessModels.model', { harness: row.harness })}</span>
          <ModelPicker
            className={FIELD}
            value={model}
            models={models}
            onChange={setModel}
            disabled={off}
            ariaLabel={t('agents.harnessModels.model', { harness: row.harness })}
          />
        </label>
        <select
          className={FIELD}
          aria-label={t('agents.harnessModels.effort', { harness: row.harness })}
          value={effort}
          disabled={off}
          onChange={(e) => setEffort(e.target.value)}
        >
          <option value="">{t('agents.run.harnessDefault')}</option>
          {EFFORTS.map((e) => <option key={e} value={e}>{e}</option>)}
        </select>
        <button
          type="button"
          data-testid={`harness-model-save-${row.harness}`}
          className="rounded-row bg-accent px-2 py-1 text-meta font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50"
          disabled={off || !dirty}
          onClick={() => void save()}
        >
          {t('agents.harnessModels.save')}
        </button>
      </div>
      {saved && <p role="status" className="text-meta text-fg-subtle" data-testid={`harness-model-saved-${row.harness}`}>{t('agents.harnessModels.saved')}</p>}
      {error && <p role="alert" className="text-meta text-danger">{error}</p>}
    </li>
  );
}

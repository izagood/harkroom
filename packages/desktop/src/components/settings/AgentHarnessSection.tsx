/**
 * 에이전트 상세의 **"더 돌릴 수 있는 하네스"** 절(X5a, 서버 `agent_harness`).
 *
 * 에이전트는 하네스 하나(위 「하네스」 칸)로 돈다. 이 절은 그 밖에 **이 에이전트를 돌려도 되는 하네스**를 고른다 —
 * 뒤 판(X5b)부터 서버가 (하네스, 자격)을 함께 골라, 첫 하네스의 자격이 모두 막혔을 때 다른 하네스로 돌 수 있게 한다.
 * 지금은 저장만 하고 아무도 읽지 않는다(동작 그대로) — 그래서 문구도 「다음 판부터」라고 말한다.
 *
 * - **소유자에게만 그린다**(서버 문이 사람·소유자 `owner_only`).
 * - 첫 칸은 위 「하네스」 칸이 정한다 — 여기서는 바꾸지 못한다(서버도 409 `primary_via_agent`). 첫 하네스를 바꾸는 길에
 *   정의 변경 감사·권한 정지가 있어서, 그 문을 이 절이 비켜 가지 않게.
 * - 읽기가 실패하면(옛 서버 404 등) **절을 그리지 않는다**. 저장은 읽은 뒤에만 부른다.
 */
import { useEffect, useState } from 'react';
import { RUNNABLE_HARNESSES, type AgentView } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useT } from '../../i18n/useT';
import { errorText } from '../../lib/errorText';

const same = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((x, i) => x === b[i]);

export function AgentHarnessSection({ agent, disabled }: { agent: AgentView; disabled?: boolean }) {
  const t = useT();
  /** 서버가 준 목록. null = 읽는 중, 'gone' = 못 읽음(절을 그리지 않는다). */
  const [saved, setSaved] = useState<string[] | null | 'gone'>(null);
  const [draft, setDraft] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setSaved(null); setError(null);
    Promise.resolve().then(() => getController().agentHarnesses(agent.id))
      .then((l) => { if (alive) { setSaved(l); setDraft(l); } })
      .catch(() => { if (alive) setSaved('gone'); });
    return () => { alive = false; };
    // 첫 하네스를 저장하면 서버 자리 1 이 바뀌므로 다시 읽는다.
  }, [agent.id, agent.harness]);

  if (saved === null || saved === 'gone') return null;
  const primary = saved[0];
  if (primary === undefined) return null;
  const rest = draft.slice(1);
  const off = busy || disabled;
  const dirty = !same(draft, saved);
  const others = (RUNNABLE_HARNESSES as readonly string[]).filter((h) => h !== primary);

  const toggle = (h: string) => setDraft((prev) => (
    prev.includes(h) ? prev.filter((x) => x !== h) : [...prev, h]
  ));

  const save = async () => {
    setBusy(true); setError(null);
    try {
      const l = await getController().setAgentHarnesses(agent.id, [primary, ...rest]);
      setSaved(l); setDraft(l);
    } catch (err) {
      setError(t('agents.harnessSet.saveFailed', { reason: errorText(err, t) }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="rounded-row border border-border p-3" data-testid="agent-harness-set">
      <div className="text-meta font-medium text-fg-muted">{t('agents.harnessSet.heading')}</div>
      <p className="mt-1 text-meta text-fg-subtle">{t('agents.harnessSet.note')}</p>
      <p className="mt-2 text-meta text-fg" data-testid="harness-set-primary">
        {t('agents.harnessSet.primary', { harness: primary })}
      </p>
      <div className="mt-2 flex flex-wrap gap-3">
        {others.map((h) => (
          <label key={h} className="flex items-center gap-1 text-meta text-fg-muted">
            <input
              type="checkbox"
              aria-label={t('agents.harnessSet.toggle', { harness: h })}
              checked={rest.includes(h)}
              disabled={off}
              onChange={() => toggle(h)}
            />
            <span className="font-mono">{h}</span>
          </label>
        ))}
      </div>
      <div className="mt-2 flex justify-end">
        <button
          type="button"
          data-testid="harness-set-save"
          className="rounded-row bg-accent px-2 py-1 text-meta font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50"
          disabled={off || !dirty}
          onClick={() => void save()}
        >
          {t('agents.harnessSet.save')}
        </button>
      </div>
      {error && <p role="alert" className="mt-2 text-meta text-danger">{error}</p>}
    </div>
  );
}

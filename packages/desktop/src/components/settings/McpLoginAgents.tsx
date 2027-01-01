/** 처음 로그인한 뒤 「어느 에이전트가 쓰나」를 그 자리에서 고른다(설정 › 외부 도구). 이미 켠 에이전트는 체크된 채로 선다. */
import { useState } from 'react';
import type { AgentView } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { errorText } from '../../lib/errorText';
import { useT } from '../../i18n/useT';
import { Button } from './primitives';
import { PersonalScopeConfirm } from './PersonalScopeConfirm';

const nameOf = (a: AgentView) => a.displayName || a.handle;

export function McpLoginAgents({ tool, personal, agents, onClose, onSaved }: {
  tool: string;
  /** 개인 자격증명을 쓰는 도구인가 — 켜면 책임자만 부를 수 있게 되는 에이전트에 그렇게 적는다. */
  personal: boolean;
  /** 내가 책임자인 에이전트 전부. */
  agents: AgentView[];
  onClose(): void;
  /** 하나라도 바꿨다 — 목록을 다시 읽는다. */
  onSaved(): void;
}) {
  const t = useT();
  const isOn = (a: AgentView) => (a.mcpServers ?? []).includes(tool);
  const [picked, setPicked] = useState<string[]>(() => agents.filter(isOn).map((a) => a.id));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const narrows = (a: AgentView) => personal && a.credentialScope !== 'personal';

  /** 켜면 책임자만 부를 수 있게 되는 에이전트 — 되돌릴 수 없어 저장 전에 한 번 묻는다. */
  const [asking, setAsking] = useState(false);
  const changes = agents.filter((a) => picked.includes(a.id) !== isOn(a));
  const closing = changes.filter((a) => picked.includes(a.id) && narrows(a));

  const save = async () => {
    setAsking(false); setBusy(true); setError(null);
    const left = changes.map(nameOf);
    let saved = false;
    try {
      // 도구 목록은 통째로 바꿔 쓴다 — 화면을 연 뒤 다른 곳에서 바뀐 것을 지우지 않게 지금 값에서 이 도구만 바꾼다.
      const now = new Map((await getController().listAgents()).map((a) => [a.id, a]));
      for (const shown of changes) {
        const on = picked.includes(shown.id);
        const a = now.get(shown.id);
        // 고른 뒤에 책임자가 바뀌었거나 좁아지는 조건이 생겼으면 바꾸지 않는다 — 사람이 보지 못한 변경이다.
        if (!a || a.ownerAccountId !== shown.ownerAccountId || (on && narrows(a) !== narrows(shown))) throw new Error(t('mcpLogin.pick.changed', { name: nameOf(shown) }));
        if (isOn(a) !== on) {
          await getController().updateAgent(a.id, {
            mcpServers: on ? [...(a.mcpServers ?? []), tool] : (a.mcpServers ?? []).filter((n) => n !== tool),
            ...(on && narrows(a) ? { credentialScope: 'personal' as const, invokeScope: 'owner' as const } : {}),
          });
        }
        saved = true;
        left.shift();
      }
      onSaved(); onClose();
    } catch (e) {
      setError(t('mcpLogin.pick.failed', { names: left.join(', '), reason: errorText(e, t) }));
      if (saved) onSaved();
      setBusy(false);
    }
  };

  return (
    <fieldset className="mt-1 min-w-0 rounded-row bg-surface-sunken px-3 py-2.5" data-testid={`mcp-login-pick-${tool}`}>
      <legend className="sr-only">{t('mcpLogin.pick.title')}</legend>
      <p aria-hidden="true" className="font-semibold text-fg">{t('mcpLogin.pick.title')}</p>
      <div className="mt-1.5 flex flex-col gap-1">
        {agents.map((a) => (
          <label key={a.id} className="flex min-w-0 items-start gap-2 text-fg">
            <input type="checkbox" className="app-check mt-px shrink-0" checked={picked.includes(a.id)} disabled={busy || asking}
              onChange={(e) => setPicked((p) => (e.target.checked ? [...p, a.id] : p.filter((x) => x !== a.id)))} />
            <span className="min-w-0 [overflow-wrap:anywhere]">{nameOf(a)}
              {narrows(a) && !isOn(a) && <span className="text-fg-muted"> · {t('mcpLogin.pick.narrows')}</span>}</span>
          </label>
        ))}
      </div>
      {error && <p role="alert" className="mt-1.5 text-danger [overflow-wrap:anywhere]"><span aria-hidden="true">✕ </span>{error}</p>}
      {asking ? (
        <PersonalScopeConfirm named agents={closing.map((a) => ({ id: a.id, name: nameOf(a) }))} onConfirm={() => void save()} onCancel={() => setAsking(false)} />
      ) : <div className="mt-2 flex flex-wrap gap-2">
        <Button testId={`mcp-login-pick-save-${tool}`} variant="solid" disabled={busy} onClick={() => { if (closing.length > 0) setAsking(true); else void save(); }}>{t('mcpLogin.pick.save')}</Button>
        <Button disabled={busy} onClick={onClose}>{t('mcpLogin.pick.later')}</Button>
      </div>}
    </fieldset>
  );
}

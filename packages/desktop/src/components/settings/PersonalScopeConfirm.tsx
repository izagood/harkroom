/**
 * 개인 자격증명 도구를 켜기 전의 확인 — 켜면 책임자만 부를 수 있게 되고 되돌릴 수 없다. 에이전트 설정과 「처음 연결」이 같은 것을 쓴다.
 * 든 팀도 함께 말한다(068): 안 적으면 팀을 부른 사람은 왜 이 에이전트만 안 왔는지 모른다.
 */
import { useEffect, useRef, useState } from 'react';
import { getController } from '../../state/controller';
import { useT } from '../../i18n/useT';

/** 에이전트마다 든 팀 이름. 팀 명단은 `GET /teams/:id` 에서만 온다 — 확인할 때만 받는다. */
async function teamsOf(ids: string[]): Promise<Map<string, string[]>> {
  const c = getController();
  const out = new Map<string, string[]>();
  for (const team of await c.listTeams()) {
    const { members } = await c.getTeam(team.id);
    for (const id of ids) if (members.some((m) => m.accountId === id)) out.set(id, [...(out.get(id) ?? []), team.name]);
  }
  return out;
}

export function PersonalScopeConfirm({ agents, named = false, onConfirm, onCancel }: {
  agents: { id: string; name: string }[];
  /** 어느 에이전트인지 이름으로 말한다 — 여럿 가운데 고른 자리. */
  named?: boolean;
  onConfirm(): void;
  onCancel(): void;
}) {
  const t = useT();
  const [teams, setTeams] = useState<Map<string, string[]> | 'failed' | null>(null);
  const key = agents.map((a) => a.id).join(',');
  useEffect(() => {
    let live = true;
    setTeams(null);
    void Promise.resolve().then(() => teamsOf(key.split(','))).then((m) => { if (live) setTeams(m); }, () => { if (live) setTeams('failed'); });
    return () => { live = false; };
  }, [key]);
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => { cancelRef.current?.focus(); }, []);
  const found = teams instanceof Map ? agents.filter((a) => teams.has(a.id)) : [];
  const at = (id: string) => (teams instanceof Map ? teams.get(id) ?? [] : []).map((n) => `@${n}`).join(', ');
  return (
    <div role="alertdialog" aria-label={t('agents.mcp.confirmTitle')} data-testid="agent-mcp-confirm-personal"
      className="mt-2 break-keep rounded-row border border-warning-border bg-warning-surface p-2 text-meta text-warning [overflow-wrap:anywhere]">
      <p>{named ? t('mcpLogin.pick.confirm', { names: agents.map((a) => a.name).join(', ') }) : t('agents.mcp.confirmPersonal')}</p>
      {found.map((a) => (
        <p key={a.id} className="mt-1" data-testid="agent-mcp-confirm-teams">
          {named ? t('mcpLogin.pick.confirmTeams', { name: a.name, teams: at(a.id) }) : t('agents.mcp.confirmPersonalTeams', { teams: at(a.id) })}
        </p>
      ))}
      {teams === null && <p role="status" className="mt-1">{t('agents.mcp.confirmTeamsChecking')}</p>}
      {teams === 'failed' && <p className="mt-1" data-testid="agent-mcp-confirm-teams-unknown">{t('agents.mcp.confirmTeamsUnknown')}</p>}
      <div className="mt-2 flex gap-2">
        <button type="button" className="rounded-row border border-warning-border px-2 py-1 font-medium disabled:opacity-50" data-testid="agent-mcp-confirm-yes" disabled={teams === null} onClick={onConfirm}>{t('agents.mcp.confirmYes')}</button>
        <button type="button" ref={cancelRef} className="rounded-row px-2 py-1" onClick={onCancel}>{t('agents.mcp.cancel')}</button>
      </div>
    </div>
  );
}

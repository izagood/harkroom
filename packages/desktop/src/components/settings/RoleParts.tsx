/** 역할 절과 폼이 함께 쓰는 이름과 글. */
import type { RoleAccept, RoleStart, RoleStopped, RoleView } from '@harkroom/shared';
import { useActiveStore } from '../../state/communities';
import { useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n/en';
import type { RoleFailure } from '../../lib/agentRole';

export const START_NAME: Record<RoleStart, MessageKey> = { schedule: 'role.start.schedule', automation: 'role.start.automation' };
export const ACCEPT_NAME: Record<RoleAccept, MessageKey> = {
  none: 'role.accept.none', same_owner: 'role.accept.sameOwner', team_members: 'role.accept.team', listed: 'role.accept.listed',
};
export const STOPPED_TEXT: Record<RoleStopped, MessageKey> = {
  granter_gone: 'role.stopped.gone', granter_guest: 'role.stopped.guest', owner_changed: 'role.stopped.owner', group_gone: 'role.stopped.group',
};
export const FAILURE_TEXT: Record<RoleFailure, MessageKey> = {
  busy: 'role.fail.busy', off: 'role.fail.off', unsure: 'role.fail.unsure', failed: 'role.fail.save', changed: 'role.fail.changed', gone: 'role.fail.gone',
};

/** 넘긴 일을 누구에게서 받나 — 한 줄 글. */
export function useAcceptText(): (r: Pick<RoleView, 'acceptFrom' | 'acceptAgentIds'>) => string {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  return (r) => {
    if (r.acceptFrom === null) return t('role.accept.unsetRead');
    const name = t(ACCEPT_NAME[r.acceptFrom]);
    if (r.acceptFrom !== 'listed') return name;
    return `${name}: ${r.acceptAgentIds.map((id) => (accounts[id] && !accounts[id]!.deleted ? `@${accounts[id]!.handle}` : t('role.agent.gone'))).join(', ')}`;
  };
}

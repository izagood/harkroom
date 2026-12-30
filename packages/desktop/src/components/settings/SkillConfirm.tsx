import { useEffect, useState } from 'react';
import { skillGroupOf, type WorkspaceSkillView } from '@harkroom/shared';
import type { SettingDelegates } from '../../lib/api';
import { useActiveStore, useCommunityRegistry } from '../../state/communities';
import { getController } from '../../state/controller';
import { useT } from '../../i18n/useT';
import { useAccountName } from './settingChangeParts';

/** 설정을 맡은 에이전트가 바로 쓴 본문이라 사람의 확인을 기다리는가. 끈 스킬은 아무도 쓰지 않으므로 묻지 않는다. */
export const needsConfirm = (s: WorkspaceSkillView): boolean => skillGroupOf(s) === 'approved' && !!s.unconfirmedAt;

/**
 * 목차의 「! n」 — 확인할 수 있는 관리자에게만 센다. 못 읽으면 0. 스킬 화면이 열려 있으면 그 화면이 읽은 수를 `set` 으로
 * 넣어, 목차와 「확인 필요」 묶음이 같은 값을 말한다.
 */
export function useSkillsToConfirm(): [number, (n: number) => void] {
  const community = useCommunityRegistry((r) => r.activeId);
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const revision = useActiveStore((s) => s.skillsRevision);
  const [found, setFound] = useState<{ community: string | null; n: number }>({ community: null, n: 0 });
  useEffect(() => {
    if (!isAdmin) return;
    let alive = true;
    void Promise.resolve()
      .then(() => getController().listSkills())
      .then((all) => { if (alive) setFound({ community, n: all.filter(needsConfirm).length }); })
      .catch(() => { if (alive) setFound({ community, n: 0 }); });
    return () => { alive = false; };
  }, [community, isAdmin, revision]);
  return [isAdmin && found.community === community ? found.n : 0, (n) => setFound({ community, n })];
}

/** 설정을 맡은 에이전트들. 관리자에게는 서버가 전부 준다. 못 읽으면 null — 「없다」고 적지 않는다. */
export function useSettingDelegates(isAdmin: boolean): SettingDelegates | null {
  const [data, setData] = useState<SettingDelegates | null>(null);
  useEffect(() => {
    if (!isAdmin) return;
    let alive = true;
    void Promise.resolve()
      .then(() => getController().settingDelegates())
      .then((d) => { if (alive) setData(d); })
      .catch(() => { if (alive) setData(null); });
    return () => { alive = false; };
  }, [isAdmin]);
  return data;
}

/** 지금 누가 새 내용을 쓰고 누가 아직인지. */
export function WhoUses({ skill, delegates }: { skill: WorkspaceSkillView; delegates: SettingDelegates | null }) {
  const t = useT();
  const nameOf = useAccountName();
  const accounts = useActiveStore((s) => s.accounts);
  const isNew = typeof skill.confirmedBody !== 'string';
  const chosen = delegates?.delegates.map((d) => d.agentId) ?? null;
  const others = Object.values(accounts).filter((a) => a.kind === 'agent' && !a.deleted && !chosen?.includes(a.id)).length;
  return (
    <div data-testid={`skill-who-${skill.slug}`} className="grid overflow-hidden rounded-row border border-border text-meta text-fg [grid-template-columns:repeat(auto-fit,minmax(min(100%,17rem),1fr))]">
      <div className="bg-state-active-surface px-3 py-2">
        <div className="font-semibold"><span aria-hidden="true">✓ </span>{chosen ? t(chosen.length === 0 ? 'skills.toConfirm.everyone' : 'skills.toConfirm.others', { count: others }) : t('skills.toConfirm.othersUnknown')}</div>
        <div>{t(isNew ? 'skills.toConfirm.usingNew' : 'skills.toConfirm.using')}</div>
      </div>
      {chosen?.length !== 0 && (
        <div className="bg-warning-surface px-3 py-2">
          <div className="font-semibold [overflow-wrap:anywhere]"><span aria-hidden="true">▲ </span>{chosen ? chosen.map(nameOf).join(', ') : t('skills.toConfirm.delegates')}</div>
          <div>{t(isNew ? 'skills.toConfirm.waitingNew' : 'skills.toConfirm.waiting')}</div>
        </div>
      )}
    </div>
  );
}

/**
 * 「에이전트」 화면의 본문 — 지금 하는 일과 기다리는 예약을 보고 멈추는 자리. 채널 자리에 선다(`Workspace`).
 *
 * 이 파일은 스토어와 서버를 두 묶음에 물려 주기만 한다. 두 목록은 **따로 묻는다**: 하는 일은 기기가 끊기면
 * 알 수 없지만 예약은 언제나 알 수 있다.
 */
import type { AgentWakeView } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { threadTitle, useAgentWakes, useThreadRoots, useVisibleTurns } from '../lib/agentTurns';
import { effectiveThreadTitle } from '../lib/threadTitle';
import { useT } from '../i18n/useT';
import { AgentTurns } from './AgentTurns';
import { AgentWaits } from './AgentWaits';

/** 빈 배열 리터럴을 매 렌더 새로 만들면 의존성이 매번 달라진다. */
const NO_TEAMS: never[] = [];

export function AgentTower({ onOpenThread }: {
  /** 스레드로 이동. **부르는 쪽이 칸까지 되돌린다** — 이 화면이 본문을 쥔 채면 그 채널이 가려진다. */
  onOpenThread: (threadRootId: string) => void;
}) {
  const t = useT();
  const { snapshot, retry } = useVisibleTurns();
  const wakes = useAgentWakes(true);
  const accounts = useActiveStore((s) => s.accounts);
  const me = useActiveStore((s) => s.me);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS;
  const channels = useActiveStore((s) => s.channels);
  const dms = useActiveStore((s) => s.dms);
  const set = useActiveStore((s) => s.set);

  const placeOf = (id: string): string | null => {
    const channel = channels.find((c) => c.id === id);
    if (channel?.name) return `${channel.visibility === 'private' ? '🔒' : '#'}${channel.name}`;
    const dm = dms.find((d) => d.id === id);
    if (!dm) return null;
    const who = dm.memberIds.filter((x) => x !== me?.id).map((x) => accounts[x]?.handle ?? '…').join(', ');
    return who ? t('automations.form.dmLabel', { who }) : t('sidebar.dm.justMe');
  };
  const servedTitle = (wake: AgentWakeView): string | null => effectiveThreadTitle(wake.threadTitle ?? {})?.text ?? null;
  const roots = useThreadRoots([
    ...(snapshot.kind === 'known' ? snapshot.turns.map((turn) => turn.threadRootId) : []),
    // 서버가 제목을 주지 않은 예약(옛 서버이거나 제목을 달지 않은 스레드)은 첫 글로 이름을 만든다. 볼 수 없는 곳이면 받아 오지 못한다.
    ...(wakes.kind === 'known' ? wakes.wakes.filter((w) => !servedTitle(w)).map((w) => w.threadRootId) : []),
  ]);
  const titleOf = (rootId: string): string | null => {
    const row = roots.get(rootId);
    return row ? effectiveThreadTitle({ ...row.threadTitle, rule: threadTitle(row, accounts, groups, teams) })?.text ?? null : null;
  };

  return (
    <main data-testid="agent-tower" className="flex min-w-0 flex-1 flex-col overflow-y-auto bg-surface">
      {/* 내 차례 화면과 같은 상한 — 넓은 창에서 이름과 단추가 멀어지지 않게 한다. */}
      <div className="w-full max-w-[960px]">
      <AgentTurns
        snapshot={snapshot} accounts={accounts} me={me} placeOf={placeOf} titleOf={titleOf}
        onOpenThread={onOpenThread} onRetry={() => { void retry(); }}
        onStop={(turns) => getController().cancelAgentTurns(turns.flatMap((turn) => turn.sessionId ?? []))}
        onOpenTerminal={({ agentAccountId, channelId, threadRootId }) => {
          if (threadRootId) set({ terminalTarget: { agentAccountId, channelId, threadRootId } });
        }}
      />
      <AgentWaits
        snapshot={wakes} accounts={accounts} placeOf={placeOf} onOpenThread={onOpenThread}
        titleOf={(wake) => servedTitle(wake) ?? titleOf(wake.threadRootId)}
      />
      <p className="px-5 pb-6 text-meta text-fg-muted break-keep">{t('agentTurns.scope')}</p>
      </div>
    </main>
  );
}

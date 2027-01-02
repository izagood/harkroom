import { useMemo } from 'react';
import type { AccountView, MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useWindowTerminal } from '../state/windowView';
import { Identity } from './Identity';
import { canOpenTerminal } from './TerminalChip';
import { useT } from '../i18n/useT';
import { useLocalLanes } from '../lib/localLanes';
import type { Liveness } from './../lib/threadState';
import type { ThreadTurn } from '../lib/threadProgress';

/**
 * 이 스레드에 참여 중인 에이전트의 얼굴(계획 Task 8 Step 3).
 *
 * ## 아바타의 세 얼굴
 *
 * 도는 자는 진하게, 응답 없는 자는 흐리게. **생존을 모를 때(`live === null`)는 전부 진하게**
 * 둔다 — `threadState`·`waitChain` 과 같은 규약이다. 모른다는 이유로 흐리게 그리면 소켓이
 * 잠깐 끊긴 동안 멀쩡한 에이전트가 죽은 것처럼 보인다.
 */
/** 머리에 펴는 아바타 수(시안 v1 안 B). 스레드 패널이 820px 보다 좁으면 `AVATAR_MAX_NARROW` 개만 — 나머지는 `+N`. */
export const AVATAR_MAX = 5;
export const AVATAR_MAX_NARROW = 3;

/** 등장 순서대로 — 먼저 말한 쪽이 먼저 선다. */
function threadAgents(messages: readonly MessageRow[], accounts: Readonly<Record<string, AccountView>>): AccountView[] {
  const seen = new Set<string>();
  for (const m of messages) {
    // 시스템 줄의 author 는 참여자가 아니다(C안 c3) — 알림 대상 에이전트일 뿐 그 스레드에서 말하지 않았다.
    if (m.kind !== 'system' && accounts[m.authorId]?.kind === 'agent') seen.add(m.authorId);
  }
  return [...seen].map((id) => accounts[id]!);
}

/**
 * 이 스레드에서 내가 열 수 있는 터미널(⋯ 메뉴 「터미널 보기」). 세션은 **(에이전트, 스레드)당 하나**라 여럿이 일하면
 * 문도 여럿이다. 판정은 `TerminalChip` 과 같다 — 소유자 본인만이고, 남의 에이전트는 비활성이 아니라 **없다**.
 *
 * 글을 쓴 에이전트에 **지금 도는 에이전트**(`turns`)를 더한다 — 첫 글이 늦거나 시작하다 멈춘 때가 터미널을 가장 보고
 * 싶은 때다. 말한 적도 없고 돌지도 않는 에이전트는 넣지 않는다: 열면 부르지도 않은 새 터미널이 뜬다.
 */
export function useThreadTerminals(
  messages: readonly MessageRow[],
  rootId: string | null,
  turns: readonly ThreadTurn[],
): { id: string; handle: string; blocked: boolean; current: boolean; open: () => void }[] {
  const accounts = useActiveStore((s) => s.accounts);
  const me = useActiveStore((s) => s.me);
  const lanes = useLocalLanes();
  // 이 패널이 선 **창의** 터미널 자리 — 스레드·채널 창에서 고르면 그 창에 연다.
  const terminal = useWindowTerminal();
  return useMemo(() => [...new Set([
    ...threadAgents(messages, accounts).map((a) => a.id),
    ...turns.map((x) => x.agentAccountId),
  ])].map((id) => accounts[id]).filter((a) => canOpenTerminal(a, me)).flatMap((account) => {
    const a = account!;
    const last = messages.findLast((m) => m.kind !== 'system' && m.authorId === a.id);
    // #98 앵커식 — `TerminalChip` 과 같은 식이어야 러너가 만든 세션을 찾는다. 글이 없으면 이 스레드 자신이 그 자리다.
    const threadRootId = last ? last.threadRootId ?? last.id : rootId;
    const channelId = (last ?? messages[0])?.channelId;
    if (!threadRootId || !channelId) return [];
    return [{
      id: a.id,
      handle: a.handle,
      // API 키로 도는 에이전트는 아직 터미널을 못 연다(designer v3 ⑥).
      blocked: lanes.has(a.id),
      current: terminal.target?.agentAccountId === a.id && terminal.target.threadRootId === threadRootId,
      open: () => terminal.open({ agentAccountId: a.id, channelId, threadRootId }),
    }];
  }), [messages, rootId, turns, accounts, me, lanes, terminal]);
}

export function ThreadParticipants({ messages, live, onMore }: {
  messages: MessageRow[]; live: Liveness;
  /** `+N` 을 누르면 — 에이전트 표 패널을 연다. */
  onMore?: () => void;
}) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);

  const all = threadAgents(messages, accounts);
  if (all.length === 0) return null;
  // 도는 에이전트를 앞으로 당긴다(시안 규칙 1) — 접힌 `+N` 뒤에 지금 일하는 쪽이 숨지 않게. 모르면 등장 순 그대로.
  const agents = live === null ? all : [...all.filter((a) => live.has(a.id)), ...all.filter((a) => !live.has(a.id))];
  const shown = agents.slice(0, AVATAR_MAX);
  const rest = agents.length - shown.length;
  const restNarrow = agents.length - Math.min(agents.length, AVATAR_MAX_NARROW);

  return (
    <div data-testid="thread-participants" className="flex items-center gap-1.5">
      <span className="flex -space-x-1" aria-hidden="true">
        {shown.map((a, i) => (
          <span
            key={a.id}
            // 좁은 패널(<820px)에서는 앞 5개만 — 패널 뿌리(thread-pane)가 `@container` 다.
            data-narrow-hidden={i >= AVATAR_MAX_NARROW || undefined}
            data-testid={`participant-${a.handle}`}
            // 모를 때는 흐리게 하지 않는다(위 주석).
            data-alive={live === null ? 'unknown' : live.has(a.id)}
            // #471: 아바타와 같은 곡률이 없으면 링이 각진 사각형으로 그려져 겹친 자리에 세로선이 생긴다.
            className={`rounded-avatar ring-1 ring-surface-raised ${live !== null && !live.has(a.id) ? 'opacity-40' : ''} ${i >= AVATAR_MAX_NARROW ? '@max-[820px]:hidden' : ''}`}
          >
            <Identity account={a} className="h-6 w-6 text-meta" variant="avatar" />
          </span>
        ))}
      </span>
      {restNarrow > 0 && (
        /* 넓을 때는 `+{rest}`, 좁을 때는 `+{restNarrow}` — 둘을 같은 자리에 두고 컨테이너 폭으로 하나만 보인다. */
        <button
          type="button"
          data-testid="participants-more"
          data-agents-panel-toggle=""
          aria-label={t('threadHead.more', { n: agents.length })}
          onClick={onMore}
          className={`rounded-row px-1 text-meta text-fg-muted hover:bg-surface-hover ${rest > 0 ? '' : '@min-[820px]:hidden'}`}
        >
          {rest > 0 && <span data-testid="participants-more-wide" className="@max-[820px]:hidden">+{rest}</span>}
          <span data-testid="participants-more-narrow" className={rest > 0 ? 'hidden @max-[820px]:inline' : ''}>+{restNarrow}</span>
        </button>
      )}
    </div>
  );
}

import { useState } from 'react';
import type { AccountView, MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useWindowTerminal } from '../state/windowView';
import { Identity } from './Identity';
import { useT } from '../i18n/useT';
import { useLocalLanes } from '../lib/localLanes';
import type { Liveness } from './../lib/threadState';

/**
 * 이 스레드에 참여 중인 에이전트 줄 + 터미널 선택자(계획 Task 8 Step 3·4).
 *
 * ## 아바타의 세 얼굴
 *
 * 도는 자는 진하게, 응답 없는 자는 흐리게. **생존을 모를 때(`live === null`)는 전부 진하게**
 * 둔다 — `threadState`·`waitChain` 과 같은 규약이다. 모른다는 이유로 흐리게 그리면 소켓이
 * 잠깐 끊긴 동안 멀쩡한 에이전트가 죽은 것처럼 보인다.
 *
 * ## 터미널이 왜 여기 있는가
 *
 * 세션은 **(에이전트, 스레드)당 하나**이므로 문은 스레드에 달린다. 여럿이 일하면 문도
 * 여럿이라 손잡이는 버튼이 아니라 **선택자**여야 한다(규칙 06).
 *
 * 소유자·admin 이 아닌 에이전트는 그 목록에 **아예 없다** — 비활성이 아니라 부재다.
 * 고를 것이 하나도 없으면 손잡이 자체를 그리지 않는다: 0 은 자리를 차지하지 않는다.
 *
 * 메시지의 `TerminalChip` 은 남겨 둔다 — 작은 화면에서 헤더가 먼저 접힌다.
 */
/** 머리에 펴는 아바타 수(시안 v1 안 B). 스레드 패널이 560px 보다 좁으면 `AVATAR_MAX_NARROW` 개만 — 나머지는 `+N`. */
export const AVATAR_MAX = 8;
export const AVATAR_MAX_NARROW = 5;

export function ThreadParticipants({ messages, live, onMore }: {
  messages: MessageRow[]; live: Liveness;
  /** `+N` 을 누르면 — 에이전트 표 패널을 연다. */
  onMore?: () => void;
}) {
  const t = useT();
  const lanes = useLocalLanes();
  const accounts = useActiveStore((s) => s.accounts);
  const me = useActiveStore((s) => s.me);
  // 이 패널이 선 **창의** 터미널 자리 — 스레드·채널 창에서 고르면 그 창에 연다(`useWindowTerminal`).
  const terminal = useWindowTerminal();
  const [open, setOpen] = useState(false);

  // 등장 순서를 지킨다 — 먼저 말한 쪽이 먼저 선다.
  const seen: string[] = [];
  for (const m of messages) {
    // 시스템 줄의 author 는 참여자가 아니다(C안 c3) — 알림 대상 에이전트일 뿐 그 스레드에서 말하지 않았다.
    if (m.kind !== 'system' && !seen.includes(m.authorId) && accounts[m.authorId]?.kind === 'agent') seen.push(m.authorId);
  }
  const all = seen.map((id) => accounts[id]).filter((a): a is AccountView => a != null);
  if (all.length === 0) return null;
  // 도는 에이전트를 앞으로 당긴다(시안 규칙 1) — 접힌 `+N` 뒤에 지금 일하는 쪽이 숨지 않게. 모르면 등장 순 그대로.
  const agents = live === null ? all : [...all.filter((a) => live.has(a.id)), ...all.filter((a) => !live.has(a.id))];
  const shown = agents.slice(0, AVATAR_MAX);
  const rest = agents.length - shown.length;
  const restNarrow = agents.length - Math.min(agents.length, AVATAR_MAX_NARROW);

  /**
   * 터미널을 열 수 있는 에이전트만 목록에 든다. 판정은 `TerminalChip` 과 **같아야 한다** —
   * 서버의 `checkOwnerOrAdmin` 이 진짜 게이트이고, 화면이 더 넓으면 눌러서 403 을 받고
   * 더 좁으면 admin 이 열 수 있는 문을 못 찾는다.
   */
  const openable = agents.filter((a) => {
    if (!me) return false;
    const isOwner = a.ownerAccountId !== null && a.ownerAccountId === me.id;
    return me.isAdmin || isOwner;
  });

  /** 이 스레드에서 그 에이전트의 마지막 메시지 — 세션의 스레드 키를 그것으로 낸다. */
  const lastOf = (id: string): MessageRow =>
    [...messages].reverse().find((m) => m.authorId === id)!;

  return (
    <div data-testid="thread-participants" className="flex items-center gap-1.5">
      <span className="flex -space-x-1" aria-hidden="true">
        {shown.map((a, i) => (
          <span
            key={a.id}
            // 좁은 패널(<560px)에서는 앞 5개만 — 패널 뿌리(thread-pane)가 `@container` 다.
            data-narrow-hidden={i >= AVATAR_MAX_NARROW || undefined}
            data-testid={`participant-${a.handle}`}
            // 모를 때는 흐리게 하지 않는다(위 주석).
            data-alive={live === null ? 'unknown' : live.has(a.id)}
            // #471: 아바타와 같은 곡률이 없으면 링이 각진 사각형으로 그려져 겹친 자리에 세로선이 생긴다.
            className={`rounded-avatar ring-1 ring-surface-raised ${live !== null && !live.has(a.id) ? 'opacity-40' : ''} ${i >= AVATAR_MAX_NARROW ? '@max-[560px]:hidden' : ''}`}
          >
            {/* `h-5` 상자에는 10px 글리프가 짝이다(`Identity` 의 주석) — 이 자리만 9px 이라
                같은 20px 원인데 인박스의 아바타보다 머리글자가 작았다. 4단과는 무관한
                축이지만 **상자별로 하나여야** 하는 값이므로 짝을 맞춘다. */}
            <Identity account={a} className="h-5 w-5 text-[10px]" variant="avatar" />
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
          className={`rounded-row px-1 text-meta text-fg-muted hover:bg-surface-hover ${rest > 0 ? '' : '@min-[560px]:hidden'}`}
        >
          {rest > 0 && <span data-testid="participants-more-wide" className="@max-[560px]:hidden">+{rest}</span>}
          <span data-testid="participants-more-narrow" className={rest > 0 ? 'hidden @max-[560px]:inline' : ''}>+{restNarrow}</span>
        </button>
      )}

      {openable.length > 0 && (
        <div className="relative">
          <button
            data-testid="terminal-picker"
            aria-expanded={open}
            className="rounded-row px-1.5 py-0.5 text-meta text-fg-muted hover:bg-surface-hover"
            onClick={() => setOpen((v) => !v)}
          >
            {t('chat.terminalMenu')}
          </button>
          {open && (
            <ul
              data-testid="terminal-picker-menu"
              className="absolute right-0 z-10 mt-1 min-w-32 rounded-card
                         bg-surface-raised py-1 shadow-float"
            >
              {openable.map((a) => (
                <li key={a.id}>
                  <button
                    data-testid={`terminal-open-${a.handle}`}
                    // API 키로 도는 에이전트는 아직 터미널을 못 연다(designer v3 ⑥) — 목록에 두되 꺼 둔다.
                    disabled={lanes.has(a.id)}
                    title={lanes.has(a.id) ? t('agents.lane.terminalBlocked') : undefined}
                    className="w-full px-3 py-1 text-left text-meta hover:bg-surface-hover disabled:cursor-not-allowed disabled:opacity-60"
                    onClick={() => {
                      const m = lastOf(a.id);
                      terminal.open({
                        agentAccountId: a.id,
                        channelId: m.channelId,
                        // #98 앵커식 — `TerminalChip` 과 같은 식이어야 러너가 만든 세션을 찾는다.
                        threadRootId: m.threadRootId ?? m.id,
                      });
                      setOpen(false);
                    }}
                  >
                    @{a.handle}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}

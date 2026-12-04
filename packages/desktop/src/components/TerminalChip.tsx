import { useId } from 'react';
import type { AccountView, MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useWindowTerminal } from '../state/windowView';
import { useT } from '../i18n/useT';
import { useLocalLane } from '../lib/localLanes';

/**
 * 진행 중인 에이전트 터미널로 들어가는 진입점(#141 Phase 2, 스펙 §5 "소유자").
 *
 * **소유자가 아니면 칩 자체가 없다 — 비활성이 아니라 부재다.** 스펙의 원 요구가
 * "에이전트 작업은 기본은 안 보여야 맞다"이므로, 눌러도 안 되는 버튼을 보여 주는 것은
 * 그 요구를 반쯤 어긴다: 남의 러너 셸이 여기 있다는 사실 자체가 새고, 사람은 권한을
 * 달라고 물을 대상을 찾게 된다. 서버도 같은 판정으로 403 을 주지만(그쪽이 진짜 게이트다),
 * 화면은 그 판정을 **미리 반영**해서 없는 문을 그리지 않는다.
 *
 * admin 도 허용한다 — 서버의 `checkOwnerOrAdmin` 과 같은 판정이어야 한다. 화면이 더
 * 좁으면 admin 이 열 수 있는 문을 못 찾고, 더 넓으면 눌러서 403 을 받는다.
 *
 * 소유자가 `null` 인 에이전트에는 admin 에게만 뜬다: `008` 마이그레이션이 backfill 을
 * 넣지 않은 것은 의도였고(#181), 그래서 `null` 은 "아무나"가 아니라 "아직 아무도"다.
 */
export function TerminalChip({ account, message, variant = 'chip' }: {
  account: AccountView | undefined;
  /**
   * 칩이 붙어 있는 메시지(#339). 에이전트 id 만으로는 부족하다 — 세션은 (에이전트,
   * 스레드)당 하나라, 같은 에이전트가 스레드 여럿에서 돌면 어느 스레드의 터미널을
   * 보려는 것인지는 **눌린 메시지**만이 안다.
   */
  message: MessageRow;
  /**
   * `primary` 면 주 버튼 모양 [터미널 열기](폴더 신뢰 카드). `secondary` 면 테두리 있는 보조 버튼 —
   * 카드 바탕이 칩과 같은 `surface-raised` 인 자리(느린 시작 카드)에서 글자로만 보이지 않게 한다. 기본은 칩이다.
   */
  variant?: 'chip' | 'primary' | 'secondary';
}) {
  const me = useActiveStore((s) => s.me);
  // 누른 칩이 선 **창의** 터미널 자리 — 새 창 안 칩은 그 창에 연다(`useWindowTerminal`).
  const terminal = useWindowTerminal();
  // 훅은 아래 두 `return null` 보다 먼저여야 한다.
  const t = useT();
  // API 키로 도는 에이전트(이 맥 설정)는 아직 터미널을 못 연다(designer v3 ⑥) — 문은 그리되 꺼 두고 까닭을 단다.
  const lane = useLocalLane(account?.id);
  const reasonId = useId();

  if (!account || !canOpenTerminal(account, me)) return null;

  if (lane) {
    // `disabled` 가 아니라 `aria-disabled` 다(designer n2) — `disabled` 는 키보드 포커스를 빼서 까닭(title)에 닿을 길이 없다.
    // 포커스는 받되 누르면 아무것도 안 하고, 까닭은 `aria-describedby` 로 스크린리더에 읽힌다.
    return (
      <>
        <button
          type="button"
          aria-disabled="true"
          aria-describedby={reasonId}
          data-testid="terminal-chip-lane-blocked"
          className="cursor-not-allowed rounded-row bg-surface-raised px-1.5 py-0.5 text-meta text-fg-subtle opacity-60"
          title={t('agents.lane.terminalBlocked')}
          onClick={(e) => e.preventDefault()}
        >
          {t('terminal.chip.label')}
        </button>
        <span id={reasonId} className="sr-only">{t('agents.lane.terminalBlocked')}</span>
      </>
    );
  }

  return (
    <button
      onClick={() => terminal.open({
        agentAccountId: account.id,
        channelId: message.channelId,
        // #98 앵커식: 채널 최상위 멘션(threadRootId 가 null)은 그 메시지 자신이 스레드
        // 루트다. 러너(agent/main.ts)가 같은 식으로 세션의 스레드 키를 만들므로,
        // 여기서 다른 식을 쓰면 패널이 그 세션을 영영 못 찾는다.
        threadRootId: message.threadRootId ?? message.id,
      })}
      data-testid={variant === 'primary' ? 'terminal-chip-primary' : variant === 'secondary' ? 'terminal-chip-secondary' : undefined}
      className={variant === 'primary'
        ? 'rounded-row bg-accent px-2 py-0.5 text-meta font-medium text-fg-on-strong hover:bg-accent-hover'
        : variant === 'secondary'
          ? 'rounded-row border border-border bg-surface px-1.5 py-0.5 text-meta text-fg hover:bg-surface-hover'
          : 'rounded-row bg-surface-raised px-1.5 py-0.5 text-meta text-fg hover:bg-surface-hover'}
      title={t('terminal.chip.open', { handle: account.handle })}
    >
      {t(variant === 'primary' ? 'gate.terminal.open' : 'terminal.chip.label')}
    </button>
  );
}

/** 칩이 스스로 그려지는가 — 부르는 쪽이 칩 대신 다른 말을 둘 때 같은 판정을 쓴다. */
export function canOpenTerminal(account: AccountView | undefined, me: AccountView | null): boolean {
  if (!account || account.kind !== 'agent' || !me) return false;
  // `ownerAccountId === null` 은 `me.id` 와 결코 같아지지 않으므로 이 비교만으로도
  // admin 전용이 되지만, 판정의 근거를 비교의 부산물로 두지 않는다 —
  // `auth/plugin.ts::checkOwnerOrAdmin` 이 같은 이유로 null 분기를 명시한다.
  const isOwner = account.ownerAccountId !== null && account.ownerAccountId === me.id;
  return me.isAdmin || isOwner;
}

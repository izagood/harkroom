import { readDeviceWait, readWakeLoop, readWakeMeta, WAKE_CHECKED_EMOJI, type MessageRow } from '@harkroom/shared';
import { displayBody } from '../lib/mention';
import { useActiveStore } from '../state/communities';
import { selectAccountNames, shownHandle } from '../lib/accountNames';
import { stampLabel } from '../lib/day';
import { useLocale, useT } from '../i18n/useT';
import { DeviceMoveRow, DeviceWaitRow } from './DeviceWaitRow';

/**
 * 기다림을 **상태 한 줄**로 그린다(마이그레이션 040 · 규칙 02).
 *
 * 이 줄이 있는 이유: 2026-09-07 15:15 에 사용자가 화면을 보고 물은 것이 "죽었나 도나?"
 * 였고, 화면은 그 답을 갖고 있지 않았다. 예약이 보이지 않으면 **조용히 기다리는 6분과
 * 죽은 6분이 똑같이 보인다** — 그래서 이 한 줄이 예약의 존재 이유의 절반을 차지한다.
 *
 * 말풍선이 아닌 이유: 발화가 아니다. 러너의 발화 판정도 이것을 세지 않는다
 * (agent/src/prompt.ts::countOwnPostsSince) — 화면과 러너가 같은 것을 같게 본다.
 *
 * 시각을 `stampLabel` 로 읽는 이유: 서버는 ISO 사실만 싣는다(`readWakeMeta`
 * 주석). 문자열로 구워 보냈다면 이 줄은 다른 시간대에서 거짓을 말하게 된다.
 *
 * ✅ 상태(2026-11-05): 깨어난 턴이 새 글 없이 끝나면 러너가 **보통 글 대신** 이 줄에 ✅를 단다. 줄 주인이 단 것만 확인이다 — 사람이
 * 단 ✅로 「확인함」이 되면 거짓이다. 줄 자체가 상태이므로 리액션 칩은 그리지 않고, 초록 강조도 하지 않는다(끝난 대기는 나를 막지 않는다, 규칙 03).
 *
 * 🔁 목적 확인 줄(2026-11-29): 서버가 목적을 다시 알리려고 세운 줄(`meta.wake.loop`)은 회차와 시각만 말한다. 사유는 에이전트에게
 * 하는 긴 지시문이라 사람에게는 hover 로만 보인다. 시계 대신 🔁 를 쓰는 것은 에이전트가 건 예약과 서버가 다시 부르는 줄을 가르려는 것이다.
 */
/** 빈 배열 리터럴을 매 렌더 새로 만들지 않는다. */
const NO_TEAMS_FALLBACK: never[] = [];

export function WakeRow({ message }: { message: MessageRow }) {
  const t = useT();
  const author = useActiveStore((s) => s.accounts[message.authorId]);
  const locale = useLocale();
  // 사유도 본문이다 — 본문 렌더러를 지나지 않으므로 `<@id>` 를 여기서 푼다(`lib/mention` 주석).
  // 이름 쪽만 구독한다 — 상태·아바타 이벤트에 행마다 다시 그려지지 않도록(`lib/accountNames`).
  const accounts = useActiveStore(selectAccountNames);
  // 집합·팀 토큰(#845)도 이름으로 되돌린다 — 안 주면 미리보기에 `@알 수 없음` 이 뜬다.
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS_FALLBACK;
  const wake = readWakeMeta(message.meta);
  // 시각을 못 읽어도 줄은 그린다 — 대기 자체가 사실이고, 시각을 모르는 것이 그 사실을 지우지 않는다.
  const label = wake === null || Number.isNaN(new Date(wake.wakeAt).getTime())
    ? null
    : stampLabel(wake.wakeAt, locale);
  const checked = message.reactions.some((r) => r.emoji === WAKE_CHECKED_EMOJI && r.accountIds.includes(message.authorId));
  const checkedLabel = checked && wake?.checkedAt && !Number.isNaN(new Date(wake.checkedAt).getTime())
    ? stampLabel(wake.checkedAt, locale)
    : null;
  const reason = displayBody(message, accounts, groups, teams);
  const status = checked
    ? (checkedLabel === null ? t('chat.wake.checked') : t('chat.wake.checkedAt', { when: checkedLabel }))
    : (label === null ? t('chat.wake.again') : t('chat.wake.againAt', { when: label }));

  const loop = readWakeLoop(wake);
  if (loop && wake) {
    const stamp = (iso: string | undefined): string | null =>
      typeof iso === 'string' && !Number.isNaN(new Date(iso).getTime()) ? stampLabel(iso, locale) : null;
    const fired = stamp(wake.firedAt);
    const phase = checked ? status
      : typeof wake.firedAt === 'string' ? (fired === null ? null : t('chat.wake.loop.firedAt', { when: fired }))
      : typeof wake.canceledAt === 'string' ? t('chat.wake.loop.canceled')
      : (label === null ? t('chat.wake.loop.again') : t('chat.wake.loop.againAt', { when: label }));
    // 첫 회차는 견줄 지난 회차가 없다. ✅ 줄은 문구가 이미 「새로 없음」이다.
    const tail = checked || loop.round <= 1 ? null : t(loop.changed ? 'chat.wake.loop.changed' : 'chat.wake.loop.quiet');
    const pending = !checked && typeof wake.firedAt !== 'string' && typeof wake.canceledAt !== 'string';
    const parts = [t('chat.wake.loop.round', { round: loop.round, max: loop.max }), phase].filter((x): x is string => x !== null);
    const chips = [tail, pending && loop.round >= loop.max ? t('chat.wake.loop.last') : null].filter((x): x is string => x !== null);
    return (
      <div data-testid="wake-row" data-loop-round={loop.round} className="px-4 py-0.5">
        <div className="flex items-center gap-1.5 text-meta text-fg-muted" title={reason}>
          <span aria-hidden="true" className="shrink-0">{checked ? WAKE_CHECKED_EMOJI : '🔁'}</span>
          <span className="shrink-0 font-medium text-fg-agent">{shownHandle(author, t)}</span>
          <span className="min-w-0 truncate">{parts.join(' · ')}</span>
          {/* 좁으면 꼬리(「새로 없음 · 마지막」)가 먼저 줄고, 시각이 든 본문은 나중에 준다(LP4 n1). */}
          {chips.length > 0 && <span className="min-w-0 shrink-[999] truncate text-fg-subtle">· {chips.join(' · ')}</span>}
        </div>
      </div>
    );
  }

  // 시각이 아니라 기기나 이 턴의 끝을 기다리는 줄 — 적힌 시각을 「다시 본다」로 읽으면 틀린다.
  if (wake && readDeviceWait(wake)) return <DeviceWaitRow message={message} wake={wake} />;
  if (wake && !checked && (wake.deviceMove !== undefined || wake.notLinked !== undefined)) return <DeviceMoveRow message={message} wake={wake} />;

  return (
    <div data-testid="wake-row" className="px-4 py-0.5">
      <div
        className="flex items-center gap-1.5 text-meta text-fg-muted"
        title={checkedLabel !== null && label !== null ? t('chat.wake.checkedTitle', { when: label, checked: checkedLabel }) : undefined}
      >
        {/* 시계는 강조가 아니다 — 기다리는 것은 나를 막지 않는다(규칙 03). */}
        <span aria-hidden="true" className="shrink-0">{checked ? WAKE_CHECKED_EMOJI : '🕐'}</span>
        <span className="shrink-0 font-medium text-fg-agent">{shownHandle(author, t)}</span>
        <span className="shrink-0 whitespace-nowrap">{status}</span>
        <span className="min-w-0 truncate text-fg-subtle" title={reason}>· {reason}</span>
      </div>
    </div>
  );
}

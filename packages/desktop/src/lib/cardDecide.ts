import type { Translate } from '../i18n';
import type { DecideCheck, DecideScopeCard } from './api';

/**
 * 승인 카드 하나를 이 사람이 어디까지 정할 수 있나 — 서버 `decide-check` 의 `card` 칸. 단추는 `options` 만 보고 고르고,
 * 나머지는 문구를 고르는 값이다. 칸이 없거나 모르는 꼴이면 null 이고, 화면은 이 칸이 생기기 전 그대로 그린다.
 * 단추는 안내일 뿐이고 판정은 누를 때 서버가 다시 한다.
 */
export function readDecideCard(check: DecideCheck | null): DecideScopeCard | null {
  const c = check?.card as unknown as Record<string, unknown> | null | undefined;
  if (!c || typeof c !== 'object' || !Array.isArray(c.options)) return null;
  if (c.upTo !== 'none' && c.upTo !== 'once' && c.upTo !== 'week') return null;
  return {
    upTo: c.upTo,
    options: c.upTo === 'none' ? [] : c.options.filter((o): o is string => typeof o === 'string'),
    why: c.why === 'stage' || c.why === 'not_asker' || c.why === 'asker_unknown' ? c.why : null,
    stage: c.stage === 1 || c.stage === 2 || c.stage === 3 ? c.stage : null,
  };
}

const level = (card: DecideScopeCard, t: Translate): string =>
  card.why === 'stage' && card.stage !== null ? ` ${t('cardDecide.level', { n: String(card.stage) })}` : '';

const onlyOwner = (owner: string | null, t: Translate): string =>
  owner ? t('cardDecide.onlyOwner', { owner }) : t('cardDecide.onlyOwnerUnnamed');

const ownerDecides = (owner: string | null, t: Translate): string =>
  owner ? t('cardDecide.ownerDecides', { owner }) : t('decideBy.unnamed.owner');

/** 7일 단추를 뺀 자리의 까닭. `left` 는 여기서 허락할 다른 길이 남았나. */
export function noWeekParts(card: DecideScopeCard, owner: string | null, left: boolean, t: Translate): { head: string; why: string } {
  const who = onlyOwner(owner, t);
  return left
    ? { head: t('commandCard.noWeek.head'), why: t('cardDecide.noWeek', { who }) + level(card, t) }
    : { head: t('cardDecide.weekOnly.head'), why: t('cardDecide.weekOnly.why', { who }) + level(card, t) };
}

/** 아무것도 정할 수 없는 사람에게 — 누가 정하고, 왜 나는 아닌가. */
export function cannotDecideText(card: DecideScopeCard, owner: string | null, t: Translate): string {
  const tail = card.why === 'not_asker' ? ` ${t('cardDecide.notAsker')}` : card.why === 'asker_unknown' ? ` ${t('cardDecide.askerUnknown')}` : level(card, t);
  return ownerDecides(owner, t) + tail;
}

/** 누름이 거절된 뒤. `unread` 는 다시 읽지도 못한 것, `named` 는 누가 정하는지까지 말한 문구다. */
export interface Refused { text: string; unread: boolean; named: boolean }

/** `before`·`now` 는 누르기 전과 다시 읽은 값. `approvals` 는 이 카드에 실린 허락 선택지(거절 말고)다. */
export function refusedText(before: DecideScopeCard | null, now: DecideScopeCard, owner: string | null, approvals: readonly string[], t: Translate): Refused {
  const line = (why: string, named: boolean): Refused => ({ text: t('cardDecide.refused', { why }), unread: false, named });
  const decides = ownerDecides(owner, t);
  const left = approvals.some((o) => now.options.includes(o));
  // 이 카드에서 누를 수 있는 것이 그대로면 「바뀌었다」고 하지 않는다 — 다른 까닭으로 거절된 것이다.
  if ([...approvals, 'deny'].every((o) => (!before || before.options.includes(o)) === now.options.includes(o))) {
    return line(t('cardDecide.notAccepted'), false);
  }
  if (before && before.stage !== now.stage && now.why === 'stage') {
    if (now.upTo === 'none') {
      return line(`${now.stage === null ? t('cardDecide.ended') : t('cardDecide.moved', { n: String(now.stage) })}. ${decides}`, true);
    }
    if (now.upTo === 'once' && now.stage !== null) {
      return line(`${t('cardDecide.movedNoWeek', { n: String(now.stage) })}. ${left ? t('cardDecide.onceLeft') : decides}`, !left);
    }
  }
  return line(t('cardDecide.changed'), false);
}

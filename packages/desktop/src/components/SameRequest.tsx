import { readAskMeta, type InboxTodayOpenItem, type MessageRow, type PermissionMirrorMeta } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useT } from '../i18n/useT';
import { lineWithHandles } from '../lib/mention';
import { plainText, visibleLines } from '../lib/plainText';
import { effectiveThreadTitle, ruleTitleFromText } from '../lib/threadTitle';
import { CardMessageLink } from './CardMessageLink';
import { STANDING } from './MandateLineBody';

/** 같은 요청이 다른 스레드의 카드에서 기다린다는 줄인가(서버 `permissionMirror.sameRequest`). */
export function sameRequestOf(meta: Record<string, unknown> | undefined): PermissionMirrorMeta | null {
  const m = meta?.permissionMirror as PermissionMirrorMeta | undefined;
  return m?.sameRequest === true && typeof m.rootId === 'string' ? m : null;
}

/** 다른 스레드에 선 한 줄. 정하는 자리는 원래 카드 하나뿐이라 여기에는 고를 것을 두지 않는다. */
export function SameRequestLine({ message, mirror }: { message: MessageRow; mirror: PermissionMirrorMeta }) {
  const t = useT();
  const ask = readAskMeta(message.meta);
  const target = <code className="rounded-sm bg-surface-sunken px-1 font-mono">{plainText(mirror.target ?? '')}</code>;
  const answered = ask?.answeredWith ?? null;
  const state = answered === 'deny' ? 'denied' : answered && STANDING.includes(answered) ? 'allowed' : answered ? 'elsewhere'
    : ask?.closedReason === 'expired' ? 'expired' : ask?.closedAt ? 'closed' : 'waiting';
  return (
    <p data-testid="same-request" data-state={state} className="py-0.5 text-sub text-fg-muted [overflow-wrap:anywhere]">
      {state === 'waiting' ? <>{target} {t('sameRequest.waiting')}</> : <>{t(`sameRequest.${state}`)} · {target}</>}{' '}
      <CardMessageLink messageId={mirror.rootId} className="whitespace-nowrap text-link underline" testId="same-request-open">{t('sameRequest.open')}</CardMessageLink>
    </p>
  );
}

/**
 * 버튼 바로 위 — 이 허락이 어느 스레드까지 미치나. 좁은 허락은 이 스레드의 턴에만 통한다. `narrow`·`wide` 는 그 카드에 있는 버튼의 이름이다.
 * 거절은 기다리는 스레드 모두에 미친다. 이름을 모르는 스레드는 수만 적고, 하나뿐이면 그 수에 링크를 건다.
 */
export function AlsoThreads({ threads, narrow, wide }: { threads: NonNullable<InboxTodayOpenItem['alsoThreads']>; narrow?: string | null; wide?: string | null }) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams);
  if (threads.length === 0) return null;
  const named = threads.flatMap((x) => {
    const name = effectiveThreadTitle({
      // 지운 뒤에 보이는 글자가 없는 이름은 없는 이름이다 — 글자 없는 링크가 서지 않게 고르기 전에 지운다.
      manual: visibleLines(x.threadTitle?.manual ?? ''), agent: visibleLines(x.threadTitle?.agent ?? ''),
      rule: x.threadExcerpt ? visibleLines(ruleTitleFromText(visibleLines(lineWithHandles(x.threadExcerpt, accounts, groups, teams ?? undefined))) ?? '') : null,
    })?.text;
    return name ? [{ id: x.threadRootId, name }] : [];
  });
  const unnamed = threads.filter((x) => !named.some((n) => n.id === x.threadRootId));
  const rest = t(named.length > 0 ? 'sameRequest.unnamed' : 'sameRequest.places', { count: unnamed.length });
  const only = unnamed.length === 1 ? unnamed[0] : undefined;
  return (
    <div data-testid="also-threads" className="mt-2 text-sub text-fg-muted">
      {narrow && <p data-testid="reach-here">{t('sameRequest.reachHere', { name: narrow, count: threads.length })}</p>}
      {wide && <WideReach name={wide} others={threads.length} />}
      <DenyReach others={threads.length} />
      <p>{t('sameRequest.alsoWaiting')}{' '}
        {named.map((x, i) => <span key={x.id}>{i > 0 && ', '}<CardMessageLink messageId={x.id} className="text-link underline">{x.name}</CardMessageLink></span>)}
        {unnamed.length > 0 && <span>{named.length > 0 && ', '}{only ? <CardMessageLink messageId={only.threadRootId} className="text-link underline">{rest}</CardMessageLink> : rest}</span>}
      </p>
    </div>
  );
}

/** [거절]이 적용되는 스레드 수. `others` 는 이 카드의 스레드 말고 같이 기다리는 수다. */
function DenyReach({ others }: { others: number }) {
  const t = useT();
  return <p data-testid="reach-deny">{t('sameRequest.reachAll', { name: t('mandateCard.deny'), count: others + 1 })}</p>;
}

/** 오래 가는 허락이 적용되는 스레드 수. `name` 은 그 버튼의 이름이다. */
function WideReach({ name, others }: { name: string; others: number }) {
  const t = useT();
  return <p data-testid="reach-wide">{t('sameRequest.reachAll', { name, count: others + 1 })}</p>;
}

/** 묶음 카드의 줄 — 스레드 모두에 적용되는 답만 적는다. 좁은 허락의 「이 스레드」는 거기서 묶음이 선 스레드로 읽힌다. */
export function BundleReach({ ids, wide, canDeny }: { ids: unknown; wide: string | null; canDeny: boolean }) {
  const others = (Array.isArray(ids) ? ids : []).filter((x) => typeof x === 'string').length;
  if (others === 0 || (!wide && !canDeny)) return null;
  return <div className="mt-2 text-sub text-fg-muted">{wide && <WideReach name={wide} others={others} />}{canDeny && <DenyReach others={others} />}</div>;
}

/** 스레드의 권한 카드 — 카드에는 스레드 id 만 있어 이름은 받아 둔 첫 글에서 찾는다. */
export function CardAlsoThreads({ ids, channelId, narrow, wide }: { ids: unknown; channelId: string; narrow: string | null; wide: string | null }) {
  const messages = useActiveStore((s) => s.messages[channelId]);
  const threads = (Array.isArray(ids) ? ids : []).filter((x): x is string => typeof x === 'string').map((id) => {
    const root = messages?.find((m) => m.id === id && !m.deletedAt);
    return { threadRootId: id, ...(root ? { threadExcerpt: root.body } : {}), ...(root?.threadTitle ? { threadTitle: root.threadTitle } : {}) };
  });
  return <AlsoThreads threads={threads} narrow={narrow} wide={wide} />;
}

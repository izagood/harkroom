import { readAskMeta, type InboxTodayOpenItem, type MessageRow, type PermissionMirrorMeta } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useT } from '../i18n/useT';
import { lineWithHandles } from '../lib/mention';
import { plainText } from '../lib/plainText';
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
 * 버튼 바로 위 — 이 허락이 어느 스레드까지 미치나. 「이번 실행만」은 이 스레드의 턴에만 통한다(`narrow`).
 * 이름을 모르는 스레드는 수만 적는다.
 */
export function AlsoThreads({ threads, narrow, wide }: { threads: NonNullable<InboxTodayOpenItem['alsoThreads']>; narrow?: boolean; wide?: string | null }) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams);
  if (threads.length === 0) return null;
  const named = threads.flatMap((x) => {
    const name = effectiveThreadTitle({
      manual: x.threadTitle?.manual, agent: x.threadTitle?.agent,
      rule: x.threadExcerpt ? ruleTitleFromText(plainText(lineWithHandles(x.threadExcerpt, accounts, groups, teams ?? undefined))) : null,
    })?.text;
    return name ? [{ id: x.threadRootId, name: plainText(name) }] : [];
  });
  const rest = threads.length - named.length;
  return (
    <div data-testid="also-threads" className="mt-2 text-sub text-fg-muted">
      {wide && <p>{t('sameRequest.reachAll', { name: wide, count: threads.length + 1 })}</p>}
      {narrow && <p>{wide && `${t('mandateCard.turn')}: `}{t('sameRequest.reachHere', { count: threads.length })}</p>}
      <p>{t('sameRequest.alsoWaiting')}{' '}
        {named.map((x, i) => <span key={x.id}>{i > 0 && ', '}<CardMessageLink messageId={x.id} className="text-link underline">{x.name}</CardMessageLink></span>)}
        {rest > 0 && <span>{named.length > 0 && ', '}{t('sameRequest.unnamed', { count: rest })}</span>}
      </p>
    </div>
  );
}

/** 스레드의 권한 카드 — 카드에는 스레드 id 만 있어 이름은 받아 둔 첫 글에서 찾는다. */
export function CardAlsoThreads({ ids, channelId, narrow, wide }: { ids: unknown; channelId: string; narrow: boolean; wide: string | null }) {
  const messages = useActiveStore((s) => s.messages[channelId]);
  const threads = (Array.isArray(ids) ? ids : []).filter((x): x is string => typeof x === 'string').map((id) => {
    const root = messages?.find((m) => m.id === id && !m.deletedAt);
    return { threadRootId: id, ...(root ? { threadExcerpt: root.body } : {}) };
  });
  return <AlsoThreads threads={threads} narrow={narrow} wide={wide} />;
}

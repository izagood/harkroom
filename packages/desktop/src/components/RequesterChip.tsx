/**
 * 「누구의 일」 — 이 일을 누가 시켰는지.
 *
 * 누구를 보여도 되는지는 서버가 정해 `requestedBy` 에 싣는다. 여기서는 받은 것만 그리고, 칸이 없으면 자리도 없다.
 * 모르는 몫은 점선과 `?` 로 따로 세운다 — 「내가 시킨 일」로 치지 않는다.
 */
import type { AccountView, AgentTurnRequester } from '@harkroom/shared';
import { useT } from '../i18n/useT';
import { Identity } from './Identity';

const CHIP = 'inline-flex max-w-full items-center gap-1 rounded-full border px-2 text-meta font-medium';

const NAME_MAX = 16;
const shorten = (name: string): string => {
  const chars = [...name];
  return chars.length > NAME_MAX ? `${chars.slice(0, NAME_MAX - 1).join('')}…` : name;
};

/** 이름 둘을 나란히 적을 때 하나의 폭(라틴 글자 수). 한글·한자·가나는 두 칸으로 센다 — 글자 수로 세면 폭 420 에서 「시킨 일」이 밀려난다. */
const PAIR_WIDTH = 14;
const widthOf = (c: string): number => (/[\u1100-\u11ff\u2e80-\ud7af\uf900-\ufaff\uff00-\uff60]/.test(c) ? 2 : 1);
const shortenPair = (name: string): string => {
  const chars = [...name];
  if (chars.reduce((n, c) => n + widthOf(c), 0) <= PAIR_WIDTH) return name;
  let used = 1; // 말줄임표
  const kept: string[] = [];
  for (const c of chars) { used += widthOf(c); if (used > PAIR_WIDTH) break; kept.push(c); }
  return `${kept.join('')}…`;
};

export function RequesterChip({ by, accounts, meId, testId }: {
  by: AgentTurnRequester | undefined;
  accounts: Record<string, AccountView>;
  meId: string | null;
  testId: string;
}) {
  const t = useT();
  if (!by) return null;
  const ids = [...new Set(by.accountIds)];
  const mine = meId !== null && ids.includes(meId);
  const others = ids.filter((id) => id !== meId);
  const nameOf = (id: string): string => accounts[id]?.displayName || accounts[id]?.handle || t('agentTurns.bySomeone');
  const [first, second] = others;

  const describe = (name: (id: string) => string): string | null => {
    if (!first) return mine ? t('requestedTurns.mine') : null;
    if (mine) return others.length === 1 ? t('agentTurns.byMeAnd', { name: name(first) }) : t('agentTurns.byMeAndMany', { n: others.length });
    if (!second) return t('agentTurns.byName', { name: name(first) });
    return others.length === 2
      ? t('agentTurns.byTwo', { a: name(first), b: name(second) })
      : t('agentTurns.byMany', { name: name(first), n: others.length - 1 });
  };
  // 긴 이름은 이름만 줄인다 — 통째로 자르면 「시킨 일」이 사라져 무슨 표시인지 모른다. 온 이름은 `title` 에 있다.
  const pair = !mine && others.length === 2;
  const label = describe((id) => (accounts[id] ? (pair ? shortenPair : shorten)(nameOf(id)) : nameOf(id)));
  const onlyMe = mine && !first;
  // 얼굴은 둘까지. 나를 앞에 둔다 — 글의 차례와 같다.
  const faces = onlyMe ? [] : [...(mine ? [meId] : []), ...others].slice(0, 2);

  return (
    <>
      {label !== null && (
        <span data-testid={testId} data-mine={onlyMe || undefined} title={describe(nameOf) ?? undefined}
          className={`${CHIP} ${onlyMe ? 'border-link text-link' : 'border-border-strong bg-surface-raised text-fg'}`}>
          {onlyMe ? <span aria-hidden="true">■</span> : faces.map((id) => (
            <span key={id} aria-hidden="true" className="flex shrink-0"><Identity account={accounts[id]} variant="avatar" className="!h-4 !w-4" /></span>
          ))}
          <span className="truncate">{label}</span>
        </span>
      )}
      {by.unknown && (
        <span data-testid={`${testId}-unknown`} className={`${CHIP} border-dashed border-warning-border text-warning`}>
          <span aria-hidden="true">?</span>
          <span className="truncate">{t('agentTurns.byUnknown')}</span>
        </span>
      )}
    </>
  );
}

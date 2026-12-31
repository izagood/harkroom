import type { ReactNode } from 'react';
import type { SettingChangeField, SettingChangeKind } from '../../lib/api';
import { useActiveStore } from '../../state/communities';
import { useT } from '../../i18n/useT';
import type { MessageKey, Translate } from '../../i18n';
import { Overlay } from '../Overlay';
import { Value, changedLines, fieldOf, sharesTier } from '../SettingAskCard';
import { MoreBelow, useMoreBelow } from './moreBelow';

/** 「설정 변경」 화면의 두 탭이 함께 쓰는 조각. */

/** 계정의 보이는 이름. 명부에 없으면 「사람」이다 — 이름을 지어내지 않는다. */
export function useAccountName(): (id: string | null | undefined) => string {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  return (id) => {
    const a = id && Object.hasOwn(accounts, id) ? accounts[id] : undefined;
    return a?.displayName || a?.handle || t('common.someone');
  };
}

export const fieldLabel = (name: string, kind: SettingChangeKind, t: Translate): string =>
  (kind === 'skill' && name === 'body' ? t('settingAsk.field.skillBody') : fieldOf(name, t));

/** 값을 볼 수 있는 칸인가. 가린 칸은 `withheld` 가 있고 앞뒤 값이 없다. */
export const isOpen = (f: SettingChangeField): boolean => !('withheld' in f) && 'before' in f && 'after' in f;

const LONG = 160;
/** 줄로 견줄 글인가. */
export const isText = (name: string, ...values: unknown[]): boolean =>
  name === 'instructions' || name === 'body' || values.some((v) => typeof v === 'string' && (v.length > LONG || v.includes('\n')));
const str = (v: unknown): string => (typeof v === 'string' ? v : '');

/** 바뀐 줄만 보인다. 더함과 지움은 기호와 글자로도 갈린다. */
export function LineDiff({ before, after, label }: { before: unknown; after: unknown; label: string }) {
  const t = useT();
  const { lines } = changedLines(str(before), str(after));
  const { box, more, measure } = useMoreBelow<HTMLUListElement>(after);
  return (
    <div>
    <ul ref={box} onScroll={measure} aria-label={label} tabIndex={0} className="max-h-72 overflow-y-auto rounded-row border border-border text-meta">
      {lines.map((l, i) => ('same' in l
        ? <li key={i} className="border-y border-border bg-surface-sunken px-2 py-1 text-fg-muted first:border-t-0 last:border-b-0">⋯ {t('settingAsk.sameLines', { count: l.same })}</li>
        : (
          <li key={i} className={`grid grid-cols-[minmax(3.6rem,max-content)_minmax(0,1fr)] gap-2 px-2 py-1 ${l.mark === '+' ? 'bg-state-active-surface' : 'bg-warning-surface'}`}>
            <span className={`font-semibold ${l.mark === '+' ? 'text-link' : 'text-warning'}`}>{l.mark} {t(l.mark === '+' ? 'settingChanges.added' : 'settingChanges.removed')}</span>
            <span className={`whitespace-pre-wrap text-fg [overflow-wrap:anywhere] ${l.mark === '+' ? '' : 'line-through'}`}>{l.text}</span>
          </li>
        )))}
    </ul>
    {more && <MoreBelow />}
    </div>
  );
}

export function diffCount(before: unknown, after: unknown, t: Translate): string {
  const { added, removed } = changedLines(str(before), str(after));
  if (removed === 0) return t('settingChanges.linesAdded', { added });
  if (added === 0) return t('settingChanges.linesRemoved', { removed });
  return t('settingChanges.lines', { added, removed });
}

/** 전 → **뒤**. 차례는 줄이 여럿이라 위아래로 둔다. */
export function FromTo({ name, before, after }: { name: string; before: unknown; after: unknown }) {
  const t = useT();
  const tiered = name === 'pool' && (sharesTier(before) || sharesTier(after));
  const stack = name === 'pool';
  return (
    <div className={`break-keep text-fg [overflow-wrap:anywhere] ${stack ? 'space-y-1' : ''}`}>
      <span className={`text-fg-muted ${stack ? 'block' : ''}`}><Value v={before} name={name} tiered={tiered} /></span>
      <span aria-hidden> → </span><span className="sr-only">{t('settingAsk.to')}</span>
      <b className={`font-semibold ${stack ? 'block' : ''}`}><Value v={after} name={name} tiered={tiered} /></b>
    </div>
  );
}

/** 이 화면의 겹창 — 제목, 스크롤되는 본문, 오른쪽 아래 버튼. 하는 중에는 닫히지 않는다. */
export function Dialog({ title, children, actions, busy = false, onClose, testId, narrow = false }: {
  title: string; children: ReactNode; actions: ReactNode; busy?: boolean; onClose(): void; testId: string; narrow?: boolean;
}) {
  const close = () => { if (!busy) onClose(); };
  return (
    <Overlay label={title} onClose={close} onOutside={() => undefined} align="center" className={`w-full ${narrow ? 'max-w-[440px]' : 'max-w-[560px]'}`}>
      <div data-testid={testId} className="flex min-h-0 flex-col break-keep [overflow-wrap:anywhere]">
        <h2 className="px-5 pt-4 text-name font-semibold text-fg">{title}</h2>
        <div className="min-h-0 overflow-y-auto px-5 py-3">{children}</div>
        <div className="flex flex-wrap justify-end gap-2 border-t border-border px-5 py-3">{actions}</div>
      </div>
    </Overlay>
  );
}

/** 주의할 것 한 줄 — 느낌표 상자와 글. */
export function Notice({ children, testId }: { children: ReactNode; testId?: string }) {
  return (
    <div data-testid={testId} className="mt-1.5 flex items-start gap-1.5 break-keep text-meta text-fg">
      <span aria-hidden className="mt-px grid size-4 shrink-0 place-items-center rounded-sm bg-accent font-semibold leading-none text-fg-on-strong">!</span>
      <span className="min-w-0">{children}</span>
    </div>
  );
}

/** 문장 목록 — 앞 기호는 읽히지 않는다. */
export function Points({ mark = '·', items }: { mark?: string; items: (string | false)[] }) {
  return (
    <ul className="mt-1 space-y-1 text-fg">
      {items.filter((x): x is string => x !== false).map((x) => <li key={x} className="flex gap-1.5"><span aria-hidden>{mark}</span><span className="min-w-0">{x}</span></li>)}
    </ul>
  );
}

export const KIND_KEY: Record<SettingChangeKind, MessageKey> = {
  agent: 'settingChanges.kind.agent', automation: 'settingChanges.kind.automation', skill: 'settingChanges.kind.skill',
};

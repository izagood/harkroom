/** 「사용 허용」 목록·주기·거두기가 함께 쓰는 조각. */
import type { ReactNode } from 'react';
import type { UseItems, UsePlace, UseStage, UseSubject, UseWhy } from '@harkroom/shared';
import { useActiveStore } from '../../state/communities';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n/en';
import type { Growth } from '../../lib/useGrants';

export const STAGE_NAME: Record<UseStage, MessageKey> = { 1: 'use.stage.1', 2: 'use.stage.2', 3: 'use.stage.3' };
const STAGE_TONE: Record<UseStage, string> = {
  1: 'border-border-strong text-fg',
  2: 'border-state-active bg-state-active-surface text-fg',
  3: 'border-warning-border bg-warning-surface text-warning',
};

/** 단계는 색만으로 가르지 않는다 — 숫자와 이름이 늘 같이 선다. */
export function StageChip({ stage }: { stage: UseStage | null }) {
  const t = useT();
  return (
    <span data-stage={stage ?? 'none'} className={`inline-block whitespace-nowrap rounded-row border px-1.5 text-meta font-semibold ${stage ? STAGE_TONE[stage] : 'border-dashed border-border-strong text-fg-muted'}`}>
      {t(stage ? STAGE_NAME[stage] : 'use.none')}
    </span>
  );
}

/** 대상의 이름. 계정·그룹을 아직 모르면 id 를 대신 적지 않는다. */
export function useSubjectName(): (s: UseSubject) => string {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  return (s) => {
    if (s.kind === 'channel_members') return t('use.subject.channelMembers');
    if (s.kind === 'anyone') return t('use.subject.anyone');
    if (s.kind === 'group') {
      const g = groups.find((x) => x.id === s.id);
      return g ? `@${g.handle}` : t('use.subject.someGroup');
    }
    const a = s.id ? accounts[s.id] : undefined;
    return a ? a.displayName || a.handle : t('use.subject.someone');
  };
}

export function usePlaceName(): (p: UsePlace) => string {
  const t = useT();
  const channels = useActiveStore((s) => s.channels);
  return (p) => {
    if (p.kind === 'all') return t('use.place.all');
    const name = p.kind === 'channel' ? channels.find((c) => c.id === p.channelId)?.name : null;
    return name ? `#${name}` : t('use.place.hidden');
  };
}

export function useDay(): (iso: string) => string {
  const locale = useLocale();
  return (iso) => new Date(iso).toLocaleDateString(locale, { month: 'long', day: 'numeric' });
}

export function useWhyText(): (w: UseWhy, revives: boolean) => string {
  const t = useT();
  const name = useSubjectName();
  return (w, revives) => {
    if (w.kind === 'none') return t('use.why.none');
    if (w.kind === 'group') return t(revives ? 'use.why.groupAgain' : 'use.why.group', { group: name({ kind: 'group', id: w.groupId }) });
    if (w.kind === 'channel_members') return t('use.why.channelMembers');
    if (w.kind === 'anyone') return t('use.why.anyone');
    return t('use.why.person');
  };
}

export function itemLabels(items: UseItems, t: ReturnType<typeof useT>): string[] {
  return [
    ...items.secrets.map((x) => t('use.item.secret', { name: x.name })),
    ...items.apis.map((x) => t('use.item.api', { name: x.name })),
    ...(items.memory ? [t('use.item.memory')] : []),
    ...items.mcp.map((name) => t('use.item.mcp', { name })),
  ];
}

/** 「2단계」 — 문장 안에서 쓰는 짧은 이름. */
export const shortStage = (stage: UseStage, t: ReturnType<typeof useT>): string => t('use.stage.short', { n: stage });

/** 늘어나는 것을 단계·항목·기한 차례로. 정지된 비밀은 따로 적는다. */
export function growthLines(g: Growth, t: ReturnType<typeof useT>, withExpiry = true): string[] {
  const up = g.revives ?? g.rises;
  const live = itemLabels({ ...g.items, secrets: g.items.secrets.filter((x) => !x.paused) }, t);
  const paused = itemLabels({ secrets: g.items.secrets.filter((x) => x.paused), apis: [], memory: false, mcp: [] }, t);
  return [
    ...(up !== null ? [t('use.grow.stage', { stage: shortStage(up, t) })] : []),
    ...(live.length > 0 ? [t('use.grow.items', { items: live.join(', ') })] : []),
    ...(paused.length > 0 ? [t('use.grow.itemsPaused', { items: paused.join(', ') })] : []),
    ...(withExpiry && g.expiry ? [t(g.expiry === 'none' ? 'use.grow.expiryNone' : 'use.grow.expiryLater')] : []),
  ];
}

export function ItemChips({ items }: { items: UseItems }) {
  const t = useT();
  const labels = itemLabels(items, t);
  if (labels.length === 0) return <span className="text-fg-muted">{t('use.item.none')}</span>;
  return (
    <span className="flex min-w-0 flex-wrap gap-1">
      {labels.map((x) => <span key={x} className="max-w-full rounded-row border border-border px-1.5 text-meta text-fg [overflow-wrap:anywhere]">{x}</span>)}
    </span>
  );
}

export function Note({ tone = 'info', role, testId, children }: { tone?: 'info' | 'warn' | 'done' | 'unsure' | 'wait'; role?: 'alert' | 'status'; testId?: string; children: ReactNode }) {
  const sign = { info: 'i', warn: '!', done: '✓', unsure: '?', wait: '⏳' }[tone];
  const look = tone === 'warn' ? 'border-warning-border bg-warning-surface'
    : tone === 'unsure' ? 'border-dashed border-border-strong'
      : tone === 'done' ? 'border-state-active bg-state-active-surface' : 'border-border bg-surface-sunken';
  return (
    <div role={role} data-testid={testId} className={`flex gap-2 break-keep rounded-row border px-2.5 py-1.5 text-sub text-fg [overflow-wrap:anywhere] ${look}`}>
      <span aria-hidden="true" className="shrink-0 font-semibold">{sign}</span>
      <div className="min-w-0 flex-1">{children}</div>
    </div>
  );
}

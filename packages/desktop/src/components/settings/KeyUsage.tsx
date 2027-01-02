/**
 * 「API 키 사용량」(시안 v2) — 키 하나가 카드 하나, 펼치면 모델마다 한 줄. 접은 줄과 펼친 줄의 칸이 위아래로 맞는다.
 *
 * 네 칸을 더한 「총 토큰」은 두지 않는다 — 거의 캐시 읽기만 남는다. 상태는 글자와 기호로 말하고 색만으로 가르지 않는다.
 * 칸 폭이 760px 보다 좁으면 이름이 한 줄을 다 쓰고 네 칸이 그 아래로 내려간다 — 그보다 좁은데 한 줄로 두면 수 칸이 자리를 다 써서
 * 이름이 글자 단위로 꺾인다. 400px 보다 좁으면 네 칸도 두 칸씩 두 줄로 나눈다.
 */
import { Fragment, useId, useState, type ReactNode } from 'react';

import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n/en';
import {
  DELETED_SHOWN, deletedKeys, deletedTitles, KEY_USAGE_DAYS, MODELS_SHOWN, periodLine, sumTokens, usedTime,
  type KeyUsage, type KeyUsageDays, type KeyUsageRow, type ModelUsage, type Tokens,
} from '../../lib/keyUsage';
import { tokenLabel } from '../../lib/workCost';
import { Button } from './primitives';
import { Chevron, ChoiceSeg, LoadError, Tag } from './rows';
import type { KeyUsageState } from './useKeyUsage';

const GRID = 'grid grid-cols-2 items-end gap-x-2 gap-y-1 pr-3.5 @min-[400px]:grid-cols-4 @min-[760px]:grid-cols-[minmax(0,1fr)_repeat(4,4.75rem)_5.5rem_2.5rem] @min-[760px]:items-center @min-[760px]:gap-x-3';
const COLUMNS: readonly { key: keyof Tokens; label: MessageKey; cache?: true }[] = [
  { key: 'input', label: 'keyUsage.input' }, { key: 'output', label: 'keyUsage.output' },
  { key: 'cacheRead', label: 'keyUsage.cacheRead', cache: true }, { key: 'cacheWrite', label: 'keyUsage.cacheWrite', cache: true },
];
const DAYS: Record<KeyUsageDays, MessageKey> = { 1: 'keyUsage.days.today', 7: 'keyUsage.days.week', 30: 'keyUsage.days.month' };

/** 칸 머리 — 제목, 무엇을 세는지, 기간. 세는 범위는 수보다 먼저 읽혀야 한다. */
export function KeyUsageHead({ state }: { state: KeyUsageState }) {
  const t = useT();
  const line = useId();
  return (
    <>
      <div className="mb-2 flex flex-wrap items-end justify-between gap-x-5 gap-y-2 break-keep">
        <div className="min-w-0 flex-[1_1_260px]">
          <h3 className="font-semibold text-fg">{t('keyUsage.title')}</h3>
          <p className="mt-0.5 text-fg">{t('keyUsage.separate')}</p>
          <p className="mt-0.5 text-meta text-fg-muted">{t('keyUsage.scope')}</p>
        </div>
        <div className="flex flex-col items-start gap-1 @min-[760px]:items-end">
          <ChoiceSeg dense label={t('keyUsage.period')} describedBy={line} value={state.days} onChange={state.setDays}
            options={KEY_USAGE_DAYS.map((d) => ({ value: d, label: t(DAYS[d]) }))} />
          <p id={line} data-testid="key-usage-period" className="min-h-[1lh] text-meta text-fg-muted">{state.usage && periodLine(state.usage, t)}</p>
        </div>
      </div>
      {/* 읽는 중은 칸 전체에 하나 — 키마다 두면 화면 낭독기가 같은 말을 키 수만큼 읽는다. */}
      <p role="status" className="sr-only">{!state.usage && !state.failed && t('keyUsage.loading')}</p>
      {state.failed && <LoadError testId="key-usage-error" title={t('keyUsage.loadFailed')} onRetry={state.reload} />}
      <div aria-hidden="true" className={`hidden pb-1 pl-3.5 text-right text-meta text-fg-muted @min-[760px]:grid ${GRID}`}>
        <span />{COLUMNS.map((c) => <span key={c.key} title={c.key === 'input' ? t('keyUsage.inputHint') : undefined}>{t(c.label)}</span>)}<span>{t('keyUsage.lastUsed')}</span><span />
      </div>
    </>
  );
}

export function KeyUsageFoot() {
  return <p data-testid="key-usage-foot" className="mb-4 break-keep px-0.5 text-meta text-fg-muted">{useT()('keyUsage.retention')}</p>;
}

function Numbers({ n, strong }: { n: Tokens; strong: boolean }) {
  const t = useT();
  const locale = useLocale();
  return COLUMNS.map((c) => (
    <div key={c.key} data-testid={`key-usage-${c.key}`} className="min-w-0 @min-[760px]:text-right">
      <span className="block text-meta text-fg-muted @min-[760px]:sr-only" title={c.key === 'input' ? t('keyUsage.inputHint') : undefined}>{t(c.label)} </span>
      <span className={`whitespace-nowrap tabular-nums ${c.cache ? 'text-fg-muted' : strong ? 'font-semibold text-fg' : 'font-medium text-fg'}`}
        title={t('keyUsage.tokens', { n: new Intl.NumberFormat(locale).format(n[c.key]) })}>{tokenLabel(n[c.key], locale)}</span>
    </div>
  ));
}

function LastUsed({ at, now }: { at: number | null; now: number }) {
  const t = useT();
  // 90일보다 전에 썼을 수 있다 — 「쓴 적 없음」이라고 하지 않고 비운다.
  if (at === null) return <span className="hidden @min-[760px]:block" />;
  return (
    <div data-testid="key-usage-last" className="col-span-full text-meta text-fg-muted @min-[760px]:col-span-1 @min-[760px]:text-right">
      <span className="@min-[760px]:sr-only">{t('keyUsage.lastUsed')} </span>{usedTime(at, now, t)}
    </div>
  );
}

function ModelLine({ m, now }: { m: ModelUsage; now: number }) {
  const t = useT();
  return (
    <div data-testid="key-usage-model" className={`border-t border-border bg-surface-sunken py-2 pl-10 @min-[760px]:pl-3.5 ${GRID}`}>
      <div className="col-span-full flex min-w-0 flex-wrap items-baseline gap-x-2 @min-[760px]:col-span-1 @min-[760px]:pl-6.5">
        <span className={`min-w-0 [overflow-wrap:anywhere] ${m.model === null ? 'text-fg-muted' : 'font-mono text-meta text-fg'}`}>{m.model ?? t('keyUsage.unknownModel')}</span>
        <span className="whitespace-nowrap text-meta text-fg-muted">{t('keyUsage.turns', { count: m.turns })}</span>
      </div>
      <Numbers n={m} strong={false} />
      <LastUsed at={m.lastUsedAt} now={now} />
      <span className="hidden @min-[760px]:block" />
    </div>
  );
}

/** 긴 주소가 낱말 중간보다 점 뒤에서 먼저 꺾이게 한다. 마지막 점 뒤는 뺀다 — 「com」만 다음 줄에 남는다. */
function DotBreaks({ text }: { text: string }) {
  const parts = text.split('.');
  return parts.map((p, i) => <Fragment key={i}>{p}{i < parts.length - 1 && '.'}{i < parts.length - 2 && <wbr />}</Fragment>);
}

/**
 * 키 하나. `row` 가 없으면(아직 못 읽었거나 목록에 막 들어온 키) 수 자리를 비운다 — 0 으로 적지 않는다.
 * `children` 은 그 키에 딸린 것(쓰는 에이전트 없음·고치는 칸)이다.
 */
export function KeyUsageCard({ testId, title, tags, sub, row, loading, now, users, deleted = false, menu, children }: {
  testId: string; title: string; tags: ReactNode; /** 접었을 때만 이름 아래에 서는 흐린 한 줄. */ sub?: string;
  row: KeyUsageRow | null; loading: boolean; now: number; users: readonly string[]; deleted?: boolean; menu?: ReactNode; children?: ReactNode;
}) {
  const t = useT();
  const body = useId();
  const [open, setOpen] = useState(false);
  const [all, setAll] = useState(false);
  const models = row?.models ?? [];
  const missed = row?.turnsWithoutTokens ?? 0;
  const only = models.length === 0 && missed > 0;
  // 펼쳐도 나올 것이 없는 줄에는 화살표를 두지 않는다. 쓰는 에이전트는 수를 못 읽었어도 안다.
  const canOpen = models.length > 0 || users.length > 0;
  const shown = open && canOpen;
  return (
    <section data-testid={testId} aria-label={title} className={`mb-2.5 rounded-card border bg-surface-raised ${deleted ? 'border-dashed border-border-strong' : 'border-border'}`}>
      <div className={`relative py-2.5 pl-3.5 ${GRID}`}>
        <div className={`col-span-full flex min-w-0 items-start gap-1.5 @min-[760px]:col-span-1 ${menu ? 'pr-12 @min-[760px]:pr-0' : ''}`}>
          <span className="flex w-5 shrink-0 justify-center">
            {canOpen && <Chevron open={open} controls={body} label={t(open ? 'keyUsage.collapse' : 'keyUsage.expand', { name: title })} onToggle={() => setOpen(!open)} />}
          </span>
          <div className="min-w-0 break-keep [overflow-wrap:anywhere]">
            <div className="flex flex-wrap items-center gap-1.5 font-medium text-fg"><span><DotBreaks text={title} /></span>{tags}</div>
            {sub && !shown && <div data-testid="key-usage-top-model" className="text-meta text-fg-muted">{sub}</div>}
          </div>
        </div>
        {row === null
          // 이름이 윗줄을 쓰는 배치에서는 막대가 오른쪽 위의 ⋯ 바로 아래에 온다 — 닿지 않게 띄운다.
          ? <div className="col-span-full min-h-[1lh] pt-2.5 @min-[760px]:col-span-5 @min-[760px]:pt-0">{loading && <div aria-hidden="true" className="h-2.5 animate-pulse rounded-full bg-border motion-reduce:animate-none" />}</div>
          : (
            <>
              {models.length > 0 ? <Numbers n={sumTokens(models)} strong /> : (
                <div data-testid="key-usage-none" className="col-span-full break-keep text-meta text-fg-muted @min-[760px]:col-span-4">
                  {only ? <><span className="block text-fg"><span aria-hidden="true">? </span>{t('keyUsage.onlyMissed', { count: missed })}</span>{t('keyUsage.onlyMissedNote')}</> : t('keyUsage.none')}
                </div>
              )}
              <LastUsed at={row.lastUsedAt} now={now} />
            </>
          )}
        <div className="absolute right-3.5 top-2 @min-[760px]:static @min-[760px]:justify-self-end">{menu}</div>
        {missed > 0 && !only && !shown && <p data-testid="key-usage-missed" className="col-span-full pl-6.5 text-meta text-fg"><span aria-hidden="true">? </span>{t('keyUsage.missed', { count: missed })}</p>}
      </div>
      {children && <div className="space-y-2 px-3.5 pb-3">{children}</div>}
      {shown && (
        <div id={body}>
          {models.slice(0, all ? undefined : MODELS_SHOWN).map((m, i) => <ModelLine key={m.model ?? `?${i}`} m={m} now={now} />)}
          {!all && models.length > MODELS_SHOWN && (
            <div className="border-t border-border py-2 pl-10 pr-3.5"><Button testId="key-usage-more-models" onClick={() => setAll(true)}>{t('keyUsage.moreModels', { n: models.length - MODELS_SHOWN })}</Button></div>
          )}
          {missed > 0 && !only && (
            <div data-testid="key-usage-missed" className="break-keep border-t border-border py-2 pl-10 pr-3.5 text-meta text-fg-muted">
              <span className="block font-medium text-fg"><span aria-hidden="true">? </span>{t('keyUsage.missed', { count: missed })}</span>{t('keyUsage.missedNote')}
            </div>
          )}
          {users.length > 0 && <p className="border-t border-border py-2 pl-10 pr-3.5 text-meta text-fg-muted [overflow-wrap:anywhere]">{t('keyUsage.agents', { names: users.join(', ') })}</p>}
          {deleted && <p className="break-keep border-t border-border py-2 pl-10 pr-3.5 text-meta text-fg-muted">{t('keyUsage.deletedNote')}</p>}
        </div>
      )}
    </section>
  );
}

/** 지운 키 — 맨 끝에 최근에 쓴 것부터. 넷부터는 셋만 보이고 접는다. */
export function DeletedKeys({ usage }: { usage: KeyUsage }) {
  const t = useT();
  const [all, setAll] = useState(false);
  const rows = deletedKeys(usage);
  const titles = deletedTitles(rows, t);
  const top = (k: KeyUsageRow) => {
    const model = k.models[0]?.model ?? t('keyUsage.unknownModel');
    return k.models.length > 1 ? t('keyUsage.topModel', { model, n: k.models.length - 1 }) : model;
  };
  const rest = all ? 0 : rows.length - DELETED_SHOWN;
  return (
    <>
      {rows.slice(0, rest > 0 ? DELETED_SHOWN : undefined).map((k, i) => (
        <KeyUsageCard key={k.credentialId} testId={`key-usage-deleted-${k.credentialId}`} title={titles[i]!} deleted row={k} loading={false} now={usage.now} users={[]}
          sub={top(k)} tags={<Tag><span aria-hidden="true">– </span>{t('keyUsage.deleted')}</Tag>} />
      ))}
      {rest > 0 && <div className="mb-2.5"><Button testId="key-usage-more-deleted" onClick={() => setAll(true)}>{t('keyUsage.moreDeleted', { count: rest })}</Button></div>}
    </>
  );
}

/**
 * 「에이전트」 화면의 **기다리는 예약**(대화 쪽 시안 11판). 하는 일이 없을 때 「멈췄나, 기다리나」에 답한다.
 *
 * 예약은 서버의 표에 있어 기기가 끊겨도 알 수 있다 — 위의 「하는 일」을 못 받았어도 이 묶음은 따로 선다.
 * 하나도 없으면 아무것도 그리지 않는다.
 */
import type { AccountView, AgentWakeView } from '@harkroom/shared';
import type { AgentWakesSnapshot } from '../lib/agentTurns';
import { localDayKey, monthDayLabel, timeLabel } from '../lib/day';
import { waitLabel } from '../lib/time';
import { useLocale, useT } from '../i18n/useT';
import type { Locale, Translate } from '../i18n';
import { accountName } from './AgentTurns';
import { Identity } from './Identity';
import { ErrorState } from './ui/PaneState';

/** 한 시간 안이면 남은 시간, 그 뒤면 시각을 적는다. 오늘이 아니면 날짜를 앞에 둔다. */
export function wakeWhen(iso: string, now: number, locale: Locale, t: Translate): string {
  const at = Date.parse(iso);
  if (!Number.isFinite(at)) return t('agentWaits.whenUnknown');
  const left = at - now;
  if (left < 60_000) return t('agentWaits.soon');
  if (left < 3_600_000) return t('agentWaits.in', { wait: waitLabel(left, locale, t) });
  const today = new Date(now);
  const day = localDayKey(iso) === localDayKey(today.toISOString()) ? '' : `${monthDayLabel(iso, locale, today)} `;
  return t('agentWaits.at', { time: `${day}${timeLabel(iso, locale)}` });
}

export function AgentWaits({ snapshot, accounts, titleOf, placeOf, onOpenThread, now = Date.now() }: {
  snapshot: AgentWakesSnapshot;
  accounts: Record<string, AccountView>;
  /** 예약이 돌아갈 스레드의 제목. 없으면 `null`. */
  titleOf: (wake: AgentWakeView) => string | null;
  placeOf: (channelId: string) => string | null;
  onOpenThread: (threadRootId: string) => void;
  now?: number;
}) {
  const t = useT();
  const locale = useLocale();
  if (snapshot.kind === 'checking') return null;
  if (snapshot.kind === 'unknown') {
    return (
      <section data-testid="agent-waits" className="max-w-[960px] px-5 pb-4">
        <ErrorState frame="box" testId="agent-waits-unknown" title={t('agentWaits.unknown')} raw={{ label: t('agentTurns.unknownRaw'), text: snapshot.reason }} />
      </section>
    );
  }
  if (!snapshot.wakes.length) return null;
  return (
    <section data-testid="agent-waits" aria-labelledby="agent-waits-title" className="max-w-[960px] px-5 pb-4">
      <h3 id="agent-waits-title" className="pb-2 text-sub font-semibold text-fg-muted">{t('agentWaits.title', { n: snapshot.wakes.length })}</h3>
      <ul className="divide-y divide-border rounded-card border border-border bg-surface-raised">
        {snapshot.wakes.map((wake) => {
          const title = titleOf(wake);
          const place = placeOf(wake.channelId);
          // 제목도 채널 이름도 없으면 내가 볼 수 없는 곳이다 — 눌러도 열리지 않으니 단추로 두지 않는다.
          const hidden = !title && !place;
          const where = hidden ? t('agentWaits.hidden') : title ? t('agentWaits.thread', { title }) : t('agentWaits.untitled', { place: place! });
          const who = accountName(accounts[wake.agentAccountId]) ?? t('agentTurns.someone');
          const body = (
            <>
              <Identity account={accounts[wake.agentAccountId]} variant="avatar" className="h-6 w-6 shrink-0" />
              {/* 좁으면 시각이 아래 줄로 내려간다 — 어느 스레드인지가 먼저 읽혀야 한다. */}
              <span className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2.5">
                <span className="flex min-w-0 flex-1 basis-72 flex-wrap items-baseline gap-x-2">
                  <span className="max-w-full truncate text-body font-semibold text-fg" title={who}>{who}</span>
                  <span className="min-w-0 max-w-full truncate text-sub text-fg-muted" title={where}>{where}</span>
                </span>
                <span data-testid={`agent-wait-when-${wake.id}`} className="shrink-0 whitespace-nowrap text-sub text-fg-muted">{wake.deviceWait ? t('deviceWait.list') : wakeWhen(wake.wakeAt, now, locale, t)}</span>
              </span>
            </>
          );
          const row = 'flex w-full min-w-0 items-center gap-2.5 px-3 py-2 text-left';
          return (
            <li key={wake.id} data-testid={`agent-wait-${wake.id}`}>
              {hidden ? <div className={row}>{body}</div> : (
                <button type="button" data-testid={`agent-wait-open-${wake.id}`} title={wake.deviceWait ? undefined : wake.reason ?? undefined}
                  onClick={() => onOpenThread(wake.threadRootId)} className={`${row} rounded-card hover:bg-surface-hover`}>
                  {body}
                </button>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

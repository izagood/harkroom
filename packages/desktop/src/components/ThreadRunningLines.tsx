import type { AccountView } from '@harkroom/shared';
import type { DrawerItem } from '../lib/threadWork';
import { elapsedMs } from '../lib/progressGroup';
import { runningLabel } from '../lib/time';
import { useMinuteTick } from '../lib/useMinuteTick';
import { useActiveStore } from '../state/communities';
import { useLocale, useT } from '../i18n/useT';
import { WorkingDots } from './ui/StateChip';

/** 끝줄이 「일하는 중」을 말할 항목들. 목록 안의 같은 말(진행 줄·접힌 띠의 칩)은 이 에이전트들 것을 뺀다. */
export function runningLineItems(items: readonly DrawerItem[], accounts: Record<string, AccountView>): DrawerItem[] {
  return items.filter((i) => i.group === 'running' && i.detail.kind === 'turn' && i.actorId !== null && accounts[i.actorId]);
}

/**
 * 글 목록 끝의 「일하는 중」 줄 — 도는 에이전트마다 하나(시안 6판). 머리의 칩은 **있다**만 말하고, 누가 얼마나 무엇을 하는지는 여기다.
 * 뒷말(「— ○○」)은 이번 턴에 올린 진행 글이나 작업 제목이 있을 때만 붙는다. 못 읽은 것(`turnUnknown`)은 그리지 않는다 — 머리의 「확인할 것」 이 말한다.
 */
export function ThreadRunningLines({ items, onDetail }: {
  items: readonly DrawerItem[];
  /** 그 에이전트의 터미널을 여는 길. 열 수 없으면 `null` — 버튼이 없다. */
  onDetail: (agentId: string) => (() => void) | null;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const running = runningLineItems(items, accounts);
  useMinuteTick(running.length > 0);
  if (running.length === 0) return null;
  const now = Date.now();
  return (
    <ul data-testid="thread-running" aria-label={t('thread.running.label')} className="flex flex-col gap-1 px-5 py-2 text-sub text-fg-muted">
      {running.map((item) => {
        const ms = item.at === null ? null : elapsedMs(item.at, now);
        const open = onDetail(item.actorId!);
        return (
          <li key={item.key} className="flex min-w-0 items-center gap-2.5">
            <span className="flex shrink-0 text-state-active"><WorkingDots /></span>
            <span className="min-w-0 truncate" title={item.title ?? undefined}>
              <span className="font-semibold text-fg">{accounts[item.actorId!]!.handle}</span>{' '}
              {t('thread.chip.working')}
              {ms !== null && ` · ${runningLabel(ms, locale, t)}`}
              {item.title && ` — ${item.title}`}
            </span>
            {open && (
              <button type="button" data-testid="thread-running-detail" className="ml-auto shrink-0 rounded-row text-link hover:underline" onClick={open}>
                {t('thread.running.detail')}
              </button>
            )}
          </li>
        );
      })}
    </ul>
  );
}

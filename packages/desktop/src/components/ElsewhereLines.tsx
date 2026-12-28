import { useState } from 'react';
import type { MessageKey } from '../i18n';
import { elsewhereLines, type ElsewhereLine, type ElsewhereWait, type ElsewhereWork } from '../lib/elsewhereWork';
import { bodyWithHandles } from '../lib/mention';
import { elapsedMs } from '../lib/progressGroup';
import { ruleTitleFromText } from '../lib/threadTitle';
import { durationLabel, runningLabel } from '../lib/time';
import { useMinuteTick } from '../lib/useMinuteTick';
import { useActiveStore } from '../state/communities';
import { useLocale, useT } from '../i18n/useT';
import { CrossGlyph, DashedCircleGlyph } from './ui/glyphs';
import { WorkingDots } from './ui/StateChip';

/** 네 줄부터는 이만큼만 보이고 나머지는 접는다. */
const SHOWN = 3;

/**
 * 「일하는 중」 줄 아래 — 이 스레드에서 시작해 다른 스레드에서 도는 일과 기다리는 것. 도는 턴이 없어도 일이 멈춘 것이 아님을 말한다.
 * 상태는 모양과 낱말로 가른다: 움직이는 점(일하는 중) · 점선 원(기다림) · ✕ 와 「막힘」.
 */
export function ElsewhereLines({ work, onOpen }: {
  work: ElsewhereWork;
  /** 그 일의 스레드로 간다. */
  onOpen: (threadRootId: string, channelId: string) => void;
}) {
  const t = useT();
  const [all, setAll] = useState(false);
  const lines = elsewhereLines(work);
  useMinuteTick(lines.length > 0);
  if (lines.length === 0) return null;
  const shown = all || lines.length <= SHOWN ? lines : lines.slice(0, SHOWN);
  return (
    <div data-testid="thread-elsewhere" className="px-5 py-2 text-sub text-fg-muted">
      <ul aria-label={t('elsewhere.label')} className="flex flex-col gap-1">
        {shown.map((line, i) => <Line key={`${line.kind}:${i}`} line={line} onOpen={onOpen} />)}
      </ul>
      {lines.length > SHOWN && (
        <button type="button" data-testid="thread-elsewhere-more" className="mt-1 rounded-row text-link hover:underline" onClick={() => setAll(!all)}>
          {all ? t('elsewhere.less') : t('elsewhere.more', { n: lines.length - shown.length })}
        </button>
      )}
    </div>
  );
}

const WAIT: Record<ElsewhereWait['kind'], MessageKey> = {
  agent: 'elsewhere.wait.agent', checks: 'elsewhere.wait.checks', queue: 'elsewhere.wait.queue',
  merge: 'elsewhere.wait.merge', deploy: 'elsewhere.wait.deploy', release: 'elsewhere.wait.release',
};
const BLOCK: Record<NonNullable<NonNullable<ElsewhereWait['blocked']>['reason']>, MessageKey> = {
  silent: 'elsewhere.block.silent', failed: 'elsewhere.block.failed', quota: 'elsewhere.block.quota',
  checks: 'elsewhere.block.checks', conflict: 'elsewhere.block.conflict', queue: 'elsewhere.block.queue',
  review: 'elsewhere.block.review', merge: 'elsewhere.block.merge',
};

function waitKey(w: ElsewhereWait): MessageKey {
  if (w.blocked) return w.blocked.reason ? BLOCK[w.blocked.reason] : 'elsewhere.block.unknown';
  if (w.kind === 'checks' && w.checksFailed) return 'elsewhere.wait.checksFailed';
  if (w.kind === 'deploy' && !w.known) return 'elsewhere.wait.deployUnknown';
  if (w.kind === 'release' && !w.known) return 'elsewhere.wait.releaseUnknown';
  return WAIT[w.kind];
}

function Line({ line, onOpen }: { line: ElsewhereLine; onOpen: (threadRootId: string, channelId: string) => void }) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams);
  if (line.kind === 'hidden') {
    return (
      <li data-kind="hidden" className="flex min-w-0 items-center gap-2.5">
        <span className="flex w-4 shrink-0 justify-center"><DashedCircleGlyph /></span>
        <span className="min-w-0 truncate" title={t('elsewhere.hidden')}>{t('elsewhere.hidden')}</span>
      </li>
    );
  }
  const turn = line.kind === 'turn' ? line.turn : null;
  const wait = line.kind === 'wait' ? line.wait : null;
  const blocked = wait?.blocked ?? null;
  const agentId = turn?.agentAccountId ?? wait?.agentAccountId ?? null;
  // 저장소는 이름만 적는다 — 소유자까지 적으면 좁은 칸에서 정작 상태가 잘린다. 온전한 이름은 도움말에 있다.
  const name = agentId !== null
    ? accounts[agentId]?.handle ?? '?'
    : `${wait?.repo?.split('/').pop() ?? 'PR'} #${wait?.number ?? '?'}`;
  const at = turn ? turn.startedAt : blocked?.since ?? wait?.since ?? null;
  const ms = at === null ? null : elapsedMs(at, Date.now());
  const said = [turn ? t('elsewhere.working') : t(waitKey(wait!)), ...(ms === null ? [] : [turn ? runningLabel(ms, locale, t) : t('elsewhere.for', { duration: durationLabel(ms, locale, 'coarse') })])].join(' · ');
  // 하는 일은 진행 글의 첫 줄 원문이다 — 멘션은 이름으로 바꾸고 마크다운을 걷는다. 서버가 자른 끝에 걸린 토큰 조각은 버린다.
  // 백틱은 먼저 걷는다: `bodyWithHandles` 는 코드 구간의 멘션을 바꾸지 않아 계정 id 가 그대로 남는다.
  const what = turn
    ? turn.doing && ruleTitleFromText(bodyWithHandles(turn.doing.replace(/`/g, '').replace(/<@[^>\s]*$/, ''), accounts, groups, teams ?? undefined))
    : wait!.title;
  const { threadRootId, channelId } = turn ?? wait!;
  return (
    <li data-kind={turn ? 'turn' : blocked ? 'blocked' : 'wait'} className="flex min-w-0 items-start gap-2.5">
      <span className={`flex h-lh w-4 shrink-0 items-center justify-center ${turn ? 'text-state-active' : blocked ? 'text-danger' : ''}`}>
        {turn ? <WorkingDots /> : blocked ? <CrossGlyph /> : <DashedCircleGlyph />}
      </span>
      {/* 좁은 칸에서도 「무엇을 하는지」가 보이게 두 줄까지 쓴다. */}
      <span className="line-clamp-2 min-w-0 break-keep [overflow-wrap:anywhere]" title={[wait?.repo ? `${wait.repo} #${wait.number}` : name, said, what].filter(Boolean).join(' — ')}>
        <span className="font-semibold text-fg">{name}</span>{' '}
        {blocked && <span className="font-semibold text-danger">{t('elsewhere.blocked')} </span>}
        {said}
        {what && ` — ${what}`}
      </span>
      <button type="button" data-testid="thread-elsewhere-open" aria-label={t('elsewhere.openAria', { name })}
        className="ml-auto shrink-0 rounded-row text-link hover:underline" onClick={() => onOpen(threadRootId, channelId)}>
        {t('elsewhere.open')}
      </button>
    </li>
  );
}

import type { ReactNode } from 'react';
import { useT } from '../../i18n/useT';
import type { OperatorWait, WaitReason } from '../../lib/operatorWait';

const REASON = {
  disk: 'devices.wait.disk',
  memory: 'devices.wait.memory',
  cpu: 'devices.wait.cpu',
  ceiling: 'devices.wait.ceiling',
  other: 'devices.wait.other',
} as const satisfies Record<WaitReason, string>;

/** 그다음 어떻게 되는가. 까닭을 다 알지 못하면 저절로 시작한다고 약속하지 않는다. */
function nextKey(reasons: WaitReason[], isHere: boolean) {
  const only = reasons.length === 1;
  if (reasons[0] === 'disk') {
    if (isHere) return only ? 'devices.wait.freeHere' : 'devices.wait.freeHereFirst';
    return only ? 'devices.wait.freeThere' : 'devices.wait.freeThereFirst';
  }
  if (reasons.includes('other')) return null;
  return only && reasons[0] === 'ceiling' ? 'devices.wait.afterOne' : 'devices.wait.afterRoom';
}

/**
 * 기기 줄 아래의 두 줄 — 새 일이 왜 기다리는지, 그다음 어떻게 되는지. 저절로 풀리면 파랑 ⏸, 사람이 비워야 하면 주황 !,
 * 모르는 것이 있으면 회색 ? 다(저절로 풀린다고 말할 수 없다). 표식의 모양과 글자가 함께 갈린다(적록색약).
 */
export function DeviceWaitNote({ wait, isHere, testId }: { wait: OperatorWait; isHere: boolean; testId?: string }) {
  const t = useT();
  const question = <Box className="border border-dashed border-border-strong text-fg-muted">?</Box>;
  if (wait.kind === 'unknown') {
    return (
      <Line testId={testId} state="unknown" mark={question}>
        <div className="text-fg-muted">{t('devices.wait.unknown')}</div>
      </Line>
    );
  }
  const look = wait.reasons[0] === 'disk' ? 'needs-person' : wait.reasons.includes('other') ? 'unsure' : 'waiting';
  const next = nextKey(wait.reasons, isHere);
  return (
    <Line
      testId={testId}
      state={look}
      mark={{
        'needs-person': <Box className="bg-accent text-fg-on-strong">!</Box>,
        unsure: question,
        waiting: <Box className="border border-state-active text-state-active"><PauseGlyph /></Box>,
      }[look]}
    >
      <div className={`font-medium ${{ 'needs-person': 'text-accent', unsure: 'text-fg', waiting: 'text-state-active' }[look]}`}>
        {[t('devices.wait.title'), ...wait.reasons.map((r) => t(REASON[r]))].join(' · ')}
      </div>
      <div className="text-fg-muted">{t('devices.wait.keeps')}{next && ` ${t(next)}`}</div>
    </Line>
  );
}

function Line({ mark, state, testId, children }: { mark: ReactNode; state: string; testId?: string; children: ReactNode }) {
  return (
    <div data-testid={testId} data-state={state} className="mt-1 flex items-start gap-1.5 text-meta">
      {mark}
      <div className="min-w-0">{children}</div>
    </div>
  );
}

function Box({ className, children }: { className: string; children: ReactNode }) {
  return <span aria-hidden="true" className={`mt-0.5 grid size-4 shrink-0 place-items-center rounded-sm font-semibold leading-none ${className}`}>{children}</span>;
}

/** 글자 ⏸ 는 기기에 따라 색 있는 그림 글자로 나와 직접 그린다. */
function PauseGlyph() {
  return (
    <svg viewBox="0 0 10 10" width="8" height="8"><path d="M3 1.5v7M7 1.5v7" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" /></svg>
  );
}

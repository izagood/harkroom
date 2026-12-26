import { threadStateLabel, isBlocking, type ThreadState } from '../lib/threadState';
import { useT } from '../i18n/useT';

/**
 * 스레드 상태 한 조각. 화면 여러 곳이 **같은 어휘와 같은 색**을 쓰도록 한 자리에서 낸다
 * (`threadState` 를 순수 함수로 뽑은 것과 같은 이유 — 세 곳에 흩으면 조용히 갈라진다).
 *
 * ## 강조는 둘뿐이고, 그 둘도 색이 다르다
 *
 * `my-turn` 은 `state-turn`(주황), `stuck` 은 `state-stuck`(빨강)이다. 둘 다 사람을 부르지만
 * **사람이 할 일이 다르다** — "답하면 풀린다"와 "손을 대야 한다".
 *
 * 나머지 넷(`waiting`·`running`·`done`·`stopped`)은 무채색이다. 강조가 다섯에 고르게 뿌려지는 순간
 * "내 차례"라는 신호가 죽는다(규칙 03).
 */
export function ThreadStateBadge({ state, className = '' }: { state: ThreadState; className?: string }) {
  const t = useT();
  return (
    <span
      data-testid="thread-state"
      data-state={state}
      data-blocking={isBlocking(state)}
      className={`inline-flex items-center gap-1 rounded-row px-1.5 text-meta font-medium ${TONE[state]} ${className}`}
    >
      <span aria-hidden="true" className={`h-1.5 w-1.5 rounded-full ${DOT[state]}`} />
      {threadStateLabel(state, t)}
    </span>
  );
}

/**
 * 「모름」(A3, 시안 ④) — 서버에서 답글을 못 받아 상태를 셀 수 없는 스레드. `ThreadState` 에 넣지 않는 이유:
 * 그 어휘는 받은 줄로 **계산한** 사실이고, 이것은 계산할 줄이 없다는 표지다(보드·요약은 이 값을 모른다).
 * `done` 처럼 무채색이다 — 사람이 할 일은 없고, 다시 붙으면 저절로 걷힌다.
 */
export function UnknownThreadStateBadge({ className = '' }: { className?: string }) {
  const t = useT();
  return (
    <span
      data-testid="thread-state"
      data-state="unknown"
      data-blocking={false}
      className={`inline-flex items-center gap-1 rounded-row px-1.5 text-meta font-medium text-fg-subtle ${className}`}
    >
      <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full border border-fg-subtle" />
      {t('thread.state.unknown')}
    </span>
  );
}

/** 글자·면. `done` 은 아무 면도 받지 않는다 — 끝난 것은 배경이다. */
const TONE: Record<ThreadState, string> = {
  'my-turn': 'bg-accent-surface text-state-turn',
  stuck: 'bg-danger-surface text-state-stuck',
  waiting: 'text-fg-muted',
  running: 'text-fg-agent',
  done: 'text-fg-subtle',
  stopped: 'text-fg-muted',
};

const DOT: Record<ThreadState, string> = {
  'my-turn': 'bg-state-turn',
  stuck: 'bg-state-stuck',
  waiting: 'bg-state-waiting',
  running: 'bg-state-running',
  done: 'bg-state-done',
  stopped: 'bg-state-waiting',
};

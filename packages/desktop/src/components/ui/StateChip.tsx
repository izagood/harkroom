import type { ReactElement } from 'react';
import {
  BangGlyph, CheckGlyph, CrossGlyph, DashedCircleGlyph, DashGlyph, DotGlyph, QuestionGlyph, StopGlyph,
} from './glyphs';

/**
 * 상태를 말하는 두 벌. **어느 쪽도 색만으로 말하지 않는다** — 모양이 종류마다 다르고 `label` 이
 * 필수다. 흑백으로 봐도, 적록색약이어도 갈려야 한다. 초록은 쓰지 않는다(빨강·주황과 한 줄에 선다).
 *
 * - `StateChip` — 스레드의 상태. 테두리가 있는 알약. 칸보다 길면 글자만 말줄임하고 전체는 `title` 로 보인다.
 *   이름이 든 말(`parts`)은 이름만 말줄임한다 — 어순이 말마다 달라 통째로 자르면 한국어는 「답 기다림」이 먼저 사라진다.
 *   긴 제목과 한 줄에 서도 줄어들지 않는다 — 줄어드는 쪽은 제목이다.
 * - `StateMark` — 에이전트·연결·설정 줄의 상태. 테두리 없이 표식 + 글자.
 *
 * 낱말은 부르는 화면이 사전에서 꺼내 준다. 여기에 기본 낱말을 두면 화면마다 다른 말
 * (「내 차례」·「○○ 답 기다림」)을 덮어쓰는 갈래가 생긴다.
 */
export type ChipState =
  /** 전달됨 */ | 'sent'
  /** 일하는 중 */ | 'working'
  /** 기다리는 중 */ | 'waiting'
  /** 내 차례 — **답할 사람이 나일 때만**. 남의 답을 기다리면 `waiting` 이다. */ | 'my-turn'
  /** 막힘 */ | 'stuck'
  /** 끝남 */ | 'done'
  /** 멈춤 — 사람이 멈췄다. 끝까지 한 「끝남」과 가른다. */ | 'stopped'
  /** 상태 확인 안 됨 */ | 'unknown';

const CHIP: Record<ChipState, { tone: string; mark: ReactElement | null }> = {
  sent: { tone: 'border-border text-fg-muted', mark: null },
  working: { tone: 'border-transparent bg-state-active-surface text-state-active', mark: <WorkingDots /> },
  waiting: { tone: 'border-border text-fg-muted', mark: <DashedCircleGlyph /> },
  'my-turn': { tone: 'border-accent bg-accent text-fg-on-strong', mark: <DotGlyph /> },
  stuck: { tone: 'border-dashed border-danger text-danger', mark: <CrossGlyph /> },
  done: { tone: 'border-border text-fg-muted', mark: <CheckGlyph /> },
  stopped: { tone: 'border-border text-fg-muted', mark: <StopGlyph /> },
  unknown: { tone: 'border-dashed border-border-strong text-fg-muted', mark: <QuestionGlyph /> },
};

export function StateChip({ state, label, parts, hint = label, testId = 'state-chip' }: {
  state: ChipState;
  label: string;
  /** `label` 을 이름 앞·이름·이름 뒤로 나눈 것. 주면 이름만 줄어든다. */
  parts?: readonly [before: string, name: string, after: string];
  /** 좁아서 짧은 낱말을 쓸 때 도움말에 남길 온전한 말. 없으면 `label`. */
  hint?: string;
  testId?: string;
}) {
  const { tone, mark } = CHIP[state];
  return (
    <span
      data-testid={testId}
      data-state={state}
      title={hint}
      className={`inline-flex max-w-full shrink-0 items-center gap-1 rounded-full border px-2 text-meta font-semibold ${tone}`}
    >
      {mark}
      {parts ? (
        <span className="flex min-w-0 whitespace-pre">
          {parts[0] && <span className="shrink-0">{parts[0]}</span>}
          <span className="min-w-0 truncate">{parts[1]}</span>
          {parts[2] && <span className="shrink-0">{parts[2]}</span>}
        </span>
      ) : <span className="truncate">{label}</span>}
    </span>
  );
}

/** 움직이는 점 셋. 움직임을 줄이라고 한 기기에서는 멈춘 점 셋이다 — 그래도 모양은 남는다. */
export function WorkingDots() {
  return (
    <span aria-hidden="true" className="inline-flex shrink-0 gap-0.5">
      {[0, 200, 400].map((delay) => (
        <span
          key={delay}
          className="size-1 animate-dot rounded-full bg-current motion-reduce:animate-none"
          style={{ animationDelay: `${delay}ms` }}
        />
      ))}
    </span>
  );
}

export type MarkState =
  /** 일하는 중 */ | 'working'
  /** 부를 수 있음 */ | 'ready'
  /** 쉬는 중·꺼짐·한도를 다 씀 */ | 'resting'
  /** 연결됨·켜짐·쓸 수 있음 */ | 'ok'
  /** 끊김·실패·만료 */ | 'failed'
  /** 손볼 것·주의 */ | 'attention'
  /** 확인 안 됨 */ | 'unknown'
  /** 없음·해당 없음 */ | 'none';

const MARK: Record<MarkState, { tone: string; box: string; mark: ReactElement | null }> = {
  working: { tone: 'text-state-active', box: 'rounded-full bg-state-active', mark: null },
  ready: { tone: 'text-fg-muted', box: 'rounded-full border-2 border-fg-subtle', mark: null },
  resting: { tone: 'text-fg-muted', box: 'rounded-sm bg-border-strong text-fg', mark: <DashGlyph /> },
  ok: { tone: 'text-state-active', box: '', mark: <CheckGlyph size={16} /> },
  failed: { tone: 'font-semibold text-accent-text', box: 'rounded-sm bg-accent text-fg-on-strong', mark: <CrossGlyph /> },
  attention: { tone: 'font-semibold text-accent-text', box: 'rounded-sm bg-accent text-fg-on-strong', mark: <BangGlyph /> },
  unknown: { tone: 'text-fg-muted', box: 'rounded-full border border-dashed border-fg-muted', mark: <QuestionGlyph /> },
  none: { tone: 'text-fg-muted', box: 'rounded-full border border-dashed border-fg-muted', mark: <DashGlyph /> },
};

export function StateMark({ state, label, testId = 'state-mark' }: { state: MarkState; label: string; testId?: string }) {
  const { tone, box, mark } = MARK[state];
  return (
    <span data-testid={testId} data-state={state} className={`inline-flex items-center gap-1.5 text-sub ${tone}`}>
      <span aria-hidden="true" className={`inline-grid size-4 shrink-0 place-items-center ${box}`}>{mark}</span>
      {label}
    </span>
  );
}

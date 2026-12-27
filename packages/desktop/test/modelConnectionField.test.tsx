// API 키 연결의 주소 검사·상태 칸. 상세의 「모델 연결」 입력 칸은 s363 R6 에서 걷었다(자격 목록의 키 줄 + 옮기기 띠 `execLaneMoveBand.test.tsx`).
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor, act } from '@testing-library/react';
import { usePrefsStore } from '../src/state/prefsStore';
import { laneModelRaw, ModelConnectionStatus, urlProblem } from '../src/components/settings/ModelConnectionField';
import { laneCodeKey, laneCodeName } from '../src/lib/laneCodes';
import type { LaneSecretOption, ProviderLaneState } from '../src/lib/useProviderLane';

const secret = (name: string, over: Partial<LaneSecretOption> = {}): LaneSecretOption => ({
  id: `s-${name}`, name, expiresAt: null, granted: true, suspended: false, channelLimited: false, unreadable: false, ...over,
});

function laneState(over: Partial<ProviderLaneState> = {}): ProviderLaneState {
  return {
    available: true, present: true, lane: null, status: null, pending: false, pendingSince: null, secrets: [secret('llm-api-key')], secretsError: null, error: null,
    reload: vi.fn(), save: vi.fn(async () => {}), ...over,
  };
}

beforeEach(() => { usePrefsStore.getState().setLocale('ko'); });
afterEach(() => { cleanup(); });

describe('주소 검사·모델 이름', () => {
  it('https 만, 루프백 http 하나만 예외 — 까닭을 가른다', () => {
    expect(urlProblem('https://gateway.example/anthropic')).toBeNull();
    expect(urlProblem('http://127.0.0.1:8080')).toBeNull();
    expect(urlProblem('http://gateway.example')).toBe('badScheme');
    expect(urlProblem('https://gateway.example/?key=1')).toBe('badParts');
    expect(urlProblem('https://u:p@gateway.example')).toBe('badParts');
    expect(urlProblem('')).toBeNull();
  });

  // 2026-10-24 jaebin: 모델 칸에는 gateway 가 받는 이름 그대로 — opencode 머리는 러너가 안에서 붙인다. 남은 옛 값만 원문으로 되돌린다.
  it('laneModelRaw: 옛 harkroom-lane/ 머리만 떼고, 원문·빈 값은 고치지 않는다', () => {
    expect(laneModelRaw('harkroom-lane/ExampleOrg/example-model')).toBe('ExampleOrg/example-model');
    expect(laneModelRaw('ExampleOrg/example-model')).toBeNull();
    expect(laneModelRaw('harkroom-lane/')).toBeNull();
    expect(laneModelRaw(null)).toBeNull();
  });
});

describe('laneCodes', () => {
  it('허용 목록 밖은 unknown 으로 접는다 — 주소 같은 값을 비추지 않는다', () => {
    expect(laneCodeKey('not_granted')).toBe('lane.code.not_granted');
    expect(laneCodeKey('forbidden')).toBe('lane.code.not_granted');
    expect(laneCodeKey('interactive_unsupported')).toBe('lane.code.interactive_unsupported');
    expect(laneCodeKey('https://gateway.example')).toBe('lane.code.unknown');
    expect(laneCodeName('https://gateway.example')).toBe('unknown');
  });
});

// C1: 켜기·끄기는 러너가 다시 떠야 든다. 그 사이는 「적용 대기」로 보인다.
describe('적용 시점(C1)', () => {
  it('러너 모드가 설정과 다르면 상태 칸에 「적용 대기」 — 끈 직후(설정 없음)에도 보인다', () => {
    render(<ModelConnectionStatus lane={laneState({ lane: { baseUrl: 'https://gateway.example', secretName: 'k' }, pending: true })} />);
    expect(screen.getByTestId('lane-pending').textContent).toContain('적용 대기');
    cleanup();
    render(<ModelConnectionStatus lane={laneState({ lane: null, pending: true })} />);
    // 끈 직후(designer s2): 방향을 밝히고, 지운 연결을 설명하는 줄은 숨긴다.
    expect(screen.getByTestId('lane-pending').textContent).toContain('구독 연결로 일한다');
    expect(screen.queryByText(/구독 연결을 쓰지 않는다/)).toBeNull();
    expect(screen.queryByText(/API 키를 쓴 턴이 아직 없다/)).toBeNull();
    cleanup();
    render(<ModelConnectionStatus lane={laneState({ lane: { baseUrl: 'https://gateway.example', secretName: 'k' }, pending: false })} />);
    expect(screen.queryByTestId('lane-pending')).toBeNull();
  });

  // designer C D1·n1: 풀 없는 하네스는 끈 직후 「이 맥 로그인으로」, 연결 중엔 「구독 연결을 쓰지 않는다」 군말이 없다.
  it('kilo 는 끈 직후 「이 맥에 로그인한 계정으로 일한다」, 연결 중 「구독 연결을 쓰지 않는다」 줄이 없다', () => {
    render(<ModelConnectionStatus harness="kilo" lane={laneState({ lane: null, pending: true })} />);
    expect(screen.getByTestId('lane-pending').textContent).toContain('이 맥에 로그인한 계정으로 일한다');
    cleanup();
    render(<ModelConnectionStatus harness="kilo" lane={laneState({ lane: { baseUrl: 'https://gateway.example', secretName: 'k' } })} />);
    expect(screen.queryByText(/구독 연결을 쓰지 않는다/)).toBeNull();
    cleanup();
    render(<ModelConnectionStatus harness="claude-code" lane={laneState({ lane: { baseUrl: 'https://gateway.example', secretName: 'k' } })} />);
    expect(screen.getByText(/구독 연결을 쓰지 않는다/)).toBeTruthy();
  });
});

// API 키 연결 후속(designer 실물 3차 n11·n14·n15·n16·n18).
describe('상태 칸·stdio 줄(후속)', () => {
  const on = { baseUrl: 'https://gateway.example', secretName: 'k' };
  it('키는 받았는데 그 턴이 API 오류면 초록이 아니라 회색 줄(n16)', () => {
    render(<ModelConnectionStatus lane={laneState({ lane: on, status: { at: '2026-10-23T00:00:00Z', ok: true, apiFailed: true } })} />);
    expect(screen.getByTestId('lane-status-apifail').textContent).toContain('API 오류로 실패');
    expect(screen.queryByTestId('lane-status-ok')).toBeNull();
  });
  it('대기 상자와 마지막 턴 줄은 한 자리를 번갈아 쓴다(n18)', () => {
    render(<ModelConnectionStatus lane={laneState({ lane: on, pending: true, pendingSince: 0, status: { at: '2026-10-23T00:00:00Z', ok: true } })} now={1000} />);
    expect(screen.getByTestId('lane-pending')).toBeTruthy();
    expect(screen.queryByTestId('lane-status-ok')).toBeNull();
  });
  it('대기가 3분을 넘으면 「다시 시작하지 않았다」와 [재시작](n14)', () => {
    const onRestart = vi.fn();
    render(<ModelConnectionStatus lane={laneState({ lane: on, pending: true, pendingSince: 0 })} now={3 * 60_000} onRestart={onRestart} />);
    expect(screen.getByTestId('lane-pending').textContent).toContain('다시 시작하지 않았다');
    fireEvent.click(screen.getByTestId('lane-pending-restart'));
    expect(onRestart).toHaveBeenCalled();
    cleanup();
    render(<ModelConnectionStatus lane={laneState({ lane: on, pending: true, pendingSince: 0 })} now={60_000} onRestart={onRestart} />);
    expect(screen.queryByTestId('lane-pending-restart')).toBeNull();
  });
  it('끈 직후 제목은 「적용 상태」(n15)', () => {
    render(<ModelConnectionStatus lane={laneState({ lane: null, pending: true, pendingSince: 0 })} now={0} />);
    expect(screen.getByText('적용 상태')).toBeTruthy();
  });
});

// designer n20: 다시 읽기가 렌더를 안 일으켜도 3분이 되면 [재시작]이 뜬다(스스로 시계를 건다).
describe('대기 3분 시계(n20)', () => {
  it('다른 렌더 없이 시간만 흘러도 3분 뒤 [재시작]이 보인다', () => {
    vi.useFakeTimers({ now: Date.parse('2026-10-23T00:00:00Z') });
    try {
      const lane = laneState({ lane: { baseUrl: 'https://gateway.example', secretName: 'k' }, pending: true, pendingSince: Date.now() });
      render(<ModelConnectionStatus lane={lane} onRestart={() => {}} />);
      expect(screen.queryByTestId('lane-pending-restart')).toBeNull();
      act(() => { vi.advanceTimersByTime(3 * 60_000 + 100); });
      expect(screen.getByTestId('lane-pending-restart')).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });
});

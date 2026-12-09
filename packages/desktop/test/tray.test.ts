import { describe, expect, it } from 'vitest';
import { translator } from '../src/i18n';
import { runnerStatusLine } from '../src/lib/tray';
import type { RunnerState } from '../src/lib/runnerLauncher';

const st = (agentId: string, status: RunnerState['status']) => ({ agentId, status }) as RunnerState;
const states = (...xs: RunnerState[]) => Object.fromEntries(xs.map((x) => [x.agentId, x]));

describe('runnerStatusLine (#3049 designer ④)', () => {
  const en = translator('en');
  const ko = translator('ko');

  it('0·1·N 개를 가른다(en 단수형, 없음 문구)', () => {
    expect(runnerStatusLine({}, en)).toEqual({ text: 'No runners running', attention: false });
    expect(runnerStatusLine({}, ko).text).toBe('실행 중인 러너 없음');
    expect(runnerStatusLine(states(st('a', 'running')), en).text).toBe('1 runner running');
    expect(runnerStatusLine(states(st('a', 'running'), st('b', 'adopted')), en).text).toBe('2 runners running');
  });

  it('멈춘 러너가 하나면 까닭을, 둘 이상이면 수만 쓴다', () => {
    expect(runnerStatusLine(states(st('a', 'failed'), st('b', 'running')), en))
      .toEqual({ text: '1 runner stopped — failed to start', attention: true });
    expect(runnerStatusLine(states(st('a', 'failed'), st('b', 'needs_login')), en))
      .toEqual({ text: '2 runners stopped', attention: true });
    expect(runnerStatusLine(states(st('a', 'failed'), st('b', 'needs_login')), ko).text).toBe('러너 2개 멈춤');
  });
});

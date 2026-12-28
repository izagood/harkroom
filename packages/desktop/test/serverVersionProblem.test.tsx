// 커뮤니티 줄은 서버 버전에 **문제가 있을 때만** 말한다(#693, 소유자 결정 2026-12-24).
import { describe, it, expect } from 'vitest';
import { MIN_SERVER_VERSION, type ServerVersion } from '@harkroom/shared';
import { serverVersionProblem } from '../src/lib/serverVersionProblem';
import { translator } from '../src/i18n';

const ko = translator('ko');

/** 하한에서 patch 를 옮긴 버전 — 숫자를 박아 두면 하한을 올리는 날 이 파일이 이유 없이 깨진다. */
function fromFloor(delta: number): string {
  const [major, minor, patch] = MIN_SERVER_VERSION.split('.').map(Number) as [number, number, number];
  return `${major}.${minor}.${patch + delta}`;
}
const problem = (version: ServerVersion['version']) =>
  serverVersionProblem({ version, commit: 'bd06243', startedAt: '2026-09-10T09:00:00.000Z' }, ko);

describe('serverVersionProblem', () => {
  it('하한을 넘으면 앱과 달라도 아무 말도 하지 않는다', () => {
    expect(problem(MIN_SERVER_VERSION)).toBeNull();
    expect(problem(fromFloor(5))).toBeNull();
  });

  it('아직 못 받았거나 견줄 수 없는 버전을 문제라고 부르지 않는다', () => {
    expect(serverVersionProblem(null, ko)).toBeNull();
    expect(problem('dev')).toBeNull();
  });

  it('하한보다 한 판만 낮아도 고장색이고, 지금 버전과 요구 버전을 말한다', () => {
    const p = problem(fromFloor(-1))!;
    expect(p.testid).toBe('server-version-incompatible');
    expect(p.tone).toBe('danger');
    expect(p.text).toContain(fromFloor(-1));
    expect(p.detail).toBe(`이 앱은 서버 v${MIN_SERVER_VERSION} 이상이 필요하다. 재배포하기 전까지 일부 기능이 동작하지 않는다.`);
  });

  it('버전을 안 싣는 옛 서버는 주의색이고, 재배포하라고 말한다', () => {
    const p = problem(null)!;
    expect(p.testid).toBe('server-version-legacy');
    expect(p.tone).toBe('warning');
    expect(p.detail).toContain('재배포');
  });
});

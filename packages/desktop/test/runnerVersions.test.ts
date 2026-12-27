/**
 * 뒤처진 러너 판정의 회귀선.
 *
 * ## 기준은 오퍼레이터다 (2026-09-29)
 *
 * 앞 판본은 보는 데스크탑의 버전(`appVersion`)과 `!==` 로 견줬다. 그래서 infra·rowlol 처럼
 * 보는 앱보다 **새** 러너가 `0.3.45 · 뒤처짐` 으로 떴고, 어느 앱에서 보느냐에 따라 판정이 갈렸다.
 * 이제 기준은 그 러너를 띄운 오퍼레이터의 버전이다(2026-12-27 전에는 배정된 오퍼레이터였다) — 러너에 `AGENT_VERSION` 을 심는 쪽이다.
 *
 * ## 왜 판정을 함수 하나로 뽑았나
 *
 * 이 판정을 읽는 화면이 둘이다 — 프로필의 한 에이전트, 설정의 전체 재기동. 두 곳이
 * 각자 비교하면 한쪽만 고치는 사고가 나고, 그 사고는 조용하다: 사람은 "전체 재기동"이
 * 고른 대상과 프로필이 경고하는 대상이 어긋난 것을 알 방법이 없다.
 *
 * ## `unknown` 을 뒤처짐과 가른 것이 이 파일의 핵이다
 *
 * `runnerVersion` 은 러너가 `AGENT_VERSION` 으로 알려 준 값이다(마이그레이션 013).
 * 그 환경변수를 못 받은 러너는 `'unknown'` 을 보고하고, 서버는 그것을 그대로 적는다.
 * **모르는 것을 뒤처졌다고 단정하면 거짓 신호다**(docs/design.md §4) — 최신 러너인데도
 * 재기동 대상에 들어가고, 재기동해도 여전히 `unknown` 이라 영원히 대상에 남는다.
 * 그래서 모르는 것은 **따로 센다**: 화면이 "버전을 모르는 러너 M대"라고 말하고, 사람이
 * 개별 재기동으로 그 값을 채우게 한다.
 */
import { describe, expect, it } from 'vitest';
import { judgeRunner, operatorVersionMap, staleRunners } from '../src/lib/runnerVersions';

const live = (...ids: string[]) => new Set(ids);
/** 그 기기가 띄운 러너 — 서버가 폴이 온 기기와 버전을 같이 적은 모양이다. */
const ran = (operatorId: string, version: string) => ({ runnerVersion: version, runnerDevices: [{ operatorId, version }] });

describe('staleRunners — 뒤처진 러너를 고른다', () => {
  it('살아 있고 버전이 자기 오퍼레이터와 다른 러너만 고른다', () => {
    const result = staleRunners({
      agents: [
        { id: 'old', ...ran('op-a', '0.1.6') },
        { id: 'current', ...ran('op-a', '0.1.15') },
      ],
      live: live('old', 'current'),
      operators: operatorVersionMap([{ id: 'op-a', version: '0.1.15' }]),
    });

    expect(result.stale).toEqual(['old']);
    expect(result.unknown).toEqual([]);
  });

  /**
   * **이번 버그의 회귀선**(2026-09-29). 러너가 보는 앱보다 새것이어도, 자기 오퍼레이터와 같으면
   * 최신이다 — 판정에 앱 버전이 들어갈 자리가 아예 없다(입력에 없다).
   */
  it('러너가 보는 앱보다 새것이어도 오퍼레이터와 같으면 최신이다', () => {
    const result = staleRunners({
      agents: [
        { id: 'infra', ...ran('op-infra', '0.3.45') },
        { id: 'rowlol', ...ran('op-mac', '0.3.45') },
      ],
      live: live('infra', 'rowlol'),
      operators: operatorVersionMap([
        { id: 'op-infra', version: '0.3.45' },
        { id: 'op-mac', version: '0.3.45' },
      ]),
    });

    expect(result.stale).toEqual([]);
    expect(result.unknown).toEqual([]);
  });

  it('기준은 에이전트마다 자기 오퍼레이터다 — 같은 러너 버전도 오퍼레이터에 따라 갈린다', () => {
    const result = staleRunners({
      agents: [
        { id: 'on-new', ...ran('op-new', '0.3.44') },
        { id: 'on-old', ...ran('op-old', '0.3.44') },
      ],
      live: live('on-new', 'on-old'),
      operators: operatorVersionMap([
        { id: 'op-new', version: '0.3.47' },
        { id: 'op-old', version: '0.3.44' },
      ]),
    });

    // 오퍼레이터가 0.3.47 로 갱신됐는데 러너는 adopted 로 남은 옛 번들 — 재기동 대상이다.
    expect(result.stale).toEqual(['on-new']);
  });

  it('버전을 모르는 러너는 뒤처짐이 아니라 따로 센다', () => {
    const result = staleRunners({
      agents: [
        { id: 'mystery', ...ran('op-a', 'unknown') },
        { id: 'never-reported', runnerVersion: null, runnerDevices: [] },
        { id: 'old', ...ran('op-a', '0.1.6') },
      ],
      live: live('mystery', 'never-reported', 'old'),
      operators: operatorVersionMap([{ id: 'op-a', version: '0.1.15' }]),
    });

    expect(result.stale).toEqual(['old']);
    expect(result.unknown).toEqual(['mystery', 'never-reported']);
  });

  it('러너가 없는 에이전트는 어느 쪽에도 넣지 않는다 — 재기동할 것이 없다', () => {
    const result = staleRunners({
      agents: [
        { id: 'sleeping', ...ran('op-a', '0.1.6') },
        { id: 'awake', ...ran('op-a', '0.1.6') },
      ],
      live: live('awake'),
      operators: operatorVersionMap([{ id: 'op-a', version: '0.1.15' }]),
    });

    expect(result.stale).toEqual(['awake']);
    expect(result.unknown).toEqual([]);
  });

  /**
   * **오퍼레이터 버전을 모르면 모른다** — 앱 버전으로 물러서지 않는다(그 물러섬이 이번 버그다).
   * 모르는 갈래는 넷이다: 목록을 못 읽음 · 띄운 기기를 모름 · 목록에 없는 오퍼레이터 · 버전을 안 보내는 오퍼레이터.
   */
  it('오퍼레이터 버전을 모르면 아무것도 뒤처졌다고 하지 않는다', () => {
    const operators = operatorVersionMap([
      { id: 'op-silent', version: null },
      // 이 필드가 생기기 전 서버의 응답 — `version` 이 아예 없다.
      { id: 'op-old-server' },
    ]);
    const result = staleRunners({
      agents: [
        { id: 'no-device', runnerVersion: '0.1.6', runnerDevices: [] },
        { id: 'no-field', runnerVersion: '0.1.6' },
        { id: 'invisible', ...ran('op-not-listed', '0.1.6') },
        { id: 'silent', ...ran('op-silent', '0.1.6') },
        { id: 'old-server', ...ran('op-old-server', '0.1.6') },
      ],
      live: live('no-device', 'no-field', 'invisible', 'silent', 'old-server'),
      operators,
    });

    // 비교할 기준이 없다. 그때 "뒤처졌다"고 말하는 것은 근거 없는 단정이다 —
    // 대신 "모른다"로 넘겨 사람이 판단하게 한다.
    expect(result.stale).toEqual([]);
    expect(result.unknown).toEqual(['no-device', 'no-field', 'invisible', 'silent', 'old-server']);

    const unread = staleRunners({
      agents: [{ id: 'old', ...ran('op-a', '0.1.6') }],
      live: live('old'),
      operators: null,
    });
    expect(unread).toEqual({ stale: [], unknown: ['old'] });
  });
});

/** 러너가 배정과 다른 기기에서 돌거나 두 기기에서 함께 돌 때(2026-12-27). */
describe('judgeRunner — 같은 기기의 두 버전만 견준다', () => {
  const operators = operatorVersionMap([
    { id: 'op-assigned', version: '0.5.1' },
    { id: 'op-extra', version: '0.5.2' },
    { id: 'op-silent', version: null },
  ]);
  const devices = (...d: [string, string][]) => ({
    runnerVersion: d[0]?.[1] ?? null,
    runnerDevices: d.map(([operatorId, version]) => ({ operatorId, version })),
  });

  it('배정된 기기가 꺼져 낡았어도, 러너를 띄운 기기와 같으면 최신이다', () => {
    const agent = { id: 'a', assignment: { operatorId: 'op-assigned' }, ...devices(['op-extra', '0.5.2']) };
    expect(judgeRunner(agent, operators)).toEqual({ verdict: 'current', version: '0.5.2', baseline: '0.5.2' });
    expect(staleRunners({ agents: [agent], live: live('a'), operators })).toEqual({ stale: [], unknown: [] });
  });

  it('띄운 기기를 모르면 배정된 기기로 물러서지 않는다', () => {
    const agent = { id: 'a', runnerVersion: '0.5.2', assignment: { operatorId: 'op-assigned' } };
    expect(judgeRunner(agent, operators)).toEqual({ verdict: 'unknown', version: '0.5.2', baseline: null });
    expect(judgeRunner({ ...agent, runnerDevices: [] }, operators).verdict).toBe('unknown');
  });

  it('두 기기에서 서로 다른 버전으로 돌아도 각자 기기와 같으면 최신이다', () => {
    expect(judgeRunner(devices(['op-extra', '0.5.2'], ['op-assigned', '0.5.1']), operators).verdict).toBe('current');
  });

  it('한 기기에만 옛 러너가 남았어도 뒤처짐이고, 그 기기의 두 버전을 말한다', () => {
    expect(judgeRunner(devices(['op-assigned', '0.5.1'], ['op-extra', '0.5.1']), operators))
      .toEqual({ verdict: 'stale', version: '0.5.1', baseline: '0.5.2' });
  });

  it('못 견준 기기가 있으면 최신이라고도 하지 않는다', () => {
    expect(judgeRunner(devices(['op-extra', '0.5.2'], ['op-silent', '0.5.2']), operators).verdict).toBe('unknown');
    expect(judgeRunner(devices(['op-extra', 'unknown']), operators)).toEqual({ verdict: 'unknown', version: null, baseline: '0.5.2' });
    expect(judgeRunner(devices(['op-extra', '0.5.2']), null).verdict).toBe('unknown');
  });
});

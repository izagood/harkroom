import { describe, expect, it } from 'vitest';
import type { ExecCredentialRow } from './api';
import { execLineNames } from './execLineName';

const row = (id: string, kind: ExecCredentialRow['kind'], name: string, over: Partial<ExecCredentialRow> = {}): ExecCredentialRow => ({
  id, name, kind, harnesses: ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, ...over,
});
const names = (rows: ExecCredentialRow[], devices: [string, string][] = []) => Object.fromEntries(
  [...execLineNames(rows, new Map(devices), { login: (d) => `${d}에 로그인한 계정`, hiddenPool: '가려진 구독' })].map(([id, n]) => [id, n.tag ? `${n.base} · ${n.tag}` : n.base]),
);

describe('execLineNames', () => {
  it('자동 이름은 풀 이름·기기 이름·주소로 부르고 임의 글자를 뺀다', () => {
    expect(names([
      row('p', 'pool', 'claude-code pool 11e413', { poolName: 'work' }),
      row('l', 'local', 'codex login 8f2c59', { harnesses: ['codex'], operatorId: 'op-1' }),
      row('k', 'key', 'API key · api.example.com · 20d5da41'),
    ], [['op-1', 'mac-a']])).toEqual({ p: 'work', l: 'mac-a에 로그인한 계정', k: 'api.example.com' });
  });

  it('사람이 붙인 이름은 그대로다', () => {
    expect(names([row('p', 'pool', '회사 계정', { poolName: 'work' })])).toEqual({ p: '회사 계정' });
  });

  it('같은 이름이라도 서비스가 다르면 임의 글자를 붙이지 않고, 서비스까지 같을 때만 붙인다', () => {
    expect(names([
      row('a', 'pool', 'claude-code pool aaaaaa', { poolName: 'main' }),
      row('b', 'pool', 'codex pool bbbbbb', { poolName: 'main', harnesses: ['codex'] }),
    ])).toEqual({ a: 'main', b: 'main' });
    expect(names([
      row('a', 'pool', 'claude-code pool aaaaaa', { poolName: 'main' }),
      row('b', 'pool', 'claude-code pool bbbbbb', { poolName: 'main' }),
    ])).toEqual({ a: 'main · aaaaaa', b: 'main · bbbbbb' });
  });

  it('가려진 풀은 그렇다고 적고, 기기 이름을 모르면 서버 이름 그대로다', () => {
    expect(names([
      row('p', 'pool', 'claude-code pool 11e413'),
      row('l', 'local', 'claude-code login 052bff', { operatorId: 'op-x' }),
    ])).toEqual({ p: '가려진 구독', l: 'claude-code login 052bff' });
  });
});

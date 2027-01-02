import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { MessageItem } from '../src/components/MessageItem';
import { systemLineShape, systemRecordIcon } from '../src/lib/systemLine';
import { acc, msg } from './helpers/fakeApi';

/**
 * 시스템 줄 C안(2026-10-24 jaebin 선택) — 시스템 줄은 누구의 발화로도 그리지 않는다.
 * 사례: 채팅 승인 거절 줄이 그 글을 쓴 사람(author)의 이름·얼굴로 그려져 그 사람 말처럼 보였다.
 */
const POST_ID = '44444444-4444-4444-8444-444444444444';

beforeEach(() => {
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u2', 'other'), accounts: { u1: acc('u1', 'jaebin'), u2: acc('u2', 'other'), a1: acc('a1', 'forge') } });
});
afterEach(() => cleanup());

describe('시스템 줄 두 겹', () => {
  it('채팅 승인 결과는 응답 줄 — 작성자는 Harkroom·시스템, 사람은 원 글로 가는 칩에만', () => {
    render(<MessageItem message={msg('s1', 'c1', 1, '⚠️ 승인 안 됨: 카드 없음', 'u1', {
      kind: 'system', meta: { accountId: 'u1', chatApproval: { messageId: POST_ID, results: [], reason: 'noCard' } },
    })} />);

    const name = screen.getByTestId('author-name');
    expect(name.textContent).toContain('Harkroom');
    expect(name.textContent).not.toContain('jaebin');
    expect(name.tagName).toBe('SPAN'); // 누를 수 없다(c5)
    expect(screen.getByTestId('author-gutter').getAttribute('data-system')).toBe('response');
    const chip = screen.getByTestId('system-target-chip');
    expect(chip.textContent).toContain('jaebin');
    expect(chip.getAttribute('href')).toBe(`harkroom://message/${POST_ID}`);
    // 접근 이름에는 「↳」가 없다 — 보이는 글자에만 있고 aria-hidden 이다.
    expect(screen.getByRole('link', { name: 'About jaebin’s message, open the message' })).toBe(chip);
    expect(chip.textContent).toContain('↳');
    expect(chip.querySelector('[aria-hidden="true"]')?.textContent).toContain('↳');
  });

  it('에이전트가 일으킨 막힘 카드도 응답 줄 — 칩은 그 에이전트의 요청, 링크 없음', () => {
    render(<MessageItem message={msg('s2', 'c1', 1, '막힘', 'a1', {
      kind: 'system', meta: { blocked: { code: 'cause_not_human' } },
    })} />);
    expect(screen.getByTestId('author-name').textContent).not.toContain('forge');
    const chip = screen.getByTestId('system-target-chip');
    expect(chip.textContent).toContain('forge');
    expect(chip.tagName).toBe('SPAN');
    expect(chip.querySelector('[aria-hidden="true"]')?.textContent).toContain('↳');
  });

  // designer ④ — 지워진 계정·모르는 id 는 칩에 「알 수 없음」. id 를 날것으로 그리지 않는다.
  it('칩의 사람을 모르면 「알 수 없음」 으로', () => {
    render(<MessageItem message={msg('s4', 'c1', 1, '막힘', 'gone-id', {
      kind: 'system', meta: { blocked: { code: 'cause_not_human' } },
    })} />);
    const chip = screen.getByTestId('system-target-chip');
    expect(chip.textContent).toContain('알 수 없음');
    expect(chip.textContent).not.toContain('gone-id');
  });

  // designer s2 — 긴 handle 은 말줄임으로. inline-flex 면 text-overflow 가 안 먹는다.
  it('칩은 inline-block·truncate 라 말줄임이 선다', () => {
    render(<MessageItem message={msg('s5', 'c1', 1, '막힘', 'a1', { kind: 'system', meta: { blocked: { code: 'x' } } })} />);
    const cls = screen.getByTestId('system-target-chip').className;
    expect(cls).toContain('inline-block');
    expect(cls).toContain('truncate');
    expect(cls).not.toContain('inline-flex');
  });

  it('스레드 모델 지정은 기록 줄 — 이름줄 없이 한 줄, 스크린리더에는 「시스템 알림」(c2)', () => {
    render(<MessageItem message={msg('s3', 'c1', 1, 'x', 'u1', {
      kind: 'system', meta: { accountId: 'u1', i18n: { key: 'system.threadModel.cleared', args: { accountId: 'u1', agentId: 'a1' } } },
    })} />);
    expect(screen.queryByTestId('author-name')).toBeNull();
    const line = screen.getByTestId('system-record-line');
    expect(line.textContent).toMatch(/^System notice: /);
  });

  it('판정 — 일반 글은 null, 표지 없는 옛 시스템 줄은 기록, 머지 결과 표지는 응답', () => {
    expect(systemLineShape({ kind: 'user', meta: {} })).toBeNull();
    expect(systemLineShape({ kind: 'system', meta: {} })).toBe('record');
    expect(systemLineShape({ kind: 'system', meta: { i18n: { key: 'system.member.addedBy', args: { actorId: 'u1', accountId: 'a1' } } } })).toBe('record');
    expect(systemLineShape({ kind: 'system', meta: { i18n: { key: 'system.merge.merged', args: { repo: 'o/r', number: 1, sha: 'abc' } } } })).toBe('response');
    expect(systemRecordIcon({ meta: { i18n: { key: 'system.member.added', args: { accountId: 'a1' } } } })).toBe('＋');
    expect(systemRecordIcon({ meta: { i18n: { key: 'system.member.left', args: { accountId: 'a1' } } } })).toBe('−');
    expect(systemRecordIcon({ meta: {} })).toBe('•');
  });

  // 실행 자격 넘김 줄(R2b) — 그 턴이 다른 자격으로 돌았다는 기록이다(누구의 요청에 대한 응답이 아니다).
  it('실행 자격 넘김 줄은 기록 줄 — ↪', () => {
    for (const key of ['system.credFailover.quota', 'system.credFailover.keyCap']) {
      const m = { kind: 'system' as const, meta: { credFailover: { kind: 'cred.failover' }, i18n: { key, args: { agentId: 'a1', from: 'work sub', to: 'team key' } } } };
      expect(systemLineShape(m)).toBe('record');
      expect(systemRecordIcon(m)).toBe('↪');
    }
  });

  it('일이 섞이기 시작한 기기의 줄은 기록 줄 ⓘ — 할 일이 있는 「최소 버전」 줄은 그대로 응답 줄', () => {
    const line = (key: string, args: Record<string, string>) => ({ kind: 'system' as const, meta: { i18n: { key, args } } });
    const mixed = line('system.operator.sandboxMixed', { operatorName: 'mac' });
    expect(systemLineShape(mixed)).toBe('record');
    expect(systemRecordIcon(mixed)).toBe('ⓘ');
    expect(systemLineShape(line('system.operator.outdatedUnknown', { operatorName: 'mac', min: '1' }))).toBe('response');
  });

  it('새 기기에서 돌 수 있게 된 줄은 기록 줄 — 🖥️ 하나, 「요청」 칩이 없다', () => {
    const args = { agentId: 'a1', operatorName: 'mac' };
    const lines = { added: {}, addedSecrets: { secrets: 'k1' }, addedOthers: { others: '2' }, addedSecretsOthers: { secrets: 'k1', others: '2' } };
    for (const [key, more] of Object.entries(lines)) {
      const m = { kind: 'system' as const, meta: { i18n: { key: `system.runDevice.${key}`, args: { ...args, ...more } } } };
      expect(systemLineShape(m)).toBe('record');
      expect(systemRecordIcon(m)).toBe('🖥️');
    }
    render(<MessageItem message={msg('s10', 'c1', 1, 'x', 'a1', { kind: 'system', meta: { i18n: { key: 'system.runDevice.addedSecrets', args: { ...args, secrets: 'k1' } } } })} />);
    expect(screen.queryByTestId('system-target-chip')).toBeNull();
    const line = screen.getByTestId('system-record-line');
    expect(line.textContent).toContain('k1');
    // 아이콘은 줄 옆에 따로 선다 — 문장에 또 있으면 겹친다.
    expect(line.textContent).not.toContain('🖥️');
  });

  // 러너 알림 줄(2026-11-02, designer 1·2) — 사람 멘션의 상태라 기록 줄이다. 응답 줄이면 「↳ 에이전트의 요청에 대해」 칩이 틀린 말을 한다.
  it('러너 알림 줄은 기록 줄 — 대기는 ⏳, 넘겨받음은 ↪, 문장에는 기호가 없다', () => {
    const runner = (key: string, args: Record<string, unknown>) => ({ kind: 'system' as const, meta: { i18n: { key, args } } });
    expect(systemLineShape(runner('system.runner.blockedByTurn', { agentId: 'a1' }))).toBe('record');
    expect(systemLineShape(runner('system.runner.fenced', { agentId: 'a1' }))).toBe('record');
    expect(systemLineShape(runner('system.runner.controlled', { agentId: 'a1', handle: 'h', pending: 1 }))).toBe('record');
    expect(systemLineShape(runner('system.runner.controlledByOwner', { agentId: 'a1', pending: 1 }))).toBe('record');
    expect(systemRecordIcon(runner('system.runner.blockedByTurn', { agentId: 'a1' }))).toBe('⏳');
    expect(systemRecordIcon(runner('system.runner.controlledByOwner', { agentId: 'a1', pending: 1 }))).toBe('⏳');
    expect(systemRecordIcon(runner('system.runner.fenced', { agentId: 'a1' }))).toBe('↪');
    for (const key of ['boxNetwork', 'boxFiles', 'boxTools']) {
      const m = runner(`system.runner.${key}`, { agentId: 'a1' });
      expect(systemLineShape(m)).toBe('record');
      expect(systemRecordIcon(m)).toBe('ⓘ');
    }

    render(<MessageItem message={msg('s9', 'c1', 1, 'x', 'a1', runner('system.runner.blockedByTurn', { agentId: 'a1' }))} />);
    expect(screen.queryByTestId('author-name')).toBeNull();
    expect(screen.queryByTestId('system-target-chip')).toBeNull();
    const line = screen.getByTestId('system-record-line');
    expect(line.textContent).toContain('forge');
    expect(line.textContent).not.toContain('⏳⏳');
  });
});

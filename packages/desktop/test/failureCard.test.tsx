// 실패 어휘 — 여덟 가지 말 중 유일하게 **에이전트가 먼저 사람을 부르는** 말이다.
//
// 계획서에 이 어휘를 세우는 Task 가 없어 Task 5 가 우회해 두었던 자리를 여기서 닫는다
// (`lib/agentExchange.ts::addressesHuman`). Task 6(`stuck`)·Task 7(교착)이 이것을 전제로 한다.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, within } from '@testing-library/react';
import type { FailureMeta, MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { MessageItem } from '../src/components/MessageItem';
import { groupAgentExchanges } from '../src/lib/agentExchange';
import { groupProgress } from '../src/lib/progressGroup';
import { acc, msg } from './helpers/fakeApi';

const ME = 'u-me';
const FORGE = 'a-forge';
const CODEX = 'a-codex';
const AGENTS = new Set([FORGE, CODEX]);

const failMeta = (over: Partial<FailureMeta['failure']> = {}): Record<string, unknown> => ({
  kind: 'failure',
  failure: { retryable: true, ...over },
} as unknown as Record<string, unknown>);

const failMsg = (meta: Record<string, unknown>, authorId = FORGE): MessageRow =>
  msg('m-fail', 'c1', 1, '마이그레이션을 끝내지 못했다', authorId, { meta });

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  setController({} as unknown as Controller);
  useAppStore.getState().set({
    me: acc(ME, 'alice'),
    accounts: {
      [ME]: acc(ME, 'alice'),
      // 소유자가 나인 에이전트 — 터미널 진입점이 뜬다.
      [FORGE]: acc(FORGE, 'forge', 'agent', false, { ownerAccountId: ME }),
      [CODEX]: acc(CODEX, 'codex', 'agent'),
    },
  });
});
// **언어를 고정한다**(이 묶음의 문구가 사전을 지나면서 기본이 영어가 됐다). 이 파일이
// 재는 것은 언어가 아니라 **그 언어로 표현된 규율**이다 — 언어를 재는 자리는
// `i18n.test.tsx` 하나이고, 두 곳에서 재면 문구를 고칠 때 한쪽만 고쳐진다
// (`gallery.test.tsx`·`skillsSettings.test.tsx`·`agentGrid.test.tsx` 와 같은 규약).
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
});

describe('FailureCard', () => {
  it('스레드에 그 에이전트의 모델 지정이 있으면 [기본으로 되돌리고 다시 부르기] 하나로 묶는다(결정 6)', async () => {
    const setThreadAgentModel = vi.fn(async () => undefined);
    setController({ setThreadAgentModel } as unknown as Controller);
    useAppStore.getState().set({ threadAgentModels: { 'm-root': [{
      threadRootId: 'm-root', agentId: FORGE, harness: 'claude-code', model: 'bogus', effort: null,
      setBy: ME, setAt: '2026-10-01T00:00:00.000Z', stale: false, setByKind: 'human', currentHarness: 'claude-code',
    }] } });
    const m = { ...failMsg(failMeta({ retryable: true, code: 'thread_model_rejected' })), threadRootId: 'm-root' };
    render(<MessageItem message={m} inThread />);
    // 같은 모델로 또 실패하므로 일반 [다시 부르기]는 숨고 [모델 고르기]가 선다.
    expect(screen.queryByTestId('failure-retry')).toBeNull();
    expect(screen.getByTestId('model-trigger-forge').textContent).toBe('모델 고르기');
    fireEvent.click(screen.getByTestId('failure-reset-model'));
    expect(setThreadAgentModel).toHaveBeenCalledWith('c1', 'm-root', FORGE, null, null);
    await vi.waitFor(() => expect(useAppStore.getState().drafts['thread:m-root']).toContain('@forge'));
  });

  it('표지가 없는 실패(한도·정지)에는 지정이 있어도 그 버튼이 서지 않는다 — 문구로 가르지 않는다', () => {
    useAppStore.getState().set({ threadAgentModels: { 'm-root': [{
      threadRootId: 'm-root', agentId: FORGE, harness: 'claude-code', model: 'opus', effort: null,
      setBy: ME, setAt: '2026-10-01T00:00:00.000Z', stale: false, setByKind: 'human', currentHarness: 'claude-code',
    }] } });
    const m = { ...failMsg(failMeta({ what: '이 스레드에 지정한 모델을 하네스가 받지 않았다' })), threadRootId: 'm-root' };
    render(<MessageItem message={m} inThread />);
    expect(screen.queryByTestId('failure-reset-model')).toBeNull();
    expect(screen.getByTestId('failure-retry')).toBeTruthy();
  });

  it('강조와 함께 무엇을·왜를 말한다', () => {
    render(<MessageItem message={failMsg(failMeta({ what: '008 적용', reason: '스테이징 DB 에 붙지 못했다' }))} />);
    expect(screen.getByTestId('failure-card')).toBeTruthy();
    expect(screen.getByText('끝내지 못했다')).toBeTruthy();
    expect(screen.getByText('008 적용')).toBeTruthy();
    expect(screen.getByText('스테이징 DB 에 붙지 못했다')).toBeTruthy();
  });

  it('retryable 이면 다시 부르기가 작성창을 채운다 — 바로 보내지 않는다', () => {
    render(<MessageItem message={failMsg(failMeta({ retryable: true }))} />);
    fireEvent.click(screen.getByTestId('failure-retry'));
    // 한 번의 확인을 남긴다: 누르자마자 보내면 무엇이 나갈지 못 보고 러너가 또 돈다.
    expect(useAppStore.getState().drafts['c1']).toBe('@forge 다시 해 줘');
  });

  it('retryable 이 아니면 다시 부르기가 없다 — 눌러도 안 되는 버튼은 없는 문이다', () => {
    render(<MessageItem message={failMsg(failMeta({ retryable: false }))} />);
    expect(screen.getByTestId('failure-card').dataset.retryable).toBe('false');
    expect(screen.queryByTestId('failure-retry')).toBeNull();
  });

  it('소유자가 아니면 터미널 진입점이 없다', () => {
    render(<MessageItem message={failMsg(failMeta(), CODEX)} />);
    expect(screen.queryByText('터미널 보기')).toBeNull();
  });

  it('형식을 못 알아보면 상자를 그리지 않고 본문만 남는다', () => {
    for (const meta of [{}, { kind: 'failure' }, { kind: 'failure', failure: { retryable: 'yes' } }]) {
      cleanup();
      render(<MessageItem message={failMsg(meta as Record<string, unknown>)} />);
      expect(screen.queryByTestId('failure-card')).toBeNull();
      expect(screen.getByText(/마이그레이션을 끝내지 못했다/)).toBeTruthy();
    }
  });
});

/**
 * Task 5 가 남겨 둔 자리를 닫는다. 계획서의 원래 요구가 **"구간 안에 실패가 있으면 접지
 * 않는다"** 였고, 이제 실패 어휘가 생겼으므로 그대로 지킬 수 있다.
 */
describe('실패는 에이전트 주고받기에 접히지 않는다', () => {
  it('구간 안의 실패에서 묶음이 갈린다', () => {
    const out = groupAgentExchanges(groupProgress([
      msg('m1', 'c1', 1, 'a', FORGE),
      msg('m2', 'c1', 2, 'b', CODEX),
      msg('f1', 'c1', 3, '못 끝냈다', FORGE, { meta: failMeta() }),
      msg('m3', 'c1', 4, 'c', CODEX),
      msg('m4', 'c1', 5, 'd', FORGE),
    ]), (id) => AGENTS.has(id));
    // 실패는 제자리에 남고 앞뒤가 따로 접힌다 — 접으면 사람이 그것을 못 본다.
    expect(out.map((s) => s.kind)).toEqual(['exchange', 'message', 'exchange']);
  });
});

// 계정 관문(designer #1053 F1·F2): 실패가 아니라 내 차례다 — 선택 카드 모양, 계정을 말하는 한 줄.
describe('FailureCard — 계정 관문', () => {
  it('내 차례 모양·"선택을 기다립니다"·계정 순번을 굵게, 러너의 what·reason 은 그리지 않는다', () => {
    const m = failMsg(failMeta({
      retryable: false, code: 'account_gate', claudePoolRank: 2, claudeAccountRank: 1,
      what: '하네스가 사람의 확인을 기다린다', reason: '그 터미널에서 화면의 물음에 답하면 이 턴이 그 자리에서 이어진다',
    }));
    render(<MessageItem message={m} />);
    const card = screen.getByTestId('failure-card');
    expect(card.getAttribute('data-gate')).toBe('true');
    expect(card.className).toContain('border-state-turn');
    expect(card.className).not.toContain('border-dashed border-danger');
    expect(card.textContent).toContain('선택을 기다립니다');
    expect(card.textContent).not.toContain('끝내지 못했다');
    const line = screen.getByTestId('gate-card-line');
    expect(line.querySelector('strong')?.textContent).toBe('↓ 연결 2 · 계정 1');
    expect(line.textContent).toContain('다시 시작됩니다');
    expect(card.textContent).not.toContain('하네스');
  });
  it('순번이 없으면(옛 러너·기본 로그인) 계정 없이 말하는 줄', () => {
    render(<MessageItem message={failMsg(failMeta({ retryable: false, code: 'account_gate' }))} />);
    expect(screen.getByTestId('failure-card').getAttribute('data-gate')).toBe('true');
    const line = screen.getByTestId('gate-card-line');
    expect(line.querySelector('strong')).toBeNull();
    expect(line.textContent).toContain('설정 화면에서 멈췄습니다');
  });
  it('관문이 아닌 실패는 그대로 빨간 실패 카드다', () => {
    render(<MessageItem message={failMsg(failMeta({ retryable: true, what: 'x' }))} />);
    expect(screen.getByTestId('failure-card').className).toContain('border-dashed border-danger');
  });
});

// 폴더 신뢰·늦은 시작·풀림(designer v1).
describe('FailureCard — 폴더 신뢰·늦은 시작·풀림', () => {
  it('폴더 신뢰: 내 차례 모양·제목·줄, 계정 칩·계정 터미널·다시 부르기 없이 [터미널 열기] 주 버튼', () => {
    render(<MessageItem message={failMsg(failMeta({
      retryable: true, code: 'folder_trust', claudeAccountRank: 1, what: '러너 문구', reason: '러너 이유',
    }))} />);
    const card = screen.getByTestId('failure-card');
    expect(card.getAttribute('data-gate')).toBe('true');
    expect(card.className).toContain('border-state-turn');
    expect(card.textContent).toContain('폴더 신뢰 확인을 기다립니다');
    expect(screen.getByTestId('gate-card-line').textContent).toContain('이 폴더를 신뢰할지');
    expect(screen.getByTestId('gate-card-line').querySelector('strong')).toBeNull();
    expect(card.textContent).not.toContain('러너');
    expect(screen.queryByTestId('failure-retry')).toBeNull();
    expect(screen.queryByTestId('gate-terminal-open')).toBeNull();
    expect(screen.queryByTestId('gate-terminal-account')).toBeNull();
    const open = screen.getByTestId('terminal-chip-primary');
    expect(open.textContent).toBe('터미널 열기');
    expect(open.className).toContain('bg-accent');
    expect(within(card).queryByText('터미널 보기')).toBeNull();
  });
  it('폴더 신뢰: 터미널을 못 여는 사람에게는 소유자가 답한다고 말한다', () => {
    render(<MessageItem message={failMsg(failMeta({ retryable: false, code: 'folder_trust' }), CODEX)} />);
    expect(screen.queryByTestId('terminal-chip-primary')).toBeNull();
    expect(screen.getByTestId('folder-trust-owner-answers').textContent).toBe('책임자가 이 에이전트를 돌리는 맥의 터미널에서 답해야 합니다');
  });
  it('늦은 시작: 회색 조용한 카드, 제목·줄과 [터미널 보기] 하나뿐', () => {
    render(<MessageItem message={failMsg(failMeta({ retryable: true, code: 'slow_start', what: '러너 문구' }))} />);
    const card = screen.getByTestId('failure-card');
    expect(card.getAttribute('data-gate')).toBeNull();
    expect(card.className).toContain('border-border');
    expect(card.className).not.toContain('border-dashed border-danger');
    expect(card.textContent).toContain('시작이 늦어집니다');
    expect(screen.getByTestId('slow-start-line').textContent).toContain('1분 넘게');
    expect(card.textContent).not.toContain('러너 문구');
    expect(within(card).getByText('터미널 보기')).toBeTruthy();
    expect(card.querySelectorAll('button')).toHaveLength(1);
    // 카드 바탕(surface-raised)과 같은 면이 되지 않게 테두리 있는 보조 버튼이다(designer 고칠 것 1)
    const chip = screen.getByTestId('terminal-chip-secondary');
    expect(chip.className).toContain('border-border');
    expect(chip.className).not.toContain('bg-surface-raised');
  });
  it('사람이 멈춤: 회색 조용한 카드에 「멈춤」과 [다시 부르기]만 — 실패 문구·터미널이 없다', () => {
    render(<MessageItem message={failMsg(failMeta({ retryable: true, code: 'canceled', what: '러너 문구', reason: '러너 까닭' }))} />);
    const card = screen.getByTestId('failure-card');
    expect(card.className).not.toContain('border-danger');
    expect(card.textContent).toContain('멈춤');
    expect(card.textContent).not.toContain('러너');
    expect(within(card).getAllByRole('button').map((b) => b.getAttribute('data-testid'))).toEqual(['failure-retry']);
  });
  it('작성자 에이전트의 ✅ 면 한 줄로 접고 버튼을 다 숨긴다', () => {
    const cases: [string, string][] = [
      ['account_gate', '설정 확인 — 풀려서 이어졌다'],
      ['folder_trust', '폴더 신뢰 확인 — 풀려서 이어졌다'],
      ['slow_start', '늦게 시작했지만 이어졌다'],
    ];
    for (const [code, line] of cases) {
      cleanup();
      const m = { ...failMsg(failMeta({ retryable: true, code: code as 'account_gate', claudeAccountRank: 1 })), reactions: [{ emoji: '✅', accountIds: [ME, FORGE] }] };
      render(<MessageItem message={m} />);
      const card = screen.getByTestId('failure-card');
      expect(card.getAttribute('data-resolved')).toBe('true');
      expect(screen.getByTestId('gate-resolved-line').textContent).toBe(`✓ ${line}`);
      expect(card.querySelectorAll('button')).toHaveLength(0);
    }
  });
  it('사람이 단 ✅ 로는 접히지 않는다', () => {
    const m = { ...failMsg(failMeta({ retryable: false, code: 'folder_trust' })), reactions: [{ emoji: '✅', accountIds: [ME] }] };
    render(<MessageItem message={m} />);
    expect(screen.getByTestId('failure-card').getAttribute('data-resolved')).toBeNull();
    expect(screen.queryByTestId('gate-resolved-line')).toBeNull();
    expect(screen.getByTestId('terminal-chip-primary')).toBeTruthy();
  });
  it('관문이 아닌 실패는 ✅ 가 있어도 접지 않는다', () => {
    const m = { ...failMsg(failMeta({ retryable: true })), reactions: [{ emoji: '✅', accountIds: [FORGE] }] };
    render(<MessageItem message={m} />);
    expect(screen.getByTestId('failure-card').className).toContain('border-dashed border-danger');
  });
});

describe('FailureCard — API 키 연결(designer v3 ④)', () => {
  it('까닭 코드를 표의 문장으로, 계정 로그인으로 넘어가지 않는다는 말과 [에이전트 설정 열기]를 둔다', () => {
    const onOpenSettings = vi.fn();
    const m = failMsg(failMeta({ retryable: false, code: 'provider_lane', laneCode: 'secret_expired', what: '러너 문구', reason: '러너 이유' }));
    render(<MessageItem message={m} onOpenSettings={onOpenSettings} />);
    expect(screen.getByText('@forge 턴을 띄우지 않았다')).toBeTruthy();
    const line = screen.getByTestId('lane-failure-line');
    expect(line.textContent).toBe('키 비밀이 만료됐다 · 계정 로그인으로 대신 돌지 않는다.');
    expect(screen.queryByText('러너 문구')).toBeNull();
    expect(screen.queryByText('러너 이유')).toBeNull();
    // 터미널은 아직 못 연다 — 카드 안에 진입점을 그리지 않는다(이름줄 칩은 TerminalChip 이 따로 끈다). 다시 부르기도 없다.
    expect(screen.getByTestId('failure-card').textContent).not.toContain('터미널 보기');
    expect(screen.queryByTestId('failure-retry')).toBeNull();
    expect(screen.getByTestId('lane-failure-code').textContent).toBe('secret_expired');
    fireEvent.click(screen.getByTestId('lane-open-settings'));
    expect(onOpenSettings).toHaveBeenCalledWith('agents', `${FORGE}#run`);
  });

  it('임대를 잃은 실패(no_lease·lease_invalid)는 [에이전트 설정 열기]를 감추고 [다시 부르기]를 주 버튼으로 세운다(designer #1584)', () => {
    for (const laneCode of ['no_lease', 'lease_invalid'] as const) {
      const { unmount } = render(<MessageItem message={failMsg(failMeta({ retryable: true, code: 'provider_lane', laneCode }))} onOpenSettings={vi.fn()} />);
      expect(screen.queryByTestId('lane-open-settings'), laneCode).toBeNull();
      expect(screen.getByTestId('failure-retry').className, laneCode).toContain('bg-accent');
      expect(screen.getByTestId('lane-failure-line').textContent, laneCode).toContain('다시 불러 달라');
      unmount();
    }
  });

  it('오래된 부름(call_too_old)은 실제 까닭을 적고 [다시 부르기]를 세운다 — 임대 없음(no_lease)은 까닭을 단정하지 않는다', () => {
    const line = (laneCode: 'call_too_old' | 'no_lease') => {
      const { unmount } = render(<MessageItem message={failMsg(failMeta({ retryable: true, code: 'provider_lane', laneCode }))} onOpenSettings={vi.fn()} />);
      expect(screen.queryByTestId('lane-open-settings'), laneCode).toBeNull();
      expect(screen.getByTestId('failure-retry').className, laneCode).toContain('bg-accent');
      const text = screen.getByTestId('lane-failure-line').textContent ?? '';
      unmount();
      return text;
    };
    expect(line('call_too_old')).toContain('요청이 오래돼 실행하지 않았다');
    expect(line('no_lease')).not.toMatch(/오래돼|다시 시작/);
  });

  it('모델과 연결이 안 맞으면 둘의 이름과 고칠 곳을 적고, 재료가 틀리면 코드 문장으로 물러난다', () => {
    const line = (modelMismatch: unknown) => {
      const { unmount } = render(<MessageItem message={failMsg(failMeta({ retryable: false, code: 'provider_lane', laneCode: 'combo_unusable', modelMismatch: modelMismatch as never }))} />);
      const text = screen.getByTestId('lane-failure-line').textContent ?? '';
      unmount();
      return text;
    };
    const agent = line({ connection: 'team pool', model: 'glm-4.6', from: 'agent' });
    expect(agent).toContain('「team pool」 연결은 glm-4.6 모델을 쓸 수 없고 지금 대신 쓸 연결도 없어');
    expect(agent).toContain('에이전트 설정의 모델을 바꾸거나');
    expect(line({ connection: 'team pool', model: 'glm-4.6', from: 'thread' })).toContain('이 스레드에서 고른 모델을 바꾸거나');
    // 책임자가 아닌 사람이 고른 스레드 모델이면 「대신 쓸 연결도 없다」·「연결을 더하라」고 하지 않는다.
    const held = line({ connection: 'team pool', model: 'glm-4.6', from: 'thread', holdsTier: true });
    expect(held).toContain('이 스레드에서 고른 모델을 바꾼 뒤 다시 불러라. 다음 단계의 연결로 넘어가는 모델은 에이전트 책임자만 고를 수 있다');
    expect(held).not.toMatch(/대신 쓸 연결|연결을 더한/);
    expect(line({ connection: 7, model: 'glm-4.6', from: 'agent' })).toContain('실행 기기가 이 스레드의 연결을 받지 않아');
  });

  it('모르는 까닭 코드는 unknown 문장으로 접는다', () => {
    const m = failMsg(failMeta({ retryable: false, code: 'provider_lane', laneCode: 'https://x.example' as never }));
    render(<MessageItem message={m} />);
    expect(screen.getByTestId('lane-failure-line').textContent).toContain('API 키를 준비하지 못했다');
    expect(screen.getByTestId('lane-failure-code').textContent).toBe('unknown');
    expect(screen.queryByTestId('lane-open-settings')).toBeNull();
  });
});

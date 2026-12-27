/**
 * 「변경 제안」 화면(대화 쪽 시안 11판). 이 시험이 지키는 것은 모양이 아니라 **판단**이다:
 * 모름을 0 으로 그리지 않기, 상태 이름 고르기, 올린 쪽의 말을 확인된 것처럼 적지 않기, 옛 서버에 없는 값을 지어내지 않기.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { CollabOp, CollabProposal, CollabProposalsView, CollabRepoView } from '@harkroom/shared';
import { ProposalsPane } from '../src/components/ProposalsPane';
import { Workspace } from '../src/components/Workspace';
import { ApiError } from '../src/lib/api';
import { cleanDeep, conflictReason, countFor, decisionOutcome, keyTail, matchesFilter, missingCheck, proposalChecks, proposalFiles, proposalKind } from '../src/lib/collabProposals';
import { useActiveStore as useAppStore, useCommunityRegistry } from '../src/state/communities';
import { Controller, setController } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, chan, fakeApi } from './helpers/fakeApi';

const op = (oid: string, over: Partial<CollabOp> = {}): CollabOp => ({ oid, purpose: oid, actorKeyId: null, status: 'proposed', blockedReason: null, evidence: [], ...over });
const proposal = (intentOid: string, over: Partial<CollabProposal> = {}): CollabProposal => ({
  intentOid, title: intentOid, ownerKeyId: 'k-alice', lastLogIndex: 1, ops: [], decisions: [], state: 'open', conflicts: [], effects: null, ...over,
});
const repo = (proposals: CollabProposal[], over: Partial<CollabRepoView> = {}): CollabRepoView => ({
  repo: 'example/app', channelIds: ['c1'], error: null, proposals, reducedAt: { cursor: 42, materializer: 'm', treeHash: 't' }, ...over,
});
const view = (repos: CollabRepoView[], over: Partial<CollabProposalsView> = {}): CollabProposalsView => ({
  baseUrl: '', configured: true, repos, actors: { 'k-alice': 'u-alice' }, ...over,
});

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().set({
    channels: [chan('c1', 'app'), chan('c2', 'ops')], accounts: { 'u-alice': acc('u-alice', 'alice') }, connected: true, myTurnOpen: false, proposalsOpen: false,
  });
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

async function show(answer: CollabProposalsView | Error, onOpenSettings = vi.fn()) {
  const collabProposals = vi.fn(async () => { if (answer instanceof Error) throw answer; return answer; });
  setController(new Controller(fakeApi({ collabProposals })));
  render(<Workspace onLogout={vi.fn()} onOpenSettings={onOpenSettings} />);
  fireEvent.click(screen.getByTestId('sidebar-proposals'));
  const pane = await screen.findByTestId('proposals-pane');
  await waitFor(() => expect(collabProposals).toHaveBeenCalled());
  return { pane: within(pane), collabProposals, onOpenSettings };
}
const open = async (title: string) => { fireEvent.click(await screen.findByRole('button', { name: title })); return within(await screen.findByTestId('collab-detail')); };

describe('변경 제안 — 값 읽기', () => {
  it('상태 이름: 결정 필요가 먼저, 그다음 규칙에 막힘이다. 모르는 값은 모름이다', () => {
    expect(proposalKind(proposal('a', { state: 'needs_decision', blockedByRule: true }))).toBe('need');
    expect(proposalKind(proposal('a', { state: 'rejected', blockedByRule: true }))).toBe('rule');
    expect(proposalKind(proposal('a', { state: 'check_failed' }))).toBe('review');
    expect(proposalKind(proposal('a', { state: 'later' as never }))).toBe('unknown');
  });

  it('`blockedByRule` 이 없는 옛 서버: 까닭이 온 거부만 규칙에 막힌 것이다', () => {
    expect(proposalKind(proposal('a', { state: 'rejected', ops: [op('o', { status: 'rejected', blockedReason: 'rule x: y' })] }))).toBe('rule');
    expect(proposalKind(proposal('a', { state: 'rejected', ops: [op('o', { status: 'rejected' })] }))).toBe('rejected');
  });

  it('검토 기다림·규칙에 막힘·모름은 열림에 든다', () => {
    const all = [proposal('r', { state: 'check_failed' }), proposal('b', { state: 'rejected', blockedByRule: true }), proposal('u', { state: 'unknown' }), proposal('ok', { state: 'accepted' }), proposal('no', { state: 'rejected' })];
    expect(all.filter((p) => matchesFilter(p, 'open')).map((p) => p.intentOid)).toEqual(['r', 'b', 'u']);
    expect(countFor([repo(all)], 'done')).toBe(2);
  });

  it('검증은 기록마다 한 번 세고 시각 순으로 세운다. 옛 서버는 요약 글을 가른다', () => {
    const e = (oid: string, day: number) => ({ oid, summary: 'unit_test pass', actorKeyId: null, kind: 'unit_test', result: 'pass', createdAt: `2026-12-0${day}T00:00:00Z` });
    const now = proposalChecks(proposal('a', { ops: [op('1', { evidence: [e('late', 3)] }), op('2', { evidence: [e('early', 1), e('late', 3)] })] }));
    expect(now.checks.map((c) => c.oid)).toEqual(['early', 'late']);
    expect(now.ordered).toBe(true);
    const old = proposalChecks(proposal('a', { ops: [op('1', { evidence: [{ oid: 'x', summary: 'custom:a b fail', actorKeyId: null }] })] }));
    expect(old.checks[0]).toMatchObject({ kind: 'custom:a b', result: 'fail', at: null });
    expect(old.ordered).toBe(false);
  });

  it('파일 칸이 없으면 모름이고, 비어 있으면 없음이다', () => {
    expect(proposalFiles(proposal('a', { ops: [op('1')] }))).toBeNull();
    expect(proposalFiles(proposal('a', { ops: [op('1', { files: [] })] }))).toEqual([]);
  });

  it('avcs 의 정해진 글만 옮기고 나머지는 받은 글 그대로다', () => {
    expect(conflictReason('concurrent edits to a overlap on 2 line range(s) — pick one')).toEqual({ kind: 'overlap', count: 2 });
    expect(conflictReason('2 self-reported evidence ignored; rule x: requires human decision').kind).toBe('policyDecide');
    expect(conflictReason('no viable op')).toEqual({ kind: 'raw', text: 'no viable op' });
    expect(missingCheck('rule r: missing trusted custom:owner-ok=pass')).toEqual({ check: 'custom:owner-ok', result: 'pass' });
    expect(missingCheck('something else')).toBeNull();
  });

  it('겨룬 결정은 이 제안의 작업이 뽑혔는지로 읽는다', () => {
    const d = { oid: 'd', reason: '', decidedByKeyId: null, chosenOps: ['mine'], rejectedOps: ['theirs'] };
    expect(decisionOutcome(proposal('a', { ops: [op('mine')] }), d)).toBe('accepted');
    expect(decisionOutcome(proposal('b', { ops: [op('theirs')] }), d)).toBe('rejected');
    expect(decisionOutcome(proposal('b', { ops: [op('theirs')] }), { oid: 'd', reason: '', decidedByKeyId: null })).toBeNull();
  });

  it('받은 글에서 방향 바꿈 문자를 지우고 줄바꿈은 남긴다', () => {
    const got = cleanDeep({ files: [{ path: 'a\u202etxt.exe' }], reason: '하나\r\n둘\u202e', count: 2, none: null });
    expect(got).toEqual({ files: [{ path: 'a‹U+202E›txt.exe' }], reason: '하나\n둘 ', count: 2, none: null });
  });

  it('경로의 보이지 않는 글자는 적어 보인다 — 그 글자만 다른 파일이 한 줄로 합쳐지지 않는다', () => {
    const file = (path: string) => ({ path, change: 'edit' as const, fromPath: null });
    const got = cleanDeep(proposal('p', { ops: [op('o', { files: ['src/a.ts', 'src/\u200ba.ts', 'src/\u202ea.ts', 'src/a.ts'].map(file) })] }));
    expect(proposalFiles(got)!.map((f) => f.path)).toEqual(['src/a.ts', 'src/‹U+200B›a.ts', 'src/‹U+202E›a.ts']);
    // 표시와 똑같이 적은 이름, 보통이 아닌 공백, 빈 점자도 저마다 다른 줄이다.
    const alike = cleanDeep(proposal('p', { ops: [op('o', { files: ['src/\u202ea.ts', 'src/‹U+202E›a.ts', 'src/ a.ts', 'src/\u00a0a.ts', 'src/\u2800a.ts'].map(file) })] }));
    expect(proposalFiles(alike)!.map((f) => f.path)).toEqual(['src/‹U+202E›a.ts', 'src/‹U+2039›U+202E›a.ts', 'src/ a.ts', 'src/‹U+00A0›a.ts', 'src/‹U+2800›a.ts']);
    expect(cleanDeep({ key: 'file:한글 이름.md', title: '\u{1F468}\u200d\u{1F4BB}' })).toEqual({ key: 'file:한글 이름.md', title: '\u{1F468}\u200d\u{1F4BB}' });
  });

  it('끝자리는 글자와 숫자로 네 자다', () => expect(keyTail('ed25519:zzza41f==')).toBe('a41f'));
});

describe('변경 제안 — 화면', () => {
  it('서버가 준 순서 그대로 세우고, 저장소 하나를 못 읽어도 나머지는 선다', async () => {
    const { pane } = await show(view([repo([proposal('b', { state: 'needs_decision' }), proposal('a')]), repo([], { repo: 'example/down', error: 'unreachable', reducedAt: null })]));
    await pane.findByTestId('collab-row-b');
    expect(pane.getAllByTestId(/^collab-row-/).map((r) => r.dataset.testid)).toEqual(['collab-row-b', 'collab-row-a']);
    expect(pane.getByTestId('collab-repo-error-example/down')).toBeTruthy();
  });

  it('못 받으면 빈 목록이 아니라 오류이고, 다시 시도하면 다시 묻는다', async () => {
    const { pane, collabProposals } = await show(new Error('refused'));
    await pane.findByTestId('collab-unknown');
    expect(pane.queryByTestId('collab-empty')).toBeNull();
    const before = collabProposals.mock.calls.length;
    fireEvent.click(pane.getByRole('button', { name: '다시 시도' }));
    await waitFor(() => expect(collabProposals.mock.calls.length).toBe(before + 1));
  });

  it('연결 안 함은 제안 없음과 다르다. 설정으로 가는 단추는 관리자에게만 선다', async () => {
    useAppStore.getState().set({ me: { ...acc('u-me', 'me'), isAdmin: false } as never });
    const first = await show(view([], { baseUrl: null, configured: false }));
    await first.pane.findByTestId('collab-no-server');
    expect(first.pane.queryByTestId('collab-open-connection')).toBeNull();
    cleanup();
    useAppStore.getState().set({ me: { ...acc('u-me', 'me'), isAdmin: true } as never });
    const second = await show(view([], { baseUrl: null, configured: undefined }));
    fireEvent.click(await second.pane.findByTestId('collab-open-connection'));
    expect(second.onOpenSettings).toHaveBeenCalledWith('integrations');
  });

  it('바깥에서 낸 제안은 끝자리만 적고 키를 다 보이지 않는다', async () => {
    const { pane } = await show(view([repo([proposal('x', { ownerKeyId: 'ed25519:longkeya41f' })])]));
    const row = await pane.findByTestId('collab-row-x');
    expect(row.textContent).toContain('하크룸 밖에서 냄 · 끝자리 a41f');
    expect(row.textContent).not.toContain('longkey');
  });

  it('자세히: 통과를 확인된 것으로 적지 않고 올린 쪽을 함께 보인다. 글은 글자로만 그린다', async () => {
    await show(view([repo([proposal('제목', {
      createdAt: '2026-12-01T00:00:00Z',
      ops: [op('o', {
        evidence: [{ oid: 'e', summary: '', actorKeyId: 'k-alice', kind: '**굵게**', result: 'pass', createdAt: 'not a date' }],
        files: [{ path: '[x](https://evil.test)/<b>a</b>', change: 'edit', fromPath: null }],
      })],
    })])]));
    const detail = await open('제목');
    const check = detail.getByTestId('collab-check');
    expect(check.textContent).toContain('통과');
    expect(check.textContent).toContain('alice 올림');
    expect(check.textContent).toContain('**굵게**');
    expect(detail.getByText(/하크룸이 확인한 것은 아니다/)).toBeTruthy();
    const file = detail.getByTestId('collab-file');
    expect(file.textContent).toContain('[x](https://evil.test)/<b>a</b>');
    expect(file.querySelector('a, b')).toBeNull();
  });

  it('겹친 상대로 건너가고, 돌아오면 목록이다', async () => {
    const conflicts = [{ id: 'c', key: 'file:a.yml', reason: 'score tie — needs a human', kind: 'concurrent_write', optionCount: 2 }];
    const { pane } = await show(view([repo([proposal('하나', { state: 'needs_decision', conflicts }), proposal('둘', { state: 'needs_decision', conflicts })])]));
    const detail = await open('하나');
    fireEvent.click(detail.getByRole('button', { name: '「둘」' }));
    expect(within(screen.getByTestId('collab-detail')).getByRole('heading', { level: 1 }).textContent).toBe('둘');
    expect(document.activeElement?.tagName).toBe('H1');
    fireEvent.click(pane.getByTestId('collab-back'));
    expect(document.activeElement?.textContent).toBe('둘');
    expect(document.activeElement?.tagName).toBe('BUTTON');
  });

  it('옛 서버: 없는 값을 지어내지 않는다', async () => {
    await show(view([repo([proposal('옛것', { state: 'accepted', ops: [op('o', { status: 'accepted', evidence: [{ oid: 'e', summary: 'lint pass', actorKeyId: null }] })] })])], { configured: undefined }));
    fireEvent.click(await screen.findByTestId('collab-filter-done'));
    const detail = await open('옛것');
    expect(detail.getByText('이 서버는 바뀐 파일을 알려 주지 않는다.')).toBeTruthy();
    expect(detail.getByTestId('collab-check').textContent).toContain('올린 사람 모름');
    expect(detail.queryByText(/에 냄/)).toBeNull();
  });

  it('채널이 여럿이면 고르고, 가면 화면을 내려놓는다. 「내 차례」와 함께 켜지지 않는다', async () => {
    const { pane } = await show(view([repo([proposal('a')], { channelIds: ['c1', 'c2'] })]));
    fireEvent.click(await pane.findByRole('button', { name: /채널로 가기 · 2곳/ }));
    fireEvent.click(pane.getByRole('button', { name: '#ops' }));
    await waitFor(() => expect(screen.queryByTestId('proposals-pane')).toBeNull());
    useAppStore.getState().set({ myTurnOpen: true });
    fireEvent.click(screen.getByTestId('sidebar-proposals'));
    expect(useAppStore.getState().myTurnOpen).toBe(false);
  });
});

describe('변경 제안 — 누구의 답인가', () => {
  const answer = (title: string) => view([repo([proposal(title)])]);
  const session = (ask: () => Promise<CollabProposalsView>) => new Controller(fakeApi({ collabProposals: ask }));
  const later = () => { let done!: (v: CollabProposalsView) => void; const wait = new Promise<CollabProposalsView>((r) => { done = r; }); return { wait, done }; };
  const pane = () => render(<ProposalsPane onOpenConnection={vi.fn()} />);
  const row = (title: string) => screen.queryByTestId(`collab-row-${title}`);

  it('화면을 닫은 뒤 늦게 온 답은 버린다', async () => {
    const first = later();
    const second = later();
    const ask = vi.fn().mockReturnValueOnce(first.wait).mockReturnValueOnce(second.wait);
    setController(session(ask));
    pane().unmount();
    await act(async () => { first.done(answer('옛것')); });
    pane();
    expect(row('옛것')).toBeNull();
    await act(async () => { second.done(answer('새것')); });
    expect(row('새것')).toBeTruthy();
  });

  it('계정이 바뀌면 앞 목록이 곧바로 사라지고 새로 묻는다. 앞 계정의 늦은 답도 서지 않는다', async () => {
    const slow = later();
    const mine = vi.fn().mockResolvedValueOnce(answer('앞 계정')).mockReturnValueOnce(slow.wait);
    setController(session(mine));
    pane();
    await waitFor(() => expect(row('앞 계정')).toBeTruthy());
    const next = later();
    act(() => setController(session(() => next.wait)));
    expect(row('앞 계정')).toBeNull();
    await act(async () => { slow.done(answer('앞 계정')); });
    expect(row('앞 계정')).toBeNull();
    await act(async () => { next.done(answer('새 계정')); });
    expect(row('새 계정')).toBeTruthy();
  });

  it('커뮤니티를 바꾸면 앞 커뮤니티의 목록이 남지 않는다', async () => {
    const before = useCommunityRegistry.getState().activeId;
    setController(session(async () => answer('앞 커뮤니티')));
    pane();
    await waitFor(() => expect(row('앞 커뮤니티')).toBeTruthy());
    const other = useCommunityRegistry.getState().register({ baseUrl: 'https://two.example.com', controller: session(() => new Promise(() => {})) });
    act(() => useCommunityRegistry.getState().setActive(other.id));
    expect(row('앞 커뮤니티')).toBeNull();
    cleanup();
    act(() => useCommunityRegistry.getState().setActive(before));
    useCommunityRegistry.getState().remove(other.id);
  });

  it('다시 묻기가 실패하면 읽던 것을 두고 언제 것인지 말한다. 볼 권한이 없다는 답이면 내린다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const ask = vi.fn().mockResolvedValueOnce(answer('읽던 것')).mockRejectedValueOnce(new Error('down')).mockResolvedValueOnce(answer('읽던 것')).mockRejectedValueOnce(new ApiError(403, 'forbidden', 'forbidden'));
      setController(session(ask));
      pane();
      await open('읽던 것');
      await act(() => vi.advanceTimersByTimeAsync(20_000));
      expect(screen.getByTestId('collab-detail')).toBeTruthy();
      expect(screen.getByTestId('collab-stale').textContent).toMatch(/새로 받지 못했다 · .+ 기준/);
      // 머리에 서서 읽던 내용을 밀지 않는다. 시각은 한 번만 적는다.
      expect(screen.getByTestId('collab-stale').closest('header')).toBeTruthy();
      expect(document.querySelector('header')!.textContent).not.toContain('에 확인');
      screen.getByRole('button', { name: '다시 시도' }).focus();
      fireEvent.click(screen.getByRole('button', { name: '다시 시도' }));
      await waitFor(() => expect(screen.queryByTestId('collab-stale')).toBeNull());
      // 누른 버튼이 사라졌다 — 포커스는 읽던 제안의 제목으로 간다.
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole('heading', { level: 1, name: '읽던 것' })));
      await act(() => vi.advanceTimersByTimeAsync(20_000));
      expect(screen.queryByTestId('collab-detail')).toBeNull();
      expect(screen.getByTestId('collab-unknown')).toBeTruthy();
    } finally { vi.useRealTimers(); }
  });

  it('까닭의 줄바꿈을 살리고, 바뀐 파일이 없으면 제목에 수를 적지 않는다', async () => {
    setController(session(async () => view([repo([proposal('제목', {
      ops: [op('o', { files: [] })], decisions: [{ oid: 'd', reason: '첫 줄\n둘째 줄', decidedByKeyId: null }],
    })])])));
    pane();
    const detail = await open('제목');
    expect(detail.getByText(/첫 줄/).className).toContain('whitespace-pre-line');
    expect(detail.getByRole('heading', { name: '바뀐 파일' })).toBeTruthy();
  });
});

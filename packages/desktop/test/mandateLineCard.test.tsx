/** W4 위임장 줄 카드(designer 시안 v1) — 선택지 묶음·거울(진짜/중립)·이름 없는 칩·끝난 상태·글로 답함 표시. */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { AskCard } from '../src/components/AskCard';
import { bodyForLineCard } from '../src/components/MandateLineBody';
import { getController, setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const ME = 'owner-1';
const ROOT = '11111111-2222-4333-8444-555555555555';
const M2 = '22222222-3333-4444-8555-666666666666';
const CHAT = '33333333-4444-4555-8666-777777777777';
const MANDATE = { id: 'md1', name: 'M2.7 전환', ownerId: ME, startedAt: '2026-10-21T03:00:00Z' };
const LINE = { cap: 'merge', scope: 'repo:example-org/svc', limits: { approve_mandate: { untilMs: 7 * 86_400_000 }, approve_once: { pr: 404, head: '7b7dd25abc', uses: 1 } } };
function card(opts: { options?: string[]; pr?: Record<string, unknown>; ask?: Record<string, unknown>; mirror?: Record<string, unknown> } = {}): MessageRow {
  const options = (opts.options ?? ['approve_mandate', 'deny']).map((id) => ({ id, label: id }));
  return {
    id: 'm1', seq: 1, channelId: 'c1', threadRootId: 't1', authorId: 'agent-1', body: 'card', kind: 'user', createdAt: '', editedAt: null, reactions: [], attachments: [],
    meta: {
      kind: 'ask', ask: { options, to: { kind: 'human' }, ...opts.ask },
      ...(opts.mirror ? { permissionMirror: opts.mirror } : {
        permissionRequest: { requestId: 'r1', agentId: 'agent-1', ownerAccountId: ME, kind: 'tool', target: 'Bash(psql:*)', status: 'pending', mandate: MANDATE, line: { cap: 'tool', scope: 'Bash(psql:*)', limits: { approve_mandate: { untilMs: 7 * 86_400_000 } } }, ...opts.pr },
      }),
    },
  } as unknown as MessageRow;
}
let answerAsk: ReturnType<typeof vi.fn>;
let rootRead: ReturnType<typeof vi.fn>;
let decideCheck: ReturnType<typeof vi.fn>;
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({ me: acc(ME, 'alice'), accounts: { [ME]: acc(ME, 'alice'), 'agent-1': acc('agent-1', 'rcms', 'agent', false, { ownerAccountId: ME }), other: acc('other', 'carol') } });
  answerAsk = vi.fn(async () => {});
  rootRead = vi.fn(async () => { throw new Error('403'); });
  decideCheck = vi.fn(async () => ({ viewerCanDecide: false, asOwner: false, decideScope: 'owner', ownerAccountId: 'other' }));
  setController({ answerAsk, closeAsk: vi.fn(), api: { message: rootRead, decideCheck } } as unknown as Controller);
});
afterEach(cleanup);

describe('W4 mandate line card', () => {
  it('open tool card: chip, line box, primary + underlined deny, no option list', () => {
    render(<AskCard message={card()} />);
    expect(screen.getByTestId('mandate-chip').textContent).toContain('M2.7 전환 · alice · 10-21 시작');
    expect(screen.getByTestId('mandate-line-cap').textContent).toBe('명령·도구 쓰기');
    expect(screen.getByTestId('mandate-line-scope').textContent).toBe('Bash(psql:*)');
    expect(screen.getByTestId('mandate-line-limits').textContent).toContain('7일');
    expect(screen.getByTestId('ask-option-approve_mandate').textContent).toBe('최대 7일 허락');
    expect(screen.queryByTestId('ask-option-approve_once')).toBeNull();
    expect(screen.getByTestId('ask-option-deny').getAttribute('aria-label')).toBe('이 요청 거절');
    expect(screen.queryByTestId('ask-decline')).toBeNull();
    fireEvent.click(screen.getByTestId('ask-option-approve_mandate'));
    expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_mandate', 'c1');
  });
  it('no-mandate turn: [위임장 만들고 최대 7일 허락] and 「위임장 없음」', () => {
    render(<AskCard message={card({ options: ['approve_new_mandate', 'deny'], pr: { mandate: undefined, line: { cap: 'tool', scope: 'x', limits: { approve_new_mandate: { untilMs: 604_800_000 } } } } })} />);
    expect(screen.getByTestId('ask-option-approve_new_mandate').textContent).toBe('위임장 만들고 최대 7일 허락');
    expect(screen.getByTestId('mandate-chip').textContent).toContain('위임장 없음');
  });
  it('nameless chip falls back to 위임장 · owner · MM-DD 시작', () => {
    render(<AskCard message={card({ pr: { mandate: { ...MANDATE, name: '' } } })} />);
    expect(screen.getByTestId('mandate-chip').textContent).toBe('🔑 위임장 · alice · 10-21 시작');
    expect(screen.getByTestId('mandate-chip').dataset.nameless).toBe('true');
  });
  it('command card: [이번 한 번] is the primary and answers approve_once', () => {
    render(<AskCard message={card({ options: ['approve_once', 'deny'], pr: { kind: 'command', line: { cap: 'command', scope: 'gh pr edit 1', limits: { approve_once: { untilMs: 3_600_000, uses: 1 } } } } })} />);
    expect(screen.getByTestId('mandate-line-limits').textContent).toContain('1시간');
    fireEvent.click(screen.getByTestId('ask-option-approve_once'));
    expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_once', 'c1');
  });
  describe('7-day approval tied to a repository and folder', () => {
    const DAY7 = 7 * 86_400_000;
    const PLACE = { repo: 'acme/web', path: 'packages/api' };
    const tool = (pr: Record<string, unknown> = {}, options = ['approve_new_mandate', 'deny'], ask: Record<string, unknown> = {}) => card({
      options, ask,
      pr: { mandate: undefined, target: 'Bash(make test)', place: PLACE, line: { cap: 'tool', scope: 'Bash(make test)', limits: { approve_new_mandate: { untilMs: DAY7 }, approve_mandate: { untilMs: DAY7 } } }, ...pr },
    });
    const command = (pr: Record<string, unknown>, week = true) => card({
      options: week ? ['approve_once', 'approve_exact_7d', 'deny'] : ['approve_once', 'deny'],
      pr: { kind: 'command', mandate: undefined, askerAccountId: ME, approval: { week, noWeek: null, runsFileCode: true, byPrincipal: true }, line: { cap: 'command', scope: 'make test', limits: { approve_once: { uses: 1 }, approve_exact_7d: { untilMs: DAY7 } } }, ...pr },
    });
    const text = (id: string) => screen.getByTestId(id).textContent;

    it('tool card: the place, both warnings, the 7-day button name, and nothing about a mandate', () => {
      render(<AskCard message={tool()} />);
      expect(text('grant-place')).toBe('저장소acme/web위치packages/api');
      expect(text('week-notes')).toContain('7일 허락은 이 폴더에서만 통한다');
      expect(text('week-notes')).toContain('카드 없이 다른 일이 실행될 수 있어');
      expect(text('week-notes')).toContain('다른 브랜치에도 통한다');
      expect(text('mandate-line-limits')).toBe('허락한 때부터 7일');
      expect(text('mandate-line-where')).toBe('이 채널에서');
      expect(text('ask-option-approve_new_mandate')).toBe('이 명령만 7일 허락');
      expect(document.body.textContent).not.toContain('위임장');
      fireEvent.click(screen.getByTestId('ask-option-approve_new_mandate'));
      expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_new_mandate', 'c1');
    });
    it.each([['tool', 'approve_new_mandate'], ['command', 'approve_exact_7d']])('%s card allowed for 7 days: the warnings go once the 7 days are over, the place stays', (kind, answeredWith) => {
      const show = (grantExpiresAt: string) => {
        const pr = { status: 'granted', grantExpiresAt, place: PLACE };
        const ask = { answeredWith, answeredBy: ME };
        const m = kind === 'tool' ? tool(pr, undefined, ask) : command(pr);
        return render(<AskCard message={kind === 'tool' ? m : { ...m, meta: { ...m.meta, ask: { ...(m.meta!.ask as object), ...ask } } } as typeof m} />);
      };
      const { unmount } = show(new Date(Date.now() + DAY7).toISOString());
      expect(text('week-notes')).toContain('7일 허락하면');
      expect(text('week-notes')).toContain('다른 브랜치에도 통한다');
      unmount();
      show('2020-11-09T12:00:00.000Z');
      expect(text('week-notes')).not.toContain('7일 허락하면');
      expect(text('week-notes')).not.toContain('다른 브랜치에도 통한다');
      expect(text('grant-place')).toContain('packages/api');
    });
    it('tool card with this-run too: each deadline is named', () => {
      render(<AskCard message={tool({ mandate: MANDATE }, ['approve_turn', 'approve_mandate', 'deny'])} />);
      expect(text('mandate-line-limits')).toContain('이 명령만 7일 허락: 허락한 때부터 7일');
      expect(text('mandate-line-limits')).toContain('이번 실행만 허락: ');
    });
    it('command card shows the place too, and drops it when 7 days is not offered', () => {
      const { unmount } = render(<AskCard message={command({ place: PLACE })} />);
      expect(text('grant-place')).toContain('packages/api');
      unmount();
      render(<AskCard message={command({ place: PLACE }, false)} />);
      expect(screen.queryByTestId('grant-place')).toBeNull();
    });
    it('top folder in words; no repository means an absolute path and the other warning', () => {
      const { unmount } = render(<AskCard message={tool({ place: { repo: 'acme/web', path: '.' } })} />);
      expect(text('grant-place-path')).toBe('저장소의 맨 위 폴더');
      unmount();
      render(<AskCard message={tool({ place: { repo: '', path: '/srv/work/tools' } })} />);
      expect(text('grant-place-repo')).toBe('? 알 수 없음');
      expect(text('grant-place-path')).toBe('/srv/work/tools');
      expect(text('week-notes')).toContain('받아 둔 코드에도 통한다');
      expect(text('week-notes')).not.toContain('다른 브랜치');
    });
    it('a path is plain text: no formatting, no links, nothing cut', () => {
      const path = 'docs/**bold**/[open](x)/`run`/<b>api</b>/' + 'long-name/'.repeat(30) + 'end';
      render(<AskCard message={tool({ place: { repo: 'acme/web', path } })} />);
      const el = screen.getByTestId('grant-place-path');
      expect(el.textContent).toBe(path);
      expect(el.querySelector('a, b, strong, code')).toBeNull();
    });
    it.each([['place_unknown', '어느 폴더에서 실행하는지 확인하지 못했다'], ['moves_folder', '다른 폴더의 파일을 쓸 수 있는 명령이다']])('no 7-day option: %s', (code, why) => {
      const { unmount } = render(<AskCard message={command({ approval: { week: false, noWeek: code, runsFileCode: true, byPrincipal: true } }, false)} />);
      expect(text('week-notes')).toBe(`·7일 허락 없음 — ${why}`);
      unmount();
      render(<AskCard message={tool({ place: undefined, noWeek: code, mandate: MANDATE }, ['approve_turn', 'deny'])} />);
      expect(text('week-notes')).toBe(`·7일 허락 없음 — ${why}`);
    });
    it('approved for 7 days: until when, and still where', () => {
      const until = new Date(Date.now() + 6 * 86_400_000).toISOString();
      render(<AskCard message={tool({ status: 'granted', grantExpiresAt: until }, undefined, { answeredWith: 'approve_new_mandate', answeredBy: ME })} />);
      expect(document.body.textContent).toContain('까지 허락함 · alice');
      expect(document.body.textContent).not.toContain('위임장');
      expect(text('grant-place')).toContain('packages/api');
      expect(screen.queryByTestId('mandate-line-limits')).toBeNull();
      expect(text('mandate-line-where')).toBe('이 채널에서');
    });
    it('without a place the tool card still says the whole channel', () => {
      render(<AskCard message={tool({ place: undefined })} />);
      expect(text('mandate-line-where')).toBe('이 채널 전체');
    });
    it('allowed for this run only: the 7-day lines go', () => {
      render(<AskCard message={tool({ mandate: MANDATE, status: 'granted' }, ['approve_turn', 'approve_mandate', 'deny'], { answeredWith: 'approve_turn', answeredBy: ME })} />);
      expect(screen.queryByTestId('grant-place')).toBeNull();
    });
    it('someone who cannot give 7 days sees the reason instead of the place', async () => {
      useActiveStore.getState().set({ me: acc('other', 'carol'), serverVersion: { version: '9.9.9' } } as never);
      decideCheck.mockResolvedValue({ viewerCanDecide: true, asOwner: false, decideScope: 'list', ownerAccountId: ME, card: { upTo: 'once', options: ['approve_turn', 'deny'], why: 'stage', stage: 2 } });
      render(<AskCard message={tool({ mandate: MANDATE }, ['approve_turn', 'approve_mandate', 'deny'])} />);
      await screen.findByTestId('card-no-week');
      expect(screen.queryByTestId('grant-place')).toBeNull();
      expect(screen.queryByTestId('ask-option-approve_mandate')).toBeNull();
    });
    it('a mirror with the place shows it', () => {
      render(<AskCard message={card({ options: ['approve_new_mandate', 'deny'], mirror: { rootId: ROOT, neutral: false, kind: 'tool', ownerAccountId: ME, place: PLACE, line: { cap: 'tool', scope: 'Bash(make test)', limits: { approve_new_mandate: { untilMs: DAY7 } } } } })} />);
      expect(text('grant-place')).toContain('acme/web');
      expect(text('ask-option-approve_new_mandate')).toBe('이 명령만 7일 허락');
      expect(text('mandate-line-where')).toBe('원 채널에서');
    });
  });
  describe('command card with this-run and 7-day buttons', () => {
    const LIMITS = { approve_once: { untilMs: 3_600_000, uses: 1 }, approve_turn: { turn: true }, approve_exact_7d: { untilMs: 7 * 86_400_000 } };
    const command = (approval: Record<string, unknown>, asker: string | null, pr: Record<string, unknown> = {}, ask: Record<string, unknown> = {}) => card({
      options: approval.week ? ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny'] : ['approve_once', 'approve_turn', 'deny'], ask,
      pr: { kind: 'command', mandate: undefined, target: 'npm run build', askerAccountId: asker, approval, line: { cap: 'command', scope: 'npm run build', limits: LIMITS }, ...pr },
    });
    const RUNS = { week: true, noWeek: null, runsFileCode: true, byPrincipal: true };

    it('narrowest first, once is primary, no limit chips, and the 7-day warning in full', () => {
      render(<AskCard message={command(RUNS, ME)} />);
      const ids = screen.getAllByTestId(/^ask-option-/).map((b) => b.dataset.testid);
      expect(ids).toEqual(['ask-option-approve_once', 'ask-option-approve_turn', 'ask-option-approve_exact_7d', 'ask-option-deny']);
      expect(screen.queryByTestId('mandate-line-limits')).toBeNull();
      expect(document.body.textContent).toContain('허락 요청');
      expect(document.body.textContent).not.toContain('위임장');
      expect(screen.getByTestId('week-notes').textContent).toBe('⚠7일 허락하면 — 이 명령은 파일에 적힌 코드를 실행해. 7일 안에 에이전트가 그 파일을 바꾸면 카드 없이 다른 일이 실행될 수 있어. 머지·push·배포도 포함돼.');
      expect(screen.getByTestId('asker-tag').textContent).toBe('나');
      fireEvent.click(screen.getByTestId('ask-option-approve_exact_7d'));
      expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_exact_7d', 'c1');
    });
    it('someone else asked: says who, and that 7 days covers only their tasks', () => {
      render(<AskCard message={command({ ...RUNS, runsFileCode: false }, 'other')} />);
      expect(screen.getByTestId('asker-row').textContent).toContain('@carol 다른 사람');
      expect(screen.getByTestId('week-notes').textContent).toContain('시킨 일에만 통한다');
    });
    it('no 7-day button: says why', () => {
      render(<AskCard message={command({ week: false, noWeek: 'unread', runsFileCode: false, byPrincipal: true }, null)} />);
      expect(screen.queryByTestId('ask-option-approve_exact_7d')).toBeNull();
      expect(screen.getByTestId('asker-tag').textContent).toBe('모름');
      expect(screen.getByTestId('week-notes').textContent).toContain('명령을 다 읽지 못했다');
      expect(screen.getByTestId('week-notes').textContent).toContain('7일 허락 없음');
    });
    it('files the approval is not tied to: says so instead of claiming it is', () => {
      const files = { week: false, noWeek: 'reads_files', runsFileCode: false, byPrincipal: true };
      const { unmount } = render(<AskCard message={command({ ...files, filesUnchecked: true }, ME)} />);
      expect(screen.getByTestId('week-notes').textContent).toContain('파일 내용은 확인하지 않았다');
      expect(screen.getByTestId('week-notes').textContent).not.toContain('지금 내용에 묶인다');
      unmount();
      render(<AskCard message={command(files, ME)} />);
      expect(screen.getByTestId('week-notes').textContent).toContain('지금 내용에 묶인다');
      expect(screen.getByTestId('week-notes').textContent).not.toContain('확인하지 않았다');
    });
    it('only some files are tied: one line about the rest, and no line that promises to ask again', () => {
      const approval = { week: false, noWeek: 'reads_files', runsFileCode: false, byPrincipal: true, filesUnchecked: true };
      const { unmount } = render(<AskCard message={command(approval, ME, { warnings: ['mutates_remote', 'reads_file'] })} />);
      const notes = screen.getByTestId('week-notes').textContent;
      expect(notes).toContain('일부 파일은 내용을 확인하지 않았다 — 그 파일은 승인한 뒤에 바뀌어도 이 승인으로 실행된다');
      expect(notes).toContain('읽는 파일에 따라 하는 일이 달라지는 명령이다');
      expect(screen.getByTestId('mandate-line-warnings').querySelectorAll('li')).toHaveLength(1);
      expect(document.body.textContent).not.toContain('파일이 바뀌면 다시 묻는다');
      unmount();
      render(<AskCard message={command({ ...approval, filesUnchecked: false }, ME, { warnings: ['reads_file'] })} />);
      expect(document.body.textContent).toContain('파일이 바뀌면 다시 묻는다');
    });
    it('a chart the approval is not tied to: the line names charts too', () => {
      const approval = { week: false, noWeek: 'reads_files', runsFileCode: false, byPrincipal: true, filesUnchecked: true, chartUnchecked: true };
      const { unmount } = render(<AskCard message={command(approval, ME)} />);
      expect(screen.getByTestId('week-notes').textContent).toContain('파일이나 차트의 내용은 확인하지 않았다 — 승인한 뒤에 파일이나 차트가 바뀌어도 이 승인으로 실행된다');
      unmount();
      render(<AskCard message={command(approval, ME, { warnings: ['reads_file'] })} />);
      expect(screen.getByTestId('week-notes').textContent).toContain('일부 파일이나 차트는 내용을 확인하지 않았다 — 그 파일이나 차트는 승인한 뒤에 바뀌어도 이 승인으로 실행된다');
    });
    it('approved for 7 days: the head says until when', () => {
      const until = new Date(Date.now() + 6 * 86_400_000);
      render(<AskCard message={command(RUNS, ME, { status: 'granted', grantExpiresAt: until.toISOString() }, { answeredWith: 'approve_exact_7d', answeredBy: ME })} />);
      const date = `${String(until.getMonth() + 1).padStart(2, '0')}/${String(until.getDate()).padStart(2, '0')}`;
      expect(document.body.textContent).toContain(date);
      expect(screen.queryByTestId('ask-option-approve_once')).toBeNull();
      expect(screen.getByTestId('week-notes').textContent).toContain('7일 허락하면');
    });
    it('the 7 days are over: no warning about what allowing would do, the scope stays', () => {
      const over = { status: 'granted', grantExpiresAt: '2020-11-09T12:00:00.000Z' };
      const ask = { answeredWith: 'approve_exact_7d', answeredBy: ME };
      const { unmount } = render(<AskCard message={command(RUNS, ME, over, ask)} />);
      expect(document.body.textContent).toContain('7일 허락 끝남');
      expect(screen.queryByTestId('week-notes')).toBeNull();
      unmount();
      render(<AskCard message={command(RUNS, 'other', over, ask)} />);
      expect(screen.getByTestId('week-notes').textContent).not.toContain('7일 허락하면');
      expect(screen.getByTestId('week-notes').textContent).toContain('시킨 일에만 통한다');
    });
    it.each([['approve_once', 'approved_once'], ['approve_turn', 'granted'], ['deny', 'denied']])('ended by %s: the 7-day lines go, the unread warning stays', (answeredWith, status) => {
      const ask = { answeredWith, answeredBy: ME };
      const { unmount } = render(<AskCard message={command(RUNS, ME, { status }, ask)} />);
      expect(screen.queryByTestId('week-notes')).toBeNull();
      unmount();
      render(<AskCard message={command({ week: false, noWeek: 'unread', runsFileCode: false, byPrincipal: true }, ME, { status }, ask)} />);
      expect(screen.getByTestId('week-notes').textContent).toContain('명령을 다 읽지 못했다');
      expect(screen.getByTestId('week-notes').textContent).not.toContain('7일 허락 없음');
    });
    describe('mirror', () => {
      const mirror = { rootId: ROOT, neutral: false, kind: 'command', ownerAccountId: ME, askerAccountId: 'other', approval: RUNS, line: { cap: 'command', scope: 'npm run build', limits: LIMITS } };
      const options = ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny'];
      it('a decider sees who asked, the warning and the same buttons', () => {
        render(<AskCard message={card({ mirror, options })} />);
        expect(screen.getByTestId('asker-row').textContent).toContain('다른 사람');
        expect(screen.getByTestId('week-notes').textContent).toContain('7일 허락하면');
        expect(screen.getAllByTestId(/^ask-option-/).map((b) => b.dataset.testid)).toEqual(options.map((o) => `ask-option-${o}`));
      });
      it('a neutral mirror filled in from the original keeps who asked and the approval notes', async () => {
        const approval = { week: false, noWeek: 'reads_files', runsFileCode: false, byPrincipal: true, filesUnchecked: true };
        rootRead.mockResolvedValue({ ...command(approval, 'other', { channelId: 'c-origin', warnings: ['reads_file'] }), id: ROOT, channelId: 'c-origin' });
        render(<AskCard message={card({ mirror: { rootId: ROOT, neutral: true }, options: ['approve_once', 'approve_turn', 'deny'] })} />);
        await screen.findByTestId('mandate-line');
        expect(screen.getByTestId('asker-row').textContent).toContain('다른 사람');
        expect(screen.getByTestId('week-notes').textContent).toContain('일부 파일은 내용을 확인하지 않았다');
        expect(document.body.textContent).not.toContain('파일이 바뀌면 다시 묻는다');
      });
      it.each([['2999-11-09T12:00:00.000Z', true], ['2020-11-09T12:00:00.000Z', false]])('a mirror reads the deadline from the original: %s', async (grantExpiresAt, warned) => {
        rootRead.mockResolvedValue({ ...command(RUNS, 'other', { channelId: 'c-origin', status: 'granted', grantExpiresAt }), id: ROOT, channelId: 'c-origin' });
        render(<AskCard message={card({ mirror, options, ask: { answeredWith: 'approve_exact_7d', answeredBy: ME } })} />);
        await screen.findByText(warned ? /까지 허락함/ : /7일 허락 끝남/);
        expect(screen.getByTestId('week-notes').textContent!.includes('7일 허락하면')).toBe(warned);
      });
      it('someone who cannot decide does not see who asked', () => {
        useActiveStore.getState().set({ me: acc('other', 'carol') });
        render(<AskCard message={card({ mirror, options })} />);
        expect(screen.queryByTestId('asker-row')).toBeNull();
        expect(screen.queryByTestId('ask-option-approve_exact_7d')).toBeNull();
      });
    });
    it('a card without the new fields is drawn as before', () => {
      render(<AskCard message={card({ options: ['approve_once', 'deny'], pr: { kind: 'command', line: { cap: 'command', scope: 'x', limits: { approve_once: { uses: 1 } } } } })} />);
      expect(screen.queryByTestId('asker-row')).toBeNull();
      expect(screen.queryByTestId('week-notes')).toBeNull();
      expect(screen.getByTestId('mandate-line-limits')).toBeTruthy();
    });
  });
  it('original merge-refusal card: one card — PR/head inside, [이번 한 번] secondary once, account row inside the card', () => {
    setController({ answerAsk, closeAsk: vi.fn(), approvePermissionOnce: vi.fn(), getMergeAccounts: vi.fn(async () => ({ operatorId: null, report: null })) } as unknown as Controller);
    render(<AskCard message={card({ pr: { kind: 'merge', line: LINE, once: { number: 404, headSha: '7b7dd25abc', reason: 'not_granted' } } })} />);
    expect(screen.getByTestId('ask-option-approve_mandate')).toBeTruthy();
    expect(screen.getAllByTestId('ask-option-approve_once')).toHaveLength(1);
    const body = screen.getByTestId('mandate-body');
    expect(body.contains(screen.getByTestId('merge-once-card'))).toBe(true);
    expect(body.contains(screen.getByTestId('merge-once-head'))).toBe(true);
    expect(body.contains(screen.getByTestId('merge-once-account-row'))).toBe(true);
    expect(screen.getByTestId('merge-once-account-row').textContent).toContain('실행 기기가 고름');
    expect(screen.queryByTestId('merge-once-open')).toBeNull();
    const change = screen.getByTestId('merge-once-change-account');
    expect(change.className).toContain('text-fg-subtle');
    expect(change.className).toContain('decoration-dotted');
  });
  it('CI-override card shows the once button exactly once, labelled 「CI 실패 무시하고 이번 한 번」', async () => {
    const approvePermissionOnce = vi.fn(async () => ({ status: 'approved_once', approvalExpiresAt: '2099-10-11T05:14:00Z', cardMessageId: 'm1' }));
    setController({ answerAsk, closeAsk: vi.fn(), approvePermissionOnce, getMergeAccounts: vi.fn() } as unknown as Controller);
    const ciLine = { cap: 'merge', scope: 'repo:example-org/svc', limits: { approve_once: { pr: 61, head: '3c9e0a1', uses: 1, ciOverride: true } } };
    // 서버가 싣는 그대로 — CI 거절 카드의 선택지는 [거절] 하나다(`permissionCardOptions`). 2개짜리 목으로는 10-28 사고(버튼 없음)를 못 잡았다.
    render(<AskCard message={card({ options: ['deny'], pr: { kind: 'merge', line: ciLine, once: { number: 61, headSha: '3c9e0a1ff', reason: 'ci_not_green', failedChecks: ['tflint'] } } })} />);
    expect(screen.getByTestId('ask-card')).toBeTruthy();
    const btns = screen.getAllByRole('button').filter((b) => /이번 한 번/.test(b.textContent ?? ''));
    expect(btns).toHaveLength(1);
    const onceBtn = btns[0]!;
    expect(onceBtn.textContent).toBe('CI 실패 무시하고 이번 한 번');
    expect(screen.getByTestId('merge-once-checks').textContent).toContain('tflint');
    // g-n1/g-n2: PR 줄이 서면 줄 상자에 PR·head 칩이 없고, head 는 7자다.
    const chips = screen.getAllByTestId('mandate-line-where').map((x) => x.textContent);
    expect(chips).not.toContain('PR #61');
    expect(chips.join(' ')).not.toContain('head');
    expect(screen.getByTestId('mandate-line').textContent).toContain('CI 무시');
    expect(screen.getByTestId('merge-once-head').textContent).toBe('3c9e0a1');
    fireEvent.click(onceBtn);
    await vi.waitFor(() => expect(approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'r1', { relaxChecks: true, number: 61, headSha: '3c9e0a1ff', failedChecks: ['tflint'] }));
    expect(answerAsk).not.toHaveBeenCalled();
    await screen.findByTestId('merge-once-approved');
    expect(screen.queryByTestId('ask-option-approve_once')).toBeNull();
  });
  it('picking an account under [계정 바꾸기…] then [이번 한 번] sends that ghUser; [취소] collapses back to default', async () => {
    useActiveStore.getState().set({ serverVersion: { version: '0.4.199' } as never });
    const approvePermissionOnce = vi.fn(async () => ({ status: 'approved_once', approvalExpiresAt: '2099-10-11T05:14:00Z', cardMessageId: 'm1' }));
    const getMergeAccounts = vi.fn(async () => ({ operatorId: 'op', report: {
      logins: ['remote-a', 'remote-b'], defaultGhUser: null, byScope: { 'example-org/*': 'remote-a' },
      reach: [{ scope: 'example-org/*', login: 'remote-a', reachable: true }], reportedAt: new Date(Date.now() - 2 * 60_000).toISOString(),
    } }));
    setController({ answerAsk, closeAsk: vi.fn(), approvePermissionOnce, getMergeAccounts } as unknown as Controller);
    render(<AskCard message={card({ pr: { kind: 'merge', target: 'example-org/svc', line: LINE, once: { number: 404, headSha: '7b7dd25abc', reason: 'not_granted' } } })} />);
    await screen.findByTestId('merge-once-reported');
    expect(screen.getByTestId('merge-once-account-current').textContent).toContain('example-org/* → remote-a');
    expect(screen.getByTestId('merge-once-reported').textContent).toContain('2분 전 보고');
    fireEvent.click(screen.getByTestId('merge-once-change-account'));
    const sel = await screen.findByTestId('merge-once-remote-account') as HTMLSelectElement;
    expect(screen.getByText('머지 계정 (그 기기)')).toBeTruthy();
    fireEvent.change(sel, { target: { value: 'remote-b' } });
    expect(screen.getByTestId('merge-once-account-pinned').textContent).toContain('remote-b');
    fireEvent.click(screen.getByTestId('merge-once-cancel'));
    expect(screen.queryByTestId('merge-once-form')).toBeNull();
    expect(screen.queryByTestId('merge-once-account-pinned')).toBeNull();
    fireEvent.click(screen.getByTestId('merge-once-change-account'));
    fireEvent.change(await screen.findByTestId('merge-once-remote-account'), { target: { value: 'remote-b' } });
    fireEvent.click(screen.getByTestId('ask-option-approve_once'));
    await vi.waitFor(() => expect(approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'r1', { ghUser: 'remote-b', relaxChecks: false, number: 404, headSha: '7b7dd25abc' }));
    expect(answerAsk).not.toHaveBeenCalled();
  });
  it('merge card with both buttons: each limit is listed under its own button name, no channel scope', () => {
    render(<AskCard message={card({ mirror: { rootId: ROOT, neutral: false, kind: 'merge', line: LINE, mandate: MANDATE } })} />);
    const until = screen.getByTestId('mandate-line-limits').textContent;
    expect(until).toContain('최대 7일 허락: 위임장이 끝나면 같이 끝난다');
    expect(until).toContain('이번 한 번: 1회');
    expect(screen.getAllByTestId('mandate-line-where').map((e) => e.textContent)).toEqual(['이번 한 번: PR #404 · head 7b7dd25']);
  });
  it('tool card seen elsewhere: the standing grant says the original channel, not the thread', () => {
    const line = { cap: 'tool', scope: 'Bash(psql:*)', limits: { approve_mandate: { untilMs: 7 * 86_400_000 } } };
    render(<AskCard message={card({ mirror: { rootId: ROOT, neutral: false, kind: 'tool', line, mandate: MANDATE } })} />);
    expect(screen.getByTestId('ask-option-approve_mandate').textContent).toBe('원 채널에서 최대 7일 허락');
    expect(screen.getByTestId('mandate-line-where').textContent).toBe('원 채널 전체');
  });
  it('genuine mirror renders the same card incl. [이번 한 번]', () => {
    render(<AskCard message={card({ mirror: { rootId: ROOT, neutral: false, kind: 'merge', line: LINE, mandate: MANDATE, once: { number: 404, headSha: '7b7dd25abc', reason: 'not_granted' } } })} />);
    expect(screen.getByTestId('mandate-mirror-genuine')).toBeTruthy();
    expect(screen.getByTestId('mandate-mirror-link').getAttribute('href')).toBe(`harkroom://message/${ROOT}`);
    fireEvent.click(screen.getByTestId('ask-option-approve_once'));
    expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_once', 'c1');
    expect(screen.queryByTestId('merge-once-account')).toBeNull();
    expect(screen.queryByTestId('merge-once-account-row')).toBeNull();
    expect(screen.queryByTestId('merge-once-change-account')).toBeNull();
    expect(screen.getAllByTestId('ask-option-approve_once')).toHaveLength(1);
  });
  it('neutral mirror the viewer cannot read: one line, no link, no buttons, nothing about the original', async () => {
    render(<AskCard message={card({ mirror: { rootId: ROOT, neutral: true } })} />);
    await waitFor(() => expect(rootRead).toHaveBeenCalledWith(ROOT));
    expect(screen.getByTestId('mandate-mirror-neutral').textContent).toBe('다른 채널의 결정 카드다');
    expect(screen.queryByTestId('mandate-mirror-link')).toBeNull();
    expect(screen.queryByTestId('mandate-line')).toBeNull();
    expect(screen.queryByTestId('ask-option-deny')).toBeNull();
  });
  it('neutral mirror the viewer can read: the original target and reason appear, and pressing answers the mirror (via: mirror)', async () => {
    rootRead.mockResolvedValue({
      ...card({ pr: { channelId: 'c-origin' } }), id: ROOT, channelId: 'c-origin', body: '권한 요청 · @rcms\n명령 허용 `Bash(psql:*)`\n이유: 로그를 봐야 한다',
    });
    const m = card({ mirror: { rootId: ROOT, neutral: true } });
    render(<AskCard message={m} />);
    await screen.findByTestId('mandate-line');
    expect(screen.getByTestId('mandate-line-scope').textContent).toBe('Bash(psql:*)');
    expect(screen.getByTestId('mandate-context').textContent).toContain('이유: 로그를 봐야 한다');
    expect(screen.queryByTestId('mandate-mirror-neutral')).toBeNull();
    fireEvent.click(screen.getByTestId('ask-option-approve_mandate'));
    expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_mandate', 'c1');
  });
  it('neutral mirror of an owner approval card: says where to decide and links to the original, no buttons', async () => {
    rootRead.mockResolvedValue({ ...card({ pr: { kind: 'secret', line: undefined, mandate: undefined, target: '' } }), id: ROOT, channelId: 'c-origin' });
    render(<AskCard message={card({ mirror: { rootId: ROOT, neutral: true } })} />);
    const link = await screen.findByTestId('mandate-mirror-link');
    expect(link.getAttribute('href')).toBe(`harkroom://message/${ROOT}`);
    expect(screen.getByTestId('mandate-mirror-neutral').textContent).toBe('권한 요청 · rcms원래 카드가 있는 채널에서 내용을 확인하고 정해 주세요.원래 카드 열기');
    expect(screen.queryByTestId('ask-option-deny')).toBeNull();
    cleanup();
    render(<AskCard message={card({ mirror: { rootId: ROOT, neutral: true }, ask: { answeredWith: 'deny', answeredBy: ME } })} />);
    await screen.findByTestId('mandate-mirror-link');
    expect(screen.getByTestId('mandate-mirror-neutral').textContent).not.toContain('정해 주세요');
  });
  it('answered mirror whose original ended as a 7-day grant says the date, not 「added to the mandate」', async () => {
    rootRead.mockResolvedValue({ ...card({ pr: { status: 'granted', grantExpiresAt: '2099-11-09T00:00:00.000Z' } }), id: ROOT });
    const m = card({ mirror: { rootId: ROOT, neutral: false, kind: 'tool', ownerAccountId: ME, line: { cap: 'tool', scope: 'x', limits: {} } }, ask: { answeredWith: 'approve_mandate', answeredBy: ME } });
    render(<AskCard message={m} />);
    await waitFor(() => expect(screen.getByTestId('ask-card').textContent).toMatch(/\d\d\/\d\d까지 허락함 · alice/));
  });
  it('genuine mirror: a non-owner who may decide gets the buttons, asked on the request channel not the mirror channel', async () => {
    useActiveStore.getState().set({ serverVersion: { version: '9.9.9' } } as never);
    rootRead.mockResolvedValue({ ...card({ pr: { channelId: 'c-origin', ownerAccountId: 'other' } }), id: ROOT, channelId: 'c-origin' });
    decideCheck.mockResolvedValue({ viewerCanDecide: true, asOwner: false, decideScope: 'community', ownerAccountId: 'other' });
    const m = card({ mirror: { rootId: ROOT, neutral: false, kind: 'tool', ownerAccountId: 'other', line: { cap: 'tool', scope: 'x', limits: {} } } });
    render(<AskCard message={m} />);
    fireEvent.click(await screen.findByTestId('ask-option-approve_mandate'));
    expect(decideCheck).toHaveBeenCalledWith('agent-1', 'c-origin', 'r1');
    expect(screen.getByTestId('ask-option-approve_mandate').textContent).toBe('원 스레드 위임장 동안 허락');
    expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_mandate', 'c1');
    expect(screen.queryByTestId('mandate-chip')).toBeNull();
  });
  // r5: 답한 줄 카드는 머리가 결과를 말하고, 같은 말만 하는 상태 줄은 빠진다.
  it.each([
    ['이 위임장에 더함 · alice', { pr: { status: 'granted' }, ask: { answeredWith: 'approve_mandate', answeredBy: ME } }],
    ['위임장을 만들고 더함 · alice', { options: ['approve_new_mandate', 'deny'], pr: { status: 'granted', mandate: undefined }, ask: { answeredWith: 'approve_new_mandate', answeredBy: ME } }],
    ['이번 한 번 허락함 · alice', { options: ['approve_once', 'deny'], pr: { status: 'approved_once', kind: 'command', line: { cap: 'command', scope: 'x', limits: { approve_once: { uses: 1 } } } }, ask: { answeredWith: 'approve_once', answeredBy: ME } }],
    ['거절함 · alice', { pr: { status: 'denied' }, ask: { answeredWith: 'deny', answeredBy: ME } }],
    // S2: 위임장을 못 세워 7일로 다시 한 카드 — 답은 「위임장 만들고 더하기」로 적혔지만 줄(lineId)이 없고 7일 기한만 있다.
    // #1713 nit 1: 기한을 쓴다 — 살아 있으면 「{date}까지 허락함」, 지났으면 「7일 허락 끝남」.
    ['까지 허락함 · alice', { options: ['approve_new_mandate', 'deny'], pr: { status: 'granted', mandate: undefined, grantExpiresAt: '2999-11-09T00:00:00.000Z' }, ask: { answeredWith: 'approve_new_mandate', answeredBy: ME } }],
    ['7일 허락 끝남 · alice', { options: ['approve_new_mandate', 'deny'], pr: { status: 'granted', mandate: undefined, grantExpiresAt: '2020-11-09T00:00:00.000Z' }, ask: { answeredWith: 'approve_new_mandate', answeredBy: ME } }],
    // t1: 「이번 실행만 허락」 결과 머리.
    ['이번 실행만 허락함 · alice', { options: ['approve_mandate', 'approve_turn', 'deny'], pr: { status: 'granted', lineId: 'l-t1' }, ask: { answeredWith: 'approve_turn', answeredBy: ME } }],
    ['위임장을 만들고 더함 · alice', { options: ['approve_new_mandate', 'deny'], pr: { status: 'granted', mandate: undefined, grantExpiresAt: '2026-11-09T00:00:00.000Z', lineId: 'line-1' }, ask: { answeredWith: 'approve_new_mandate', answeredBy: ME } }],
  ])('answered line card head says the result: %s', (head, opts) => {
    render(<AskCard message={card(opts as Parameters<typeof card>[0])} />);
    expect(screen.getByTestId('ask-card').textContent).toContain(head);
    expect(screen.getByTestId('ask-card').textContent).not.toContain('정해졌다');
    expect(screen.getByTestId('ask-card').textContent).not.toContain('골랐다');
    expect(screen.queryByTestId('mandate-ended')).toBeNull();
    expect(screen.getByTestId('mandate-line')).toBeTruthy();
  });
  it('t1: [이번 실행만 허락] only when the server offers it, as the first and primary button with its tooltip; answered turn card has no [줄 빼기]', () => {
    const line = { cap: 'tool', scope: 'x', limits: { approve_mandate: { untilMs: 7 * 86_400_000 }, approve_turn: { turn: true } } };
    render(<AskCard message={card({ options: ['approve_mandate', 'approve_turn', 'deny'], pr: { line } })} />);
    const btn = screen.getByTestId('ask-option-approve_turn');
    expect(btn.textContent).toBe('이번 실행만 허락');
    expect(btn.getAttribute('title')).toBe('이 실행이 끝나면 다시 묻는다(최대 1시간)');
    // 좁은 허락이 주 버튼이고 오래 가는 허락은 그 뒤의 보통 버튼이다(스레드 시안 6판).
    const standing = screen.getByTestId('ask-option-approve_mandate');
    expect(btn.className).toContain('bg-accent');
    expect(standing.className).not.toContain('bg-accent');
    expect(btn.compareDocumentPosition(standing) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // 버튼이 둘이면 어느 버튼의 기한인지 이름을 붙여 줄마다 적는다.
    const until = screen.getByTestId('mandate-line-limits').textContent;
    expect(until).toContain('이번 실행만 허락: 이번 실행이 끝날 때까지, 최대 1시간');
    expect(until).toContain('최대 7일 허락: 위임장이 먼저 끝나도 남는다');
    // 채널 전체에 걸리는 것은 오래 가는 허락뿐이다.
    expect(screen.getAllByTestId('mandate-line-where').map((e) => e.textContent)).toEqual(['최대 7일 허락: 이 채널 전체']);
    cleanup();
    render(<AskCard message={card({ options: ['approve_mandate', 'deny'], pr: { line } })} />);
    expect(screen.queryByTestId('ask-option-approve_turn')).toBeNull();
    cleanup();
    render(<AskCard message={card({ options: ['approve_mandate', 'approve_turn', 'deny'], pr: { line, status: 'granted', lineId: 'l-t1' }, ask: { answeredWith: 'approve_turn', answeredBy: ME } })} />);
    expect(screen.getByTestId('mandate-line').textContent).toContain('이번 실행이 끝날 때까지, 최대 1시간');
    expect(screen.queryByTestId('mandate-line-revoke')).toBeNull();
  });
  it('result head in English, chat marker kept after it', () => {
    usePrefsStore.getState().setLocale('en');
    render(<AskCard message={card({ pr: { status: 'denied', decidedVia: { kind: 'chat', messageId: CHAT } }, ask: { answeredWith: 'deny', answeredBy: ME } })} />);
    expect(screen.getByTestId('ask-card').textContent).toContain('alice denied');
    expect(screen.getByTestId('ask-answered-via-chat')).toBeTruthy();
  });
  it('unknown owner: read-only line waits for "the owner", not a someone placeholder', () => {
    useActiveStore.getState().set({ me: acc('other', 'carol') });
    render(<AskCard message={card({ pr: { ownerAccountId: 'ghost' } })} />);
    expect(screen.getByTestId('mandate-owner-only').textContent).toBe('이 에이전트를 부를 수 있는 사람이 정한다');
  });
  it.each([
    ['denied', { pr: { status: 'denied' } }],
    ['added', { pr: { status: 'granted' } }],
    ['expired', { pr: { status: 'expired' }, ask: { closedAt: '2026-10-22T00:00:00Z', closedReason: 'expired' } }],
    ['superseded', { pr: { status: 'superseded' }, ask: { closedAt: '2026-10-22T00:00:00Z', closedReason: 'superseded', supersededBy: M2 } }],
  ])('ended state %s', (state, opts) => {
    render(<AskCard message={card(opts as Parameters<typeof card>[0])} />);
    expect(screen.getByTestId('mandate-ended').dataset.state).toBe(state);
    expect(screen.getByTestId('mandate-line')).toBeTruthy();
    expect(screen.queryByTestId('ask-option-deny')).toBeNull();
    if (state === 'superseded') expect(screen.getByTestId('mandate-new-card').getAttribute('href')).toBe(`harkroom://message/${M2}`);
  });
  it('used-once card and seeing mirror show the operator-picked gh account', () => {
    const line = { cap: 'command', scope: 'x', limits: { approve_once: { uses: 1 } } };
    render(<AskCard message={card({ options: ['approve_once', 'deny'], pr: { status: 'approved_once', kind: 'command', line, ghUserUsed: 'picked-account' }, ask: { answeredWith: 'approve_once', answeredBy: ME } })} />);
    expect(screen.getByTestId('mandate-ended').textContent).toContain('gh picked-account');
    cleanup();
    render(<AskCard message={card({ options: ['approve_once', 'deny'], mirror: { rootId: 'root-1', neutral: false, kind: 'command', line, mandate: MANDATE, ghUserUsed: 'picked-account' }, ask: { answeredWith: 'approve_once', answeredBy: ME } })} />);
    expect(screen.getByTestId('mandate-ended').dataset.state).toBe('once');
    expect(screen.getByTestId('mandate-ended').textContent).toContain('gh picked-account');
  });
  it('viewer not owner: read-only, no chip', () => {
    useActiveStore.getState().set({ me: acc('other', 'carol') });
    render(<AskCard message={card()} />);
    expect(screen.getByTestId('mandate-owner-only').textContent).toContain('alice');
    expect(screen.queryByTestId('mandate-chip')).toBeNull();
    expect(screen.queryByTestId('ask-option-approve_mandate')).toBeNull();
  });
  it('chat-answered marker links to the message', () => {
    render(<AskCard message={card({ pr: { status: 'granted', decidedVia: { kind: 'chat', messageId: CHAT } }, ask: { answeredWith: 'approve_mandate', answeredBy: ME } })} />);
    const m = screen.getByTestId('ask-answered-via-chat');
    expect(m.textContent).toContain('글로 답함');
    expect(m.querySelector('a')!.getAttribute('href')).toBe(`harkroom://message/${CHAT}`);
  });
  it('owner unknown: read-only, no buttons, no chip', () => {
    render(<AskCard message={card({ pr: { ownerAccountId: undefined, mandate: undefined } })} />);
    expect(screen.getByTestId('mandate-owner-only')).toBeTruthy();
    expect(screen.queryByTestId('mandate-chip')).toBeNull();
    expect(screen.queryByTestId('ask-option-approve_mandate')).toBeNull();
    expect(screen.queryByTestId('ask-option-deny')).toBeNull();
  });
  it('viewer unknown (me not loaded): read-only', () => {
    useActiveStore.getState().set({ me: null });
    render(<AskCard message={card()} />);
    expect(screen.getByTestId('mandate-owner-only').textContent).toContain('alice');
    expect(screen.queryByTestId('ask-option-approve_mandate')).toBeNull();
  });
  it('non-uuid meta ids render no link', () => {
    const bad = 'x" onclick="y';
    render(<AskCard message={card({ mirror: { rootId: bad, neutral: true } })} />);
    expect(screen.getByTestId('mandate-mirror-neutral')).toBeTruthy();
    expect(screen.queryByTestId('mandate-mirror-link')).toBeNull();
    cleanup();
    render(<AskCard message={card({ pr: { status: 'superseded' }, ask: { closedAt: '2026-10-22T00:00:00Z', closedReason: 'superseded', supersededBy: 'm2/../x' } })} />);
    expect(screen.queryByTestId('mandate-new-card')).toBeNull();
    expect(screen.getByTestId('mandate-ended').textContent).toContain('다시');
    cleanup();
    render(<AskCard message={card({ pr: { status: 'granted', decidedVia: { kind: 'chat', messageId: 'chat-1' } }, ask: { answeredWith: 'approve_mandate', answeredBy: ME } })} />);
    const m = screen.getByTestId('ask-answered-via-chat');
    expect(m.textContent).toContain('글로 답함');
    expect(m.querySelector('a')).toBeNull();
  });

  describe('g1 줄 빼기', () => {
    const added = (pr: Record<string, unknown> = {}) => card({ pr: { status: 'granted', lineId: 'ln1', ...pr }, ask: { answeredWith: 'approve_mandate', answeredBy: ME } });

    it('owner sees [줄 빼기] only when the card carries lineId; confirm calls the route and shows 「줄을 뺐다」', async () => {
      const revokeMandateLine = vi.fn(async () => ({ ok: true as const, lineId: 'ln1', revokedAt: '2026-10-24T01:05:00Z' }));
      setController({ answerAsk, closeAsk: vi.fn(), api: { revokeMandateLine } } as unknown as Controller);
      render(<AskCard message={card({ pr: { status: 'granted' }, ask: { answeredWith: 'approve_mandate', answeredBy: ME } })} />);
      expect(screen.queryByTestId('mandate-line-revoke')).toBeNull();
      cleanup();
      render(<AskCard message={added()} />);
      fireEvent.click(screen.getByTestId('mandate-line-revoke'));
      expect(revokeMandateLine).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole('button', { name: '줄 빼기' }));
      await waitFor(() => expect(screen.getByTestId('mandate-ended').getAttribute('data-state')).toBe('revoked'));
      expect(revokeMandateLine).toHaveBeenCalledWith('md1', 'ln1');
      expect(screen.getByTestId('mandate-ended').textContent).toContain('줄을 뺐다 · ');
      expect(screen.queryByTestId('mandate-line-revoke')).toBeNull();
    });

    it('7-day grant still live: dialog says the grant stays until its date, links to grant settings, state notes the grant', async () => {
      const revokeMandateLine = vi.fn(async () => ({ ok: true as const, lineId: 'ln1', revokedAt: '2026-10-24T01:05:00Z' }));
      setController({ answerAsk, closeAsk: vi.fn(), api: { revokeMandateLine } } as unknown as Controller);
      const future = new Date(Date.now() + 3 * 86_400_000).toISOString();
      const onOpenSettings = vi.fn();
      render(<AskCard message={added({ grantExpiresAt: future })} onOpenSettings={onOpenSettings} />);
      fireEvent.click(screen.getByTestId('mandate-line-revoke'));
      const detail = screen.getByTestId('mandate-revoke-grant-live').textContent ?? '';
      expect(detail).toContain('같은 결정으로 준 7일 허락이 ');
      expect(detail).toContain('까지 남아 그때까지는 에이전트가 이 일을 계속 할 수 있다');
      expect(detail).not.toContain('다시 묻는다');
      fireEvent.click(screen.getByTestId('mandate-revoke-open-grants'));
      expect(onOpenSettings).toHaveBeenCalledWith('agents', 'agent-1#permissions');
      expect(screen.queryByTestId('mandate-revoke-grant-live')).toBeNull();
      fireEvent.click(screen.getByTestId('mandate-line-revoke'));
      fireEvent.click(screen.getByRole('button', { name: '줄 빼기' }));
      await waitFor(() => expect(screen.getByTestId('mandate-ended').getAttribute('data-state')).toBe('revoked'));
      expect(screen.getByTestId('mandate-ended').textContent).toContain('줄을 뺐다 · 7일 허락은 남음');
    });

    it('merge line added to a mandate: the date is the line\'s own, so nothing claims a grant stays. An old plain approve still leaves one', () => {
      const future = new Date(Date.now() + 3 * 86_400_000).toISOString();
      for (const answeredWith of ['approve_mandate', 'approve_new_mandate']) {
        render(<AskCard message={card({ pr: { status: 'granted', lineId: 'ln1', kind: 'merge', grantExpiresAt: future }, ask: { answeredWith, answeredBy: ME } })} />);
        fireEvent.click(screen.getByTestId('mandate-line-revoke'));
        expect(screen.queryByTestId('mandate-revoke-grant-live')).toBeNull();
        expect(screen.getByRole('dialog').textContent).toContain('에이전트가 다시 묻는다');
        cleanup();
      }
      render(<AskCard message={card({ pr: { status: 'granted', lineId: 'ln1', kind: 'merge', grantExpiresAt: future }, ask: { answeredWith: 'approve', answeredBy: ME } })} />);
      fireEvent.click(screen.getByTestId('mandate-line-revoke'));
      expect(screen.getByTestId('mandate-revoke-grant-live')).toBeTruthy();
    });

    it('expired grant or command card: dialog keeps the ask-again sentence, state is plain 「줄을 뺐다」', () => {
      const past = new Date(Date.now() - 60_000).toISOString();
      render(<AskCard message={added({ grantExpiresAt: past })} onOpenSettings={vi.fn()} />);
      fireEvent.click(screen.getByTestId('mandate-line-revoke'));
      expect(screen.queryByTestId('mandate-revoke-grant-live')).toBeNull();
      expect(screen.getByRole('dialog').textContent).toContain('에이전트가 다시 묻는다');
      expect(screen.queryByTestId('mandate-revoke-open-grants')).toBeNull();
      cleanup();
      render(<AskCard message={added({ kind: 'command', grantExpiresAt: new Date(Date.now() + 3_600_000).toISOString() })} />);
      fireEvent.click(screen.getByTestId('mandate-line-revoke'));
      expect(screen.queryByTestId('mandate-revoke-grant-live')).toBeNull();
      cleanup();
      render(<AskCard message={added({ lineRevokedAt: '2026-10-24T01:05:00Z', grantExpiresAt: past })} />);
      expect(screen.getByTestId('mandate-ended').textContent).not.toContain('7일 허락은 남음');
      expect(screen.getByTestId('mandate-ended').textContent).toContain('줄을 뺐다 · ');
    });

    it('card already marked lineRevokedAt shows the removed state; non-owner never sees the button', () => {
      render(<AskCard message={added({ lineRevokedAt: '2026-10-24T01:05:00Z' })} />);
      expect(screen.getByTestId('mandate-ended').getAttribute('data-state')).toBe('revoked');
      cleanup();
      useActiveStore.getState().set({ me: acc('other', 'carol') });
      render(<AskCard message={added()} />);
      expect(screen.queryByTestId('mandate-line-revoke')).toBeNull();
    });
  });

  it('r3: line card head comes from i18n, not the server ask.prompt (ko/en, with and without mandate)', () => {
    const { unmount } = render(<AskCard message={card({ ask: { prompt: '권한을 줄까?' } })} />);
    expect(screen.getByTestId('ask-card').textContent).toContain('허락 요청 · alice 차례');
    expect(screen.getByTestId('ask-card').textContent).not.toContain('권한을 줄까?');
    expect(screen.getByTestId('ask-card').textContent).not.toContain('질문');
    unmount();
    usePrefsStore.getState().setLocale('en');
    const a = render(<AskCard message={card({ ask: { prompt: '권한을 줄까?' } })} />);
    expect(screen.getByTestId('ask-card').textContent).toContain("Permission request · alice's turn");
    expect(screen.getByTestId('ask-card').textContent).not.toContain('Question');
    expect(screen.getByTestId('ask-card').textContent).not.toContain('권한을 줄까?');
    a.unmount();
    render(<AskCard message={card({ options: ['approve_new_mandate', 'deny'], ask: { prompt: '권한을 줄까?' }, pr: { mandate: undefined, line: { cap: 'tool', scope: 'x', limits: { approve_new_mandate: { untilMs: 1 } } } } })} />);
    expect(screen.getByTestId('ask-card').textContent).toContain("Permission request · alice's turn");
  });
  it("r5(designer s1): owner handle unknown → head without the 「· owner 차례」 tail (ko/en, mandate and new)", () => {
    const { unmount } = render(<AskCard message={card({ pr: { ownerAccountId: 'ghost', mandate: { ...MANDATE, ownerId: 'ghost' } } })} />);
    const head = () => screen.getByTestId('ask-card').textContent ?? '';
    expect(head()).toContain('허락 요청');
    expect(head()).not.toContain('차례');
    expect(head()).not.toContain('누군가');
    unmount();
    const b = render(<AskCard message={card({ options: ['approve_new_mandate', 'deny'], pr: { mandate: undefined } })} />);
    expect(head()).toContain('허락 요청 · alice 차례');
    b.unmount();
    usePrefsStore.getState().setLocale('en');
    const c = render(<AskCard message={card({ pr: { ownerAccountId: 'ghost', mandate: { ...MANDATE, ownerId: 'ghost' } } })} />);
    expect(head()).toContain('Permission request');
    expect(head()).not.toContain('turn');
    c.unmount();
    render(<AskCard message={card({ options: ['approve_new_mandate', 'deny'], pr: { ownerAccountId: 'ghost', mandate: undefined } })} />);
    expect(head()).toContain('Permission request');
    expect(head()).not.toContain('turn');
  });
  it('r5(designer F1): when the line box is drawn, only the server target line (meta bodyTargetLine) leaves the body', () => {
    const TL = '명령 허용 `Bash(psql:*)`';
    const body = `권한 요청 · @rcms\n${TL}\n이유: 확인`;
    const m = card({ pr: { bodyTargetLine: TL } });
    expect(bodyForLineCard(body, m.meta as Record<string, unknown>)).toBe('권한 요청 · @rcms\n이유: 확인');
    // 대상 줄이 없거나(옛 카드) 줄 상자를 안 그리면(줄 없음·중립 거울·ask 없음) 본문 그대로.
    expect(bodyForLineCard(body, card().meta as Record<string, unknown>)).toBe(body);
    expect(bodyForLineCard(body, card({ pr: { bodyTargetLine: TL, line: undefined } }).meta as Record<string, unknown>)).toBe(body);
    expect(bodyForLineCard(body, card({ mirror: { rootId: ROOT, neutral: true, bodyTargetLine: TL } }).meta as Record<string, unknown>)).toBe('');
    const { ask: _ask, ...noAsk } = m.meta as Record<string, unknown>;
    expect(bodyForLineCard(body, noAsk)).toBe(body);
    // 거울도 같은 칸으로 — 같은 글이 이유 줄에 있어도 하나만 뺀다(이유는 「이유: 」로 시작해 겹치지 않는다).
    const mirror = card({ mirror: { rootId: ROOT, neutral: false, kind: 'tool', line: LINE, bodyTargetLine: TL } });
    expect(bodyForLineCard(`${body}\n${TL}`, mirror.meta as Record<string, unknown>)).toBe(`권한 요청 · @rcms\n이유: 확인\n${TL}`);
  });
  it('r3: a plain ask (no permission line) keeps its generic head and prompt', () => {
    usePrefsStore.getState().setLocale('en');
    const plain = { ...card({ ask: { prompt: 'Which one?' } }), meta: { kind: 'ask', ask: { options: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }], to: { kind: 'human' }, prompt: 'Which one?' } } } as unknown as MessageRow;
    render(<AskCard message={plain} />);
    expect(screen.getByTestId('ask-card').textContent).toContain('Question');
    expect(screen.getByTestId('ask-card').textContent).toContain('Which one?');
  });
});

describe('H4 card warnings (designer v1)', () => {
  it('draws known warnings as sentences under the limit chips, most dangerous first; unknown codes dropped', () => {
    render(<AskCard message={card({ pr: { warnings: ['uses_github_account', 'short_prefix', 'bogus'] } })} />);
    const items = [...screen.getByTestId('mandate-line-warnings').querySelectorAll('li')];
    expect(items.map((li) => li.getAttribute('data-warning'))).toEqual(['short_prefix', 'uses_github_account']);
    expect(items[1]!.textContent).toContain('GitHub 계정으로 돈다 — 이 에이전트가 도는 맥의 gh 로그인 계정이 쓰인다');
  });
  it('draws the unclassified warning as a sentence too, after the remote-change one', () => {
    render(<AskCard message={card({ pr: { warnings: ['unclassified', 'mutates_remote'] } })} />);
    const items = [...screen.getByTestId('mandate-line-warnings').querySelectorAll('li')];
    expect(items.map((li) => li.getAttribute('data-warning'))).toEqual(['mutates_remote', 'unclassified']);
    expect(items[1]!.textContent).toContain('무엇을 하는지 판정하지 못했다 — 읽기 전용으로 확인된 명령이 아니다');
  });
  it('no warnings → no list; genuine mirror draws the copied warnings', () => {
    const c = render(<AskCard message={card()} />);
    expect(screen.queryByTestId('mandate-line-warnings')).toBeNull();
    c.unmount();
    render(<AskCard message={card({ mirror: { rootId: ROOT, neutral: false, kind: 'tool', line: { cap: 'tool', scope: 'Bash(gh pr list)', limits: {} }, warnings: ['uses_github_account'] } })} />);
    expect(screen.getByTestId('mandate-line-warnings').textContent).toContain('GitHub 계정으로 돈다');
  });
  it('the server warning line (meta bodyWarningLine) leaves the body too', () => {
    const TL = '명령 허용 `Bash(gh pr list)`';
    const WL = '⚠ GitHub 계정으로 돈다';
    const body = `권한 요청 · @rcms\n${TL}\n${WL}\n이유: 확인`;
    expect(bodyForLineCard(body, card({ pr: { bodyTargetLine: TL, bodyWarningLine: WL } }).meta as Record<string, unknown>)).toBe('권한 요청 · @rcms\n이유: 확인');
  });
});

describe('permission mirror owner + in-app links', () => {
  const MIRROR_LINE = { cap: 'command', scope: 'kubectl get pods', limits: { approve_once: { uses: 1, untilMs: 3_600_000 } } };
  it('a mirror without a mandate still draws the owner buttons when the server filled ownerAccountId', () => {
    render(<AskCard message={card({ options: ['approve_once', 'deny'], mirror: { rootId: ROOT, neutral: false, kind: 'command', line: MIRROR_LINE, ownerAccountId: ME } })} />);
    expect(screen.getByTestId('ask-option-approve_once')).toBeTruthy();
    expect(screen.queryByTestId('mandate-owner-only')).toBeNull();
  });
  it('someone else is the owner → no buttons, owner-only line', () => {
    render(<AskCard message={card({ options: ['approve_once', 'deny'], mirror: { rootId: ROOT, neutral: false, kind: 'command', line: MIRROR_LINE, ownerAccountId: 'other' } })} />);
    expect(screen.queryByTestId('ask-option-approve_once')).toBeNull();
    expect(screen.getByTestId('mandate-owner-only').textContent).toContain('carol');
  });
  it('「원본 열기」 moves inside the app (openMessage), not via the webview', () => {
    const openMessage = vi.fn(async () => {});
    setController({ answerAsk, closeAsk: vi.fn(), openMessage, api: { message: rootRead, decideCheck } } as unknown as Controller);
    render(<AskCard message={card({ options: ['approve_once', 'deny'], mirror: { rootId: ROOT, neutral: false, kind: 'command', line: MIRROR_LINE, ownerAccountId: ME } })} />);
    const link = screen.getByTestId('mandate-mirror-link');
    const ev = new MouseEvent('click', { bubbles: true, cancelable: true });
    link.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    expect(openMessage).toHaveBeenCalledWith(ROOT);
  });
});

describe('P3 decide-check: people who can call the agent decide too (designer v2 ②·③)', () => {
  const MERGE_ONCE = { number: 135, headSha: 'fcd39b6aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', reason: 'no_mandate_line', repo: 'example-org/app', denialId: 'd1' };
  function useServer(check: Record<string, unknown> | 'fail', extra: Record<string, unknown> = {}) {
    useActiveStore.getState().set({ me: acc('other', 'carol'), serverVersion: { version: '0.4.315' } as never });
    const decideCheck = vi.fn(async () => { if (check === 'fail') throw new Error('boom'); return check; });
    setController({ answerAsk, closeAsk: vi.fn(), api: { decideCheck }, ...extra } as unknown as Controller);
    return decideCheck;
  }
  const newCard = () => card({ options: ['approve_new_mandate', 'deny'], pr: { mandate: undefined, line: { cap: 'tool', scope: 'x', limits: { approve_new_mandate: { untilMs: 1 } } } } });

  it('viewerCanDecide → a non-owner gets the buttons and the 「네가 정할 수 있다」 tail, but no chip', async () => {
    const decideCheck = useServer({ viewerCanDecide: true, asOwner: false, decideScope: 'community', ownerAccountId: ME });
    render(<AskCard message={newCard()} />);
    await screen.findByTestId('ask-option-approve_new_mandate');
    expect(decideCheck).toHaveBeenCalledWith('agent-1', 'c1', 'r1');
    expect(screen.getByText('허락 요청 · 네가 정할 수 있다')).toBeTruthy();
    expect(screen.queryByTestId('mandate-owner-only')).toBeNull();
    expect(screen.queryByTestId('mandate-chip')).toBeNull();
    fireEvent.click(screen.getByTestId('ask-option-approve_new_mandate'));
    expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_new_mandate', 'c1');
  });
  it('cannot decide → no buttons, no tail, scope line names who decides', async () => {
    useServer({ viewerCanDecide: false, asOwner: false, decideScope: 'list', ownerAccountId: ME });
    render(<AskCard message={newCard()} />);
    await waitFor(() => expect(screen.getByTestId('mandate-owner-only').textContent).toBe('@alice 또는 명단의 사람이 정한다'));
    expect(screen.getByText('허락 요청')).toBeTruthy();
    expect(screen.queryByTestId('ask-option-approve_new_mandate')).toBeNull();
  });
  it.each([
    ['owner', '책임자 @alice 이 정한다'], ['channel', '@alice 또는 이 채널 멤버가 정한다'],
    ['community', '@alice 또는 이 커뮤니티 사람이 정한다'], ['switchOff', '책임자 @alice 이 정한다 · 사용자 승인이 꺼져 있다'],
  ])('scope %s line', async (scope, text) => {
    useServer({ viewerCanDecide: false, asOwner: false, decideScope: scope, ownerAccountId: ME });
    render(<AskCard message={newCard()} />);
    await waitFor(() => expect(screen.getByTestId('mandate-owner-only').textContent).toBe(text));
  });
  // n1: 소유자 이름을 모르면 범위를 아는 만큼만 — owner·switchOff 범위에 「부를 수 있는 사람」이라고 쓰지 않는다.
  it.each([
    ['owner', '책임자가 정한다'], ['switchOff', '책임자가 정한다 · 사용자 승인이 꺼져 있다'],
    ['list', '책임자 또는 명단의 사람이 정한다'], ['channel', '책임자 또는 이 채널 멤버가 정한다'],
    ['community', '책임자 또는 이 커뮤니티 사람이 정한다'],
  ])('unknown owner name, scope %s line', async (scope, text) => {
    useServer({ viewerCanDecide: false, asOwner: false, decideScope: scope, ownerAccountId: 'ghost' });
    render(<AskCard message={card({ options: ['approve_new_mandate', 'deny'], pr: { ownerAccountId: 'ghost', mandate: undefined, line: { cap: 'tool', scope: 'x', limits: { approve_new_mandate: { untilMs: 1 } } } } })} />);
    await waitFor(() => expect(screen.getByTestId('mandate-owner-only').textContent).toBe(text));
  });
  it('server older than 0.4.315 → owner-only as before, never asked', async () => {
    const decideCheck = useServer('fail');
    useActiveStore.getState().set({ serverVersion: { version: '0.4.314' } as never });
    decideCheck.mockClear();
    render(<AskCard message={newCard()} />);
    expect(decideCheck).not.toHaveBeenCalled();
    expect(screen.getByTestId('mandate-owner-only').textContent).toBe('책임자 alice의 결정을 기다린다');
    expect(screen.queryByTestId('ask-option-approve_new_mandate')).toBeNull();
  });
  it('merge-refusal card: a decider gets [이번 한 번] but never [계정 바꾸기]', async () => {
    const approvePermissionOnce = vi.fn(async () => ({ approvalExpiresAt: '2026-10-31T00:00:00Z' }));
    useServer({ viewerCanDecide: true, asOwner: false, decideScope: 'community', ownerAccountId: ME }, { approvePermissionOnce, getMergeAccounts: vi.fn(async () => ({ operatorId: null, report: null })) });
    render(<AskCard message={card({ options: ['approve_new_mandate', 'deny'], pr: { kind: 'merge', target: 'repo:example-org/app', mandate: undefined, once: MERGE_ONCE, line: { cap: 'merge', scope: 'repo:example-org/app', limits: { approve_new_mandate: { untilMs: 1 }, approve_once: { pr: 135, head: 'fcd39b6', uses: 1 } } } } })} />);
    const once = await screen.findByTestId('ask-option-approve_once');
    expect(screen.queryByTestId('merge-once-change-account')).toBeNull();
    fireEvent.click(once);
    await waitFor(() => expect(approvePermissionOnce).toHaveBeenCalled());
    expect((approvePermissionOnce.mock.calls[0] as unknown[])[2]).not.toHaveProperty('ghUser');
  });
  it('a refused answer is not swallowed: mandate_unavailable shows a reason under the card', async () => {
    useActiveStore.getState().set({ me: acc(ME, 'alice') });
    answerAsk = vi.fn(async () => ({ status: 409, code: 'mandate_unavailable', message: 'x' }));
    setController({ answerAsk, closeAsk: vi.fn() } as unknown as Controller);
    render(<AskCard message={newCard()} />);
    fireEvent.click(screen.getByTestId('ask-option-approve_new_mandate'));
    expect((await screen.findByTestId('mandate-answer-error')).textContent).toContain('이 스레드에서는 위임장을 만들 수 없다');
  });
  it('a lost race (already answered) adds no error line', async () => {
    useActiveStore.getState().set({ me: acc(ME, 'alice') });
    answerAsk = vi.fn(async () => ({ status: 409, code: 'already_answered', message: 'x' }));
    setController({ answerAsk, closeAsk: vi.fn() } as unknown as Controller);
    render(<AskCard message={newCard()} />);
    fireEvent.click(screen.getByTestId('ask-option-approve_new_mandate'));
    await waitFor(() => expect(answerAsk).toHaveBeenCalled());
    await Promise.resolve();
    expect(screen.queryByTestId('mandate-answer-error')).toBeNull();
  });
});

describe('일에 더하는 카드', () => {
  const work = (o: Record<string, unknown> = {}) => ({ visible: true, canAdd: true, why: null, name: '배포 정리', messageId: ROOT, open: true, ...o });
  const notMine = work({ canAdd: false, why: 'not_requester' });
  const ended = work({ canAdd: false, why: 'closed', open: false });
  const hidden = { visible: false, canAdd: false, why: null, name: null, messageId: null, open: null };
  const line = { cap: 'merge', scope: 'repo:example-org/svc', limits: { approve_work: { untilMs: 604_800_000 }, approve_once: { pr: 404, head: '7b7dd25abc', uses: 1 } } };
  const pr = { kind: 'merge', mandate: undefined, work: {}, once: { number: 404, headSha: '7b7dd25abc', reason: 'no_mandate_line' }, line };
  /** `permission.request` 로 미리 청한 카드 — 막힌 PR 이 없어 [이번 한 번]이 없다. */
  const early = { ...pr, once: undefined, line: { ...line, limits: { approve_work: line.limits.approve_work } } };
  const show = async (answer: unknown, over: Parameters<typeof card>[0] = {}) => {
    const cardWork = vi.fn(async () => answer);
    setController({ answerAsk, closeAsk: vi.fn(), approvePermissionOnce: vi.fn(), getMergeAccounts: vi.fn(async () => ({ operatorId: null, report: null })), api: { message: rootRead, decideCheck, cardWork } } as unknown as Controller);
    render(<AskCard message={card({ options: ['approve_work', 'deny'], pr, ...over })} />);
    return cardWork;
  };
  const buttons = () => screen.getAllByTestId(/^ask-option-/) as HTMLButtonElement[];
  const names = () => buttons().map((b) => b.dataset.testid);

  it('이름·적용 범위·기한을 적고, 시킨 사람은 더한다', async () => {
    const asked = await show(work());
    await screen.findByTestId('card-work-link');
    fireEvent.click(screen.getByTestId('ask-option-approve_work'));
    expect(asked).toHaveBeenCalledWith('agent-1', 'r1');
    expect(asked).toHaveBeenCalledTimes(1);
    expect(answerAsk).toHaveBeenCalledWith('m1', 'approve_work', 'c1');
    expect(screen.getByTestId('ask-option-approve_work').textContent).toBe('이 일의 스레드에 더하기 · 최대 7일');
    expect(screen.getByTestId('card-work-link').textContent).toBe('배포 정리');
    const applies = screen.getByTestId('card-work-applies').textContent;
    expect(applies).toContain('이 일의 스레드에 더하기: 이 일이 시작된 스레드에서 내가 시켰거나 시킬 일과 그 아래 전체');
    expect(applies).toContain('rcms');
    expect(screen.getByTestId('card-work-applies').className).toContain('break-keep');
    expect(screen.getByTestId('mandate-line-limits').textContent).toContain('최대 7일. 그 스레드의 위임장이 끝나면 같이 끝난다');
    expect(screen.getByTestId('mandate-line-scope').textContent).toBe('repo:example-org/svc');
    expect(screen.queryByTestId('mandate-chip')).toBeNull();
  });
  it('답을 받기 전에는 허락 버튼이 잠기고, 받은 뒤에도 버튼 자리가 그대로다', async () => {
    let arrive: (v: unknown) => void = () => {};
    await show(new Promise((r) => { arrive = r; }));
    expect(screen.getByTestId('card-work-name').textContent).toBe('어느 일인지 확인하는 중');
    const before = names();
    expect(before).toEqual(['ask-option-approve_work', 'ask-option-approve_once', 'ask-option-deny']);
    expect(buttons().map((b) => b.disabled)).toEqual([true, true, false]);
    fireEvent.click(buttons()[0]!);
    expect(answerAsk).not.toHaveBeenCalled();
    arrive(work());
    await screen.findByTestId('card-work-link');
    expect(names()).toEqual(before);
    expect(buttons().map((b) => b.disabled)).toEqual([false, false, false]);
  });
  it('누가 쓰는 허락인지 적는다 — 더하기 전에는 서버 답, 더한 뒤에는 카드에 적힌 값', async () => {
    const wide = '다른 스레드로 넘겨받은 에이전트도 쓴다';
    const added = (everyone: boolean) => ({ ask: { answeredWith: 'approve_work', answeredBy: ME }, pr: { ...pr, status: 'granted', decidedBy: ME, work: { everyone } } });
    for (const [answer, over, all] of [
      [work({ everyone: true }), {}, true], [work({ everyone: false }), {}, false], [work(), {}, false],
      [hidden, added(true), true], [work({ everyone: true }), added(false), false],
    ] as const) {
      await show(answer, over);
      const text = (await screen.findByTestId('card-work-applies')).textContent;
      expect(text?.includes(wide)).toBe(all);
      expect(text?.includes('에이전트가 하는 머지만')).toBe(!all);
      cleanup();
    }
  });
  it('못 불러오면 그렇게 말하고 다시 묻는다 — 그동안에도 [이번 한 번]은 된다', async () => {
    const asked = await show(work());
    cleanup();
    asked.mockRejectedValueOnce(new Error('502'));
    render(<AskCard message={card({ options: ['approve_work', 'deny'], pr })} />);
    const retry = await screen.findByTestId('card-work-retry');
    expect(screen.getByTestId('card-work-name').textContent).toContain('어느 일인지 불러오지 못했다');
    // 저절로 다시 조회돼 성공해도 첫 자리의 버튼이 바뀌지 않게, 더하기는 잠근 채 제자리에 둔다.
    const order = ['ask-option-approve_work', 'ask-option-approve_once', 'ask-option-deny'];
    expect(names()).toEqual(order);
    expect(buttons().map((b) => b.disabled)).toEqual([true, false, false]);
    fireEvent.click(buttons()[0]!);
    expect(answerAsk).not.toHaveBeenCalled();
    fireEvent.click(retry);
    expect(await screen.findByTestId('card-work-link')).toBeTruthy();
    expect(names()).toEqual(order);
    expect(buttons().map((b) => b.disabled)).toEqual([false, false, false]);
  });
  it('뿌리를 못 보는 사람에게는 이름도 버튼도 없다', async () => {
    await show(hidden);
    await waitFor(() => expect(screen.getByTestId('card-work-name').textContent).toBe('볼 수 없는 채널의 일이라 더할 수 없다'));
    expect(screen.queryByTestId('card-work-link')).toBeNull();
    expect(names()).toEqual(['ask-option-approve_once', 'ask-option-deny']);
  });
  it('더할 수 없으면 서버가 준 까닭을 적는다', async () => {
    for (const [answer, text] of [
      [notMine, '이 일을 시킨 사람만 더할 수 있다'],
      [ended, '이 일은 끝났거나 멈춰서 더할 수 없다'],
      [work({ canAdd: false, why: 'not_pending' }), '이 요청은 시한이 지나 더할 수 없다'],
    ] as const) {
      await show(answer);
      expect((await screen.findByTestId('card-work-note')).textContent).toContain(text);
      expect(names()).toEqual(['ask-option-approve_once', 'ask-option-deny']);
      expect(screen.queryByTestId('card-work-deny-only')).toBeNull();
      cleanup();
    }
  });
  it('[거절]만 남는 카드는 까닭과 다음 길을 적고, 네가 정할 수 있다고 하지 않는다', async () => {
    useActiveStore.getState().set({ serverVersion: { version: '0.4.315' } as never });
    decideCheck.mockResolvedValue({ viewerCanDecide: true, asOwner: true, decideScope: 'owner', ownerAccountId: ME });
    for (const [answer, text] of [[notMine, '이 일을 시킨 사람이 정하거나'], [hidden, '이 일을 시킨 사람이 정하거나'], [ended, '[이번 한 번]으로 정할 수도 있다']] as const) {
      await show(answer, { pr: early });
      const why = await screen.findByTestId('card-work-deny-only');
      expect(why.textContent).toContain('여기서는 허락할 수 없다');
      expect(why.textContent).toContain(text);
      expect(names()).toEqual(['ask-option-deny']);
      await waitFor(() => expect(decideCheck).toHaveBeenCalled());
      expect(screen.getByTestId('ask-card').textContent).toMatch(/^허락 요청· /);
      expect(screen.getByTestId('ask-card').textContent).not.toContain('네가 정할 수 있다');
      cleanup();
    }
    await show(work(), { pr: early });
    await waitFor(() => expect(screen.getByTestId('ask-card').textContent).toContain('네가 정할 수 있다'));
    expect(names()).toEqual(['ask-option-approve_work', 'ask-option-deny']);
    expect(screen.queryByTestId('card-work-deny-only')).toBeNull();
  });
  it('더한 허락은 서버가 된다고 한 주인만 빼고, 다른 허락까지 없어졌다고 하지 않는다', async () => {
    const added = { ask: { answeredWith: 'approve_work', answeredBy: ME }, pr: { ...pr, status: 'granted', lineId: 'l1', decidedBy: ME, grantExpiresAt: new Date(Date.now() + 86_400_000).toISOString() } };
    const revokeWorkLine = vi.fn(async () => ({ ok: true as const, lineId: 'l1', revokedAt: '2026-10-18T06:00:00Z' }));
    // 뿌리를 못 보는 주인도 뺄 수 있다.
    await show({ ...hidden, canRevoke: true }, added);
    (getController().api as unknown as Record<string, unknown>).revokeWorkLine = revokeWorkLine;
    fireEvent.click(await screen.findByTestId('mandate-line-revoke'));
    expect(screen.queryByTestId('mandate-revoke-grant-live')).toBeNull();
    expect(document.body.textContent).toContain('다른 허락이 있으면 머지는 계속될 수 있다');
    fireEvent.click(screen.getAllByRole('button', { name: '허락 빼기' }).at(-1)!);
    await waitFor(() => expect(revokeWorkLine).toHaveBeenCalledWith('r1'));
    const revokedLook = async () => {
      await waitFor(() => expect(screen.getByTestId('ask-card').textContent).toMatch(/^이 카드로 더한 허락을 뺐다 · .*10.*18.*\d/));
      expect(screen.getByTestId('ask-card').textContent).not.toContain('이 일의 스레드에 더함');
      for (const id of ['card-work', 'mandate-line-limits', 'mandate-ended', 'mandate-line-revoke']) expect(screen.queryByTestId(id)).toBeNull();
      expect(screen.getByTestId('mandate-line-scope')).toBeTruthy();
    };
    await revokedLook();
    cleanup();
    // 다시 연 카드도 같다.
    await show(work({ canAdd: false, why: 'not_pending' }), { ...added, pr: { ...added.pr, lineRevokedAt: '2026-10-18T06:00:00Z' } });
    await revokedLook();
    cleanup();
    // 서버가 말하지 않으면 주인에게도 버튼이 없다.
    await show(work({ canAdd: false, why: 'not_pending' }), added);
    await screen.findByTestId('card-work-link');
    expect(screen.queryByTestId('mandate-line-revoke')).toBeNull();
    cleanup();
    // 주인이 아닌, 더한 사람.
    await show(work({ canAdd: false, why: 'not_pending' }), { ...added, pr: { ...added.pr, ownerAccountId: 'other' } });
    expect((await screen.findByTestId('card-work-owner-removes')).textContent).toBe('빼는 것은 에이전트 주인만 할 수 있다');
    expect(screen.queryByTestId('mandate-line-revoke')).toBeNull();
  });
  it('정할 수 없는 사람에게는 「시킨 사람이 정한다」까지만 적는다', async () => {
    useActiveStore.getState().set({ serverVersion: { version: '0.4.315' } as never, me: acc('other', 'carol') });
    decideCheck.mockResolvedValue({ viewerCanDecide: false, asOwner: false, decideScope: 'owner', ownerAccountId: null });
    await show(hidden, { pr: early });
    expect((await screen.findByTestId('card-work-deny-only')).textContent).toBe('여기서는 허락할 수 없다. 이 일을 시킨 사람이 정한다');
  });
  it('켜기 전에 선 머지 카드에는 [이번 한 번]과 까닭만 남는다', async () => {
    useActiveStore.getState().set({ serverVersion: { version: '0.4.315' } as never });
    const old = { ...pr, work: undefined, mandate: MANDATE, line: LINE };
    const on = { viewerCanDecide: true, asOwner: true, decideScope: 'owner', ownerAccountId: ME, mergeByWork: true };
    decideCheck.mockResolvedValue(on);
    await show(null, { options: ['approve_mandate', 'deny'], pr: old });
    expect((await screen.findByTestId('card-old-merge')).textContent).toContain('[이번 한 번]만');
    expect(names()).toEqual(['ask-option-approve_once', 'ask-option-deny']);
    cleanup();
    await show(null, { options: ['approve_mandate', 'deny'], pr: { ...old, once: undefined, line: { ...LINE, limits: { approve_mandate: LINE.limits.approve_mandate } } } });
    expect((await screen.findByTestId('card-old-merge')).textContent).toContain('다시 청하면');
    expect(names()).toEqual(['ask-option-deny']);
    cleanup();
    // 켜기 전 서버에서는 지금 그대로다.
    decideCheck.mockResolvedValue({ ...on, mergeByWork: undefined });
    await show(null, { options: ['approve_mandate', 'deny'], pr: old });
    await waitFor(() => expect(decideCheck).toHaveBeenCalled());
    expect(names()).toEqual(['ask-option-approve_mandate', 'ask-option-approve_once', 'ask-option-deny']);
    expect(screen.queryByTestId('card-old-merge')).toBeNull();
  });
  it('거울에서는 묻지도 더하지도 않는다', async () => {
    const asked = await show(work(), { mirror: { rootId: ROOT, neutral: false, kind: 'merge', ownerAccountId: ME, line: pr.line, once: pr.once } });
    expect(screen.getByTestId('card-work-elsewhere')).toBeTruthy();
    expect(screen.queryByTestId('ask-option-approve_work')).toBeNull();
    expect(asked).not.toHaveBeenCalled();
  });
  it('끝난 카드의 머리는 「이 일의 스레드에 더함」이다', async () => {
    await show(work({ canAdd: false, why: 'not_pending' }), { ask: { answeredWith: 'approve_work', answeredBy: ME }, pr: { ...pr, status: 'granted', lineId: 'l1', decidedBy: ME } });
    expect(screen.getByTestId('ask-card').textContent).toContain('이 일의 스레드에 더함 · alice');
    expect((await screen.findByTestId('card-work-applies')).textContent).toContain('내가 시켰거나');
    expect(screen.queryByTestId('card-work-note')).toBeNull();
  });
});

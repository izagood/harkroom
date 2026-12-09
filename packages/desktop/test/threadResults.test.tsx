/** s132 D — 스레드 「결과물」 탭: 버전 묶기, 끝까지 넘기기, 찾기·갈래, 「자리로」, 옛 서버 물러남. */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import type { AskMeta, AttachmentRow, MessageRow, ThreadResultKind, ThreadResultRow, ThreadResultsPage } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { ApiError } from '../src/lib/api';
import { readLaneView, resetLaneViewCache, setLaneView } from '../src/lib/laneView';
import { cleanResultTitle, filterResults, groupResults } from '../src/lib/threadResults';
import { ThreadResults } from '../src/components/ThreadResults';
import { LaneViewSwitch } from '../src/components/LaneViewSwitch';
import { acc, msg } from './helpers/fakeApi';

const ME = 'u-me';
const FORGE = 'a-forge';
const isHuman = (id: string): boolean => id === ME;

const result = (m: MessageRow, kind: ThreadResultKind): ThreadResultRow => {
  const a = m.attachments?.find((x) => x.artifact)?.artifact;
  return {
    ...m, threadRootId: 'root',
    result: { kind, artifacts: a ? [{ artifactId: a.artifactId, version: a.version, latestVersion: a.latestVersion, isLatest: a.version === a.latestVersion }] : [] },
  };
};
const artifactAtt = (artifactId: string, version: number, latestVersion: number, title: string): AttachmentRow => ({
  id: `att-${artifactId}-${version}`, filename: 'index.html', contentType: 'text/html', sizeBytes: 1,
  artifact: { artifactId, version, latestVersion, title, summary: null, coverAttachmentId: null },
});
const preview = (id: string, seq: number, artifactId: string, version: number, latest: number, title = '로그인 시안'): ThreadResultRow =>
  result(msg(id, 'c1', seq, `시안 ${id}`, FORGE, { attachments: [artifactAtt(artifactId, version, latest, title)] }), 'artifact');
const report = (id: string, seq: number, body: string): ThreadResultRow => result(msg(id, 'c1', seq, body, FORGE), 'report');
const merge = (id: string, seq: number, body: string): ThreadResultRow => result(msg(id, 'c1', seq, body, FORGE), 'merge');
const card = (id: string, seq: number, body: string, answeredWith?: string, answeredBy = ME): ThreadResultRow => {
  const a: AskMeta['ask'] = {
    options: [{ id: 'go', label: '이대로 가' }, { id: 'no', label: '거절' }], to: { kind: 'human' },
    ...(answeredWith ? { answeredWith, answeredBy } : {}),
  };
  return result(msg(id, 'c1', seq, body, FORGE, { meta: { kind: 'ask', ask: a } as unknown as Record<string, unknown> }), 'ask');
};

describe('groupResults / filterResults', () => {
  const rows = [
    preview('p1', 1, 'art', 1, 3),
    report('r1', 2, '중간 보고\n둘째 줄'),
    preview('p2', 3, 'art', 2, 3),
    preview('p3', 5, 'art', 3, 3),
    card('k1', 6, '이 안으로 갈까? harkroom://message/p3', 'go'),
    merge('m1', 7, 'PR #12 머지'),
    preview('q1', 8, 'other', 1, 1, '대시보드'),
  ];
  it('같은 artifactId 의 버전은 한 칸 — 대표는 최신 버전, 표지는 v3 · 3개', () => {
    const es = groupResults(rows, isHuman);
    expect(es.map((e) => e.key)).toEqual(['message:r1', 'artifact:art', 'message:k1', 'message:m1', 'artifact:other']);
    const art = es.find((e) => e.key === 'artifact:art')!;
    expect(art.row.id).toBe('p3');
    expect(art.versions).toEqual({ version: 3, count: 3 });
    expect(es.find((e) => e.key === 'artifact:other')!.versions).toBeNull();
  });
  it('사람이 답한 카드가 가리킨 미리보기에만 답이 붙는다(s127 A 규칙)', () => {
    const es = groupResults(rows, isHuman);
    expect(es.find((e) => e.key === 'artifact:art')!.answer).toEqual({ label: '이대로 가' });
    expect(es.find((e) => e.key === 'message:k1')!.answer).toBeNull();
    const byAgent = groupResults([preview('p1', 1, 'art', 1, 1), card('k1', 2, 'harkroom://message/p1', 'go', FORGE)], isHuman);
    expect(byAgent[0]!.answer).toBeNull();
    const text = groupResults([preview('p1', 1, 'art', 1, 1), card('k1', 2, 'harkroom://message/p1', '__text__')], isHuman);
    expect(text[0]!.answer).toEqual({ label: null });
  });
  it('이름(제목·본문)과 갈래로 거른다', () => {
    const es = groupResults(rows, isHuman);
    expect(filterResults(es, 'all', '대시').map((e) => e.key)).toEqual(['artifact:other']);
    expect(filterResults(es, 'all', '둘째').map((e) => e.key)).toEqual(['message:r1']);
    expect(filterResults(es, 'merge', '').map((e) => e.key)).toEqual(['message:m1']);
    expect(filterResults(es, 'artifact', '로그인').map((e) => e.key)).toEqual(['artifact:art']);
    expect(filterResults(es, 'ask', '로그인')).toEqual([]);
  });
});

describe('<ThreadResults>', () => {
  let threadResults: ReturnType<typeof vi.fn>;
  let openMessage: ReturnType<typeof vi.fn>;
  beforeEach(() => {
    usePrefsStore.getState().setLocale('ko');
    useAppStore.getState().reset();
    resetLaneViewCache();
    threadResults = vi.fn();
    openMessage = vi.fn(async () => {});
    setController({ api: { threadResults }, openMessage } as unknown as Controller);
    useAppStore.getState().set({ me: acc(ME, 'alice'), accounts: { [ME]: acc(ME, 'alice'), [FORGE]: acc(FORGE, 'forge', 'agent') } });
  });
  afterEach(() => { cleanup(); try { localStorage.clear(); } catch { /* */ } });

  it('hasMore 가 거짓이 될 때까지 nextBefore 로 넘겨 모두 받는다', async () => {
    const pages: ThreadResultsPage[] = [
      { messages: [preview('p3', 50, 'art', 3, 3), merge('m1', 60, 'PR 머지')], hasMore: true, nextBefore: 50 },
      { messages: [report('r1', 20, '보고'), preview('p2', 30, 'art', 2, 3)], hasMore: true, nextBefore: 20 },
      { messages: [preview('p1', 10, 'art', 1, 3)], hasMore: false, nextBefore: null },
    ];
    threadResults.mockImplementation(async () => pages.shift()!);
    render(<ThreadResults channelId="c1" rootId="root" />);
    await screen.findByTestId('thread-results');
    expect(threadResults.mock.calls.map((c) => c[2].before)).toEqual([null, 50, 20]);
    expect(screen.getAllByTestId('thread-result-entry').map((e) => e.getAttribute('data-message-id'))).toEqual(['r1', 'p3', 'm1']);
    expect(screen.getByTestId('result-versions').textContent).toBe('v3 · 버전 3개');
  });

  it('찾기·갈래 칩이 목록을 좁힌다', async () => {
    threadResults.mockResolvedValue({ messages: [report('r1', 1, '주간 보고'), merge('m1', 2, 'PR 머지')], hasMore: false, nextBefore: null });
    render(<ThreadResults channelId="c1" rootId="root" />);
    await screen.findByTestId('thread-results');
    fireEvent.click(screen.getByTestId('thread-results-kind-merge'));
    expect(screen.getAllByTestId('thread-result-entry').map((e) => e.getAttribute('data-message-id'))).toEqual(['m1']);
    fireEvent.click(screen.getByTestId('thread-results-kind-all'));
    fireEvent.change(screen.getByTestId('thread-results-search'), { target: { value: '주간' } });
    expect(screen.getAllByTestId('thread-result-entry').map((e) => e.getAttribute('data-message-id'))).toEqual(['r1']);
    fireEvent.change(screen.getByTestId('thread-results-search'), { target: { value: '없는말' } });
    expect(screen.getByTestId('thread-results-empty')).toBeTruthy();
  });

  it('「자리로」는 대화 보기로 돌리고 openMessage 로 그 글에 간다', async () => {
    setLaneView(ME, 'results');
    threadResults.mockResolvedValue({ messages: [report('r1', 1, '보고')], hasMore: false, nextBefore: null });
    render(<ThreadResults channelId="c1" rootId="root" />);
    fireEvent.click(await screen.findByTestId('thread-result-jump'));
    expect(readLaneView(ME)).toBe('chat');
    expect(openMessage).toHaveBeenCalledWith('r1', expect.objectContaining({ id: 'r1' }));
  });

  it('멘션으로 시작하는 보고는 handle 로 바꾼 뒤 앞 멘션·링크·** 를 떼고 제목을 단다(designer 1·2)', async () => {
    const BOB = '00000000-0000-4000-8000-000000000001';
    useAppStore.getState().set({ accounts: { ...useAppStore.getState().accounts, [BOB]: acc(BOB, 'bob') } });
    threadResults.mockResolvedValue({ messages: [
      report('r1', 1, `<@${BOB}> **s9 끝** — 근거 harkroom://message/abc 와 https://example.com/x`),
      card('k1', 2, `<@${BOB}> \`#12\` 머지할까?`),
    ], hasMore: false, nextBefore: null });
    render(<ThreadResults channelId="c1" rootId="root" />);
    await screen.findByTestId('thread-results');
    expect(screen.getAllByTestId('thread-result-title').map((e) => e.textContent)).toEqual(['s9 끝 — 근거 ↗ 와 ↗', '#12 머지할까?']);
    expect(screen.getAllByTestId('thread-result-kind').map((e) => e.textContent)).toEqual(['보고', '카드']);
    fireEvent.change(screen.getByTestId('thread-results-search'), { target: { value: 'example.com' } });
    expect(screen.getAllByTestId('thread-result-entry').map((e) => e.getAttribute('data-message-id'))).toEqual(['r1']);
  });

  it('cleanResultTitle — 앞 멘션 여럿·링크·백틱', () => {
    expect(cleanResultTitle('@alice, @forge 보고 `x` https://example.com/c')).toBe('보고 x ↗');
    expect(cleanResultTitle('<@zz-unknown> 모르는 토큰도 뗀다')).toBe('모르는 토큰도 뗀다');
    expect(cleanResultTitle('중간 @alice 는 둔다')).toBe('중간 @alice 는 둔다');
  });

  it('불러오기 실패면 [다시] 로 다시 받는다(designer 4)', async () => {
    threadResults.mockRejectedValueOnce(new ApiError(500, 'boom', 'x'))
      .mockResolvedValueOnce({ messages: [report('r1', 1, '보고')], hasMore: false, nextBefore: null });
    render(<ThreadResults channelId="c1" rootId="root" />);
    fireEvent.click(await screen.findByTestId('thread-results-retry'));
    await screen.findByTestId('thread-results');
    expect(threadResults).toHaveBeenCalledTimes(2);
  });

  it('새 글(refreshKey)로 다시 받을 때는 「불러오는 중」으로 돌리지 않고 목록을 둔다(designer 재검토 1)', async () => {
    let release: (v: ThreadResultsPage) => void = () => {};
    threadResults.mockResolvedValueOnce({ messages: [report('r1', 1, '보고')], hasMore: false, nextBefore: null })
      .mockImplementationOnce(() => new Promise<ThreadResultsPage>((r) => { release = r; }));
    const { rerender } = render(<ThreadResults channelId="c1" rootId="root" refreshKey={1} />);
    await screen.findByTestId('thread-results');
    rerender(<ThreadResults channelId="c1" rootId="root" refreshKey={2} />);
    await waitFor(() => expect(threadResults).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId('thread-results-loading')).toBeNull();
    expect(screen.getAllByTestId('thread-result-entry')).toHaveLength(1);
    release({ messages: [report('r1', 1, '보고'), report('r2', 2, '둘째')], hasMore: false, nextBefore: null });
    await waitFor(() => expect(screen.getAllByTestId('thread-result-entry')).toHaveLength(2));
    expect(screen.queryByTestId('thread-results-loading')).toBeNull();
  });

  it('옛 서버(404)면 조용한 한 줄로 물러난다', async () => {
    threadResults.mockRejectedValue(new ApiError(404, 'not_found', 'nope'));
    render(<ThreadResults channelId="c1" rootId="root" />);
    await waitFor(() => expect(screen.getByTestId('thread-results-unsupported')).toBeTruthy());
    expect(threadResults).toHaveBeenCalledTimes(1);
  });
});

describe('<LaneViewSwitch withResults>', () => {
  beforeEach(() => {
    usePrefsStore.getState().setLocale('ko');
    useAppStore.getState().reset();
    resetLaneViewCache();
    setController({} as unknown as Controller);
    useAppStore.getState().set({ me: acc(ME, 'alice'), accounts: { [ME]: acc(ME, 'alice') } });
  });
  afterEach(() => { cleanup(); });

  it('셋째 칸이 서고 화살표가 셋을 돈다', () => {
    render(<LaneViewSwitch withResults />);
    const sw = screen.getByTestId('lane-view-switch');
    fireEvent.keyDown(sw, { key: 'ArrowLeft' });
    expect(screen.getByTestId('lane-view-results').getAttribute('aria-checked')).toBe('true');
    fireEvent.keyDown(sw, { key: 'ArrowRight' });
    expect(screen.getByTestId('lane-view-chat').getAttribute('aria-checked')).toBe('true');
  });
  it('채널 머리(셋째 칸 없음)는 results 를 「대화」로 읽는다', () => {
    setLaneView(ME, 'results');
    render(<LaneViewSwitch />);
    expect(screen.queryByTestId('lane-view-results')).toBeNull();
    expect(screen.getByTestId('lane-view-chat').getAttribute('aria-checked')).toBe('true');
  });
});

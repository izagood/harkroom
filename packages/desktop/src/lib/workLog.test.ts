import { describe, expect, it } from 'vitest';
import type { MessageRow } from '@harkroom/shared';

import { chatFeed, firstLineOf, groupAssignee, groupWorkLog, readWorkRef, workLogKey, type WorkLogRow } from './workLog';

const ROOT = 'root';

function row(seq: number, over: Partial<WorkLogRow> & { work?: unknown } = {}): WorkLogRow {
  return {
    id: `m${seq}`,
    seq,
    threadRootId: ROOT,
    lane: 'work',
    createdAt: new Date(Date.UTC(2026, 11, 7, 14, 0, seq)).toISOString(),
    ...over,
  } as unknown as WorkLogRow;
}

const ref = (r: Partial<{ id: string; delegationId: string; planStepId: string; assigneeId: string }>) =>
  ({ id: null, delegationId: null, planStepId: null, ...r });

describe('readWorkRef — work 칸 읽기', () => {
  it('모양이 맞으면 그대로, 빈 문자열은 null 로', () => {
    expect(readWorkRef({ work: { id: 'w1', delegationId: '', planStepId: 's1' } })).toEqual({ id: 'w1', delegationId: null, planStepId: 's1' });
  });
  it('없음·null·문자열·세 칸 다 빔이면 「모른다」(null)', () => {
    expect(readWorkRef({})).toBeNull();
    expect(readWorkRef({ work: null })).toBeNull();
    expect(readWorkRef({ work: 'x' })).toBeNull();
    expect(readWorkRef({ work: { id: null, delegationId: 3, planStepId: '' } })).toBeNull();
  });
});

describe('workLogKey — 묶는 열쇠 차례: 계획 단계 > 위임 > 작업 행 > 일 없음', () => {
  it('계획 단계가 있으면 위임·작업 행보다 먼저', () => {
    expect(workLogKey({ work: ref({ id: 'w', delegationId: 'd', planStepId: 's83' }) })).toEqual({ kind: 'step', planStepId: 's83' });
  });
  it('단계가 없으면 위임', () => {
    expect(workLogKey({ work: ref({ id: 'w', delegationId: 'd' }) })).toEqual({ kind: 'delegation', delegationId: 'd' });
  });
  it('작업 행만 있으면 작업 행', () => {
    expect(workLogKey({ work: ref({ id: 'w' }) })).toEqual({ kind: 'work', workId: 'w' });
  });
  it('모르면 일 없음', () => {
    expect(workLogKey({ work: null })).toEqual({ kind: 'none' });
  });
});

describe('groupWorkLog — 일마다 묶기', () => {
  it('같은 단계 글은 한 묶음, 묶음 안은 seq 오름차순, 늦게 움직인 일이 위, 일 없음은 맨 끝', () => {
    const rows = [
      row(5, { work: ref({ planStepId: 's83' }) }),
      row(1, { work: ref({ planStepId: 's83' }) }),
      row(2, { work: null }),
      row(3, { work: ref({ delegationId: 'd1' }) }),
      row(9, { work: null }),
      row(4, { work: ref({ id: 'w1' }) }),
    ];
    const groups = groupWorkLog(rows, ROOT);
    expect(groups.map((g) => g.key)).toEqual(['step:s83', 'work:w1', 'delegation:d1', 'none']);
    expect(groups[0]!.rows.map((r) => r.seq)).toEqual([1, 5]);
    expect(groups[0]!.lastAt).toBe(rows[0]!.createdAt);
    // 일 없음 묶음은 마지막 글(seq 9)이 가장 늦어도 맨 끝이다.
    expect(groups[3]!.rows.map((r) => r.seq)).toEqual([2, 9]);
  });

  it('머리 글과 work 칸이 아닌 글(human·null)은 넣지 않는다', () => {
    const rows = [
      row(0, { id: ROOT, work: ref({ planStepId: 's1' }) }),
      row(1, { lane: 'human', work: ref({ planStepId: 's1' }) } as Partial<WorkLogRow>),
      row(2, { lane: null, work: ref({ planStepId: 's1' }) } as Partial<WorkLogRow>),
      row(3, { work: ref({ planStepId: 's1' }) }),
    ];
    const groups = groupWorkLog(rows, ROOT);
    expect(groups).toHaveLength(1);
    expect(groups[0]!.rows.map((r) => r.seq)).toEqual([3]);
  });

  it('글이 없으면 빈 목록, 넘긴 배열은 고치지 않는다', () => {
    expect(groupWorkLog([], ROOT)).toEqual([]);
    const rows = [row(2, { work: null }), row(1, { work: null })];
    groupWorkLog(rows, ROOT);
    expect(rows.map((r) => r.seq)).toEqual([2, 1]);
  });
});

describe('chatFeed — 채팅 창 글 고르기', () => {
  it('work 칸 글만 빼고, 머리·human·칸 없는 글(null·옛 서버)은 남긴다(서버 규칙 4)', () => {
    const rows = [
      { id: ROOT, lane: 'work' },
      { id: 'a', lane: 'human' },
      { id: 'b', lane: 'work' },
      { id: 'c', lane: null },
      { id: 'd' },
    ] as Array<Pick<MessageRow, 'id'> & { lane?: string | null }>;
    expect(chatFeed(rows, ROOT).map((r) => r.id)).toEqual([ROOT, 'a', 'c', 'd']);
  });
  it('머리를 모르면(null) work 글은 다 뺀다', () => {
    expect(chatFeed([{ id: 'x', lane: 'work' }, { id: 'y', lane: 'human' }], null).map((r) => r.id)).toEqual(['y']);
  });
});

describe('groupAssignee — 묶음 머리 이름은 담당(designer n5)', () => {
  const deleg = { kind: 'delegation', delegation: { to: ['mate'], open: [], unreachable: [] } };
  it('피드 work.assigneeId 가 있으면 그 값이 먼저', () => {
    const rows = [row(1, { authorId: 'boss', meta: deleg }), row(2, { authorId: 'mate', work: ref({ id: 'w', assigneeId: 'acc-mate' }) })];
    expect(groupAssignee(rows)).toEqual({ accountId: 'acc-mate' });
  });
  it('없으면 위임 글의 받는 이(to) — 첫 글 작성자(위임한 쪽)가 아니다', () => {
    const rows = [row(1, { authorId: 'boss', meta: deleg }), row(2, { authorId: 'mate', meta: {} })];
    expect(groupAssignee(rows)).toEqual({ handle: 'mate' });
  });
  it('위임 글이 없으면 위임 글이 아닌 첫 글의 작성자', () => {
    expect(groupAssignee([row(1, { authorId: 'mate', meta: {} })])).toEqual({ accountId: 'mate' });
  });
  it('아무것도 모르면 null', () => {
    expect(groupAssignee([])).toBeNull();
    expect(groupAssignee([row(1, { authorId: '', meta: {} })])).toBeNull();
  });
  it('readWorkRef 는 assigneeId 를 있을 때만 싣는다', () => {
    expect(readWorkRef({ work: { id: 'w', assigneeId: 'a' } })).toEqual({ id: 'w', delegationId: null, planStepId: null, assigneeId: 'a' });
    expect(readWorkRef({ work: { assigneeId: 'a' } })).toBeNull();
  });
});

describe('firstLineOf — 첫 줄 자르기', () => {
  it('빈 줄을 건너뛰고 60자에서 자른다', () => {
    expect(firstLineOf('\n  \n 첫 줄 \n둘째')).toBe('첫 줄');
    expect(firstLineOf('가'.repeat(61))).toBe(`${'가'.repeat(60)}…`);
    expect(firstLineOf('')).toBe('');
  });
});

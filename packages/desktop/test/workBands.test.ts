/**
 * s127 A — 작업 칸 글을 채팅 자리의 회색 띠로 되돌린다. 결과(미리보기·사람 카드·머지·실패)는
 * 띠를 끊고 채팅 칸에 서며, 띠에는 안에 든 것의 칩, 같은 미리보기의 옛 버전은 띠 안으로,
 * 승인 표지는 답한 카드가 링크로 가리킨 결과에만, 긴 띠는 앞뒤 3줄만.
 */
import { describe, it, expect } from 'vitest';
import type { AskMeta, AttachmentRow, MessageRow } from '@harkroom/shared';
import {
  answeredResults, bandChips, bandWindow, collapseArtifactVersions, groupAgentExchanges, isResult,
  type ExchangeSlot,
} from '../src/lib/agentExchange';
import { groupProgress } from '../src/lib/progressGroup';
import { msg } from './helpers/fakeApi';

const FORGE = 'a-forge';
const CODEX = 'a-codex';
const ME = 'u-me';
const isAgent = (id: string): boolean => id === FORGE || id === CODEX;

const work = (id: string, seq: number, authorId = FORGE, extra: Partial<MessageRow> = {}): MessageRow =>
  msg(id, 'c1', seq, `work ${id}`, authorId, { lane: 'work', ...extra });

const artifactAtt = (artifactId: string, version: number, latestVersion = version): AttachmentRow => ({
  id: `att-${artifactId}-${version}`, filename: 'index.html', contentType: 'text/html', sizeBytes: 1,
  artifact: { artifactId, version, latestVersion, title: 't', summary: null, coverAttachmentId: null },
});

const preview = (id: string, seq: number, artifactId: string, version: number, latest = version): MessageRow =>
  work(id, seq, FORGE, { attachments: [artifactAtt(artifactId, version, latest)] });

const ask = (id: string, seq: number, to: AskMeta['ask']['to'], answered = false, body = '고를까?'): MessageRow => {
  const a: AskMeta['ask'] = {
    options: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }], to,
    ...(answered ? { answeredWith: 'a', answeredBy: ME } : {}),
  };
  return msg(id, 'c1', seq, body, FORGE, { lane: 'work', meta: { kind: 'ask', ask: a } as unknown as Record<string, unknown> });
};

const group = (rows: MessageRow[]): ExchangeSlot[] => groupAgentExchanges(groupProgress(rows), isAgent);
const shape = (out: ExchangeSlot[]): string[] => out.map((s) => (s.kind === 'exchange' ? `band(${s.messages.map((m) => m.id).join(',')})` : s.kind === 'message' ? s.message.id : s.kind));

describe('isResult', () => {
  it('미리보기·사람 카드·머지 줄·실패는 결과다', () => {
    expect(isResult(preview('p', 1, 'art', 1))).toBe(true);
    expect(isResult(ask('k', 1, { kind: 'human' }))).toBe(true);
    expect(isResult(work('m', 1, FORGE, { meta: { merge: { pr: 1 } } }))).toBe(true);
    expect(isResult(msg('s', 'c1', 1, 'merged', 'sys', { kind: 'system', meta: { i18n: { key: 'system.merge.merged', args: { repo: 'r', number: 1, sha: 'abc' } } } }))).toBe(true);
    expect(isResult(work('f', 1, FORGE, { meta: { kind: 'failure', failure: { reason: 'x', retryable: false } } as unknown as Record<string, unknown> }))).toBe(true);
  });
  it('보통 작업 글과 에이전트에게 온 카드는 결과가 아니다', () => {
    expect(isResult(work('w', 1))).toBe(false);
    expect(isResult(ask('k', 1, { kind: 'account', accountId: CODEX } as AskMeta['ask']['to']))).toBe(false);
  });
});

describe('groupAgentExchanges — 결과가 띠를 끊는다', () => {
  it('작업 글은 띠로 접히고 결과가 그 자리에서 둘로 가른다(시간 순서 유지)', () => {
    const out = group([work('w1', 1), work('w2', 2, CODEX), preview('p1', 3, 'art', 1), work('w3', 4), work('w4', 5, CODEX)]);
    expect(shape(out)).toEqual(['band(w1,w2)', 'p1', 'band(w3,w4)']);
  });
  it('사람에게 온 카드는 답한 뒤에도 띠 밖에 선다', () => {
    const out = group([work('w1', 1), ask('k1', 2, { kind: 'human' }, true), work('w2', 3)]);
    expect(shape(out)).toEqual(['band(w1)', 'k1', 'band(w2)']);
  });
});

describe('bandChips', () => {
  it('미리보기·머지·카드 수를 센다', () => {
    const rows = [
      preview('p1', 1, 'a1', 1), preview('p2', 2, 'a1', 2),
      work('m', 3, FORGE, { meta: { merge: { pr: 1 } } }),
      ask('k', 4, { kind: 'account', accountId: CODEX } as AskMeta['ask']['to']),
      work('w', 5),
    ];
    expect(bandChips(rows)).toEqual({ previews: 2, merges: 1, cards: 1 });
  });
});

describe('collapseArtifactVersions', () => {
  it('같은 미리보기의 옛 버전은 띠로 들어가고 최신 카드에 「v3 · 3개 버전」', () => {
    const out = group([
      preview('v1', 1, 'art', 1, 3), work('w1', 2), preview('v2', 3, 'art', 2, 3), work('w2', 4), preview('v3', 5, 'art', 3, 3),
    ]);
    const { slots, tags } = collapseArtifactVersions(out);
    expect(shape(slots)).toEqual(['band(v1,w1,v2,w2)', 'v3']);
    expect(tags.get('v3')).toEqual({ version: 3, count: 3 });
    expect(tags.has('v1')).toBe(false);
  });
  it('다른 미리보기와 한 버전짜리는 그대로다', () => {
    const out = group([preview('a', 1, 'x', 1), work('w', 2), preview('b', 3, 'y', 1)]);
    const { slots, tags } = collapseArtifactVersions(out);
    expect(shape(slots)).toEqual(['a', 'band(w)', 'b']);
    expect(tags.size).toBe(0);
  });
});

describe('answeredResults', () => {
  const isHuman = (id: string): boolean => id === ME;
  const answeredAsk = (id: string, seq: number, body: string, answeredWith: string, answeredBy = ME): MessageRow => {
    const a: AskMeta['ask'] = {
      options: [{ id: 'go', label: '이대로 가' }, { id: 'no', label: '거절' }], to: { kind: 'human' },
      answeredWith, answeredBy,
    };
    return msg(id, 'c1', seq, body, FORGE, { lane: 'work', meta: { kind: 'ask', ask: a } as unknown as Record<string, unknown> });
  };
  it('답한 카드가 링크로 가리킨 미리보기에 고른 라벨이 붙는다', () => {
    const rows = [
      preview('p1', 1, 'art', 1),
      preview('p2', 2, 'art2', 1),
      ask('k1', 3, { kind: 'human' }, true, '이 안으로 갈까? harkroom://message/p1'),
      ask('k2', 4, { kind: 'human' }, false, '이것은? harkroom://message/p2'),
    ];
    expect([...answeredResults(rows, isHuman)]).toEqual([['p1', { label: 'A' }]]);
  });
  it('거절 답은 「승인」이 아니라 고른 라벨 그대로다', () => {
    const rows = [preview('p1', 1, 'art', 1), answeredAsk('k1', 2, 'harkroom://message/p1', 'no')];
    expect(answeredResults(rows, isHuman).get('p1')).toEqual({ label: '거절' });
  });
  it('글로 답했으면 라벨 없이 「답함」만', () => {
    const rows = [preview('p1', 1, 'art', 1), answeredAsk('k1', 2, 'harkroom://message/p1', '__text__')];
    expect(answeredResults(rows, isHuman).get('p1')).toEqual({ label: null });
  });
  it('결과물이 아닌 글(보고·판정)은 링크로 가리켜도 붙지 않는다', () => {
    const report = work('r1', 1, CODEX);
    const rows = [report, answeredAsk('k1', 2, '근거: harkroom://message/r1', 'go')];
    expect(answeredResults(rows, isHuman).size).toBe(0);
  });
  it('사람이 아닌 계정의 답은 세지 않는다', () => {
    const rows = [preview('p1', 1, 'art', 1), answeredAsk('k1', 2, 'harkroom://message/p1', 'go', FORGE)];
    expect(answeredResults(rows, isHuman).size).toBe(0);
  });
});

describe('bandWindow — 긴 띠', () => {
  it('20줄 이하는 전부 보인다', () => {
    expect(bandWindow(20, null)).toEqual([[0, 20]]);
  });
  it('20줄을 넘으면 앞 3 + 뒤 3', () => {
    expect(bandWindow(30, null)).toEqual([[0, 3], [27, 30]]);
  });
  it('링크로 연 줄은 앞뒤 3줄을 함께 보인다', () => {
    expect(bandWindow(30, 15)).toEqual([[0, 3], [12, 19], [27, 30]]);
    expect(bandWindow(30, 4)).toEqual([[0, 8], [27, 30]]);
  });
});

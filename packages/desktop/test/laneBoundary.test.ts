import { describe, it, expect } from 'vitest';
import type { MessageRow } from '@harkroom/shared';
import { laneBoundaryId } from '../src/lib/laneBoundary';
import { timeRangeLabels } from '../src/lib/day';
import { msg } from './helpers/fakeApi';

const laned = (m: MessageRow, lane: 'human' | 'work' | null): MessageRow => ({ ...m, lane });

describe('옛/새 경계 줄 자리 (s350 ③)', () => {
  it('옛 글 뒤 첫 표지 글 앞에 한 번', () => {
    const rows = [msg('o1', 'c', 1, 'a', 'x'), msg('o2', 'c', 2, 'b', 'y'),
      laned(msg('n1', 'c', 3, 'c', 'x'), 'human'), laned(msg('n2', 'c', 4, 'd', 'y'), 'work'),
      msg('o3', 'c', 5, 'e', 'x')];
    expect(laneBoundaryId(rows)).toBe('n1');
  });
  it('옛 글만 있거나 처음부터 표지면 없다', () => {
    expect(laneBoundaryId([msg('o1', 'c', 1, 'a', 'x')])).toBeNull();
    expect(laneBoundaryId([laned(msg('n1', 'c', 1, 'a', 'x'), 'human'), msg('o1', 'c', 2, 'b', 'x')])).toBeNull();
    expect(laneBoundaryId([])).toBeNull();
  });
});

/** 노드 ICU 판에 따라 ko 오전·오후가 「AM/PM」으로 나온다 — 기대값도 같은 Intl 로 낸다. */
const hm = (iso: string): string => new Intl.DateTimeFormat('ko', { hour: '2-digit', minute: '2-digit' }).format(new Date(iso));
const noPeriod = (iso: string): string => new Intl.DateTimeFormat('ko', { hour: '2-digit', minute: '2-digit' })
  .formatToParts(new Date(iso)).filter((p) => p.type !== 'dayPeriod').map((p) => p.value).join('').trim();

describe('기간 이름표 (designer #2954 n3·n4)', () => {
  it('같은 오전·오후면 뒤쪽을 빼고, 다르면 둘 다 둔다', () => {
    const a = new Date('2026-01-05T00:10:00').toISOString();
    const b = new Date('2026-01-05T02:16:00').toISOString();
    const c = new Date('2026-01-05T13:00:00').toISOString();
    expect(timeRangeLabels(a, b, 'ko')).toEqual({ from: hm(a), to: '02:16' });
    expect(noPeriod(b)).toBe('02:16');
    expect(timeRangeLabels(a, c, 'ko')).toEqual({ from: hm(a), to: hm(c) });
    expect(hm(c)).not.toBe('01:00');
  });
  it('24시간을 넘으면 앞쪽에 날짜를 붙인다', () => {
    const r = timeRangeLabels(new Date('2026-01-05T01:00:00').toISOString(), new Date('2026-01-06T03:00:00').toISOString(), 'ko', new Date('2026-01-06T12:00:00'));
    expect(r.from).toContain('2026. 1. 5.');
    expect(r.to).toBe(hm(new Date('2026-01-06T03:00:00').toISOString()));
  });
});

import { describe, expect, it } from 'vitest';
import { effectiveThreadTitle, ruleTitleFromText } from '../src/lib/threadTitle';

describe('규칙 제목 — 첫 글에서 무엇을 걷어내나', () => {
  it('부른 이름과 harkroom:// 링크를 걷어낸다', () => {
    expect(ruleTitleFromText('@task_manager harkroom://message/11111111-1111-4111-8111-111111111111 스레드 자동 제목 제안'))
      .toBe('스레드 자동 제목 제안');
  });

  it('링크 사이에 낀 이름도 앞자리면 걷는다', () => {
    expect(ruleTitleFromText('@a harkroom://message/x @b, 창 제목 고쳐 줘')).toBe('창 제목 고쳐 줘');
  });

  it('문장 안의 이름은 말의 일부라 남긴다', () => {
    expect(ruleTitleFromText('배포 전에 @security 검토 받기')).toBe('배포 전에 @security 검토 받기');
  });

  it('걷어낸 뒤 빈 줄이면 다음 줄을 쓴다', () => {
    expect(ruleTitleFromText('@task_manager harkroom://message/x\n\n**로그인 버그** 원인 분석')).toBe('로그인 버그 원인 분석');
  });

  it('끝까지 걷을 것뿐이면 첫 줄 원래 모양으로 물러난다 — 빈 제목을 세우지 않는다', () => {
    expect(ruleTitleFromText('@murmur')).toBe('@murmur');
  });

  it('링크가 섞여 걷을 것뿐이면 null — 날것 링크를 제목에 세우지 않는다', () => {
    expect(ruleTitleFromText('@a harkroom://message/x')).toBeNull();
  });

  it('마크다운 링크는 글자만 남긴다', () => {
    expect(ruleTitleFromText('[이 글](harkroom://message/x) 검토 부탁')).toBe('이 글 검토 부탁');
  });

  it('줄 머리 #채널 은 남기고 `# ` 머리표만 걷는다', () => {
    expect(ruleTitleFromText('#task 채널 정리')).toBe('#task 채널 정리');
    expect(ruleTitleFromText('## 로그인 버그')).toBe('로그인 버그');
  });

  it('이모지를 반쪽으로 자르지 않는다', () => {
    const t = ruleTitleFromText('😀'.repeat(10), 5)!;
    expect(Array.from(t)).toHaveLength(5);
    expect(t).toBe('😀😀😀😀…');
  });

  it('빈 본문은 null', () => {
    expect(ruleTitleFromText('  \n ')).toBeNull();
  });

  it('길면 max 에서 자르고 … 를 단다', () => {
    const t = ruleTitleFromText('가'.repeat(100), 60)!;
    expect(t).toHaveLength(60);
    expect(t.endsWith('…')).toBe(true);
  });
});

describe('md 링크 정규식 — 되돌아가지 않는다', () => {
  it('`]` 없는 긴 `[` 줄도 금방 끝난다', () => {
    const t0 = performance.now();
    ruleTitleFromText('['.repeat(8000));
    expect(performance.now() - t0).toBeLessThan(50);
    expect(ruleTitleFromText('[a](harkroom://message/x) b')).toBe('a b');
  });
});

describe('보이는 제목 — 고르는 순서', () => {
  it('사람 > 계획판 목표 > 에이전트 > 규칙', () => {
    expect(effectiveThreadTitle({ manual: '사람', goal: '목표', agent: '에이전트', rule: '규칙' })).toEqual({ text: '사람', source: 'manual' });
    expect(effectiveThreadTitle({ manual: null, goal: '목표', agent: '에이전트', rule: '규칙' })).toEqual({ text: '목표', source: 'plan' });
    expect(effectiveThreadTitle({ goal: ' ', agent: '에이전트', rule: '규칙' })).toEqual({ text: '에이전트', source: 'agent' });
    expect(effectiveThreadTitle({ rule: '규칙' })).toEqual({ text: '규칙', source: 'rule' });
    expect(effectiveThreadTitle({})).toBeNull();
  });

  it('계획판 목표는 첫 줄만, max 에서 자른다', () => {
    expect(effectiveThreadTitle({ goal: '\n로그인 고치기\n자세한 설명' })?.text).toBe('로그인 고치기');
    expect(effectiveThreadTitle({ goal: '가'.repeat(100) }, 60)?.text).toHaveLength(60);
  });
});

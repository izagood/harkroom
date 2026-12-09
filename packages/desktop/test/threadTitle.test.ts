import { describe, expect, it } from 'vitest';
import { ruleTitleFromText } from '../src/lib/threadTitle';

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

  it('빈 본문은 null', () => {
    expect(ruleTitleFromText('  \n ')).toBeNull();
  });

  it('길면 max 에서 자르고 … 를 단다', () => {
    const t = ruleTitleFromText('가'.repeat(100), 60)!;
    expect(t).toHaveLength(60);
    expect(t.endsWith('…')).toBe(true);
  });
});

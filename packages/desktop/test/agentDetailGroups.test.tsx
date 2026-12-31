import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

/**
 * 에이전트 상세의 묶음(UX ⑨b, designer 사양 ⑨): **모델·Effort 는 "실행" 묶음**이다. 전에는 "권한" 묶음에 서
 * 있었다 — 바로 위 [하네스 기본값 / 이 에이전트만] 고르기(실행 묶음)와 그것이 여는 칸이 두 묶음으로 갈렸다.
 *
 * 화면 전체를 띄우는 대신 소스의 순서를 잰다 — 이 저장소가 배치 규칙을 지키는 방식이다(`accentBudget` 등).
 * 재는 것: 두 칸의 자리가 "실행" 제목 뒤이고 "권한" 제목 앞이다.
 */
const src = readFileSync(join(import.meta.dirname, '..', 'src', 'components', 'settings', 'AgentsSettings.tsx'), 'utf8');

describe('에이전트 상세 묶음 (UX ⑨b)', () => {
  it('Model·Effort 칸은 한 벌이고, 모델 절과 연결 목록 아래의 접힌 칸이 같이 쓴다', () => {
    const fields = src.indexOf('const modelFields = (');
    const group = src.indexOf('const modelGroup = (');
    expect(fields).toBeGreaterThan(0);
    for (const at of [src.indexOf('<ModelPicker'), src.indexOf("aria-label={t('agents.run.effort')}")]) {
      expect(at).toBeGreaterThan(fields);
      expect(at).toBeLessThan(group);
    }
    expect(src.indexOf('defaultModel={modelFields}')).toBeGreaterThan(group);
    // 연결마다 모델을 고르는 서버에서는 맨 위 모델 절을 그리지 않는다.
    expect(src).toContain('(!selected || !lineModels) && modelGroup');
  });

  it('모델 절은 하네스가 맨 위다 — 하네스 → 모델 → effort', () => {
    const head = src.indexOf("title={t('agents.run.modelSection.title')}");
    const harness = src.indexOf("aria-label={t('agents.run.harness')}", head);
    const fields = src.indexOf('{modelFields}', head);
    const lines = src.indexOf("title={t('agents.run.title')}");
    expect(head).toBeGreaterThan(0);
    expect(harness).toBeGreaterThan(head);
    expect(fields).toBeGreaterThan(harness);
    expect(src.indexOf("aria-label={t('agents.run.effort')}")).toBeGreaterThan(src.indexOf('<ModelPicker'));
    // 자격 목록 절은 따로 선다.
    expect(lines).toBeGreaterThan(fields);
  });
});

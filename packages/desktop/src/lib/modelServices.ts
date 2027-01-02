import { RUNNABLE_HARNESSES } from '@harkroom/shared';
import { harnessOpen } from './extraHarnesses';

/** 사람이 아는 서비스 이름. 화면은 하네스 이름을 적지 않는다(소유자 결정 2026-12-25) — 이름을 모르는 것만 그대로 둔다. */
const SERVICE_NAME: Record<string, string> = { 'claude-code': 'Claude', codex: 'ChatGPT', grok: 'Grok' };

export interface ModelService { harness: string; name: string }

/** 모델을 고를 때 갈라 보일 서비스들. 고른 모델은 그 서비스로 일할 때 쓰이므로 하네스와 짝이다. */
export function modelServices(extraOn: boolean): ModelService[] {
  return RUNNABLE_HARNESSES.filter((h) => harnessOpen(h, extraOn)).map((harness) => ({ harness, name: modelServiceName(harness) }));
}

export function modelServiceName(harness: string): string {
  return SERVICE_NAME[harness] ?? harness;
}

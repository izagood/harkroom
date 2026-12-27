import { harnessName } from './ExecKeyForms';

/** 사람이 아는 서비스 이름 — 구독 계정은 하네스가 아니라 이 이름으로 부른다. 모르는 것은 하네스 이름 그대로다. */
const SERVICE_NAMES: Record<string, string> = { 'claude-code': 'Claude', codex: 'ChatGPT' };
export const serviceName = (harness: string): string => SERVICE_NAMES[harness] ?? harnessName(harness);

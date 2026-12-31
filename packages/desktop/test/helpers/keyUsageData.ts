/** `GET /accounts/me/key-usage` 의 가짜 답. 이름·수치는 모두 지어낸 것이다. 지금은 한국 시간 2026-12-31 14:30. */
export const NOW = '2026-12-31T05:30:00Z';
/** 한국 시간 `12-30 09:12` → ISO. */
export const kst = (at: string): string => new Date(`2026-${at.replace(' ', 'T')}:00+09:00`).toISOString();
export const model = (name: string | null, input: number, output: number, o: Record<string, unknown> = {}) => ({ model: name, input, output, cacheRead: 0, cacheWrite: 0, turns: 3, lastUsedAt: kst('12-31 13:35'), ...o });
export const usageKey = (credentialId: string, models: unknown[], o: Record<string, unknown> = {}) => ({ credentialId, name: 'x', deleted: false, lastUsedAt: kst('12-31 14:02'), turns: 5, turnsWithoutTokens: 0, models, ...o });
export const goneKey = (credentialId: string, at: string, models: unknown[]) => usageKey(credentialId, models, { name: null, deleted: true, lastUsedAt: kst(at), turnsWithoutTokens: null });
const FROM: Record<number, string> = { 1: '2026-12-31', 7: '2026-12-25', 30: '2026-12-02' };
export const keyUsage = (days: number, keys: unknown[], o: Record<string, unknown> = {}) => ({
  enabled: true, days, from: FROM[days], to: '2026-12-31', timeZone: 'Asia/Seoul', countedSince: '2026-11-20', deletedKeyUsedRecently: false, keys, now: NOW, ...o,
});

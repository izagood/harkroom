import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { ProviderUsageBars } from '../src/components/settings/ProviderUsageBars';
import { timeZoneName, timeZoneOffset } from '../src/lib/timeZoneName';
import { timeZones } from '../src/lib/memoryCleanupSettings';
import { translator } from '../src/i18n';

afterEach(cleanup);
const win = (usedPercent: number) => ({ usedPercent, resetsAtMs: null });

describe('한도 막대', () => {
  it('90%부터 「!」가 함께 서고, 모델별 창의 이름에 영어 weekly 가 남지 않는다', () => {
    render(<ProviderUsageBars nowMs={0} usage={{ account: 'a', session: win(89), weekly: win(94), extra: [{ label: 'Fable weekly', window: win(10) }], fetchedAtMs: 1 } as never} />);
    const bars = screen.getAllByTestId('provider-usage-bar');
    expect(bars.map((b) => b.textContent)).toEqual([expect.not.stringContaining('!'), expect.stringContaining('! 94%'), expect.not.stringContaining('!')]);
    expect(bars[2]!.textContent).toContain(translator('en')('providerUsage.modelWeekly', { model: 'Fable' }));
    expect(translator('ko')('providerUsage.modelWeekly', { model: 'Fable' })).toBe('Fable 주간');
  });
});

describe('시간대 이름', () => {
  it('도시 이름으로 적고, 모르는 도시는 이름의 끝 조각을 쓴다', () => {
    const ko = translator('ko');
    expect(timeZoneName('Asia/Seoul', ko)).toBe('서울 시간');
    expect(timeZoneName('America/Argentina/Buenos_Aires', ko)).toBe('Buenos Aires 시간');
    expect(timeZoneName('UTC', ko)).toBe('UTC');
    expect(timeZoneOffset('Asia/Seoul', 0)).toBe('GMT+9');
    expect(timeZoneOffset('Asia/Seol', 0)).toBe('');
    // `Etc/GMT-10` 은 GMT+10 이다 — 이름의 부호를 그대로 읽으면 거꾸로 보인다.
    expect(['Etc/GMT-10', 'Etc/GMT+3', 'Etc/GMT', 'Etc/GMT0'].map((z) => timeZoneName(z, ko))).toEqual(['GMT+10', 'GMT-3', 'GMT', 'GMT']);
    expect(timeZones().filter((z) => z.startsWith('Etc/GMT'))).toEqual([]);
  });
});

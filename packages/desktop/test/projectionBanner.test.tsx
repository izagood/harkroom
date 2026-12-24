// 투영 고장을 **화면 위쪽 띠**로 옮긴다(#488 A3-a).
//
// 문서의 진단: 이 오류가 사이드바 `ACTIVE WORK` 에서 **"설정 오류를 작업으로 그리고"**
// 있었다. 그 칸은 "지금 무슨 일이 벌어지는가"를 말하는 자리인데 거기 앉은 것은 일이
// 아니라 고장이었고, 고치는 동작도 그 좁은 칸에 들어가지 못했다.
//
// **이 파일이 가장 신경 쓰는 것은 네 사정을 뭉개지 않는 것이다**(`docs/design.md` §4).
// 빈 목록 하나가 ① 꺼짐 ② 멈춤 ③ 못 읽음 ④ 정말 없음 을 뭉갤 수 있고, 그러면
// 도그푸딩 중에 투영이 끊긴 것을 **아무도 모른다** — 화면이 평소와 똑같기 때문이다.
import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import type { ProjectionStatus } from '@harkroom/shared';
import { useActiveStore } from '../src/state/communities';
import type { SectionId } from '../src/components/settings/sections';
import { ProjectionBanner } from '../src/components/ProjectionBanner';
import { projectionBanner } from '../src/lib/projectionBanner';
import { usePrefsStore } from '../src/state/prefsStore';
import { translator } from '../src/i18n';

// 위 `beforeEach` 가 앱 언어를 `ko` 로 고정하므로, 판정 함수를 **직접** 부르는 자리도
// 같은 언어의 번역기를 넘긴다 — 화면을 지나는 축과 안 지나는 축이 다른 언어를 재면
// 그 둘이 서로를 검증하지 못한다.
const ko = translator('ko');

const status = (over: Partial<ProjectionStatus>): ProjectionStatus => ({
  state: 'ok', configured: true, lastPolledAt: Date.now(), lastError: null, ...over,
} as ProjectionStatus);

beforeEach(() => {
  useActiveStore.getState().reset();
  localStorage.clear(); // "나중에" 는 기기에 남는다(UX ②) — 테스트끼리 새지 않게.
  // **언어를 고정한다**(`#619` 후속으로 `N분 전` 이 앱 언어를 따른다). 이 파일이 재는 것은
  // 네 사정을 뭉개지 않는가이지 그 문구의 언어가 아니다.
  usePrefsStore.getState().setLocale('ko');
});
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
});

const mount = (props: { onOpenSettings?: (section?: SectionId) => void } = {}) =>
  render(<ProjectionBanner onOpenSettings={props.onOpenSettings} />);

describe('띠가 서는 사정', () => {
  it('투영이 꺼져 있으면 선다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    mount();
    expect(screen.getByTestId('strip-projection-unconfigured')).toBeTruthy();
  });

  it('멈췄으면 선다 — 언제부터인지 함께 말한다', () => {
    useActiveStore.getState().set({
      projectionStatus: status({ state: 'stalled', lastPolledAt: Date.now() - 10 * 60_000 }),
    });
    mount();
    expect(screen.getByTestId('strip-projection-stalled').textContent).toContain('10분 전부터');
  });

  /**
   * 폴링을 한 번도 못 했으면 **"N분 전"이라고 말할 수 없다.** 모르는 것을 숫자로
   * 꾸미면 화면이 없는 사실을 주장한다.
   */
  it('한 번도 못 폴링했으면 시간을 지어내지 않는다', () => {
    useActiveStore.getState().set({
      projectionStatus: status({ state: 'stalled', lastPolledAt: null }),
    });
    mount();
    const t = screen.getByTestId('strip-projection-stalled').textContent ?? '';
    expect(t).toContain('언제부터인지 알 수 없지만');
    expect(t).not.toMatch(/\d+분 전/);
  });

  it('멈춤에는 서버의 고정 영어 문구를 붙이지 않는다', () => {
    useActiveStore.getState().set({
      projectionStatus: status({ state: 'stalled', lastPolledAt: null, lastError: 'avcs read failed (see server log)' }),
    });
    mount();
    expect(screen.getByTestId('strip-projection-stalled').textContent).not.toContain('avcs read failed');
  });

  it('정상이면 아무것도 그리지 않는다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'ok' }) });
    const { container } = mount();
    expect(container.firstChild).toBeNull();
  });

  /**
   * **'확인하는 중'은 띠로 세우지 않는다.** 앱을 켤 때마다 잠깐 뜨는 띠는 정보가 아니라
   * 깜빡임이고, 그 사이 화면이 한 줄 밀린다. 그 사정은 `LeasePanel` 안에서만 말한다.
   */
  it('아직 모르는 것은 띠로 세우지 않는다 — 그러나 판정 자체는 남는다', () => {
    useActiveStore.getState().set({ projectionStatus: null, projectionStatusError: null });
    const { container } = mount();
    expect(container.firstChild).toBeNull();
    // 사정이 사라진 것이 아니다 — 세우지 않을 뿐이다(`LeasePanel` 이 이것을 쓴다).
    const b = projectionBanner({ status: null, error: null, ago: () => '방금', t: ko });
    expect(b?.testid).toBe('projection-unknown');
    expect(b?.strip).toBe(false);
  });
});

describe('네 사정을 뭉개지 않는다', () => {
  /**
   * **못 읽은 것이 먼저다.** 마지막으로 성공한 상태가 남아 있어도 그것은 지금의
   * 사실이 아니므로, 지금 못 읽고 있다는 것을 먼저 말한다.
   */
  it('못 읽는 중이면 남아 있던 정상 상태보다 그것을 먼저 말한다', () => {
    useActiveStore.getState().set({
      projectionStatus: status({ state: 'ok' }),
      projectionStatusError: '네트워크가 끊겼다',
    });
    mount();
    expect(screen.getByTestId('strip-projection-unreadable')).toBeTruthy();
  });

  it('못 읽음은 고장색(danger)이고 꺼짐·멈춤은 주의색(warning)이다', () => {
    useActiveStore.getState().set({ projectionStatusError: 'x' });
    mount();
    expect(screen.getByTestId('strip-projection-unreadable').className).toContain('danger');
    cleanup();

    useActiveStore.getState().reset();
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    mount();
    expect(screen.getByTestId('strip-projection-unconfigured').className).toContain('warning');
  });

  /**
   * **강조색을 쓰지 않는다**(문서: "급한 일과 고장이 같은 색이면 둘 다 안 보인다").
   * 강조색은 나를 막는 말에만 쓰는 색이다(규칙 04).
   */
  it('강조색을 쓰지 않는다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    mount();
    expect(screen.getByTestId('strip-projection-unconfigured').className).not.toContain('accent');
  });
});

describe('고치는 문과 닫기', () => {
  it('고치는 동작이 띠 안에 붙는다', () => {
    const onOpenSettings = vi.fn();
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    mount({ onOpenSettings });
    fireEvent.click(screen.getByTestId('projection-open-settings'));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  /**
   * **띠는 갈 곳을 지목해야 한다.** `onClick={onOpenSettings}` 로 두면 React 가 첫 인자로
   * `MouseEvent` 를 넘기고, 그 객체가 `App` 에서 `section` 자리에 앉아 설정 화면의 모든
   * 분기를 거짓으로 만든다 — 사용자가 본 것이 그것이다: 설정을 열면 **아무것도 없다**.
   * 그래서 이 회귀선은 "불렸다"가 아니라 **"무엇으로 불렸나"** 를 묻는다.
   */
  it('갈 곳을 지목해서 연다 — 이벤트 객체를 흘리지 않는다', () => {
    const onOpenSettings = vi.fn();
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    mount({ onOpenSettings });
    fireEvent.click(screen.getByTestId('projection-open-settings'));
    expect(onOpenSettings).toHaveBeenCalledWith('integrations');
  });

  it('열 수 없는 사람에게는 그 문을 그리지 않는다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    mount();
    expect(screen.queryByTestId('projection-open-settings')).toBeNull();
  });

  it('닫으면 사라진다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    const { container } = mount();
    fireEvent.click(screen.getByTestId('projection-dismiss'));
    expect(container.firstChild).toBeNull();
  });

  /**
   * **닫기는 사정별이다.** 꺼진 것을 닫아 뒀는데 그 뒤 투영이 멈추면 그것은 다른
   * 사실이므로 띠가 다시 선다 — 한 번 닫은 것으로 이후의 모든 고장을 덮으면 닫기가
   * 곧 **알림 끄기**가 된다.
   */
  it('다른 사정이 생기면 다시 선다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    mount();
    fireEvent.click(screen.getByTestId('projection-dismiss'));
    cleanup();

    // 사정이 바뀐다: 꺼짐 → 멈춤. 닫아 둔 열쇠와 다르므로 다시 서야 한다.
    useActiveStore.getState().set({
      projectionStatus: status({ state: 'stalled', lastPolledAt: Date.now() - 60_000 }),
    });
    mount();
    expect(screen.getByTestId('strip-projection-stalled')).toBeTruthy();
  });

  /**
   * **"나중에" 는 꺼짐만 이 기기에 남긴다**(UX ②). 스토어를 새로 세워도(= 앱을 다시 켜도)
   * 꺼짐 띠는 다시 안 선다. 멈춤은 남기지 않는다 — 지금 벌어진 고장까지 기억하면 "나중에"
   * 가 곧 알림 끄기가 된다.
   */
  it('꺼짐의 "나중에" 는 다시 켜도 남고, 멈춤의 닫기는 남지 않는다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false }) });
    mount();
    fireEvent.click(screen.getByTestId('projection-dismiss'));
    cleanup();
    useActiveStore.getState().set({ projectionBannerDismissed: null });
    const again = mount();
    expect(again.container.firstChild).toBeNull();
    cleanup();

    useActiveStore.getState().set({
      projectionStatus: status({ state: 'stalled', lastPolledAt: Date.now() - 60_000 }),
      projectionBannerDismissed: null,
    });
    mount();
    fireEvent.click(screen.getByTestId('projection-dismiss'));
    cleanup();
    useActiveStore.getState().set({ projectionBannerDismissed: null });
    mount();
    expect(screen.getByTestId('strip-projection-stalled')).toBeTruthy();
  });
});

/**
 * **띠와 사이드바가 같은 말을 두 번 하지 않는다**(#489 의 결함, 실측 2026-09-07).
 *
 * `projectionBanner` 가 `strip` 을 내는데 `LeasePanel` 이 그 값을 안 봐서, 화면 위쪽
 * 띠와 사이드바가 **글자까지 같은 문구**를 함께 세우고 있었다. 사용자가 화면에서
 * 먼저 발견했다 — 판정 함수를 공유해 놓고 그 결과의 한 필드를 안 쓴 것이라 어느
 * 테스트도 잡지 못했다.
 *
 * 지우는 것은 답이 아니다. 두 자리가 말해야 하는 것이 **다른 사실**이다:
 * 띠는 "고장났다"를, 이 줄은 "이 목록을 믿을 수 없다"를 말한다.
 */
describe('띠와 사이드바가 다른 말을 한다', () => {
  /**
   * **더 좁혀졌다**(문서 4 · 실측 2026-09-07). 처음에는 문장만 갈랐는데, 사용자가 앱에서
   * 보니 **같은 주의색 경고 둘이 나란히** 서 있었다 — 문장이 다른 것은 읽어야 알고 눈에는
   * 중복이다. 그래서 빈 목록에서는 그 줄을 **아예 세우지 않는다**.
   *
   * 남은 리스가 있을 때만 예외다: 띠는 "고장났다"만 말하고 **이 목록이 낡았다**는 말은
   * 하지 않으므로, 그때는 한 줄이 필요하다(`leasePanel.test.tsx` 가 그 자리를 잰다).
   */
  it('띠가 말하는 사정은 빈 목록에서 되풀이하지 않는다', async () => {
    const { LeasePanel } = await import('../src/components/LeasePanel');
    useActiveStore.getState().set({
      projectionStatus: status({ state: 'unconfigured', configured: false }),
      leases: [],
    });
    render(<LeasePanel />);
    expect(screen.queryByTestId('projection-unconfigured')).toBeNull();
  });

  /**
   * **띠가 안 서는 사정은 여기서만 말한다.** '확인하는 중'은 띠로 세우지 않으므로
   * (`strip: false`) 이 줄이 유일한 자리다 — 여기서도 뭉개면 그 사정이 화면에서 사라진다.
   */
  it("'확인하는 중'은 사이드바가 원래대로 말한다", async () => {
    const { LeasePanel } = await import('../src/components/LeasePanel');
    useActiveStore.getState().set({ projectionStatus: null, projectionStatusError: null });
    render(<LeasePanel />);
    expect(screen.getByTestId('projection-unknown').textContent).toContain('확인하는 중');
  });
});

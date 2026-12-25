import { vi } from 'vitest';

/** jsdom 은 배치를 재지 않는다 — 요소 폭을 정해 준다(`useElementWidth`). 되돌리기는 `vi.restoreAllMocks`·`unstubAllGlobals`. */
export function stubPaneWidth(width: number): void {
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} });
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(width);
}

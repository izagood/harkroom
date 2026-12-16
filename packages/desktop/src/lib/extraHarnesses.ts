import { EXTRA_HARNESSES, RUNNABLE_HARNESSES } from '@harkroom/shared';

import { useActiveStore } from '../state/communities';

/** 지금 안 쓰는 하네스(opencode·kilo·pi·omp)를 이 서버가 열어 두었는가. 칸이 없는 옛 서버·아직 못 받은 때는 꺼짐이다. */
export function useExtraHarnesses(): boolean {
  return useActiveStore((s) => s.serverVersion?.extraHarnesses === true);
}

/** 플래그가 `extraOn` 일 때 고를 수 있는가. */
export function harnessOpen(harness: string, extraOn: boolean): boolean {
  return extraOn || !(EXTRA_HARNESSES as readonly string[]).includes(harness);
}

/**
 * 하네스 선택지. 꺼진 하네스는 빼되, **지금 값이 그것이면 남기고 `off` 를 단다** — 화면이 다른 하네스인 척하지 않는다.
 */
export function harnessChoices(current: string | null, extraOn: boolean): { value: string; off: boolean }[] {
  return RUNNABLE_HARNESSES
    .filter((h) => harnessOpen(h, extraOn) || h === current)
    .map((h) => ({ value: h, off: !harnessOpen(h, extraOn) }));
}

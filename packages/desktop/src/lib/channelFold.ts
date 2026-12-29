import { MIN_CHANNEL_WIDTH, MIN_TERMINAL_WIDTH, MIN_THREAD_WIDTH } from './prefs';

/**
 * 스레드를 연 채로 채널 칸에 최소 폭(`MIN_CHANNEL_WIDTH`)을 남길 수 없는가. 남길 수 없으면 채널 칸을 접고 스레드만 보인다 —
 * 그대로 두면 스레드가 자기 최소 폭을 지키느라 채널을 150px 까지 밀어 이름과 탭이 잘렸다.
 *
 * 사람이 고른 스레드 폭이 아니라 **줄 폭과 최소 폭들**로만 정한다: 고른 폭은 채널의 몫을 남기고 스스로 줄어들고
 * (`paneMaxWidth`), 줄 폭은 접어도 그대로라 접힘과 펴짐이 되풀이되지 않는다. 폭은 CSS px 이라 글자 크기(웹뷰 배율)를
 * 키우면 줄이 그만큼 좁게 재져 같은 규칙이 든다.
 *
 * `rowWidth` 를 모르면(첫 그리기) 접지 않는다.
 */
export function foldsChannel({ rowWidth, threadShown, terminalShown }: {
  rowWidth: number | null; threadShown: boolean; terminalShown: boolean;
}): boolean {
  if (!rowWidth || !threadShown) return false;
  return rowWidth < MIN_CHANNEL_WIDTH + MIN_THREAD_WIDTH + (terminalShown ? MIN_TERMINAL_WIDTH : 0);
}

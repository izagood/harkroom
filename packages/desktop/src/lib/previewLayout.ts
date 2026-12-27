/**
 * **채널 본문의 카드로 연** 미리보기가 떠 있는 동안 무엇을 접나(designer 수정 1, #1069). 내용 칸은 둘 — 채널 + 미리보기다:
 * 스레드와 터미널을 잠시 접는다. 상태는 건드리지 않으므로 미리보기를 닫으면 접었던 칸이 그대로 돌아온다.
 * 스레드 안 카드는 여기 오지 않는다 — 스레드의 옆 칸(`ThreadSide`)이 그린다.
 *
 * 왜: 셋을 나란히 두면 1440px 창에서 채널 칸이 ~70px 로 짓눌렸다(레일+사이드바 330 + 스레드 711 + 미리보기 640).
 */
export interface PreviewLayout {
  hideThread: boolean;
  hideTerminal: boolean;
}

export function previewLayout(previewFrom: 'channel' | 'thread' | null): PreviewLayout {
  const fromChannel = previewFrom === 'channel';
  return { hideThread: fromChannel, hideTerminal: fromChannel };
}

/** 이 터미널을 스레드의 옆 칸이 그리나 — 그 스레드가 열려 있을 때다. 아니면 터미널이 제 칸으로 선다. */
export function terminalInThread(target: { threadRootId: string } | null, threadRootId: string | null): boolean {
  return target !== null && target.threadRootId === threadRootId;
}

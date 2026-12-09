import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from 'react';
import type { AttachmentRow } from '@harkroom/shared';
import { useActiveStore } from './communities';
import { getController, type OpenThreadOpts } from './controller';

/**
 * **이 창이 보고 있는 것**(채널·스레드 새 창, 완료 조건 ②).
 *
 * 스토어의 `activeChannelId`·`threadRootId` 는 **메인 창의** 자리다. 새 창은 스토어를 메인과
 * 같이 쓰지만(`lib/appWindows.ts` — 연결·알림이 하나여야 한다) 보는 자리는 따로 가진다:
 * 스레드 창은 그 스레드 하나, 채널 창은 그 채널과 **자기 스레드 패널**(W4)이다.
 *
 * 그래서 채널·스레드를 그리는 화면(`ChannelPane`·`ThreadPanel`·`TypingLine`·`MessageItem` 의
 * 「스레드 열기」)은 스토어가 아니라 이 컨텍스트를 읽는다. 공급자가 없으면 메인 창이다 —
 * 지금까지와 한 글자도 다르지 않게 스토어를 읽고 컨트롤러를 부른다.
 */
export type WindowKind = 'main' | 'thread' | 'channel';

export interface WindowView {
  kind: WindowKind;
  /**
   * 이 창의 키(`lib/appWindows` 의 `appWindowKey`). 메인은 `null` 이다. 강조·계획 단계 초점이 **어느 창의 것인지**
   * 가르는 값이다(스토어 `highlightIn`·`planFocus.window`).
   */
  windowKey: string | null;
  channelId: string | null;
  threadRootId: string | null;
  /**
   * 「새 메시지」 구분선(C5: 창마다 연 시점에 고정). 메인은 스토어의 `dividerSeq` 를 쓰므로 비워 둔다.
   * 새 창은 열 때의 읽음 위치를 얼려 여기에 싣는다.
   */
  dividerSeq?: number;
  /**
   * 스레드 패널 폭을 **이 창이** 쥘 때(채널 창, designer #1174). 없으면 메인처럼 `paneStorage` 를 쓴다.
   * `reserveLeft` 는 채널 열에 남길 최소 폭이다.
   */
  pane?: { width: number; min: number; reserveLeft: number; onWidth(next: number): void };
  /**
   * **이 창의** 미리보기(아티팩트) 패널. 새 창은 자기 것을 쥔다 — 없으면(메인) 스토어의 `artifactPreview` 다.
   * 새 창 안의 카드를 눌렀는데 메인 창에 열리던 것(2026-12-03 소유자 신고)이 이것이 없어서였다:
   * 카드는 스토어에 적고, 스토어 값은 메인 `Workspace` 의 패널만 그렸다.
   */
  preview?: WindowPreview;
  /** 이 창에서 스레드를 연다. 채널 창이면 자기 패널(W4), 메인이면 지금까지대로. */
  openThread(rootId: string, opts?: OpenThreadOpts): void;
  /** 이 창의 스레드를 닫는다. 스레드 창이면 창을 닫는다. */
  closeThread(): void;
  /**
   * 이 창에서 누른 메시지 링크(`harkroom://message/<id>`)로 간다. **누른 창만 움직인다**(2026-12-09 소유자 신고:
   * 새 창에서 누르면 메인도 같이 옮겨 갔다 — 링크가 창을 가리지 않고 메인 `controller.openMessage` 를 불렀고,
   * 강조도 스토어 하나라 같은 글을 띄운 모든 창이 그 줄로 갔다). 메인은 지금까지대로 `openMessage` 다.
   */
  openMessage(messageId: string): Promise<void>;
}

export type PreviewFrom = 'channel' | 'thread';

/** 창 하나의 미리보기 자리 — 무엇을 열었고(어느 칸의 카드에서) 어떻게 열고 닫나. */
export interface WindowPreview {
  attachment: AttachmentRow | null;
  from: PreviewFrom | null;
  /**
   * `expanded` 는 창 전체(⤢)로 바로 연다 — 글 안 뷰어의 [크게 보기]. 창 전체는 메인 창에만 있어서 새 창은 이 값을
   * 보지 않고 자기 패널에 연다(새 창은 창 자체를 키우면 된다, `ArtifactPreview` 의 ⤢ 주석).
   */
  open(attachment: AttachmentRow, from: PreviewFrom, opts?: { expanded?: boolean }): void;
  close(): void;
}

const WindowViewContext = createContext<WindowView | null>(null);

export function WindowViewProvider({ value, children }: { value: WindowView; children: ReactNode }) {
  return <WindowViewContext.Provider value={value}>{children}</WindowViewContext.Provider>;
}

/** 메인 창의 자리 — 스토어 그대로다. 공급자가 없을 때 쓴다. */
const MAIN_ACTIONS = {
  windowKey: null,
  openMessage: (messageId: string) => getController().openMessage(messageId),
  // 인자를 그대로 넘긴다 — `opts` 가 없을 때 `undefined` 를 덧붙이지 않는다(호출 모양이 예전과 같다).
  openThread: (...args: [rootId: string, opts?: OpenThreadOpts]) => { void getController().openThread(...args); },
  closeThread: () => { getController().closeThread(); },
};

export function useWindowView(): WindowView {
  const provided = useContext(WindowViewContext);
  // 훅 순서를 지키려고 공급자가 있어도 구독한다. 값은 둘 다 원시값이라 다시 그리는 일이 늘지 않는다.
  const channelId = useActiveStore((s) => s.activeChannelId);
  const threadRootId = useActiveStore((s) => s.threadRootId);
  const main = useMemo<WindowView>(
    () => ({ kind: 'main', channelId, threadRootId, ...MAIN_ACTIONS }),
    [channelId, threadRootId],
  );
  return provided ?? main;
}

const MAIN_PREVIEW_ACTIONS = {
  open: (attachment: AttachmentRow, from: PreviewFrom, opts?: { expanded?: boolean }) => {
    // 펼치기 요청이 없으면 예전 호출 모양 그대로(인자 둘) — 시험의 `toHaveBeenCalledWith` 가 갈리지 않게.
    if (opts?.expanded) getController().openArtifactPreview(attachment, from, { expanded: true });
    else getController().openArtifactPreview(attachment, from);
  },
  close: () => { getController().closeArtifactPreview(); },
};

/**
 * 이 창의 미리보기 자리. 새 창이 자기 것을 쥐었으면 그것, 아니면 메인(스토어) — 메인은 지금까지와 같은 컨트롤러를 부른다.
 */
export function useWindowPreview(): WindowPreview {
  const provided = useContext(WindowViewContext)?.preview;
  const attachment = useActiveStore((s) => s.artifactPreview);
  const from = useActiveStore((s) => (s.artifactPreview ? s.artifactPreviewFrom ?? 'channel' : null));
  const main = useMemo<WindowPreview>(() => ({ attachment, from, ...MAIN_PREVIEW_ACTIONS }), [attachment, from]);
  return provided ?? main;
}

/** 새 창이 쥘 미리보기 자리(창 안 상태). 같은 첨부를 다시 누르면 그대로 둔다 — 메인 `openArtifactPreview` 와 같다. */
export function useLocalPreview(): WindowPreview {
  const [state, setState] = useState<{ attachment: AttachmentRow; from: PreviewFrom } | null>(null);
  const open = useCallback((attachment: AttachmentRow, from: PreviewFrom) => setState({ attachment, from }), []);
  const close = useCallback(() => setState(null), []);
  return useMemo(() => ({ attachment: state?.attachment ?? null, from: state?.from ?? null, open, close }), [state, open, close]);
}

/** 이 창의 키 — 메인은 `null`. */
export function useWindowKey(): string | null {
  return useContext(WindowViewContext)?.windowKey ?? null;
}

/**
 * 이 창의 강조된 메시지 id. 다른 창이 건 강조는 보지 않는다(`highlightIn`) — 메인에서 누른 링크가 같은 스레드를
 * 띄운 새 창까지 스크롤시키지 않고, 새 창에서 누른 링크가 메인을 움직이지 않는다.
 */
export function useHighlightedId(): string | null {
  const key = useWindowKey();
  return useActiveStore((s) => (s.highlightIn === key ? s.highlightedMessageId : null));
}

/** 그 메시지가 이 창에서 강조됐는가 — 줄마다 부르는 자리(`MessageItem`)는 불리언만 구독한다. */
export function useIsHighlighted(messageId: string): boolean {
  const key = useWindowKey();
  return useActiveStore((s) => s.highlightIn === key && s.highlightedMessageId === messageId);
}

/** 메인 창인가 — 메인에만 있는 것(이력·뒤로 가기·사이드바)을 가를 때. */
export function useIsMainWindow(): boolean {
  return useContext(WindowViewContext) === null;
}

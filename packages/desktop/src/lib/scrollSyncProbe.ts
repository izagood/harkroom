/**
 * 화면 쪽 스크롤 위치 읽기와 진단 기록 — 데스크톱 앱(macOS)에만 있다. Rust `scroll_sync.rs` 의 짝이다.
 *
 * 넘기는 것은 숫자와 정해진 이름뿐이다. 기록은 이 기기의 로그 폴더에만 남고 서버로 가지 않는다.
 */
import type { ScrollPane, ScrollWriter } from './scrollResync';

/** 한 번 멈출 때의 기록. 위치는 CSS px. `After` 는 맞췄을 때만 있고, 다시 굴려 못 쟀으면 null 이다. */
export interface ScrollSyncEntry {
  pane: ScrollPane;
  writer: ScrollWriter | null;
  resynced: boolean;
  webBefore: number;
  uiBefore: number;
  webAfter: number | null;
  uiAfter: number | null;
}

export interface ScrollProbe {
  read(el: HTMLElement): Promise<number | null>;
  log(entry: ScrollSyncEntry): void;
}

type Invoke = (cmd: string, args: Record<string, unknown>) => Promise<unknown>;

/** 읽을 길이 없으면(브라우저·모바일·새 창) null. 새 창의 상자는 메인 웹뷰의 스크롤 트리에 없다. */
export function nativeScrollProbe(el: HTMLElement): ScrollProbe | null {
  const invoke = (globalThis as { __TAURI_INTERNALS__?: { invoke?: Invoke } }).__TAURI_INTERNALS__?.invoke;
  if (typeof invoke !== 'function' || el.ownerDocument !== document) return null;
  return {
    async read(box) {
      const v = await invoke('scroll_sync_read', {
        width: box.clientWidth, height: box.clientHeight, contentHeight: box.scrollHeight,
      });
      return typeof v === 'number' ? v : null;
    },
    // 기록 실패는 화면 일이 아니다.
    log(entry) { void Promise.resolve(invoke('scroll_sync_log', { entry })).catch(() => undefined); },
  };
}

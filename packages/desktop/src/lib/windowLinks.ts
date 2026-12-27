import type { MessageRow } from '@harkroom/shared';
import { getController } from '../state/controller';
import type { WindowView } from '../state/windowView';
import { openWindow } from './windowActions';

/**
 * **새 창에서 누른 메시지 링크**(`harkroom://message/<id>`)가 갈 곳 — 누른 창만 움직인다(2026-12-09 소유자 신고).
 *
 * 예전에는 링크가 창을 가리지 않고 메인의 `controller.openMessage` 를 불렀다. 그래서 새 창에서 누르면 메인의
 * 채널·스레드가 그 글로 옮겨 갔고, 강조(`highlightedMessageId`)도 하나라 같은 스레드를 띄운 새 창까지 그 줄로 갔다
 * — 사람 눈에는 「둘 다 이동」이었다.
 *
 * - 스레드 창: 그 스레드의 글이면 이 창 안에서 그 줄로 간다.
 * - 채널 창: 그 채널의 글이면 이 창 안에서 간다 — 답글이면 이 창의 스레드 패널을 연다(메인과 같은 모양).
 * - 그 밖(다른 스레드·다른 채널): 메인을 옮기지 않고 그 글의 **스레드 창**을 열거나(이미 있으면 앞으로) 거기서 간다.
 *
 * 강조는 그 창의 키로 건다(`highlightIn`). 못 찾은 글은 `resolveMessage` 가 메인과 같은 사유로 알린다.
 */
export async function openMessageInWindow(view: WindowView, messageId: string): Promise<void> {
  const key = view.windowKey;
  if (key === null) { await getController().openMessage(messageId); return; }
  const c = getController();
  const target = await c.resolveMessage(messageId);
  if (!target) return;
  const rootId = target.threadRootId ?? target.id;
  if (view.kind === 'thread' && target.channelId === view.channelId && rootId === view.threadRootId) {
    await c.jumpInWindow(key, target, 'thread');
    return;
  }
  if (view.kind === 'channel' && target.channelId === view.channelId) {
    if (target.threadRootId) {
      view.openThread(target.threadRootId);
      await c.jumpInWindow(key, target, 'thread');
    } else {
      await c.jumpInWindow(key, target, 'channel');
    }
    return;
  }
  await openInThreadWindow(target);
}

/**
 * **새 창에서 누른 「스레드 열기」**(계획판 「연결된 스레드 열기」·「⏳ 앞」, 스레드 창의 다른 스레드 손짓) — 메인은 그대로다.
 *
 * - 채널 창이고 그 채널의 스레드면 이 창의 스레드 패널에 연다.
 * - 스레드 창이 이미 그 스레드면 할 일이 없다.
 * - 그 밖(다른 채널·다른 스레드, 공급자가 없는 계획 창)은 그 스레드의 **스레드 창**을 연다(있으면 앞으로).
 *
 * 메인 창에서 누른 것은 이 함수를 부르지 않는다 — 부르는 쪽이 메인이면 지금까지대로 `controller.openThread` 다.
 */
export function openThreadFromWindow(view: Pick<WindowView, 'kind' | 'channelId' | 'threadRootId' | 'openThread'>, rootId: string, channelId: string): void {
  if (view.kind === 'channel' && view.channelId === channelId) { view.openThread(rootId); return; }
  if (view.kind === 'thread' && view.channelId === channelId && view.threadRootId === rootId) return;
  openWindow({ kind: 'thread', channelId, rootId });
}

/** 그 글의 스레드 창을 열고(있으면 앞으로) 그 창에서 그 줄로 간다. 9번째 창이면 `openWindow` 가 사유를 알린다. */
export async function openInThreadWindow(target: MessageRow): Promise<void> {
  const rootId = target.threadRootId ?? target.id;
  const r = openWindow({ kind: 'thread', channelId: target.channelId, rootId });
  if (r.kind !== 'opened' && r.kind !== 'focused') return;
  await getController().jumpInWindow(r.entry.key, target, 'thread');
}

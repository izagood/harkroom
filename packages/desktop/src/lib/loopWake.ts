import { readWakeLoop, readWakeMeta, type MessageRow, type WakeLoop } from '@harkroom/shared';

/**
 * 목적 루프 대기 줄(`meta.wake.loop`)의 판정 — 서버가 목적을 다시 알리려고 세운 줄이다.
 *
 * 회차마다 줄이 하나씩 서므로(상한 20) 그대로 두면 스레드가 같은 줄로 덮인다. 이미 지난 줄은 한 줄로 접고,
 * 아직 안 뜬 줄은 늘 펼쳐 둔다 — 그 줄이 「죽었나 도나」의 답이다(`WakeRow` 주석).
 */
export function loopOf(message: MessageRow): WakeLoop | null {
  return message.kind === 'wake' ? readWakeLoop(readWakeMeta(message.meta)) : null;
}

/** 이 줄이 이미 지났는가 — 깨어났거나 접혔다. 둘 다 서버가 적는다. */
export function loopSettled(message: MessageRow): boolean {
  const wake = readWakeMeta(message.meta);
  return wake !== null && (typeof wake.firedAt === 'string' || typeof wake.canceledAt === 'string');
}

export interface LoopFoldSlot { kind: 'loopFold'; messages: MessageRow[] }

/** 접힌 묶음이 서는 최소 줄 수. 하나는 접을 것이 없다. */
export const LOOP_FOLD_MIN = 2;

/**
 * 이어진 지난 루프 줄을 한 자리로 접는다. 묶는 조건은 넷 다다: 같은 작성자, 같은 작업(`workId`), 사이에 다른 글 없음, 이미 지남.
 * 진전이 있던 회차도 같이 접는다 — 사이에 글이 없으면 바뀐 것은 스레드 밖(계획·PR)에 있고 줄 자체에는 읽을 것이 없다. 수는 머리줄이 센다.
 *
 * 다른 묶음(진행·주고받기) 뒤에 도는 후처리다 — 그 자리들은 건드리지 않고 `message` 자리만 본다.
 */
export function foldLoopWakes<S extends { kind: string }>(slots: readonly S[]): Array<S | LoopFoldSlot> {
  const out: Array<S | LoopFoldSlot> = [];
  let run: MessageRow[] = [];
  let runSlots: S[] = [];
  let key: string | null = null;
  const flush = () => {
    if (run.length >= LOOP_FOLD_MIN) out.push({ kind: 'loopFold', messages: run });
    else out.push(...runSlots);
    run = []; runSlots = []; key = null;
  };
  for (const slot of slots) {
    const m = slot.kind === 'message' ? (slot as unknown as { message: MessageRow }).message : null;
    const loop = m ? loopOf(m) : null;
    if (m && loop && loopSettled(m)) {
      const k = `${m.authorId}\u0000${loop.workId}`;
      if (key !== null && key !== k) flush();
      key = k; run.push(m); runSlots.push(slot);
      continue;
    }
    flush();
    out.push(slot);
  }
  flush();
  return out;
}

/** 접힌 묶음의 머리줄이 세는 것. 회차 범위는 줄에 적힌 값의 최소·최대다. */
export function loopFoldSummary(messages: readonly MessageRow[]): { count: number; from: number; to: number; max: number; quiet: number; changed: number } {
  let from = Infinity; let to = 0; let max = 0; let quiet = 0; let changed = 0;
  for (const m of messages) {
    const l = loopOf(m);
    if (!l) continue;
    from = Math.min(from, l.round); to = Math.max(to, l.round); max = Math.max(max, l.max);
    if (l.changed) changed += 1; else quiet += 1;
  }
  return { count: messages.length, from: Number.isFinite(from) ? from : 0, to, max, quiet, changed };
}

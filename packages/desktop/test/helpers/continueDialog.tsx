import { useState } from 'react';
import { ThreadContinueDialog } from '../../src/components/ThreadContinuation';

/** 확인창은 머리 ⋯ 메뉴가 연다 — 시험에서는 버튼 하나가 그 메뉴를 대신한다. */
export function ContinueHarness(props: { channelId: string; rootId: string; onDone: () => void }) {
  const [open, setOpen] = useState(false);
  return <>
    <button data-testid="thread-continue" onClick={() => setOpen(true)}>open</button>
    <ThreadContinueDialog {...props} open={open} onOpenChange={setOpen} />
  </>;
}

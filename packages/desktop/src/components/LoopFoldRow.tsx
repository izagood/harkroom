import { useState } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useT } from '../i18n/useT';
import { loopFoldSummary } from '../lib/loopWake';
import { WakeRow } from './WakeRow';

/**
 * 지난 목적 확인 줄의 접힌 묶음(`lib/loopWake.ts::foldLoopWakes`). 누르면 줄마다 펼친다.
 * 상태 한 줄이다 — 말풍선도 강조도 아니다(`WakeRow` 와 같은 결).
 */
export function LoopFoldRow({ messages }: { messages: MessageRow[] }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const author = useActiveStore((s) => s.accounts[messages[0]!.authorId]);
  const s = loopFoldSummary(messages);
  const tail = [
    s.quiet > 0 ? t('chat.wake.loop.foldQuiet', { count: s.quiet }) : null,
    s.changed > 0 ? t('chat.wake.loop.foldChanged', { count: s.changed }) : null,
  ].filter((x): x is string => x !== null);
  return (
    <div data-testid="loop-fold" data-count={s.count}>
      <div className="px-2.5 py-0.5">
        <button
          type="button"
          data-testid="loop-fold-toggle"
          aria-expanded={open}
          aria-label={t(open ? 'chat.wake.loop.foldClose' : 'chat.wake.loop.foldOpen')}
          onClick={() => setOpen((v) => !v)}
          className="flex w-full min-w-0 items-center gap-1.5 rounded-row px-1.5 text-left text-meta text-fg-muted hover:bg-surface-sunken"
        >
          <span aria-hidden="true" className="w-2.5 shrink-0 text-fg-subtle">{open ? '▾' : '▸'}</span>
          <span aria-hidden="true" className="shrink-0">🔁</span>
          <span className="shrink-0 font-medium text-fg-agent">{author?.handle ?? '…'}</span>
          <span className="shrink-0 whitespace-nowrap">{t('chat.wake.loop.fold', { count: s.count, from: s.from, to: s.to, max: s.max })}</span>
          {tail.length > 0 && <span className="min-w-0 truncate text-fg-subtle">· {tail.join(' · ')}</span>}
        </button>
      </div>
      {open && (
        <div data-testid="loop-fold-rows" className="pl-4">
          {messages.map((m) => <WakeRow key={m.id} message={m} />)}
        </div>
      )}
    </div>
  );
}

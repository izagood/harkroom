import { useMemo } from 'react';
import { useT } from '../../i18n/useT';
import { addedLines } from '../../lib/addedLines';
import { MoreBelow, useMoreBelow } from './moreBelow';

/**
 * 스킬 본문 — **원문 그대로**, 글자 노드로만 둔다. 읽은 뒤 바뀌었으면 새로 들어온 줄에 바탕과 「+」를 붙인다. 표시는 CSS 로만
 * 그려 이 칸의 글자는 언제나 승인될 본문과 같다. 칸 높이가 정해져 있어, 아래에 더 있으면 있다고 말한다.
 */
export function SkillBody({ slug, body, before }: { slug: string; body: string; before?: string }) {
  const t = useT();
  const { box, more, measure } = useMoreBelow<HTMLPreElement>(body);
  const diff = useMemo(() => (before === undefined ? null : addedLines(before, body)), [before, body]);
  const lines = body.split('\n');
  return (
    <div>
      {diff && (
        <p data-testid={`skill-diff-${slug}`} className="mb-1.5 text-meta text-fg-muted">
          {t('skills.diff', { added: diff.added.size, removed: diff.removed })}
        </p>
      )}
      <pre ref={box} onScroll={measure} tabIndex={0} data-testid={`skill-body-${slug}`}
        /* 등폭 본문단 12px — `test/typeScale.test.ts` 의 `ALLOWED` 가 근거를 적어 뒀다. */
        className="max-h-96 overflow-auto whitespace-pre-wrap break-words rounded-row border border-border bg-surface p-3 font-mono text-[12px] text-fg"
      >
        {diff === null ? body : lines.map((line, i) => {
          const text = i < lines.length - 1 ? `${line}\n` : line;
          return diff.added.has(i)
            ? <span key={i} data-added="" className="bg-state-active-surface before:font-semibold before:text-state-active before:content-['+_']">{text}</span>
            : <span key={i}>{text}</span>;
        })}
      </pre>
      {more && <MoreBelow testId={`skill-more-${slug}`} />}
    </div>
  );
}

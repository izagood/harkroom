import { useT } from '../i18n/useT';
import { HARNESS_ERROR_CAUSE, HARNESS_ERROR_TODO, HARNESS_ERROR_TODO_RETRYING, type HarnessError } from '../lib/harnessError';

/** AI 서비스 오류 — 까닭·할 일은 사람 말로, 원문은 펼치면 보인다. 실패 카드와 내 차례가 같이 쓴다. */
export function HarnessErrorText({ error, retrying = false }: { error: HarnessError; retrying?: boolean }) {
  const t = useT();
  const todo = (retrying ? HARNESS_ERROR_TODO_RETRYING : HARNESS_ERROR_TODO)[error.kind];
  return (
    <div data-testid="harness-error" data-kind={error.kind} className="min-w-0 break-keep [overflow-wrap:anywhere]">
      <p>{t(HARNESS_ERROR_CAUSE[error.kind])}</p>
      <p>{[todo, retrying ? 'harnessError.retrying' as const : null].flatMap((key) => key ? [t(key)] : []).join(' ')}</p>
      {error.raw && (
        <details data-testid="harness-error-raw" className="mt-1 text-meta">
          <summary className="cursor-pointer select-none font-medium">{t('myTurn.rawError')}</summary>
          <p className="mt-0.5 whitespace-pre-wrap font-mono">{error.raw}</p>
        </details>
      )}
    </div>
  );
}

import { useT } from '../i18n/useT';

/**
 * 스레드의 **옛/새 경계 줄**(시안 s350 ③) — 「여기부터 작업 로그를 따로 접는다 · 위는 표지 없는 옛 글」.
 * 스레드에 한 번, 칸 표지가 붙은 첫 글 바로 앞에만 선다(자리는 `lib/laneBoundary`). 위쪽 옛 구간에서
 * 새어 나온 에이전트 글·머지 줄이 왜 안 접혔는지를 이 줄이 말한다 — 화면이 추측해서 접지 않는다.
 * 선은 실선(`thread-held-boundary` 의 점선은 「그 아래는 모른다」는 뜻이라 섞지 않는다).
 */
export function LaneBoundary() {
  const t = useT();
  return (
    <div data-testid="lane-boundary" role="note" className="mx-4 my-2 flex items-center gap-2 text-meta text-fg-subtle">
      <span aria-hidden="true" className="h-px flex-1 border-t border-border" />
      <span className="min-w-0 shrink text-center">{t('speech.lane.boundary')}</span>
      <span aria-hidden="true" className="h-px flex-1 border-t border-border" />
    </div>
  );
}

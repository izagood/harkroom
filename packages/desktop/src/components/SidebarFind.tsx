import { useT } from '../i18n/useT';

/**
 * 사이드바 맨 위의 찾기 줄. **입력칸이 아니라 찾기 창을 여는 버튼이다**(대화 쪽 11판).
 *
 * 예전에는 이 줄이 이름(채널·사람·에이전트)만 스토어에서 훑고, 글은 ⌘K 가 따로 찾았다. 찾는 사람은
 * 자기가 찾는 것이 이름인지 글인지로 창을 고르지 않는다 — 그래서 둘을 `SearchPalette` 하나로 합쳤다.
 * 단축키를 모르는 사람이 그 창에 닿는 길이 이 버튼이다. 어느 레일 칸에서든 같은 자리에 선다.
 */
export function SidebarFind({ onOpen }: { onOpen: () => void }) {
  const t = useT();
  return (
    <div data-testid="sidebar-find-row" className="shrink-0 border-b border-border p-2">
      <button
        type="button"
        data-testid="sidebar-find"
        aria-haspopup="dialog"
        aria-keyshortcuts="Meta+K"
        onClick={onOpen}
        className="flex w-full items-center gap-2 rounded-row border border-border bg-field px-2.5 py-1.5 text-left text-fg-subtle hover:border-border-strong"
      >
        <SearchGlyph />
        <span className="min-w-0 flex-1 truncate">{t('sidebar.find.placeholder')}</span>
        <kbd aria-hidden="true" className="shrink-0 font-sans text-meta">⌘K</kbd>
      </button>
    </div>
  );
}

export function SearchGlyph() {
  return (
    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" className="shrink-0">
      <circle cx="10.5" cy="10.5" r="6.5" /><path d="m15.5 15.5 5 5" />
    </svg>
  );
}

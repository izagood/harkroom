import type { ReactNode } from 'react';

/**
 * 제공업체 계정 화면의 **하네스 한 칸**(2026-09-28). 칸마다 제목·"선택 사항" 안내·본문이고,
 * 칸 사이는 구분선이다. `SettingsGroup`(행을 담는 카드)과 따로 둔 이유: 이 칸 안에는 행 카드가
 * 여럿 들어간다(시스템 기본값·계정들·빈 칸 안내) — 카드 안의 카드가 되면 테두리가 겹친다.
 *
 * 아이콘은 **상표 로고가 아니라 글리프**다. 로고를 앱에 싣는 것은 이 화면이 할 결정이 아니다.
 */
const GLYPH = { claude: '✳', codex: '◎', opencode: '▣', cursor: '◇' } as const;

export function ProviderSection({ icon, title, titleHidden = false, description, testId, actions, children }: {
  icon: keyof typeof GLYPH;
  title: string;
  /** 제목을 화면에서 숨긴다(읽기 프로그램에는 남는다) — 하네스 탭 안처럼 탭 이름이 이미 제목일 때(designer 4). */
  titleHidden?: boolean;
  description: string;
  testId?: string;
  /** 제목 줄 오른쪽 — 칸 전체에 걸리는 동작(사용량 새로고침, 2026-10-09). */
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="border-b border-border py-8 first:pt-0 last:border-b-0" data-testid={testId}>
      {/* items-start: 오른쪽 칸에 실패 줄이 붙어 두 줄이 돼도 제목이 끌려 내려가지 않는다(designer n1). */}
      <div className={`flex flex-wrap items-start gap-x-4 gap-y-2 ${titleHidden ? 'justify-end' : 'justify-between'}`}>
        <h3 className={titleHidden ? 'sr-only' : 'flex items-center gap-2 text-body font-semibold text-fg'}>
          <span aria-hidden className="text-fg-muted">{GLYPH[icon]}</span>
          {title}
        </h3>
        {actions}
      </div>
      <p className={`${titleHidden ? '' : 'mt-1 '}mb-5 text-fg-subtle`}>{description}</p>
      {children}
    </section>
  );
}

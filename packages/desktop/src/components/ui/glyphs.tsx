import type { ReactElement, ReactNode } from 'react';

/**
 * 공용 부품이 쓰는 그림. 관례는 `RailIcons`·`MessageIcons` 와 같다 — 24 격자, 선 1.5, `currentColor`,
 * 끝은 둥글게, `aria-hidden`(이름은 옆의 글자가 진다).
 *
 * ✓ ✕ ◌ 를 글자로 쓰지 않는 까닭도 그 파일들과 같다: 글자는 폰트마다 모양·굵기가 달라, 색을 못
 * 가르는 사람이 기댈 **모양**이 기기마다 바뀐다.
 */
function Glyph({ size, width = 1.5, children }: { size: number; width?: number; children: ReactNode }): ReactElement {
  return (
    <svg
      aria-hidden="true" className="shrink-0" width={size} height={size} viewBox="0 0 24 24" fill="none"
      stroke="currentColor" strokeWidth={width} strokeLinecap="round" strokeLinejoin="round"
    >
      {children}
    </svg>
  );
}

type Props = { size?: number; width?: number };

export const CheckGlyph = ({ size = 12, width = 2.5 }: Props) => <Glyph size={size} width={width}><path d="M5 12.5l4.5 4.5L19 7.5" /></Glyph>;
export const CrossGlyph = ({ size = 12, width = 2.5 }: Props) => <Glyph size={size} width={width}><path d="M6 6l12 12M18 6L6 18" /></Glyph>;
/** ☰ — 목차를 여는 단추. */
export const MenuGlyph = ({ size = 16, width = 2 }: Props) => <Glyph size={size} width={width}><path d="M4 7h16M4 12h16M4 17h16" /></Glyph>;
export const DashGlyph = ({ size = 12, width = 2.5 }: Props) => <Glyph size={size} width={width}><path d="M6 12h12" /></Glyph>;
/** 세로 막대 둘 — 멈춤(다시 이어질 수 있다). */
export const PauseGlyph = ({ size = 12, width = 3 }: Props) => <Glyph size={size} width={width}><path d="M8.5 5.5v13M15.5 5.5v13" /></Glyph>;
export const StopGlyph = ({ size = 12 }: Props) => <Glyph size={size}><rect x="6.5" y="6.5" width="11" height="11" rx="1.5" fill="currentColor" /></Glyph>;
export const BangGlyph = ({ size = 12, width = 3 }: Props) => <Glyph size={size} width={width}><path d="M12 5v8.5M12 18.5h.01" /></Glyph>;
export const QuestionGlyph = ({ size = 12, width = 2.5 }: Props) => <Glyph size={size} width={width}><path d="M8.5 9a3.5 3.5 0 1 1 5 3.2c-1 .5-1.5 1.2-1.5 2.3M12 18.5h.01" /></Glyph>;
/** 점선 원 — 기다림·모름. */
export const DashedCircleGlyph = ({ size = 12, width = 2 }: Props) => <Glyph size={size} width={width}><circle cx="12" cy="12" r="8.5" strokeDasharray="3 3.7" /></Glyph>;
/** 자물쇠 — 허락. */
export const LockGlyph = ({ size = 13, width = 2 }: Props) => <Glyph size={size} width={width}><rect x="5" y="11" width="14" height="9" rx="2" /><path d="M8 11V8a4 4 0 0 1 8 0v3" /></Glyph>;
/** 가로 점 셋 — 더 보기. */
export const MoreGlyph = ({ size = 18, width = 2.5 }: Props) => <Glyph size={size} width={width}><path d="M6 12h.01M12 12h.01M18 12h.01" /></Glyph>;
/** 줄 셋 — 계획. */
export const ListGlyph = ({ size = 14, width = 2 }: Props) => <Glyph size={size} width={width}><path d="M5 7h14M5 12h14M5 17h9" /></Glyph>;
/** 채운 점 — 내 차례. */
export const DotGlyph = ({ size = 12 }: Props) => <Glyph size={size}><circle cx="12" cy="12" r="6" fill="currentColor" /></Glyph>;
/** 경고 세모 — 불러오지 못함. */
export const WarnGlyph = ({ size = 16, width = 1.5 }: Props) => <Glyph size={size} width={width}><path d="M12 4.5 3.5 19h17Z" /><path d="M12 10.5v4M12 16.8h.01" /></Glyph>;
/** 대화 — 빈 스레드. */
export const ChatGlyph = ({ size = 28, width = 1.5 }: Props) => <Glyph size={size} width={width}><path d="M5 5h14a1.5 1.5 0 0 1 1.5 1.5v9A1.5 1.5 0 0 1 19 17h-7l-4.5 3.5V17H5a1.5 1.5 0 0 1-1.5-1.5v-9A1.5 1.5 0 0 1 5 5Z" /></Glyph>;
/** 도는 바퀴 — **버튼 안에서만** 쓴다. 칸을 기다릴 때는 `LoadingState` 의 뼈대다. */
export const SpinnerGlyph = ({ size = 14 }: Props) => (
  <span className="inline-flex shrink-0 animate-spin motion-reduce:animate-none">
    <Glyph size={size} width={2.5}><path d="M12 3.5a8.5 8.5 0 1 1-8.5 8.5" /></Glyph>
  </span>
);
/** 돋보기 — 찾기. */
export const SearchGlyph = ({ size = 14, width = 2 }: Props) => <Glyph size={size} width={width}><circle cx="11" cy="11" r="6" /><path d="M15.5 15.5 20 20" /></Glyph>;

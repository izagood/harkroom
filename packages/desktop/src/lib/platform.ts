/**
 * 플랫폼 판정(#270).
 *
 * `@tauri-apps/plugin-os` 의 `platform()` 이 더 정확하지만 이 앱은 그 플러그인을 의존하지
 * 않는다 — 창 장식 여백 하나를 위해 네이티브 플러그인을 늘릴 이유가 없다. 그래서 웹뷰가 항상
 * 주는 값만 본다.
 *
 * **실패하면 false 다.** 브라우저 개발 모드(`pnpm dev` 를 크롬에서 여는 경우)나 `navigator`
 * 가 없는 테스트 환경에서 던지면 화면이 통째로 안 뜬다 — 여백 하나를 잘못 맞히는 것보다 나쁘다.
 */
export function isMacOS(): boolean {
  try {
    if (typeof navigator === 'undefined') return false;
    // `platform` 은 폐기 예정이지만 아직 모든 웹뷰가 준다. 없는 날에도 userAgent 로 답이 난다.
    const platform = navigator.platform ?? '';
    const userAgent = navigator.userAgent ?? '';
    if (/Mac|iPhone|iPad|iPod/.test(platform)) return true;
    // Windows 의 UA 에는 `Mac` 이 없지만, 일부 브라우저가 호환용으로 다른 OS 이름을 함께
    // 흘리는 경우가 있어 명시적으로 배제한다.
    return /Mac/.test(userAgent) && !/Windows/.test(userAgent);
  } catch {
    return false;
  }
}

/**
 * macOS 신호등(닫기·최소화·최대화) 3 개와 그 좌우 여백이 차지하는 폭. `titleBarStyle:
 * "Overlay"` 는 신호등을 **콘텐츠 위에** 띄우므로, 창 좌상단에 있는 바가 이만큼을 비워 두지
 * 않으면 신호등이 그 바의 내용을 덮는다.
 *
 * 전체화면에서는 신호등이 사라지지만 이 여백은 그대로 남는다 — v1 에서 받아들인다. 전체화면
 * 상태를 추적하려면 창 이벤트 구독이 필요하고, 그것은 이 작업의 범위가 아니다.
 */
export const MAC_TRAFFIC_LIGHT_PL = 'pl-[78px]';

/**
 * 신호등을 비우는 폭(pt) — 창 왼쪽 끝에서 앱 내용이 시작해도 되는 가장 가까운 자리.
 * 신호등 오른쪽 끝(72.5pt, `MAC_TRAFFIC_LIGHT_POSITION`)에서 5.5pt 를 더 둔다. `MAC_TRAFFIC_LIGHT_PL`
 * 과 같은 숫자다 — 그 여백이 배율 100% 에서 비우던 폭을 배율과 무관하게 지키는 것이 아래 둘의 일이다.
 */
export const MAC_TRAFFIC_LIGHT_CLEAR_PT = 78;

/**
 * 웹뷰 배율을 CSS 가 읽는 변수(`lib/zoom.ts` 가 배율을 걸 때 같이 적는다, 기본 1).
 *
 * **왜 필요한가(2026-10-05 신고 — 배율을 낮추면 로고가 신호등 위로 넘어갔다).** 신호등은 네이티브라
 * 창 좌표(pt)에 고정인데, 그 옆 레일(70px)·여백은 CSS px 라 배율만큼 줄어든다. 배율 80% 에서
 * 브랜드 로고가 86pt → 69pt 로 와서 신호등 끝(72.5pt)을 덮었다. 그래서 신호등을 비우는 폭은
 * CSS px 로 적지 않고 `pt ÷ 배율` 로 적는다 — 배율이 어떻든 창 위에서는 같은 pt 가 된다.
 */
export const WEBVIEW_ZOOM_VAR = '--webview-zoom';
const zoomVar = `var(${WEBVIEW_ZOOM_VAR}, 1)`;

/**
 * 창 왼쪽 끝에서 `offsetPx`(CSS px) 떨어진 곳에서 시작하는 바가 신호등을 비우려면 둘 왼쪽 여백.
 * `minPadding` 은 신호등과 무관하게 원래 두던 여백이다 — `max()` 라서 배율 100% 이상에서는 그
 * 값이 이기고 화면이 지금과 같다. macOS 가 아니면 아무것도 주지 않는다(OS 장식이 그대로 있다).
 */
export function macTrafficLightInset(offsetPx: number, minPadding: string): { paddingLeft: string } | undefined {
  if (!isMacOS()) return undefined;
  return { paddingLeft: `max(${minPadding}, calc(${MAC_TRAFFIC_LIGHT_CLEAR_PT}px / ${zoomVar} - ${offsetPx}px))` };
}

/**
 * 최상단 바가 배율을 낮춰도 **창 위에서 40pt 아래로 줄지 않게** 하는 최소 높이(macOS 만).
 * 신호등 중심은 19.75pt 에 고정이다 — 바가 배율 70% 에서 28pt 로 줄면 신호등이 바 아래 선에 걸치고
 * 로고와 세로 가운데가 어긋난다. 배율 100% 이상은 `TOP_BAR_H` 가 이미 40pt 이상이라 그대로다.
 */
export function macTopBarMinHeight(): { minHeight: string } | undefined {
  if (!isMacOS()) return undefined;
  // `TOP_BAR_H`(h-9) 도 하한에 넣는다 — 이 값이 `min-height` 를 맡으면서 flex 안에서 바가 h-9 아래로
  // 눌릴 수 있게 되면(세로로 넘치는 사이드바) 배율 100% 이상에서 오히려 낮아진다.
  return { minHeight: `max(calc(var(--spacing) * 9), calc(40px / ${zoomVar}))` };
}

/**
 * macOS 신호등 자리 — `src-tauri/tauri.macos.conf.json` 의 `trafficLightPosition` 과 **같은 값**이다
 * (JSON 에는 주석을 달 수 없어서 이유를 여기 적고, `test/titlebar.test.tsx` 가 두 곳이 같은지 본다).
 * 단위는 pt(창 좌표)이고 CSS px 가 아니다.
 *
 * **왜 손으로 박나(2026-09-30).** 신호등이 다른 앱(Slack·Chrome)보다 작고 창 모서리에 붙어
 * 있었다. 실측(macOS 26.6.2, 창 캡처 2x):
 * - 크기는 **빌드한 SDK 가 정한다.** SDK 14.5 로 링크된 앱은 macOS 26 이 옛 모양(지름 12pt·
 *   간격 20pt)으로 그리고, SDK 26 으로 링크하면 다른 앱과 같은 14pt·23pt 다. 앱 코드로는 못
 *   바꾸므로 릴리스를 `release.yml` 의 `macos-26` 러너(Xcode 26)에서 빌드하고, 그 잡이 산출물의
 *   `LC_BUILD_VERSION` sdk 가 26 이상인지 확인한다.
 * - 자리는 이 값으로 옮긴다. **이 값은 SDK 26 링크 기준이다** — 왼쪽 13pt·중심 19.75pt
 *   (`TOP_BAR_H` 40px 의 세로 가운데), 오른쪽 끝 72.5pt.
 * - 가로는 여기서 더 밀지 않는다. 커뮤니티가 하나일 때 사이드바 로고가 86pt, 접힌 사이드바의
 *   펼치기 버튼 아이콘이 89pt(hover 배경은 약 79pt)에서 시작한다 — 신호등 끝과 6.5pt 이상을 남긴다.
 *
 * **macOS·SDK 판이 바뀌면 다시 재야 한다.** tao 의 `inset_traffic_lights` 는 버튼을 x 에 두고 제목
 * 막대 높이를 `버튼 지름 + y` 로 바꾸는데, 그 안에서 버튼이 서는 자리는 OS 가 정한다. 실측으로
 * SDK 26 에서는 **중심 ≈ y − 2.25pt**(y 18→15.75, 25→22.75, 26→23.75), SDK 14.5 에서는
 * **중심 ≈ y + 1.75pt** 였다 — 같은 숫자가 SDK 에 따라 4pt 어긋난다. 이전 판(#947)의 `{14, 18}` 은
 * SDK 14.5 에 맞춘 값이었다. 러너·Xcode 를 바꾸면 이 식부터 다시 잰다.
 * 재는 법: 앱을 띄우고 `screencapture -l <창 id>` 로 캡처해 빨간 버튼의 픽셀 경계를 읽는다.
 */
export const MAC_TRAFFIC_LIGHT_POSITION = { x: 13, y: 22 } as const;

/**
 * OS 타이틀바가 있던 띠의 높이. 로그인 화면처럼 좌상단에 바가 없는 화면이 창 손잡이 띠를
 * 둘 때 쓴다 — `MAC_TRAFFIC_LIGHT_PL` 이 가로 여백이라면 이쪽은 세로다.
 *
 * **40px 은 눈대중이 아니라 측정값이다.** 신호등 중심이 창 위 약 19.75pt 이므로
 * (`MAC_TRAFFIC_LIGHT_POSITION`) 위아래 여백을 같이 두면 띠는 40px 이다. 이 값은 `h-[…px]` 로
 * 적어 `--spacing` 척도를 따르지 않는다 — 신호등은 OS 좌표라 앱 척도와 무관하다.
 *
 * 초판의 38px 은 당시 신호등(중심 약 12px → 28px)보다 10px 이 컸고, 그만큼 **원래 타이틀바보다
 * 아래까지 끌리는 영역**이 되어 로그인 폼 위 빈 공간이 창 이동에 먹혔다 — 신호등 자리가 바뀌면
 * 이 값도 같이 옮기고, 그보다 크게 두지 않는다.
 */
export const MAC_TITLEBAR_H = 'h-[40px]';

/**
 * 창 최상단 바 한 줄의 높이(#359).
 *
 * 사이드바 브랜드 바와 `Workspace` 헤더는 **가로로 나란히 붙어 한 줄처럼 보인다.** 그런데
 * 각자 세로 여백(`py-3`·`py-1`)으로 높이를 따로 만들고 있어서 아래 경계가 어긋났다 —
 * 실측으로 브랜드 바 48px, 헤더 32px 이었다.
 *
 * 여백이 아니라 **높이를 못박아** 둘이 같은 값을 쓴다. 안쪽은 `items-center` 가 세로
 * 가운데를 맞추므로, 한쪽 내용이 바뀌어도 경계는 계속 맞는다. 여백으로 맞추면 폰트나
 * 아이콘 크기가 바뀔 때마다 두 숫자를 같이 고쳐야 하고, 한쪽만 고치는 순간 다시 어긋난다.
 *
 * **`h-9`(설계 당시 36px)는 두 제약 사이에서 고른 값이다.** 위로는 옛 브랜드 바(48px)처럼 두꺼우면 타이틀바로
 * 보이지 않고 화면 위쪽을 낭비한다. 아래로는 신호등 높이에 딱 맞춘 28px(`MAC_TITLEBAR_H`)이면
 * 로고·`harkroom`·`←` 가 위아래로 눌려 답답하다.
 *
 * **실제 높이는 40px 이다**(`--spacing` 0.278rem × 9, `index.css`) — 그 세로 가운데 20pt 에 신호등
 * 중심(19.75pt, `MAC_TRAFFIC_LIGHT_POSITION`)이 온다. 신호등 자리를 바꾸면 이 띠와 같이 본다.
 *
 * 손잡이 띠(`MAC_TITLEBAR_H`)와는 **일부러 다른 값이다.** 띠는 좌상단에 바가 없는 화면에서
 * "원래 타이틀바가 있던 자리"만 끌리게 하는 것이라 그 높이를 넘으면 안 되지만, 이 바는
 * 실제로 내용을 담는다.
 */
export const TOP_BAR_H = 'h-9';

/**
 * 창 최상단 바 한 줄의 **면 색**(사용자 요청 4, 2026-09-08 — "타이틀바의 색상을 통일해줘").
 *
 * 실측(이 판 직전): 그 한 줄이 **세 가지 색**이었다. 레일의 위쪽은 `bg-surface-sunken`,
 * 사이드바 브랜드 바는 아무 면도 지정하지 않아 사이드바(`sunken`)를 물려받았고,
 * `Workspace` 헤더만 `bg-surface-raised` 였다. 가로로 나란히 붙어 **한 줄처럼 보이는**
 * 세 조각이라(그래서 `TOP_BAR_H` 가 높이를 못박고 있다) 색이 갈리면 창 위쪽에 이유 없는
 * 세로 이음선이 생긴다 — 첨부 스크린샷에서 사용자가 지적한 것이 그 이음선이다.
 *
 * **높이와 같은 방식으로 색도 한 곳이 정한다.** 세 조각이 각자 색을 적으면 한쪽만 고쳐지고,
 * 그것이 방금 있었던 일이다.
 *
 * `raised` 를 고른 이유: 셋 중 하나를 고르는 문제인데 이 띠는 기둥들 **위에 얹힌** 줄이다
 * (`index.css`: raised 는 "바닥보다 한 단계 떠 있다"). 반대로 `sunken` 을 고르면 아래 기둥
 * 셋 중 사이드바와 같은 색이 되어, 색으로 기둥을 가르는 판(요청 5)과 서로 싸운다.
 */
export const TOP_BAR_BG = 'bg-surface-raised';

/** 데스크톱 OS 갈래(L1a). 판정은 `isMacOS` 와 같이 웹뷰 값만 보고, 모르면 `other` 다(던지지 않는다). */
export type DesktopOs = 'mac' | 'windows' | 'linux' | 'other';

export function desktopOs(): DesktopOs {
  try {
    if (isMacOS()) return 'mac';
    if (typeof navigator === 'undefined') return 'other';
    const hay = `${navigator.platform ?? ''} ${navigator.userAgent ?? ''}`;
    if (/Win/.test(hay)) return 'windows';
    if (/Linux|X11/.test(hay) && !/Android/.test(hay)) return 'linux';
    return 'other';
  } catch {
    return 'other';
  }
}

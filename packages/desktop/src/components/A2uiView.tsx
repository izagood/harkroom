import { useMemo, type ReactNode } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { A2UI_AGENT_COMPONENTS } from '@harkroom/shared/a2ui';
import { A2UI_DESKTOP_DRAWABLE, A2uiPicture, RejectBox, judgeTree } from './A2uiPicture';
import { CardUi, type CardHost, type PressDeps } from './CardUi';
import { isA2uiInput } from './A2uiV10';

/**
 * A2UI 그림의 입구 하나(카드 통합 P1). 글 목록·계획판은 그림을 이것으로만 그린다.
 *
 * 층(tier)은 **데이터가 온 자리**로 정한다(security B1):
 * - `agent` — 언제나 그 글의 `message.ui` 다. 이 층은 `ui` 를 인자로 받지 않는다 — 다른 데이터를 agent 층으로
 *   그리거나, 에이전트 데이터를 다른 층으로 그리는 길을 타입에서 막는다.
 * - `server_choice`·`server_grant` — 서버가 읽을 때 meta 에서 지은 `cardUi`(저장 안 함)만. 부르는 곳이 넘긴다.
 *
 * 서버 전용 5종(TextField·BundleRow·ScopeList·GrantButton·AccountSelect)은 두 겹으로 막는다:
 * ① `judgeTree(ui, tier)` 의 층 허용 목록(`checkUiTier`) — agent 층에 섞이면 트리 전체를 거절 상자로.
 * ② 그리기 등록 — CardUi 의 렌더러 표가 이 5종을 server 층에서만 꺼내 준다(`serverOnlyRenderer`).
 *    ①에 구멍이 나도 agent 층에서는 그 칸이 그려지지 않는다(누를 칸 0).
 */
export type A2uiViewProps =
  | { tier: 'agent'; message: MessageRow; host?: CardHost; deps?: PressDeps }
  | {
    tier: 'server_choice' | 'server_grant';
    ui: unknown;
    message: MessageRow;
    host?: CardHost;
    deps?: PressDeps;
    /** 판정이 거절일 때 — 서버 층은 옛 카드(B6). */
    fallback: ReactNode;
  };

export function A2uiView(props: A2uiViewProps) {
  if (props.tier === 'agent') return <AgentView message={props.message} host={props.host} deps={props.deps} />;
  return <CardUi ui={props.ui} origin={props.tier} message={props.message} host={props.host} deps={props.deps} fallback={props.fallback} />;
}

function AgentView({ message, host, deps }: { message: MessageRow; host?: CardHost; deps?: PressDeps }) {
  const verdict = useMemo(() => (message.ui == null ? null : judgeTree(message.ui, 'agent')), [message.ui]);
  if (verdict === null) return null;
  // 층 거절(서버 전용 컴포넌트가 섞임)이면 이름·업데이트 안내 없이 한 줄만(designer Q2-2).
  if (!verdict.ok) return verdict.code === 'unsupported' ? <RejectBox plain /> : <RejectBox component={verdict.unknownComponent} />;
  // 에이전트 층 계약은 받지만 이 앱이 아직 못 그리는 컴포넌트(카탈로그가 렌더러보다 먼저 늘 때) — 빈 자리 대신 이름을
  // 대는 거절 상자. 서버 전용 5종은 여기서 보지 않는다(둘째 겹 — CardUi 의 층별 그리기 등록이 막는다).
  const agentNames: readonly string[] = A2UI_AGENT_COMPONENTS;
  const undrawable = [...verdict.byId.values()].find(
    (c) => agentNames.includes(c.component) && !A2UI_DESKTOP_DRAWABLE.has(c.component),
  );
  if (undrawable) return <RejectBox component={undrawable.component} />;
  // 누를 것이 없는 그림(Stat·Table 등)은 ① 틀 없이 지금 그림 그대로(designer Q2-1).
  // v10: 입력 칸·바인딩 글(Text.text 가 {path}·함수)·데이터 모델이 있으면 CardUi 가 그린다(보는 사람의 데이터 모델).
  const v10 = Array.isArray(message.ui) && message.ui.length > 2;
  if (!v10 && ![...verdict.byId.values()].some((c) =>
    c.component === 'Button' || c.component === 'ChoicePicker' || isA2uiInput(c)
    || (c.component === 'Text' && c.text !== undefined && typeof c.text !== 'string'))) {
    return <A2uiPicture ui={message.ui} message={message} />;
  }
  return <CardUi ui={message.ui} origin="agent" message={message} host={host} deps={deps} fallback={<RejectBox />} />;
}

/**
 * 스레드의 **규칙 제목** — 첫 글에서 만드는 제목(LLM 없음, 서버 없음).
 *
 * 스레드 첫 글은 거의 언제나 `@이름 harkroom://message/… 이거 봐 줘` 꼴이다. 그 줄을 그대로
 * 창 제목에 세우면 창 메뉴에 「#task · @task_manager harkroom://message/…」만 줄지어 서서
 * 어느 창이 무슨 일인지 알 수 없다. 그래서 제목에서는 다음을 걷어낸다:
 *
 * - 줄 머리의 인용표(`>`)·머리표(`# `, 뒤에 빈칸이 올 때만 — `#task` 는 채널 이름이다)·목록표(`-`·`*`)
 * - 부른 이름(`@handle`) — 같은 줄의 다른 자리에 이미 서 있고, 제목의 앞을 차지하면 일이 밀린다
 * - `harkroom://` 링크 — 사람이 읽을 말이 아니다(가리키는 글은 눌러야 보인다).
 *   마크다운 링크 `[글자](harkroom://…)` 는 「글자」만 남긴다(링크만 걷으면 괄호가 깨진다)
 * - 굵게 표(`**`)·코드 표(`` ` ``)
 *
 * 걷어낸 뒤 빈 줄이면 **다음 줄**로 간다. 끝까지 빈 줄뿐이면 이름만 있는 줄(`@murmur`)은 그 이름을 쓰고,
 * 링크가 섞여 걷을 것뿐인 줄(`@a harkroom://message/x`)은 `null` 이다 — 날것 링크를 제목에 세우느니
 * 채널 이름으로 물러난다. 본문 자체가 비어도 `null`.
 */
export function ruleTitleFromText(text: string, max = 120): string | null {
  let fallback: string | null = null;
  for (const line of text.split('\n')) {
    const bare = line.replace(/^(?:[>\-*\s]|#+(?=\s))+/, '').trim();
    if (!bare) continue;
    if (fallback === null && !/harkroom:\/\//.test(bare)) fallback = bare;
    const cleaned = bare
      // 글자 칸에 `[`·`]`·줄바꿈을 넣지 않는다 — 넣으면 `]` 없는 긴 줄에서 제곱으로 느려진다(security #3066).
      .replace(/\[([^[\]\n]*)\]\(harkroom:\/\/[^)\s]*\)/g, '$1')
      .replace(/harkroom:\/\/\S+/g, ' ')
      .replace(/\*\*|`/g, '')
      // 부른 이름은 맨 앞에 몰려 있는 것만 걷는다 — 문장 안의 이름(「security 검토」)은 말의 일부다.
      // 모르는 계정은 `@알 수 없음`(공백이 있다)이 되므로 `@\S+` 로 자르면 말이 잘린다.
      .replace(/^(?:\s*@[A-Za-z0-9_-]+[\s,:]*)+/, '')
      .replace(/\s+/g, ' ')
      .replace(/^[\s,:·—-]+/, '')
      .trim();
    if (cleaned) return clip(cleaned, max);
  }
  return fallback === null ? null : clip(fallback, max);
}

/** 코드포인트 단위로 자른다 — UTF-16 단위로 자르면 이모지가 반쪽으로 남아 깨진 글자가 보인다. */
function clip(text: string, max: number): string {
  const cps = Array.from(text);
  return cps.length > max ? `${cps.slice(0, max - 1).join('')}…` : text;
}

/** 보이는 제목이 어디서 왔나 — `manual` 만 사람이 고친 것이고 나머지는 「자동」이다. */
export type ThreadTitleSource = 'manual' | 'plan' | 'agent' | 'rule';

/**
 * 보이는 스레드 제목을 고른다: **사람이 고친 제목 > 계획판 목표 > 에이전트가 단 제목 > 첫 글 규칙 제목**.
 * 창 제목줄·스레드 머리·피드가 이 함수 하나를 쓴다 — 자리마다 고르는 순서가 다르면 같은 스레드를 못 알아본다.
 * 계획판 목표는 길 수 있어 첫 줄만 `max` 로 자른다. 아무것도 없으면 `null`(채널 이름으로 물러날 신호).
 */
export function effectiveThreadTitle(
  parts: { manual?: string | null; goal?: string | null; agent?: string | null; rule?: string | null },
  max = 120,
): { text: string; source: ThreadTitleSource } | null {
  const pick = (v: string | null | undefined) => {
    const one = v?.split('\n').map((l) => l.trim()).find(Boolean);
    return one ? clip(one, max) : null;
  };
  const manual = pick(parts.manual);
  if (manual) return { text: manual, source: 'manual' };
  const goal = pick(parts.goal);
  if (goal) return { text: goal, source: 'plan' };
  const agent = pick(parts.agent);
  if (agent) return { text: agent, source: 'agent' };
  const rule = pick(parts.rule);
  if (rule) return { text: rule, source: 'rule' };
  return null;
}

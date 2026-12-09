/**
 * 스레드의 **규칙 제목** — 첫 글에서 만드는 제목(LLM 없음, 서버 없음).
 *
 * 스레드 첫 글은 거의 언제나 `@이름 harkroom://message/… 이거 봐 줘` 꼴이다. 그 줄을 그대로
 * 창 제목에 세우면 창 메뉴에 「#task · @task_manager harkroom://message/…」만 줄지어 서서
 * 어느 창이 무슨 일인지 알 수 없다. 그래서 제목에서는 다음을 걷어낸다:
 *
 * - 줄 머리의 인용표(`>`)·머리표(`#`)·목록표(`-`·`*`)
 * - 부른 이름(`@handle`) — 같은 줄의 다른 자리에 이미 서 있고, 제목의 앞을 차지하면 일이 밀린다
 * - `harkroom://` 링크 — 사람이 읽을 말이 아니다(가리키는 글은 눌러야 보인다)
 * - 굵게 표(`**`)·코드 표(`` ` ``)
 *
 * 걷어낸 뒤 빈 줄이면 **다음 줄**로 간다. 끝까지 빈 줄뿐이면 첫 줄의 걷기 전 모양(이름만 있는
 * 줄이면 그 이름)을 쓴다 — 빈 제목을 세우지 않는다. 본문 자체가 비었으면 `null`(채널 이름으로 물러날 신호).
 */
export function ruleTitleFromText(text: string, max = 120): string | null {
  let fallback: string | null = null;
  for (const line of text.split('\n')) {
    const bare = line.replace(/^[>#\-*\s]+/, '').trim();
    if (!bare) continue;
    fallback ??= bare;
    const cleaned = bare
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

function clip(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}

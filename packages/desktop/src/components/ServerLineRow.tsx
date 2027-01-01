import { useCallback } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { selectAccountNames } from '../lib/accountNames';
import { displayBody, lineWithHandles } from '../lib/mention';
import { quietLineText, stuckCardText } from '../lib/systemText';
import { stampLabel } from '../lib/day';
import { useLocale, useT } from '../i18n/useT';

/** 서버가 세운 알림 줄(`isServerLine`)의 글 — 앱 언어로 짓고, 표지를 못 읽으면 서버 본문이다. */
export function useServerLineText(): (message: MessageRow) => string {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore(selectAccountNames);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? undefined;
  return useCallback((message) => quietLineText(message, accounts, t, locale, (text) => lineWithHandles(text, accounts, groups, teams))
    ?? stuckCardText(message, t, locale) ?? displayBody(message, accounts, groups, teams), [accounts, groups, teams, locale, t]);
}

/**
 * 조용할 때 한 줄·「막힌 곳이 풀렸습니다」 — 본문만 그린다. 서버가 넘긴 에이전트 이름으로 세우지만 그 에이전트가 일하는 중이라는 뜻이 아니라,
 * 이름도 상태도 터미널도 붙이지 않는다. 뜻은 글과 맨 앞의 기호(⏱·✓)가 말하고 색은 쓰지 않는다.
 * 「40분째」는 줄이 선 때의 값이라, 나중에 열어도 지금 일로 읽히지 않게 선 시각을 기호 바로 뒤에 적는다.
 */
export function ServerLineRow({ message }: { message: MessageRow }) {
  const locale = useLocale();
  const line = useServerLineText()(message);
  const mark = /^[⏱✓] /.exec(line)?.[0] ?? '';
  const text = `${mark}${stampLabel(message.createdAt, locale)} · ${line.slice(mark.length)}`;
  return (
    <div data-testid="server-line" className="px-4 py-0.5">
      <p className="line-clamp-2 break-words text-meta text-fg-muted" title={text}>{text}</p>
    </div>
  );
}

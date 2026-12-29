import { useActiveStore } from '../state/communities';
import { displayBody } from './mention';
import { effectiveThreadTitle, ruleTitleFromText, type ThreadTitleSource } from './threadTitle';

/**
 * 스레드의 보이는 제목(스레드 자동 제목 2단계) — 창 제목줄과 스레드 머리가 같이 쓴다.
 * 재료: 루트 행의 `threadTitle`(사람·에이전트 칸, 마이그 250) · 받아 둔 계획판 목표 · 루트 첫 글의 규칙 제목.
 * 문자열 하나와 출처만 꺼내 구독한다 — 객체를 돌려주면 매 렌더마다 새 값이라 다시 그린다.
 */
export function useThreadTitle(
  channelId: string | null | undefined,
  rootId: string | null | undefined,
  max = 120,
): { text: string; source: ThreadTitleSource; manual: string | null } | null {
  const key = useActiveStore((s) => {
    if (!channelId || !rootId) return '';
    const root = (s.messages[channelId] ?? []).find((m) => m.id === rootId);
    const goal = s.threadPlans[rootId]?.doc.goal ?? null;
    const rule = root ? ruleTitleFromText(displayBody({ ...root, body: root.body.replace(/`/g, '') }, s.accounts, s.groups, s.teams ?? []), max) : null;
    const picked = effectiveThreadTitle({
      manual: root?.threadTitle?.manual, goal, agent: root?.threadTitle?.agent, rule,
    }, max);
    if (!picked) return '';
    // 탭은 제목에 들어갈 수 없다(effectiveThreadTitle 이 줄 하나만 고르고 규칙 제목은 빈칸을 접는다).
    return `${picked.source}\t${root?.threadTitle?.manual ?? ''}\t${picked.text}`;
  });
  if (!key) return null;
  const [source, manual, ...rest] = key.split('\t');
  return { source: source as ThreadTitleSource, manual: manual || null, text: rest.join('\t') };
}

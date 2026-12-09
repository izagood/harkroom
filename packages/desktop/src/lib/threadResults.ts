import type { ThreadResultKind, ThreadResultRow } from '@harkroom/shared';
import { answeredResults, artifactOf, type ResultAnswer } from './agentExchange';

/**
 * 스레드 「결과물」 탭(s132 D)의 한 칸. 같은 `artifactId` 의 버전들은 **한 칸**으로 접는다 — 대표는 가장 높은 버전 글이고,
 * 표지는 채팅 칸의 `ResultTags` 와 같은 「v3 · 버전 3개」다(s127 A ④).
 */
export interface ResultEntry {
  key: string;
  kind: ThreadResultKind;
  /** 대표 글 — 「자리로」가 이 글로 간다. */
  row: ThreadResultRow;
  /** 묶인 글 전부(오름차순) — 이름 찾기가 이것들을 본다. */
  rows: ThreadResultRow[];
  title: string;
  versions: { version: number; count: number } | null;
  /** 사람이 답한 카드가 이 미리보기를 가리켰으면 그 답(s127 A ⑤ — `answeredResults` 그대로). */
  answer: ResultAnswer | null;
}

export type ResultKindFilter = ThreadResultKind | 'all';

function firstLine(body: string): string {
  return body.split('\n').map((l) => l.trim()).find((l) => l.length > 0) ?? '';
}

/**
 * 줄 제목으로 쓸 한 줄을 다듬는다(designer s132 D 1·2) — 줄 맨 앞의 멘션(`@handle`)을 떼고, 링크(`https://…`·
 * `harkroom://…`)는 「↗」 하나로 줄이고, 마크다운 `**`·백틱을 떼어 낸다. 찾기는 원문으로 하므로 여기서만 다듬는다.
 */
export function cleanResultTitle(line: string): string {
  return line
    .replace(/(?:https?|harkroom):\/\/\S+/g, '↗')
    .replace(/\*\*|`/g, '')
    .replace(/^(?:(?:<@[^>\s]+>|@[^\s,:]+)[\s,:]*)+/, '')
    .replace(/\s+/g, ' ')
    .trim();
}

/** 본문을 사람이 읽는 꼴(`<@id>` → `@handle`)로 바꾸는 함수 — 화면이 `displayBody` 로 준다. 안 주면 원문. */
export type ResultDisplay = (row: ThreadResultRow) => string;

function titleOf(row: ThreadResultRow, display?: ResultDisplay): string {
  const a = artifactOf(row);
  if (a) return a.latestTitle ?? a.title;
  const shown = cleanResultTitle(firstLine(display ? display(row) : row.body));
  return shown.length > 0 ? shown : firstLine(row.body);
}

/** 결과 줄을 칸으로 묶는다. 칸의 차례는 대표 글의 `seq` 오름차순이다. */
export function groupResults(
  rows: readonly ThreadResultRow[],
  isHuman: (accountId: string) => boolean,
  display?: ResultDisplay,
): ResultEntry[] {
  const answered = answeredResults(rows, isHuman);
  const groups = new Map<string, ThreadResultRow[]>();
  for (const r of [...rows].sort((a, b) => a.seq - b.seq)) {
    const art = r.result.kind === 'artifact' ? r.result.artifacts[0] : undefined;
    const key = art ? `artifact:${art.artifactId}` : `message:${r.id}`;
    const g = groups.get(key);
    if (g) g.push(r); else groups.set(key, [r]);
  }
  const out: ResultEntry[] = [];
  for (const [key, g] of groups) {
    const verOf = (r: ThreadResultRow) => r.result.artifacts[0]?.version ?? 0;
    const head = g.reduce((a, b) => (verOf(b) >= verOf(a) ? b : a));
    const isArtifact = key.startsWith('artifact:');
    const count = new Set(g.map(verOf)).size;
    const latest = Math.max(...g.map((r) => r.result.artifacts[0]?.latestVersion ?? 0), verOf(head));
    let answer: ResultAnswer | null = null;
    for (const r of g) answer = answered.get(r.id) ?? answer;
    out.push({
      key, kind: head.result.kind, row: head, rows: g, title: titleOf(head, display),
      versions: isArtifact && (count > 1 || latest > 1) ? { version: latest, count } : null,
      answer,
    });
  }
  return out.sort((a, b) => a.row.seq - b.row.seq);
}

/** 갈래 칩과 이름(미리보기 제목·글 본문) 찾기. 대소문자는 가리지 않는다. */
export function filterResults(entries: readonly ResultEntry[], kind: ResultKindFilter, query: string): ResultEntry[] {
  const q = query.trim().toLowerCase();
  return entries.filter((e) => (kind === 'all' || e.kind === kind)
    && (!q || e.title.toLowerCase().includes(q) || e.rows.some((r) => r.body.toLowerCase().includes(q) || titleOf(r).toLowerCase().includes(q))));
}

import { PERMISSION_CARD_OPTION } from '@harkroom/shared';
import type { MessageKey, Translate } from '../i18n';

/**
 * 머지 권한 카드에 서버가 한국어로 적어 보내는 글을 **보는 사람의 앱 언어**로 다시 그린다.
 *
 * 카드 글은 모두에게 같은 한 벌로 저장된다 — 서버는 누가 어느 언어로 보는지 모르므로 화면이 바꾼다. 서버가 쓴 틀
 * (`permission_card.rs` 의 `merge_card_body`·`merge_denial_reason`·`merge_card_prompt`)만 알아보고, 에이전트가 쓴 말은 그대로 둔다.
 * 모르는 꼴이면 원문을 그대로 돌려준다. 글자만 바꾸는 층이다 — 버튼이 보내는 값과 판정은 meta 의 id 로 정해진다.
 *
 * 모바일 짝: `apps/mobile/lib/api/merge_card_text.dart`. 틀을 고치면 두 곳을 함께 고친다.
 */
export function isMergeCard(meta: Record<string, unknown> | undefined): boolean {
  const card = (meta?.permissionRequest ?? meta?.permissionMirror) as { kind?: unknown } | null | undefined;
  return !!card && typeof card === 'object' && card.kind === 'merge';
}

/** 서버의 막힌 까닭 문구 → 사전 키. 서버가 이유 글에서 `#`·`_` 를 지우므로(`one_line_reason`) 있든 없든 받는다. */
const WHY: [RegExp, MessageKey][] = [
  [/^사람이 띄운 턴이 아니라서\(cause_?not_?human\)$/, 'mergeCard.blocked.causeNotHuman'],
  [/^CI 가 초록이 아니라서\(ci_?not_?green\)$/, 'mergeCard.blocked.ciNotGreen'],
  [/^위임장에 맞는 머지 줄이 없어서\(no_?mandate_?line\)$/, 'mergeCard.blocked.noMandateLine'],
  [/^권한 없음\(not_?granted\)으로$/, 'mergeCard.blocked.notGranted'],
];

/** 「PR 12 머지가 … 막혔다 — {에이전트가 쓴 말}」 */
export function mergeReasonText(reason: string, t: Translate): string {
  const m = /^PR #?(\d+) 머지가 (.+?) 막혔다 —(?: ([\s\S]*))?$/.exec(reason);
  const key = m && WHY.find(([re]) => re.test(m[2]!))?.[1];
  if (!m || !key) return reason;
  const head = t(key, { number: m[1]! });
  return m[3] ? `${head} — ${m[3]}` : head;
}

/** 카드 본문의 서버 줄. 첫 줄이 「권한 요청 · …」이 아니면 서버 틀이 아니다. */
export function mergeBodyText(body: string, t: Translate): string {
  const lines = body.split('\n');
  const head = /^권한 요청 · (.+)$/.exec(lines[0] ?? '');
  if (!head) return body;
  return [t('mergeCard.request', { who: head[1]! }), ...lines.slice(1).map((l) => mergeBodyLine(l, t))].join('\n');
}

/** 머리 줄이 아닌 본문 한 줄. */
export function mergeBodyLine(line: string, t: Translate): string {
  let m = /^이유: (.*)$/.exec(line);
  if (m) return t('mergeCard.reason', { reason: mergeReasonText(m[1]!, t) });
  m = /^실패한 체크: (.+)$/.exec(line);
  if (m) return t('mergeCard.failedChecks', { names: m[1]! });
  m = /^CI 실패 무시하고 이번 한 번 머지 (`[^`]+`) PR #(\d+) · head (\S*)$/.exec(line);
  if (m) return t('mergeCard.ciTarget', { repo: m[1]!, number: m[2]!, head: m[3]! });
  m = /^머지 (`[^`]+`)$/.exec(line);
  if (m) return t('mergeCard.target', { repo: m[1]! });
  return line;
}

/** 카드 물음(`ask.prompt`). */
export function mergePromptText(prompt: string, t: Translate): string {
  if (prompt === 'CI 실패를 무시하고 이번 한 번 머지할까?') return t('mergeCard.promptCi');
  if (prompt === '권한을 줄까?') return t('mergeCard.prompt');
  return prompt;
}

/** 답한 뒤 상태 줄에 적을 선택지 이름 — 누를 때 본 버튼 이름과 같은 키. 모르는 id 는 `null`(서버 이름 그대로). */
export function mergeOptionKey(id: string): MessageKey | null {
  switch (id) {
    case PERMISSION_CARD_OPTION.approveMandate: return 'mandateCard.approveMandate';
    case PERMISSION_CARD_OPTION.approveNewMandate: return 'mandateCard.approveNew';
    case PERMISSION_CARD_OPTION.deny: return 'cardUi.grant.decline';
    default: return null;
  }
}

/** 머지 권한 카드 — 서버가 한국어로 쓴 글이 앱 언어로 나오는가. 저장된 글·meta 꼴은 서버가 지금 쓰는 그대로다. */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { MessageRow } from '@harkroom/shared';
import { HARKROOM_A2UI_CATALOG_ID } from '@harkroom/shared/a2ui';
import { AskCard } from '../src/components/AskCard';
import { CardUi } from '../src/components/CardUi';
import { bodyForLineCard, cardContextText } from '../src/components/MandateLineBody';
import { translator } from '../src/i18n';
import { mergeBodyText, mergeExpiryText, mergePromptText, mergeReasonText } from '../src/lib/mergeCardText';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';

const en = translator('en');
const ko = translator('ko');
const HANGUL = /[가-힣]/;
const NOTE = 'CSV export is reviewed and ready';
// 서버 `one_line_reason` 이 `#`·`_` 를 지운 저장 꼴.
const REASON = `PR 12 머지가 권한 없음(notgranted)으로 막혔다 — ${NOTE}`;
const BODY = `권한 요청 · @lead\n머지 \`example/todo-app\`\n이유: ${REASON}`;
const CI_REASON = `PR 12 머지가 CI 가 초록이 아니라서(cinotgreen) 막혔다 — ${NOTE}`;
const CI_BODY = `권한 요청 · @lead\nCI 실패 무시하고 이번 한 번 머지 \`example/todo-app\` PR #12 · head 0123abcde\n실패한 체크: \`build\`, \`test\`\n이유: ${CI_REASON}`;

function meta(opts: { ci?: boolean; kind?: string; ask?: Record<string, unknown> } = {}): Record<string, unknown> {
  const { ci = false, kind = 'merge' } = opts;
  return {
    kind: 'ask',
    ask: {
      prompt: ci ? 'CI 실패를 무시하고 이번 한 번 머지할까?' : '권한을 줄까?', to: { kind: 'human' },
      options: [...(ci ? [] : [{ id: 'approve_new_mandate', label: '이 스레드로 위임장 만들고 더하기', recommended: true }]), { id: 'deny', label: '거절' }],
      ...opts.ask,
    },
    permissionRequest: {
      requestId: 'r1', agentId: 'agent-1', ownerAccountId: 'me', kind, target: 'example/todo-app', status: 'pending', reason: ci ? CI_REASON : REASON,
      once: { number: 12, headSha: '0123abcdef', reason: ci ? 'ci_not_green' : 'not_granted', ...(ci ? { failedChecks: ['build', 'test'] } : {}) },
      line: { cap: 'merge', scope: 'repo:example/todo-app', limits: { approve_once: { pr: 12, head: '0123abcdef', uses: 1 } } },
      ...(ci ? {} : { bodyTargetLine: '머지 `example/todo-app`' }),
    },
  };
}
const msg = (m: Record<string, unknown>, body = BODY): MessageRow => ({
  id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: 'c1', threadRootId: null, authorId: 'agent-1', body, kind: 'user', meta: m,
  createdAt: '2026-01-01T00:00:00Z', editedAt: null, reactions: [], attachments: [],
} as unknown as MessageRow);
const EXPIRES = '2026-12-25T14:00:00.000Z';
const tree = (reason: string, expires = EXPIRES) => [
  { version: '1.0', createSurface: { surfaceId: 'card', catalogId: HARKROOM_A2UI_CATALOG_ID } },
  { version: '1.0', updateComponents: { surfaceId: 'card', components: [
    { id: 'root', component: 'Column', children: ['agent-note', 'scope', 'grant-approve', 'grant-decline', 'grant-approve_once'] },
    { id: 'agent-note', component: 'Text', text: reason, variant: 'body' },
    { id: 'scope', component: 'ScopeList', rows: [{ field: 'repo', value: 'example/todo-app' }, { field: 'expires', value: expires }] },
    { id: 'grant-approve', component: 'GrantButton', grant: 'approve' },
    { id: 'grant-decline', component: 'GrantButton', grant: 'decline' },
    { id: 'grant-approve_once', component: 'GrantButton', grant: 'approve_once' },
  ] } },
];
const card = (m: Record<string, unknown>, reason = REASON, expires = EXPIRES) =>
  render(<CardUi ui={tree(reason, expires)} origin="server_grant" message={msg(m)} fallback={null} />).container.textContent!;

beforeEach(() => setController({ api: {} } as unknown as Controller));
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('en'); });

describe('merge card text follows the app language', () => {
  it('open card: no Korean in an English app, agent note kept; Korean app stays Korean', () => {
    usePrefsStore.getState().setLocale('en');
    const text = card(meta());
    expect(text).toContain(`Merging PR #12 was blocked because the agent doesn't have permission yet (not_granted) — ${NOTE}`);
    expect(text).not.toMatch(HANGUL);
    cleanup();
    usePrefsStore.getState().setLocale('ko');
    expect(card(meta())).toContain(`PR #12 머지가 권한 없음(not_granted)으로 막혔다 — ${NOTE}`);
  });

  it.each(['deny', 'approve_new_mandate', 'approve_mandate', 'approve_once'])('result line after %s has no Korean', (id) => {
    usePrefsStore.getState().setLocale('en');
    const m = meta({ ask: { answeredWith: id, answeredAt: '2026-01-01T00:00:00Z', ...(id === 'approve_mandate' ? { options: [{ id, label: '이 위임장 동안' }, { id: 'deny', label: '거절' }] } : {}) } });
    card(m);
    expect(screen.getByTestId('card-status').textContent).not.toMatch(HANGUL);
  });

  it('message body: every server line, with the boxed target line still removed', () => {
    expect(bodyForLineCard(BODY, meta(), en)).toBe(`Permission request · @lead\nReason: Merging PR #12 was blocked because the agent doesn't have permission yet (not_granted) — ${NOTE}`);
    const ci = bodyForLineCard(CI_BODY, meta({ ci: true }), en);
    expect(ci).toContain('Ignore the CI failure and merge `example/todo-app` PR #12 just this once · head 0123abcde\nFailed checks: `build`, `test`');
    expect(ci).not.toMatch(HANGUL);
    expect(cardContextText(msg(meta({ ci: true }), CI_BODY), en)).not.toMatch(HANGUL);
    expect(mergeBodyText(CI_BODY, meta({ ci: true }), ko).replace('PR #12 머지가', 'PR 12 머지가').replace('ci_not_green', 'cinotgreen')).toBe(CI_BODY);
  });

  it('CI card prompt in the older card layout', () => {
    usePrefsStore.getState().setLocale('en');
    render(<AskCard message={msg(meta({ ci: true }), CI_BODY)} />);
    const text = screen.getByTestId('ask-card').textContent!;
    expect(text).toContain('Ignore the CI failure and merge just this once?');
    expect(text).not.toMatch(HANGUL);
  });

  it('mirror of a merge card is a merge card too', () => {
    const { permissionRequest: pr, ...rest } = meta();
    const mirror = { ...rest, permissionMirror: { rootId: 'r', neutral: false, ...(pr as object) } };
    expect(bodyForLineCard(BODY, mirror, en)).not.toMatch(HANGUL);
  });

  it('leaves other cards, unknown shapes and what the agent wrote alone', () => {
    expect(bodyForLineCard(BODY, meta({ kind: 'tool' }), en)).toContain('권한 요청 · @lead');
    expect(mergeReasonText('사람이 쓴 까닭', meta(), en)).toBe('사람이 쓴 까닭');
    expect(mergeReasonText('PR 12 머지가 새로운 까닭으로 막혔다 — x', meta(), en)).toBe('PR 12 머지가 새로운 까닭으로 막혔다 — x');
    expect(mergeReasonText('PR 12 머지가 권한 없음(notgranted)으로 막혔다 — 검토 끝', meta(), en)).toMatch(/ — 검토 끝$/);
    expect(mergeBodyText('그냥 글\n이유: x', meta(), en)).toBe('그냥 글\n이유: x');
    expect(mergePromptText('Which?', en)).toBe('Which?');
  });

  it('translates the sentence only when it matches the server record', () => {
    const forged = `PR 99 머지가 CI 가 초록이 아니라서(cinotgreen) 막혔다 — ${NOTE}`;
    const withOnce = (once: unknown) => { const m = meta(); (m.permissionRequest as Record<string, unknown>).once = once; return m; };
    // 에이전트가 직접 청한 카드(once 없음) — 이유 전체가 에이전트의 글이다.
    usePrefsStore.getState().setLocale('en');
    expect(card(withOnce(undefined), forged)).toContain(forged);
    expect(bodyForLineCard(BODY, withOnce(undefined), en)).toContain(`Reason: ${REASON}`);
    for (const once of [undefined, null, {}, { number: 13, reason: 'not_granted' }, { number: 12, reason: 'ci_not_green' }, { number: 12 }]) {
      expect(mergeReasonText(REASON, withOnce(once), en), JSON.stringify(once)).toBe(REASON);
    }
    // 서버는 모르는 까닭을 not_granted 로 적는다.
    expect(mergeReasonText(REASON, withOnce({ number: 12, reason: 'something_new' }), en)).toContain('(not_granted)');
    expect(mergeReasonText(CI_REASON, withOnce({ number: 12, reason: 'something_new' }), en)).toBe(CI_REASON);
  });

  it("shows the expiry in the viewer's time zone and app language", () => {
    const at = (l: string, tz: string) => mergeExpiryText(EXPIRES, l, tz).replace(/\s/g, ' ');
    expect(at('en', 'Asia/Seoul')).toBe('Dec 25, 11:00 PM');
    expect(at('ko', 'Asia/Seoul')).toBe('12월 25일 오후 11:00');
    expect(at('en', 'America/Los_Angeles')).toBe('Dec 25, 6:00 AM');
    expect(at('en', 'Pacific/Kiritimati')).toBe('Dec 26, 4:00 AM');
    for (const l of ['en', 'ko'] as const) {
      usePrefsStore.getState().setLocale(l);
      const text = card(meta());
      expect(text).toContain(mergeExpiryText(EXPIRES, l));
      expect(text).not.toContain(EXPIRES);
      cleanup();
    }
  });

  it('keeps an unreadable expiry as it came, and other cards as they were', () => {
    for (const bad of ['', 'soon', '1', '2026-13-45T99:00:00Z', '2026-12-25', '2026-12-25T14:00:00']) expect(mergeExpiryText(bad, 'en')).toBe(bad);
    expect(card(meta(), REASON, 'soon')).toContain('soon');
    cleanup();
    expect(card(meta({ kind: 'tool' }))).toContain(EXPIRES);
  });

  it('the server still writes the sentences this layer recognises', () => {
    const rs = readFileSync(resolve(__dirname, '../../../crates/harkroom-server/src/core/permission_card.rs'), 'utf8');
    for (const s of [
      '"PR #{number} 머지가 {why} 막혔다 — {body}"', '"사람이 띄운 턴이 아니라서(cause_not_human)"', '"CI 가 초록이 아니라서(ci_not_green)"',
      '"위임장에 맞는 머지 줄이 없어서(no_mandate_line)"', '"권한 없음(not_granted)으로"', '권한 요청 · {agent_handle}\\n', '\\n이유: {r}', '\\n실패한 체크: {names}',
      'CI 실패 무시하고 이번 한 번 머지 `{target}` PR #{} · head {head}', '"머지 `{target}`"', '"CI 실패를 무시하고 이번 한 번 머지할까?"', '"권한을 줄까?"',
    ]) expect(rs, s).toContain(s);
  });
});

// 카드 조작 경계 대비 — 버튼·선택지 목록·계정 고르기의 바깥선은 fg-subtle(라디오 원과 같은 값).
// border-border 는 카드 면과 1.2~1.3:1 이라 다크에서 경계가 안 보였다(WCAG 1.4.11 비텍스트 3:1).
import { describe, it, expect, afterEach, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen, cleanup, fireEvent, act } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { CardUi, type PressDeps } from '../src/components/CardUi';
import { useActiveStore } from '../src/state/communities';

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

function tree(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}
function msg(meta: Record<string, unknown>): MessageRow {
  return {
    id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: '22222222-2222-4222-8222-222222222222', threadRootId: null,
    authorId: 'a1', body: 'hi', kind: 'user', meta, createdAt: '2026-01-01T00:00:00Z', editedAt: null,
    reactions: [], attachments: [],
  } as unknown as MessageRow;
}
function deps(): PressDeps {
  return {
    uiAction: vi.fn(async () => ({})), answerAsk: vi.fn(async () => null), answerAskText: vi.fn(async () => null),
    openMessage: vi.fn(async () => undefined), planStart: vi.fn(async () => undefined),
    grantFromMergeDenial: vi.fn(async () => ({})), approvePermissionOnce: vi.fn(async () => ({})),
    getMergeAccounts: vi.fn(async () => ({ report: { logins: ['alice-bot'] } })),
  } as unknown as PressDeps;
}
const askMeta = {
  kind: 'ask',
  ask: { prompt: 'Which?', to: { kind: 'human' }, options: [{ id: 'opt-yes', label: 'Yes' }, { id: 'opt-no', label: 'No' }] },
};
const mergeOnceMeta = {
  permissionRequest: { kind: 'merge', requestId: 'req-1', agentId: 'agent-1', target: 'o/r', ownerAccountId: 'me', once: { number: 7, headSha: 'abc123' } },
};
const cls = (id: string) => screen.getByTestId(id).className.split(/\s+/);

describe('카드 조작 경계 대비', () => {
  it('outline 버튼: fg-subtle 테두리·raised 면·hover·focus 링, disabled 는 border-border', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['b'] },
      { id: 'b', component: 'Button', label: 'Go', value: 'x' },
    ]);
    render(<CardUi ui={ui} origin="server_choice" message={msg(askMeta)} deps={deps()} fallback={null} />);
    const c = cls('card-button');
    for (const k of ['border-fg-subtle', 'bg-surface-raised', 'hover:border-fg-muted', 'hover:bg-surface-hover',
      'focus-visible:ring-2', 'focus-visible:ring-accent', 'focus-visible:ring-offset-1', 'focus-visible:ring-offset-surface-raised',
      'disabled:border-border', 'disabled:opacity-60']) expect(c).toContain(k);
    expect(c).not.toContain('border-border');
  });

  it('선택지 목록 바깥은 fg-subtle, 줄 사이 구분선은 border-border 그대로', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['choice'] },
      { id: 'choice', component: 'ChoicePicker', options: [{ label: 'Yes', value: '0' }, { label: 'No', value: '1' }] },
    ]);
    render(<CardUi ui={ui} origin="server_choice" message={msg(askMeta)} deps={deps()} fallback={null} />);
    const list = screen.getByTestId('card-choice-list');
    expect(list.className.split(/\s+/)).toContain('border-fg-subtle');
    expect(list.className.split(/\s+/)).not.toContain('border-border');
    const second = list.querySelectorAll('button')[1] as HTMLElement;
    expect(second.className.split(/\s+/)).toContain('border-border');
    // 선택지 줄 키보드 포커스: 목록이 overflow-hidden 이라 바깥 링은 잘린다 → 바탕 + 안쪽 링
    for (const b of list.querySelectorAll('button')) {
      const c = (b as HTMLElement).className.split(/\s+/);
      for (const k of ['focus-visible:bg-surface-hover', 'focus-visible:outline-none', 'focus-visible:ring-2', 'focus-visible:ring-inset',
        'focus-visible:ring-accent']) expect(c).toContain(k);
    }
  });

  it('계정 고르기 열기 버튼·select 도 fg-subtle, 채운 결정 버튼은 그대로', async () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['account', 'grant-once'] },
      { id: 'account', component: 'AccountSelect' },
      { id: 'grant-once', component: 'GrantButton', grant: 'approve_once' },
    ]);
    useActiveStore.setState({ me: { id: 'me', kind: 'human' } } as never);
    render(<CardUi ui={ui} origin="server_grant" message={msg(mergeOnceMeta)} deps={deps()} fallback={null} />);
    // 열기 버튼은 다른 outline 버튼과 같은 반응(hover 테두리·focus 링)
    for (const k of ['border-fg-subtle', 'bg-surface-raised', 'hover:border-fg-muted', 'focus-visible:ring-2', 'focus-visible:ring-accent',
      'disabled:border-border']) expect(cls('card-account-open')).toContain(k);
    expect(cls('card-grant')).toContain('bg-accent');
    expect(cls('card-grant')).not.toContain('border-fg-subtle');
    await act(async () => { fireEvent.click(screen.getByTestId('card-account-open')); });
    expect(cls('card-account-select')).toContain('border-fg-subtle');
    expect(cls('card-account-select')).not.toContain('border-border');
  });

  it('묶음 줄: fg-subtle 테두리에 hover 테두리·focus 링', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['row'] },
      { id: 'row', component: 'BundleRow', item: 0 },
    ]);
    const meta = { kind: 'askBundle', askBundle: { items: [{ rootId: 'r1', prompt: 'Pick one', options: [] }] } };
    render(<CardUi ui={ui} origin="server_choice" message={msg(meta)} deps={deps()} fallback={null} />);
    const c = cls('card-bundle-row');
    for (const k of ['border-fg-subtle', 'hover:border-fg-muted', 'focus-visible:ring-2', 'focus-visible:ring-accent']) expect(c).toContain(k);
  });

  // 클래스는 토큰이라 테마가 값을 바꾼다 — 라이트·다크 두 벌 모두 fg-subtle 이 카드 면(surface-raised)과 3:1 이상인지.
  it.each(['light', 'dark'] as const)('%s: fg-subtle 경계가 카드 면과 3:1 이상', (theme) => {
    const css = readFileSync(resolve(process.cwd(), 'src/index.css'), 'utf8');
    const start = theme === 'light' ? css.indexOf(':root {') : css.indexOf(':root[data-theme="dark"] {');
    const block = css.slice(start, css.indexOf('\n}', start));
    const hex = (name: string) => {
      const m = block.match(new RegExp(`--app-${name}:\\s*(#[0-9a-fA-F]{6})`));
      expect(m, name).toBeTruthy();
      return m![1]!;
    };
    const lum = (h: string) => {
      const ch = (i: number) => {
        const v = parseInt(h.slice(i, i + 2), 16) / 255;
        return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
      };
      return 0.2126 * ch(1) + 0.7152 * ch(3) + 0.0722 * ch(5);
    };
    const [a, b] = [lum(hex('fg-subtle')), lum(hex('surface-raised'))];
    const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    expect(ratio).toBeGreaterThanOrEqual(3);
    const c = lum(hex('border'));
    expect((Math.max(c, b) + 0.05) / (Math.min(c, b) + 0.05)).toBeLessThan(3); // 옛 값은 미달이었다
  });
});

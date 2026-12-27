// 화면들이 함께 쓰는 부품 — 상태 칩 · 버튼 · 빈 화면/오류/읽는 중.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ActionButton, IconButton } from '../src/components/ui/ActionButton';
import { EmptyState, ErrorState, LOADING_DELAY_MS, LoadingState } from '../src/components/ui/PaneState';
import { StateChip, StateMark, type ChipState, type MarkState } from '../src/components/ui/StateChip';

afterEach(() => { cleanup(); vi.useRealTimers(); });

const CHIPS: ChipState[] = ['sent', 'working', 'waiting', 'my-turn', 'stuck', 'done', 'unknown'];
const MARKS: MarkState[] = ['working', 'ready', 'resting', 'ok', 'failed', 'attention', 'unknown', 'none'];

/** 색 유틸리티를 지운 모습. 이것이 겹치면 두 상태는 **색으로만** 갈린다. */
function withoutColor(el: HTMLElement): string {
  return el.outerHTML
    .replace(/ data-state="[^"]*"/g, '')
    .replace(/(?<![\w-])(?:bg|text|border)-(?:fg|surface|accent|danger|border|state)[a-z-]*/g, (c) => (c.startsWith('bg-') ? 'bg' : ''))
    .replace(/\s+/g, ' ');
}

describe('상태 표시', () => {
  it('스레드 상태는 색을 지워도 모두 다르게 생겼다', () => {
    const looks = CHIPS.map((s) => { const v = render(<StateChip state={s} label="x" />); const l = withoutColor(v.getByTestId('state-chip')); v.unmount(); return l; });
    expect(new Set(looks).size).toBe(CHIPS.length);
  });

  it('에이전트·연결 상태는 색을 지워도 모두 다르게 생겼다', () => {
    const looks = MARKS.map((s) => { const v = render(<StateMark state={s} label="x" />); const l = withoutColor(v.getByTestId('state-mark')); v.unmount(); return l; });
    expect(new Set(looks).size).toBe(MARKS.length);
  });

  it('낱말이 보이고 그림은 읽히지 않는다', () => {
    render(<StateChip state="stuck" label="막힘" />);
    const chip = screen.getByTestId('state-chip');
    expect(chip.textContent).toBe('막힘');
    expect(chip.querySelector('svg')?.getAttribute('aria-hidden')).toBe('true');
  });

  it('긴 이름은 칸 안에서 글자만 줄고, 긴 제목 옆에서는 줄지 않는다', () => {
    const short = render(<StateChip state="waiting" label="기다리는 중" hint="planner 답 기다림" />);
    expect(short.getByTestId('state-chip').textContent).toBe('기다리는 중');
    expect(short.getByTestId('state-chip').getAttribute('title')).toBe('planner 답 기다림');
    short.unmount();
    const label = '아주긴이름의에이전트-example-operator 답 기다림';
    render(<StateChip state="waiting" label={label} />);
    const chip = screen.getByTestId('state-chip');
    expect(chip.className).toMatch(/\bmax-w-full\b/);
    // 줄어드는 칩이면 긴 제목과 한 줄에 섰을 때 「막힘」 같은 짧은 글자까지 잘린다.
    expect(chip.className).toMatch(/\bshrink-0\b/);
    expect(chip.title).toBe(label);
    expect(screen.getByText(label).className).toContain('truncate');
    expect(chip.querySelector('svg')?.getAttribute('class')).toContain('shrink-0');
  });

  it.each([['', ' 답 기다림'], ['Waiting on ', '']])('이름이 든 말은 이름만 줄고 「%s…%s」는 남는다', (before, after) => {
    const name = 'release-notes-writer';
    render(<StateChip state="waiting" label={before + name + after} parts={[before, name, after]} />);
    const chip = screen.getByTestId('state-chip');
    expect(chip.textContent).toBe(before + name + after);
    expect(chip.title).toBe(before + name + after);
    expect(screen.getByText(name).className).toContain('truncate');
    const rest = screen.getByText((before + after).trim());
    expect(rest.className).toContain('shrink-0');
    expect(rest.className).not.toContain('truncate');
  });
});

describe('버튼', () => {
  it('도는 중에는 잠기고 다시 눌리지 않는다', () => {
    const onClick = vi.fn();
    render(<ActionButton variant="primary" busy onClick={onClick}>보내기</ActionButton>);
    const button = screen.getByRole('button', { name: '보내기' });
    fireEvent.click(button);
    expect(onClick).not.toHaveBeenCalled();
    expect(button.getAttribute('aria-busy')).toBe('true');
    expect(button.className).toContain('bg-accent');
  });

  it.each(['primary', 'solid', 'normal', 'quiet', 'danger', 'danger-solid'] as const)('%s 버튼은 도는 중에 마우스를 올려도 바뀌지 않는다', (variant) => {
    render(<ActionButton variant={variant} busy>보내기</ActionButton>);
    const hovers = screen.getByRole('button').className.split(' ').filter((c) => c.includes('hover:'));
    expect(hovers).toHaveLength(1);
    expect(hovers[0]).toMatch(/^enabled:not-aria-disabled:hover:/);
  });

  it('도는 중이 되어도 포커스를 잃지 않고 폼을 제출하지 않는다', () => {
    const onSubmit = vi.fn((e: { preventDefault(): void }) => e.preventDefault());
    const form = (busy: boolean) => <form onSubmit={onSubmit}><ActionButton type="submit" busy={busy}>저장</ActionButton></form>;
    const { rerender } = render(form(false));
    const button = screen.getByRole('button', { name: '저장' });
    button.focus();
    fireEvent.click(button);
    expect(onSubmit).toHaveBeenCalledTimes(1);
    rerender(form(true));
    expect(document.activeElement).toBe(button);
    expect(button.getAttribute('aria-disabled')).toBe('true');
    expect((button as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(button);
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it('채운 버튼에서도 포커스 링이 묻히지 않게 바깥에 선다', () => {
    render(<ActionButton variant="primary">답하기</ActionButton>);
    expect(screen.getByRole('button').classList.contains('action-button')).toBe(true);
    const css = readFileSync(resolve(process.cwd(), 'src/index.css'), 'utf8');
    expect(css).toMatch(/\.action-button:focus-visible\s*\{\s*outline-offset:\s*2px;/);
  });

  it('못 누를 때는 종류와 상관없이 같은 모양이다', () => {
    render(<><ActionButton variant="primary" disabled>가</ActionButton><ActionButton variant="danger" disabled>나</ActionButton></>);
    const [a, b] = screen.getAllByRole('button');
    expect(a!.className).toBe(b!.className);
  });

  it('폼 안에서 저절로 제출하지 않는다', () => {
    render(<><ActionButton>가</ActionButton><IconButton label="더 보기"><i /></IconButton></>);
    for (const b of screen.getAllByRole('button')) expect(b.getAttribute('type')).toBe('button');
    expect(screen.getByRole('button', { name: '더 보기' })).toBeTruthy();
  });
});

describe('빈 화면 · 오류 · 읽는 중', () => {
  it('빈 화면은 무엇이 없는지와 언제 생기는지를 함께 보인다', () => {
    render(<EmptyState title="아직 답글이 없어" detail="일을 시작하면 여기에 보여." action={<ActionButton>부르기</ActionButton>} />);
    expect(screen.getByText('아직 답글이 없어')).toBeTruthy();
    expect(screen.getByText('일을 시작하면 여기에 보여.')).toBeTruthy();
    expect(screen.getByRole('button', { name: '부르기' })).toBeTruthy();
  });

  it.each(['pane', 'box'] as const)('오류 원문은 접혀 있고 눌러야 보인다 (%s)', (frame) => {
    render(<ErrorState frame={frame} title="글을 불러오지 못했어" raw={{ label: '오류 원문 보기', text: 'internal' }} />);
    expect(screen.getByRole('alert').textContent).toContain('글을 불러오지 못했어');
    expect(screen.queryByText('internal')).toBeNull();
    const toggle = screen.getByRole('button', { name: '오류 원문 보기' });
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(toggle);
    expect(screen.getByText('internal').id).toBe(toggle.getAttribute('aria-controls'));
  });

  it('0.3초 안에 오면 뼈대를 그리지 않는다', () => {
    vi.useFakeTimers();
    render(<LoadingState label="글을 불러오는 중" shape="messages" />);
    act(() => { vi.advanceTimersByTime(LOADING_DELAY_MS - 1); });
    expect(screen.getByRole('status').childElementCount).toBe(0);
    act(() => { vi.advanceTimersByTime(1); });
    expect(screen.getByRole('status').textContent).toBe('글을 불러오는 중');
    expect(screen.getByRole('status').querySelectorAll('.animate-skeleton').length).toBeGreaterThan(0);
  });
});

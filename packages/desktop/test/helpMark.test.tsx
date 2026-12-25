/** 물음표 설명 — 눌러서도, 키보드로도 열리고 Esc 로 닫힌다. */
import { afterEach, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { HelpMark, shiftInto } from '../src/components/settings/HelpMark';

afterEach(cleanup);

it('포커스 없이 눌러도 열리고 Esc 로 닫힌다', () => {
  render(<HelpMark text="PNG · JPEG" />);
  const mark = screen.getByRole('button', { name: 'PNG · JPEG' });
  const tip = () => document.querySelector('[role="tooltip"]');
  expect(tip()).toBeNull();
  fireEvent.click(mark);
  expect(tip()?.textContent).toBe('PNG · JPEG');
  fireEvent.keyDown(mark, { key: 'Escape' });
  expect(tip()).toBeNull();
  fireEvent.focus(mark);
  expect(tip()).not.toBeNull();
  fireEvent.blur(mark);
  expect(tip()).toBeNull();
});

it('말풍선이 보이는 범위를 넘으면 안으로 민다', () => {
  expect(shiftInto({ left: 100, right: 324 }, [8, 600])).toBe(0);
  expect(shiftInto({ left: -79, right: 145 }, [8, 600])).toBe(87);
  expect(shiftInto({ left: 500, right: 724 }, [8, 600])).toBe(-124);
  expect(shiftInto({ left: 50, right: 274 }, [40, 200])).toBe(-10);
});

/** 물음표 설명 — 눌러서도, 키보드로도 열리고 Esc 로 닫힌다. */
import { afterEach, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { HelpMark } from '../src/components/settings/HelpMark';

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

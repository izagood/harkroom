import { describe, it, expect, afterEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import * as path from 'node:path';
import { useEffect, useState } from 'react';
import { guardedLeave, setLeaveGuard } from '../src/components/settings/pendingEdits';
import { useNotificationOpen } from '../src/lib/useNotificationOpen';

/**
 * **OS 알림을 누르면 설정이 닫힌다**(2026-10-02, designer 후속). 사람은 그 메시지를 보려고 누른
 * 것이다. 설정이 열린 채 커뮤니티만 바뀌면 메시지는 안 보이고, 설정은 말없이 다른 커뮤니티의
 * 값이 된다 — 그 상태에서 저장한 에이전트 사진이 남의 서버로 갔다.
 *
 * 저장 안 한 것이 있으면 「← 뒤로」와 같은 확인을 먼저 거친다 — 닫기도 커뮤니티 전환도 그 전에는 하지 않는다.
 *
 * App 을 `ready` 까지 띄우려면 세션·서버 전체를 흉내 내야 해서, 배선은 소스에서 재고 움직임은 같은 배선의
 * 작은 화면으로 본다.
 */
const src = readFileSync(path.resolve(__dirname, '../src/App.tsx'), 'utf8');

type Target = { communityId: string; messageId: string };

function fakeEventSurface() {
  let deliver: ((payload: unknown) => void) | undefined;
  (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
    invoke: vi.fn(async (cmd: string) => (cmd === 'plugin:event|listen' ? 3 : undefined)),
    transformCallback: (cb: (payload: unknown) => void) => { deliver = cb; return 1; },
  };
  return { emit: (payload: Target) => act(() => deliver!({ payload })) };
}

/** 저장 안 한 것이 있는 설정 본문 — 실제 섹션들(에이전트 상세·공통 지시문)이 거는 것과 같은 관문을 건다. */
function DirtySettings() {
  const [go, setGo] = useState<(() => void) | null>(null);
  useEffect(() => setLeaveGuard((next) => setGo(() => next)), []);
  return (
    <div>
      <p>settings</p>
      {go && <button onClick={go}>discard</button>}
      {go && <button onClick={() => setGo(null)}>stay</button>}
    </div>
  );
}

/** `App` 의 알림 배선과 같은 모양(아래 소스 시험이 App 쪽을 지킨다). */
function Harness({ dirty, open }: { dirty: boolean; open: (t: Target) => void }) {
  const [settings, setSettings] = useState(true);
  useNotificationOpen((target) => {
    guardedLeave(() => { setSettings(false); open(target); });
  });
  if (!settings) return <p>workspace</p>;
  return dirty ? <DirtySettings /> : <p>settings</p>;
}

const target = { communityId: 'c1', messageId: 'm1' };

afterEach(() => {
  cleanup();
  delete (globalThis as Record<string, unknown>).__TAURI_INTERNALS__;
});

describe('App — 알림 클릭', () => {
  it('알림 클릭 콜백은 떠나기 확인 안에서 설정을 닫은 뒤 그 대화를 연다', () => {
    const m = /useNotificationOpen\(\(target\) => \{\s*guardedLeave\(\(\) => \{([\s\S]*?)\}\);\s*\}\);/.exec(src);
    expect(m, '알림 콜백이 guardedLeave 를 거치지 않거나 그 밖에서 무언가를 한다').toBeTruthy();
    const close = m![1]!.indexOf('setSettings(null)');
    const open = m![1]!.indexOf('openNotificationTarget(target)');
    expect(close).toBeGreaterThanOrEqual(0);
    expect(open).toBeGreaterThan(close);
  });

  it('저장 안 한 것이 없으면 바로 닫고 연다', () => {
    const { emit } = fakeEventSurface();
    const open = vi.fn();
    render(<Harness dirty={false} open={open} />);
    emit(target);
    expect(screen.getByText('workspace')).toBeTruthy();
    expect(open).toHaveBeenCalledWith(target);
  });

  it('저장 안 한 것이 있으면 묻는다 — 머물면 설정도 커뮤니티도 그대로다', () => {
    const { emit } = fakeEventSurface();
    const open = vi.fn();
    render(<Harness dirty open={open} />);
    emit(target);
    expect(screen.getByText('settings')).toBeTruthy();
    expect(open).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText('stay'));
    expect(screen.getByText('settings')).toBeTruthy();
    expect(open).not.toHaveBeenCalled();
  });

  it('저장 안 한 것을 버리기로 하면 그때 닫고 연다', () => {
    const { emit } = fakeEventSurface();
    const open = vi.fn();
    render(<Harness dirty open={open} />);
    emit(target);
    fireEvent.click(screen.getByText('discard'));
    expect(screen.getByText('workspace')).toBeTruthy();
    expect(open).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledWith(target);
  });
});

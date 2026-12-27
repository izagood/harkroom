import type { ThreadPlanProgress } from '@harkroom/shared';
import { ThreadPlanButton } from '../../src/components/ThreadPlanButton';
import { ThreadSide, useThreadSide } from '../../src/components/ThreadSide';

/** 스레드 머리의 계획 버튼과 옆 칸을 스레드 화면과 같은 배선으로 세운다. `paneWidth` 를 비우면 넓은 칸이다. */
export function PlanInThread({ rootId, progress, paneWidth = null }: {
  rootId: string; progress: ThreadPlanProgress | null; paneWidth?: number | null;
}) {
  const side = useThreadSide({ rootId, progress, paneWidth, terminals: [], latestPreview: null });
  return (
    <>
      <ThreadPlanButton panel={side.plan} visible={side.active === 'plan'} onToggle={side.togglePlan} />
      <ThreadSide side={side} />
    </>
  );
}

import { useT } from '../../i18n/useT';
import type { SandboxMix } from '../../lib/sandboxMix';

/**
 * 기기 줄 아래의 회색 한 줄 — 샌드박스 없이 도는 일도 있다. 오래 이어지는 정상 상태라 파랑(저절로 풀림)·주황(사람이 할 일)을
 * 쓰지 않는다. 섞임은 동그라미 ⓘ, 모름은 점선 네모 ? 로 모양이 갈린다(적록색약).
 */
export function SandboxMixNote({ mix, testId }: { mix: SandboxMix; testId?: string }) {
  const t = useT();
  return (
    <div data-testid={testId} data-state={mix} className="mt-1 flex items-start gap-1.5 text-meta text-fg-muted">
      {mix === 'mixed' ? <InfoGlyph /> : (
        <span aria-hidden="true" className="mt-0.5 grid size-4 shrink-0 place-items-center rounded-sm border border-dashed border-border-strong font-semibold leading-none">?</span>
      )}
      <div className="min-w-0">{t(mix === 'mixed' ? 'devices.sandbox.mixed' : 'devices.sandbox.unknown')}</div>
    </div>
  );
}

/** 펼친 칸의 설명. 못 읽었을 때는 무엇을 세는지 적지 않는다 — 센 것이 없다. */
export function SandboxMixDetail({ mix, head, testId }: { mix: SandboxMix; head: string; testId?: string }) {
  const t = useT();
  return (
    <div data-testid={testId}>
      <h4 className={head}>{t('devices.sandbox.title')}</h4>
      <p>{t(mix === 'mixed' ? 'devices.sandbox.mixedMore' : 'devices.sandbox.unknownMore')}</p>
      <p className="text-meta text-fg-muted">{t('devices.sandbox.what')}{mix === 'mixed' && ` ${t('devices.sandbox.counts')}`}</p>
    </div>
  );
}

/** 글자 ⓘ 는 글꼴에 따라 크기가 달라 직접 그린다. */
function InfoGlyph() {
  return (
    <svg aria-hidden="true" viewBox="0 0 16 16" className="mt-0.5 size-4 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round">
      <circle cx="8" cy="8" r="6.5" /><path d="M8 7.5v3.5M8 5v.01" />
    </svg>
  );
}

/**
 * 이 기기의 `grok`(xAI grok CLI) — 있는지·어느 판인지 보이고, 사람이 누를 때만 받는다. 받는 주소·판·자리는 오퍼레이터가 정한다.
 *
 * 구독 로그인 칸과 API 키 칸이 같은 줄을 쓴다. 상태를 읽지 못하면(옛 오퍼레이터·브라우저) 줄을 그리지 않는다 — 판이 안 맞으면
 * 오퍼레이터와 러너가 따로 막는다.
 */
import { useCallback, useEffect, useRef, useState } from 'react';

import type { MessageKey } from '../../i18n/en';
import { useT } from '../../i18n/useT';
import { errorText } from '../../lib/errorText';
import { hasHarnessAccountsSurface, harnessInstall, harnessInstallStatus, type HarnessInstallStatus } from '../../lib/harnessAccounts';
import { Button } from './primitives';
import { Mark, RowNote } from './rows';

const POLL_MS = 1000;

export interface GrokCli {
  /** `loading` = 아직 모름, `unknown` = 읽을 길이 없다. */
  kind: 'loading' | 'unknown' | 'known';
  status: HarnessInstallStatus | null;
  /** 설치 요청 자체가 거절된 까닭. */
  refused: unknown;
  install(): void;
}

/** `on` 일 때만 묻는다. 받는 동안은 다시 물어 끝을 안다. */
export function useGrokCli(on: boolean): GrokCli {
  const [kind, setKind] = useState<GrokCli['kind']>('loading');
  const [status, setStatus] = useState<HarnessInstallStatus | null>(null);
  const [refused, setRefused] = useState<unknown>(null);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const read = useCallback(async () => {
    try {
      if (!hasHarnessAccountsSurface()) throw new Error('no surface');
      const next = await harnessInstallStatus('grok');
      if (alive.current) { setStatus(next); setKind('known'); }
    } catch {
      // 받는 중에 한 번 못 읽은 것으로 줄을 지우지 않는다 — 새 객체로 바꿔 다음 물음을 잇는다.
      if (alive.current) { setKind((cur) => (cur === 'known' ? cur : 'unknown')); setStatus((cur) => cur && { ...cur }); }
    }
  }, []);
  useEffect(() => { if (on) void read(); }, [on, read]);
  useEffect(() => {
    if (!on || status?.state !== 'installing') return;
    const timer = setTimeout(() => void read(), POLL_MS);
    return () => clearTimeout(timer);
  }, [on, status, read]);
  const install = () => {
    setRefused(null);
    setStatus((cur) => cur && { ...cur, state: 'installing', receivedBytes: 0, totalBytes: null });
    void harnessInstall('grok').catch((err: unknown) => { if (alive.current) setRefused(err); }).then(read);
  };
  return { kind, status, refused, install };
}

/** 판이 안 맞아 지금 로그인할 수 없는가. 상태를 모르면 막지 않는다 — 오퍼레이터가 창을 열기 전에 잰다. */
export const grokBlocked = (cli: GrokCli): boolean => cli.kind === 'loading' || grokNeedsCli(cli) || grokNoLogin(cli);

/** 쓸 수 있는 판이 없는 것이 확실한가. */
export const grokNeedsCli = (cli: GrokCli): boolean => cli.kind === 'known' && cli.status?.state !== 'ready';

/** 이 기기에서 구독 로그인을 할 수 없는 것이 확실한가. */
export const grokNoLogin = (cli: GrokCli): boolean => cli.status?.canLogin === false;

/** 로그인 안내를 세울 자리인가. 하크룸이 설치할 수도 없는 기기에서는 API 키로도 일하지 못한다 — 그때는 `GrokCliRow` 의 까닭만 보인다. */
export const grokLoginNote = (cli: GrokCli): boolean => grokNoLogin(cli) && (cli.status?.supported !== false || cli.status.state === 'ready');

/** 구독 로그인을 할 수 없는 기기의 안내. */
export function GrokNoLoginNote() {
  const t = useT();
  return <div data-testid="grok-no-login" className="break-keep px-3.5 py-3 text-meta text-fg"><span aria-hidden="true">! </span>{t('grok.loginUnsupported')}</div>;
}

const FAILED: Record<string, MessageKey> = { network: 'grok.failed', disk: 'grok.failedDisk' };

function found(s: HarnessInstallStatus): { key: MessageKey; version: string } {
  if (s.version) return { key: 'grok.old', version: s.version };
  return { key: s.state === 'old' || s.present ? 'grok.unreadable' : 'grok.missing', version: '' };
}

const megabytes = (bytes: number): string => `${Math.round(bytes / 1_000_000)}MB`;

/** 설정 칸의 한 줄. `quiet` 은 꼭 깔지 않아도 되는 자리(API 키)다 — 단추가 으뜸이 아니고, 있으면 줄을 세우지 않는다. */
export function GrokCliRow({ cli, quiet = false }: { cli: GrokCli; quiet?: boolean }) {
  const t = useT();
  const s = cli.status;
  if (cli.kind !== 'known' || !s || (quiet && s.state === 'ready')) return null;
  const busy = s.state === 'installing';
  const percent = busy && s.totalBytes ? Math.min(100, Math.floor(((s.receivedBytes ?? 0) / s.totalBytes) * 100)) : null;
  const at = found(s);
  const target = s.targetVersion ?? '';
  return (
    <div data-testid="grok-cli" data-state={s.state} className="grid gap-x-4 gap-y-1 px-3.5 py-3 sm:grid-cols-[9rem_minmax(0,1fr)]">
      <span className="font-medium text-fg">{t('grok.cli')}</span>
      <div className="min-w-0 space-y-1.5 break-keep text-meta">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="inline-flex flex-wrap items-center gap-x-1.5">
          <span role="status">
            {s.state === 'ready' ? <Mark kind="ok">{s.version ? t('grok.installed', { version: s.version }) : t('aiConn.thisDevice')}</Mark>
              : busy ? <span className="font-medium text-state-active"><span aria-hidden="true">◌ </span>{t('grok.installing')}</span>
                : <Mark kind="attention">{t(at.key, { version: at.version, target })}</Mark>}
          </span>
          {/* 1초마다 바뀌는 수라 읽어 주는 칸(status) 밖에 둔다. */}
          {percent !== null && <span data-testid="grok-cli-percent" className="tabular-nums text-fg-muted">{percent}%</span>}
          </span>
          {s.state !== 'ready' && s.supported && (
            <Button variant={quiet ? 'secondary' : 'solid'} disabled={busy} ariaBusy={busy} testId="grok-install" onClick={cli.install}>
              {t(s.state === 'failed' ? 'common.retry' : s.state === 'old' ? 'grok.installNew' : 'grok.install', { target })}
            </Button>
          )}
        </div>
        {s.state === 'failed' && <RowNote testId="grok-install-failed">{t(FAILED[s.error ?? ''] ?? 'grok.failedFile')}</RowNote>}
        {cli.refused !== null && !busy && s.state !== 'ready' && <RowNote testId="grok-install-refused">{errorText(cli.refused, t)}</RowNote>}
        {quiet && <p className="text-fg">{t(s.supported ? 'grok.keyNeedsCli' : 'grok.keyOnly')}</p>}
        {s.state !== 'ready' && (s.supported ? (
          <>
            {!busy && s.downloadBytes && <p className="text-fg-muted">{t('grok.installNote', { size: megabytes(s.downloadBytes) })}</p>}
            {s.source && <code data-testid="grok-source" className="block break-all font-mono text-fg">{s.source}</code>}
          </>
        ) : <p className="text-fg-muted">{t('grok.unsupported')}</p>)}
      </div>
    </div>
  );
}

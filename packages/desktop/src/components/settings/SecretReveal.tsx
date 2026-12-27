import { useEffect, useRef, useState } from 'react';
import { compareRelease } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { ApiError, type SecretView } from '../../lib/api';
import { useLocale, useT } from '../../i18n/useT';
import { writeConcealed } from '../../lib/concealedClipboard';
import { copyText } from '../../lib/clipboard';
import { Button } from './primitives';
import { Overlay } from '../Overlay';

/**
 * 비밀 보관소 **소유자 보기**(114, 스레드 464aff1c · designer 시안 v3). 서버 판정은 `secretRoutes.ts` 의
 * `POST /secrets/:id/reveal` 과 `/auth/step-up` — 이 파일은 그 위의 화면이다.
 *
 * 지키는 것:
 * - **잠금 해제는 보관소 단위**(소유자): 비밀번호를 한 번 넣으면 모든 행을 더 묻지 않고 본다. 끝 시각은
 *   서버가 준 `steppedUpUntil` 로만 그린다 — 화면이 따로 세면 서버와 어긋난다.
 * - **값은 이 컴포넌트의 지역 상태에만** 둔다(store·로그·i18n 인자 밖). 30초 뒤, 잠기면, 창을 숨기면 지운다.
 * - **복사도 서버에서 다시 받는다**(`action: 'copy'`) — 화면에 떠 있는 값을 복사하면 「복사함」이 자기 신고가 된다.
 * - 잠그기·설정 닫기·앱 숨김은 `DELETE /auth/step-up` 을 부르되 **응답을 기다리지 않고** 화면부터 잠근다.
 */

/** 소유자 보기가 들어간 서버 릴리스(#1253). 이보다 낮으면 버튼을 숨긴다. */
export const SECRET_REVEAL_SINCE = '0.4.20';
const HIDE_AFTER_S = 30;

export function useRevealSupported(): boolean {
  const version = useActiveStore((s) => s.serverVersion?.version ?? null);
  return version !== null && (compareRelease(version, SECRET_REVEAL_SINCE) ?? -1) >= 0;
}

/** 기록에 남길 「어디서」 — 앱이 스스로 밝히는 판·OS 다(서버는 검증하지 않는다). */
export function clientLabel(): string {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  const os = /Mac/i.test(ua) ? 'macOS' : /Win/i.test(ua) ? 'Windows' : /Linux/i.test(ua) ? 'Linux' : 'web';
  const v = typeof __APP_VERSION__ === 'string' ? __APP_VERSION__ : '?';
  return `Harkroom ${v} · ${os}`;
}

/** 429 의 남은 초 — 본문 `error.retryAfterSec`(F1). 없으면 null. */
export function retryAfterSec(e: unknown): number | null {
  if (!(e instanceof ApiError) || e.status !== 429) return null;
  const n = (e.payload as { error?: { retryAfterSec?: unknown } } | null)?.error?.retryAfterSec;
  return typeof n === 'number' && n > 0 ? n : null;
}

export type UnlockState = { until: number | null; autoLocked: boolean };

/**
 * 요청 하나의 표(security #1261 n1). 잠글 때마다 세대가 오르고, 그보다 앞서 시작한 요청의 결과는 버린다 —
 * 늦게 온 응답이 머리줄을 다시 「풀림」으로 그리거나 클립보드에 값을 넣지 않게.
 */
export type Ticket = { live: () => boolean; until: (iso: string) => void };

/** 429 의 남은 시간을 사람 말로 — 분은 올림, 60초 미만이면 「잠시 뒤」(「0분 뒤」를 만들지 않는다, designer). */
export function waitText(t: ReturnType<typeof useT>, sec: number, minutesKey: 'secrets.unlockLimited' | 'secrets.revealLimited'): string {
  if (sec < 60) return t(minutesKey === 'secrets.unlockLimited' ? 'secrets.unlockLimitedSoon' : 'secrets.revealLimitedSoon');
  return t(minutesKey, { n: String(Math.ceil(sec / 60)) });
}

/** 값 보기 띠: 잠김 → [잠금 풀기], 풀림 → 「값 보기 열림 · HH:MM까지」[잠그기]. 저절로 잠기면 그 까닭을 한 번 읽어 준다. */
export function UnlockBar({ unlock, onLock, onUnlock }: { unlock: UnlockState; onLock: () => void; onUnlock: () => void }) {
  const t = useT();
  const locale = useLocale();
  const open = unlock.until !== null;
  const time = open ? new Date(unlock.until!).toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' }) : '';
  return (
    <div className="mb-4 flex flex-wrap items-center gap-x-3 gap-y-2 rounded-card border border-border bg-surface-sunken px-3.5 py-2.5" data-testid={open ? 'secrets-unlocked' : 'secrets-locked'}>
      <div className="min-w-0 flex-[1_1_260px] break-keep">
        <b className="font-semibold text-fg">{open ? t('secrets.unlockedUntil', { time }) : t('secrets.lockedTitle')}</b>{' '}
        <span className="text-fg-muted">{t(open ? 'secrets.unlockedTitle' : 'secrets.lockedNote')}</span>{' '}
        <span aria-live="polite" className="text-fg-muted" data-testid="secrets-autolocked">{!open && unlock.autoLocked ? t('secrets.autoLocked') : ''}</span>
      </div>
      <Button onClick={open ? onLock : onUnlock}>{t(open ? 'secrets.lock' : 'secrets.unlockOpen')}</Button>
    </div>
  );
}

/** 비밀번호 확인 창 하나. 성공하면 `onDone(until)` — 누른 행이 있으면 부르는 쪽이 바로 연다. */
export function UnlockDialog({ thenName, onDone, onCancel }: {
  thenName: string | null; onDone: (until: string) => void; onCancel: () => void;
}) {
  const t = useT();
  const [password, setPassword] = useState('');
  const [error, setError] = useState<{ kind: 'wrong' } | { kind: 'limited'; sec: number } | { kind: 'other' } | null>(null);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => { input.current?.focus(); }, []);
  const submit = async () => {
    if (!password || busy) return;
    setBusy(true); setError(null);
    try {
      const r = await getController().unlockSecrets(password);
      setPassword('');
      onDone(r.steppedUpUntil);
    } catch (e) {
      const wait = retryAfterSec(e);
      if (wait !== null) setError({ kind: 'limited', sec: wait });
      else if (e instanceof ApiError && e.status === 401) { setError({ kind: 'wrong' }); input.current?.select(); }
      else setError({ kind: 'other' });
    } finally { setBusy(false); }
  };
  const limited = error?.kind === 'limited';
  return (
    // 다른 확인 창과 같은 겹창(`Overlay`) — Esc·바깥 클릭은 취소, 포커스는 창 안에 갇힌다(designer #1261 수2).
    // 도는 동안은 닫지 않는다(`ConfirmDialog` 의 busy 와 같은 규칙).
    <Overlay label={t('secrets.unlockTitle')} onClose={busy ? noop : onCancel} align="center" className="w-[min(420px,calc(100vw-32px))]">
      <div className="p-5" data-testid="secrets-unlock-dialog">
        <h2 className="text-title font-semibold text-fg">{t('secrets.unlockTitle')}</h2>
        <p className="mt-1 text-meta text-fg-muted">{t('secrets.unlockBody')}</p>
        {thenName && <p className="mt-1 text-meta text-fg-muted">{t('secrets.unlockThen', { name: thenName })}</p>}
        <form onSubmit={(e) => { e.preventDefault(); void submit(); }} className="mt-3">
          <label htmlFor="secrets-unlock-password" className="mb-1 block font-medium text-fg">{t('secrets.unlockPassword')}</label>
          <input id="secrets-unlock-password" ref={input} type="password" autoComplete="current-password" value={password} disabled={limited}
            onChange={(e) => setPassword(e.target.value)} aria-invalid={error?.kind === 'wrong' || undefined}
            data-testid="secrets-unlock-password"
            className={`w-full min-h-9 rounded-row border bg-field px-2.5 py-1.5 text-body text-fg ${error?.kind === 'wrong' ? 'border-danger' : 'border-border-strong'}`} />
          {error && (
            <p role="alert" className="mt-1 text-meta text-danger" data-testid="secrets-unlock-error">
              {error.kind === 'wrong' ? t('secrets.unlockWrong') : error.kind === 'limited' ? waitText(t, error.sec, 'secrets.unlockLimited') : t('secrets.unlockFailed')}
            </p>
          )}
          <div className="mt-3 flex justify-end gap-2">
            <Button onClick={onCancel}>{t('secrets.cancel')}</Button>
            <Button type="submit" variant="solid" disabled={limited || busy || !password} ariaBusy={busy} testId="secrets-unlock-submit">{t('secrets.unlockSubmit')}</Button>
          </div>
        </form>
      </div>
    </Overlay>
  );
}

function noop(): void {}

/**
 * 행 아래 값 패널(text). 열리면 서버에서 받아 30초 보이고 가린다. 가린 뒤에는 한 줄로 줄이고 [다시 보기]·[닫기].
 * 카운트다운 숫자에는 aria-live 를 걸지 않는다(매초 읽힌다) — 가려질 때 한 번만 알린다.
 */
export function RevealPanel({ secret, ticket, onLocked, onClose, onToast }: {
  secret: SecretView; ticket: () => Ticket; onLocked: () => void; onClose: () => void; onToast: (text: string) => void;
}) {
  const t = useT();
  const [value, setValue] = useState<string | null>(null);
  const [left, setLeft] = useState(HIDE_AFTER_S);
  const [hidden, setHidden] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const pre = useRef<HTMLPreElement>(null);

  useEffect(() => {
    let live = true;
    const tk = ticket();
    setValue(null); setHidden(false); setLeft(HIDE_AFTER_S); setError(null);
    getController().revealSecret(secret.id, { action: 'view', client: clientLabel() }).then((r) => {
      if (!live || !tk.live()) return;
      tk.until(r.steppedUpUntil);
      setValue(r.value ?? '');
    }, (e) => {
      if (!live || !tk.live()) return;
      if (e instanceof ApiError && e.status === 403) { onLocked(); return; }
      const wait = retryAfterSec(e);
      setError(wait !== null ? waitText(t, wait, 'secrets.revealLimited') : t('secrets.revealFailed'));
    });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 다시 보기(round)마다 새로 받는다.
  }, [secret.id, round]);

  useEffect(() => {
    if (value === null || hidden) return;
    if (left <= 0) { setValue(null); setHidden(true); return; }
    const timer = setTimeout(() => setLeft((n) => n - 1), 1000);
    return () => clearTimeout(timer);
  }, [value, left, hidden]);

  const copy = async () => {
    const tk = ticket();
    try {
      const r = await getController().revealSecret(secret.id, { action: 'copy', client: clientLabel() });
      // 그 사이 잠갔으면 클립보드에 넣지 않는다(n1). 서버는 이미 내줬고 그 기록은 남는다.
      if (!tk.live()) return;
      tk.until(r.steppedUpUntil);
      const text = r.value ?? '';
      if (await writeConcealed(text)) { onToast(t('secrets.copiedCleared', { name: secret.name })); return; }
      // 일반 복사로 물러난다 — 실제로 들어갔을 때만 「복사함」이라고 말한다(n3).
      const outcome = await copyText(text, pre.current);
      onToast(outcome === 'copied' ? t('secrets.copiedManual', { name: secret.name })
        : outcome === 'selected' ? t('secrets.copySelected') : t('secrets.copyFailed'));
    } catch (e) {
      if (!tk.live()) return;
      if (e instanceof ApiError && e.status === 403) { onLocked(); return; }
      setError(t('secrets.revealFailed'));
    }
  };

  return (
    <div className="rounded-row bg-surface-sunken px-3 py-2.5" data-testid="secret-reveal">
      {error && <p role="alert" className="text-meta text-danger">{error}</p>}
      {hidden && (
        <div>
          <div className="flex flex-wrap items-center gap-2 text-meta" role="status">
            <span className="font-mono text-fg-subtle">••••</span>
            <span className="text-fg-muted">{t('secrets.revealHidden')}</span>
            <span className="ml-auto flex gap-1">
              <Button onClick={() => setRound((n) => n + 1)}>{t('secrets.revealAgain')}</Button>
              <Button onClick={onClose}>{t('secrets.close')}</Button>
            </span>
          </div>
          <p className="mt-1 text-meta text-fg-subtle">{t('secrets.revealAgainNote')}</p>
        </div>
      )}
      {!hidden && value !== null && (
        <div>
          <div className="flex items-center gap-2 text-meta">
            <span className="text-fg-muted" data-testid="secret-reveal-countdown">{t('secrets.revealCountdown', { n: String(left) })}</span>
            <span className="ml-auto flex gap-1">
              <Button onClick={() => void copy()}>{t('secrets.copy')}</Button>
              <Button onClick={() => { setValue(null); setHidden(true); }}>{t('secrets.hide')}</Button>
            </span>
          </div>
          <div className="mt-1 h-0.5 w-full bg-border" aria-hidden="true">
            <div className="h-0.5 bg-fg-subtle" style={{ width: `${(left / HIDE_AFTER_S) * 100}%` }} />
          </div>
          <pre ref={pre} className="mt-2 max-h-[10.5em] overflow-auto whitespace-pre-wrap break-all font-mono text-meta text-fg" data-testid="secret-reveal-value">{value}</pre>
        </div>
      )}
      {!hidden && value === null && !error && <p className="text-meta text-fg-muted">{t('secrets.loading')}</p>}
    </div>
  );
}

/** file 종류는 미리보기 없이 내려받기만 한다 — 바이너리를 글자로 보이면 깨지고 화면에 오래 남는다. */
export async function downloadSecretFile(secret: SecretView, tk: Ticket): Promise<boolean> {
  const r = await getController().revealSecret(secret.id, { action: 'download', client: clientLabel() });
  // 그 사이 잠갔으면 파일을 만들지 않는다(n1).
  if (!tk.live()) return false;
  tk.until(r.steppedUpUntil);
  const bin = atob(r.valueBase64 ?? '');
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  const url = URL.createObjectURL(new Blob([bytes], { type: 'application/octet-stream' }));
  const a = document.createElement('a');
  a.href = url; a.download = r.filename ?? secret.filename ?? secret.name;
  document.body.appendChild(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  return true;
}

/** 아래쪽 짧은 알림(#1212 저장 토스트와 같은 모양: accent 없음, 가리키는 동안 멈춤). */
export function RevealToast({ text, onDone }: { text: string; onDone: () => void }) {
  const [paused, setPaused] = useState(false);
  useEffect(() => {
    if (paused) return;
    const timer = setTimeout(onDone, 4000);
    return () => clearTimeout(timer);
  }, [paused, onDone, text]);
  return (
    <div role="status" data-testid="secrets-toast"
      onMouseEnter={() => setPaused(true)} onMouseLeave={() => setPaused(false)} onFocus={() => setPaused(true)} onBlur={() => setPaused(false)}
      className="fixed bottom-4 left-1/2 z-50 -translate-x-1/2 rounded bg-surface-raised px-3 py-2 text-meta text-fg shadow-float">
      {text}
    </div>
  );
}

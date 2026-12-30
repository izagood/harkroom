import { useState, type CSSProperties } from 'react';
import type { SettingWithholdFound } from '../../lib/api';
import { errorText } from '../../lib/errorText';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useT } from '../../i18n/useT';
import { Button } from './primitives';
import { RowNote } from './rows';
import { Dialog, Notice, Points } from './settingChangeParts';

const MIN = 8;
const places = (f: SettingWithholdFound) => f.changes + f.cards + f.skillVersions + f.confirmedSkills;

/**
 * 기록에 남은 비밀 값을 찾아 가린다. 먼저 몇 곳인지 보이고, 확인한 뒤에 가린다 — 되돌릴 수 없다.
 * 값은 이 창의 상태에만 있고, 가리거나 닫으면 사라진다. 오류 글에도 싣지 않는다.
 */
export function SettingWithholdDialog({ onClose }: { onClose(changed: boolean): void }) {
  const t = useT();
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const [value, setValue] = useState('');
  const [show, setShow] = useState(false);
  const [found, setFound] = useState<SettingWithholdFound | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const short = value.trim().length < MIN;

  const send = async (apply: boolean) => {
    setBusy(true);
    setError(null);
    try {
      const f = await getController().withholdSettingValue(value, apply);
      if (places(f) === 0) { setFound(null); setError(t('settingChanges.withhold.none')); }
      else { setFound(f); if (f.applied) setValue(''); }
    } catch (e) {
      setError(errorText(e, t, t(apply ? 'settingChanges.withhold.failed' : 'settingChanges.withhold.findFailed')));
    } finally {
      setBusy(false);
    }
  };
  const list = found && [
    found.changes > 0 && `${t('settingChanges.tab.log')} ${found.changes}`,
    found.cards > 0 && `${t('settingChanges.withhold.cards')} ${found.cards}`,
    found.skillVersions > 0 && `${t('settingChanges.withhold.versions')} ${found.skillVersions}`,
    found.confirmedSkills > 0 && `${t('settingChanges.withhold.confirmed')} ${found.confirmedSkills}`,
  ].filter(Boolean).join(' · ');
  const rotate = <p className="mt-3 text-fg">{t('settingChanges.withhold.rotate')}</p>;
  const skillsSkipped = !isAdmin && <Notice testId="setting-withhold-no-skills">{t('settingChanges.withhold.noSkills')}</Notice>;

  const wide = value.trim().includes('\n') && <Notice testId="setting-withhold-lines">{t('settingChanges.withhold.lines')}</Notice>;

  if (found?.applied) {
    return (
      <Dialog testId="setting-withhold-dialog" title={t('settingChanges.withhold.open')} onClose={() => onClose(true)}
        actions={<Button variant="solid" onClick={() => onClose(true)}>{t('settingChanges.close')}</Button>}>
        <p role="status" className="font-medium text-fg">✓ {t('settingChanges.withhold.done', { count: places(found) })}</p>
        <p className="mt-1 text-meta text-fg-muted">{list}</p>
        {skillsSkipped}{rotate}
      </Dialog>
    );
  }
  if (found) {
    return (
      <Dialog testId="setting-withhold-dialog" busy={busy} title={t('settingChanges.withhold.title', { count: places(found) })} onClose={() => onClose(false)} actions={<>
        <Button disabled={busy} onClick={() => onClose(false)}>{t('skills.confirm.cancel')}</Button>
        <Button testId="setting-withhold-apply" variant="solid" disabled={busy} ariaBusy={busy} onClick={() => void send(true)}>{t('settingChanges.withhold.apply', { count: places(found) })}</Button>
      </>}>
        <p className="text-fg">{list}</p>
        {wide}
        {skillsSkipped}
        <Notice testId="setting-withhold-live">{t('settingChanges.withhold.live')}</Notice>
        <p className="mt-3 font-semibold text-fg">{t('settingChanges.withhold.lost')}</p>
        <Points mark="✗" items={[
          t('settingChanges.withhold.lostValue'),
          found.changes > 0 && t('settingChanges.withhold.lostUndo', { count: found.changes }),
          found.waitingCards > 0 && t('settingChanges.withhold.lostCards', { count: found.waitingCards }),
          found.skillVersions > 0 && t('settingChanges.withhold.lostVersions', { count: found.skillVersions }),
          found.confirmedSkills > 0 && t('settingChanges.withhold.lostConfirmed', { count: found.confirmedSkills }),
        ]} />
        {rotate}
        {error && <RowNote className="mt-2">✕ {error}</RowNote>}
      </Dialog>
    );
  }
  return (
    <Dialog testId="setting-withhold-dialog" busy={busy} title={t('settingChanges.withhold.open')} onClose={() => onClose(false)} actions={<>
      <Button disabled={busy} onClick={() => onClose(false)}>{t('skills.confirm.cancel')}</Button>
      <Button testId="setting-withhold-find" variant="solid" disabled={busy || short} ariaBusy={busy} onClick={() => void send(false)}>{t('settingChanges.withhold.find')}</Button>
    </>}>
      <p className="text-fg">{t('settingChanges.withhold.about')}</p>
      <p className="mt-1 text-meta text-fg-muted">{t('settingChanges.withhold.mine')}</p>
      {skillsSkipped}
      <Notice testId="setting-withhold-live">{t('settingChanges.withhold.live')}</Notice>
      <label className="mt-3 block font-medium text-fg" htmlFor="setting-withhold-value">{t('settingChanges.withhold.value')}</label>
      <div className="mt-1 flex items-start gap-2">
        {/* 개인 키처럼 여러 줄인 값도 그대로 받는다 — 한 줄 칸은 붙여 넣을 때 줄바꿈을 지워 값을 못 찾는다. */}
        <textarea id="setting-withhold-value" data-testid="setting-withhold-value" data-masked={!show} rows={3} autoComplete="off" autoCapitalize="off" autoCorrect="off" spellCheck={false} value={value} disabled={busy}
          style={show ? undefined : ({ WebkitTextSecurity: 'disc' } as CSSProperties)}
          className="min-w-0 flex-1 resize-none rounded-row border border-border-strong bg-field px-3 py-2 text-body text-fg"
          onChange={(e) => { setValue(e.target.value); setError(null); }}
          onKeyDown={(e) => { if (e.key !== 'Enter' || e.shiftKey) return; e.preventDefault(); if (!e.nativeEvent.isComposing && !short && !busy) void send(false); }} />
        <Button ariaLabel={t(show ? 'settingChanges.withhold.hideValue' : 'settingChanges.withhold.showValue')} onClick={() => setShow(!show)}>{t(show ? 'settingChanges.withhold.hide' : 'settingChanges.withhold.show')}</Button>
      </div>
      {wide}
      {value !== '' && short && <p className="mt-1.5 text-meta text-fg">! {t('settingChanges.withhold.short')}</p>}
      {error && <RowNote testId="setting-withhold-error" className="mt-1.5">✕ {error}</RowNote>}
    </Dialog>
  );
}

/**
 * 「AI 연결」의 회사·개인 표시. 설정 변경 기능이 켜진 서버에서만 선다 — 표시는 에이전트가 쓸 풀을 바꿀 때 물을지 정하는 데만 쓰인다.
 *
 * - 표시는 그 줄의 주인만 적는다. 관리자에게는 남의 줄도 오므로 `mine` 인 풀·기기 로그인과 내 키만 다룬다.
 * - 이름을 보고 미리 채우거나 권하지 않는다. 회사와 개인은 색과 함께 모양(■·◆·점선 ?)과 글자로 가른다.
 * - 계정이 바뀌었을 수 있으면 서버가 표시를 지운다. 이 화면이 떠 있는 사이 지워진 것은 말하고 다시 고르게 한다.
 */
import { useEffect, useRef, useState } from 'react';

import type { MessageKey } from '../../i18n';
import { useT } from '../../i18n/useT';
import type { AccountSide, ExecCredentialRow } from '../../lib/api';
import { errorText } from '../../lib/errorText';
import { getController } from '../../state/controller';
import { Menu } from '../Menu';
import { Button } from './primitives';
import { ChoiceSeg, RowActions, RowNote, SettingBox, SettingRow, Tag } from './rows';
import { serviceName } from './serviceName';
import { deviceNames, type PoolDeviceIndex } from './usePoolDevices';

type Mark = AccountSide | 'none';
const MARKS: readonly Mark[] = ['company', 'personal', 'none'];
const SIGN: Record<Mark, string> = { company: '■', personal: '◆', none: '?' };
const NAME: Record<Mark, MessageKey> = { company: 'aiSide.company', personal: 'aiSide.personal', none: 'aiSide.none' };
const LOOK: Record<Mark, string> = {
  company: 'border-state-active bg-state-active text-fg-on-strong', personal: 'border-warning bg-warning-surface text-warning', none: 'border-dashed border-border-strong text-fg',
};
const markOf = (row: ExecCredentialRow): Mark => row.accountSide ?? 'none';
const sideOf = (m: Mark): AccountSide | null => (m === 'none' ? null : m);

/** 이 앱이 도는 기기를 모르면 다른 기기라고 말하지 않는다. */
const whereKey = (row: ExecCredentialRow, devices: PoolDeviceIndex): MessageKey => (devices.thisDeviceId === null ? 'aiSide.local' : row.operatorId === devices.thisDeviceId ? 'aiSide.localHere' : 'aiSide.localElsewhere');

/** 표시할 줄 하나. `group` 은 한 번에 표시하기의 묶음이다. */
export interface SideLine { row: ExecCredentialRow; group: 'pool' | 'key' | 'local'; name: string; note: string }

async function save(devices: PoolDeviceIndex, id: string, mark: Mark): Promise<void> {
  await getController().api.setAccountSide(id, sideOf(mark));
  devices.noteSide(id, sideOf(mark));
}

/** 줄 이름 옆의 표시. 누르면 셋 중에서 바꾼다. */
export function SideTag({ row, name, devices }: { row: ExecCredentialRow; name: string; devices: PoolDeviceIndex }) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const now = markOf(row);
  const pick = async (next: Mark) => {
    if (busy || next === now) return;
    setBusy(true); setError(null);
    try { await save(devices, row.id, next); }
    catch (e) { setError(errorText(e, t, t('aiSide.failed'))); }
    setBusy(false);
  };
  return (
    <>
      <span className="relative inline-flex">
        <Menu placement="bottom" className="left-0" items={MARKS.map((m) => ({ label: `${m === now ? '✓ ' : ''}${SIGN[m]} ${t(NAME[m])}`, checkable: m !== now, onSelect: () => void pick(m) }))}
          renderTrigger={(p) => (
            <button {...p} type="button" disabled={busy} aria-busy={busy} data-testid={`ai-side-${row.id}`} aria-label={t('aiSide.change', { name, side: t(NAME[now]) })}
              className={`inline-flex items-center gap-1 whitespace-nowrap rounded-sm border px-1.5 text-meta font-semibold disabled:opacity-50 ${LOOK[now]}`}>
              <span aria-hidden="true">{SIGN[now]}</span>{t(NAME[now])}<span aria-hidden="true" className="font-normal">▾</span>
            </button>
          )} />
      </span>
      {error && <span role="alert" data-testid={`ai-side-error-${row.id}`} className="basis-full text-meta font-normal text-danger">{error}</span>}
    </>
  );
}

/** 문장에 적을 이름. 이름이 겹치는 줄에만 서비스를 붙인다 — Claude 와 ChatGPT 에 같은 이름의 풀이 있을 수 있다. */
const namesOf = (some: readonly SideLine[], all: readonly SideLine[], t: ReturnType<typeof useT>): string[] => some.map((l) => (
  all.some((x) => x !== l && x.name === l.name) ? t('aiSide.withService', { name: l.name, service: l.row.harnesses.map(serviceName).join(', ') }) : l.name));
/** 저장 실패에 적을 이름 수. 더 있으면 수만 적는다 — 까닭이 이름에 밀려나지 않게. */
const FAILED_NAMES = 3;

/** 표시가 지워진 줄을 말한다. */
function Lost({ lines, devices }: { lines: readonly SideLine[]; devices: PoolDeviceIndex }) {
  const t = useT();
  const names = namesOf(lines.filter((l) => devices.sideLost.has(l.row.id)), lines, t);
  if (names.length === 0) return null;
  return <p role="status" data-testid="ai-side-lost" className="text-meta text-fg [overflow-wrap:anywhere]">{t('aiSide.lost', { names: names.join(', ') })}</p>;
}

/** 표시 없는 연결이 있을 때 목록 위의 띠. */
export function SideBand({ lines, devices, onOpen }: { lines: readonly SideLine[]; devices: PoolDeviceIndex; onOpen(): void }) {
  const t = useT();
  const count = lines.filter((l) => !l.row.accountSide).length;
  if (count === 0) return null;
  return (
    <div data-testid="ai-side-band" className="mb-6 flex flex-wrap items-center gap-x-4 gap-y-2.5 rounded-card border border-warning bg-warning-surface px-3.5 py-3">
      <div className="min-w-0 flex-[1_1_260px] break-keep">
        <div className="font-semibold text-fg"><span aria-hidden="true">! </span>{t('aiSide.band', { count })}</div>
        <p className="text-meta text-fg">{t('aiSide.bandNote')}</p>
        <Lost lines={lines} devices={devices} />
      </div>
      <Button variant="solid" testId="ai-side-open" onClick={onOpen}>{t('aiSide.open')}</Button>
    </div>
  );
}

const GROUP: Record<SideLine['group'], MessageKey> = { pool: 'aiSide.pools', key: 'credKind.key', local: 'credKind.local' };

/** 한 번에 표시하기. 바꾼 줄만 하나씩 보내고, 못 보낸 것은 고른 채로 남긴다. */
export function SidePanel({ lines, devices, onClose }: { lines: readonly SideLine[]; devices: PoolDeviceIndex; onClose(saved: boolean): void }) {
  const t = useT();
  const [picks, setPicks] = useState<ReadonlyMap<string, Mark>>(new Map());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const title = useRef<HTMLHeadingElement>(null);
  useEffect(() => { title.current?.focus(); }, []);
  // 고르는 사이 서버가 표시를 지운 줄은 고른 것도 거둔다 — 계정이 바뀐 줄 모르고 고른 값이다. 그 뒤에 다시 고른 것은 둔다.
  const lostBefore = useRef(devices.sideLost);
  useEffect(() => {
    const fresh = [...devices.sideLost].filter((id) => !lostBefore.current.has(id));
    lostBefore.current = devices.sideLost;
    if (fresh.length > 0) setPicks((prev) => new Map([...prev].filter(([id]) => !fresh.includes(id))));
  }, [devices.sideLost]);
  const of = (l: SideLine): Mark => picks.get(l.row.id) ?? markOf(l.row);
  const changed = lines.filter((l) => of(l) !== markOf(l.row));
  const fill = (m: Mark) => setPicks(new Map(lines.map((l) => [l.row.id, m])));
  const submit = async () => {
    if (busy || changed.length === 0) return;
    setBusy(true); setError(null);
    const failed: SideLine[] = [];
    let why: unknown;
    for (const l of changed) {
      try { await save(devices, l.row.id, of(l)); } catch (e) { failed.push(l); why = e; }
    }
    if (failed.length === 0) { onClose(true); return; }
    const shown = namesOf(failed.slice(0, FAILED_NAMES), lines, t).join(', ');
    const names = failed.length > FAILED_NAMES ? t('aiSide.namesMore', { names: shown, n: failed.length - FAILED_NAMES }) : shown;
    setError(t('aiSide.saveFailed', { count: failed.length, names, reason: errorText(why, t, t('aiSide.failed')) }));
    setBusy(false);
  };
  const both = (['company', 'personal'] as const);
  return (
    <section data-testid="ai-side-panel" aria-label={t('aiSide.title')} className="mb-6 divide-y divide-border break-keep rounded-card border border-border bg-surface-raised">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2.5 px-3.5 py-3">
        <div className="min-w-0 flex-[1_1_260px]">
          <h3 ref={title} tabIndex={-1} className="font-semibold text-fg outline-none">{t('aiSide.title')}</h3>
          <p className="text-meta text-fg-muted">{t('aiSide.about')}</p>
          <Lost lines={lines} devices={devices} />
        </div>
        <div className="flex flex-wrap gap-2">
          {both.map((m) => <Button key={m} disabled={busy} testId={`ai-side-all-${m}`} ariaLabel={t('aiSide.all', { side: t(NAME[m]) })} onClick={() => fill(m)}>{t('aiSide.all', { side: `${SIGN[m]} ${t(NAME[m])}` })}</Button>)}
        </div>
      </div>
      {(['pool', 'key', 'local'] as const).map((g) => {
        const rows = lines.filter((l) => l.group === g);
        return rows.length > 0 && (
          <div key={g} className="divide-y divide-border">
            <h4 className="bg-surface-sunken px-3.5 py-1.5 text-meta font-semibold text-fg-muted">{t(GROUP[g])}</h4>
            {rows.map((l) => (
              <div key={l.row.id} data-testid={`ai-side-row-${l.row.id}`} className="flex flex-wrap items-center gap-x-4 gap-y-2 px-3.5 py-3">
                <div className="min-w-0 flex-[1_1_260px] [overflow-wrap:anywhere]"><span className="font-medium text-fg">{l.name}</span> <span className="text-meta text-fg-muted">{l.note}</span></div>
                <ChoiceSeg<Mark> dense label={t('aiSide.choose', { name: l.name })} value={of(l)} onChange={(m) => { if (!busy) setPicks((prev) => new Map(prev).set(l.row.id, m)); }}
                  options={MARKS.map((m) => ({ value: m, label: `${SIGN[m]} ${t(NAME[m])}`, ariaLabel: t(NAME[m]) }))} />
              </div>
            ))}
          </div>
        );
      })}
      <div className="space-y-2 px-3.5 py-3">
        <div className="flex flex-wrap items-center gap-2">
          <p data-testid="ai-side-counts" className="mr-auto text-meta text-fg">
            {MARKS.map((m) => `${SIGN[m]} ${t(NAME[m])} ${lines.filter((l) => of(l) === m).length}`).join(' · ')}
          </p>
          <RowActions>
            <Button disabled={busy} onClick={() => onClose(false)}>{t('skills.confirm.cancel')}</Button>
            {/* 보내는 동안 `disabled` 로 잠그면 실패했을 때 키보드 초점이 사라진다. */}
            <Button variant="solid" testId="ai-side-save" disabled={!busy && changed.length === 0} ariaDisabled={busy} ariaBusy={busy} onClick={() => void submit()}>{t('aiSide.save')}</Button>
          </RowActions>
        </div>
        {error && <RowNote testId="ai-side-save-failed">{error}</RowNote>}
      </div>
    </section>
  );
}

/** 기기에 직접 로그인한 계정들. 여기서는 표시만 바꾼다. */
export function DeviceLogins({ lines, devices }: { lines: readonly SideLine[]; devices: PoolDeviceIndex }) {
  const t = useT();
  const rows = lines.filter((l) => l.group === 'local');
  if (rows.length === 0) return null;
  return (
    <SettingBox title={t('credKind.local')}>
      {rows.map((l) => (
        <SettingRow key={l.row.id} testId={`ai-local-${l.row.id}`} note={t(whereKey(l.row, devices))}
          label={<span className="flex flex-wrap items-center gap-1.5"><span>{l.name}</span><SideTag row={l.row} name={l.name} devices={devices} /><Tag>{l.row.harnesses.map(serviceName).join(', ')}</Tag></span>} />
      ))}
    </SettingBox>
  );
}

/** 내가 표시할 수 있는 줄들. 목록을 못 읽었으면 null — 「표시가 없다」고 말하지 않는다. */
export function sideLines(devices: PoolDeviceIndex, keys: readonly { id: string; title: string }[], open: (harness: string) => boolean, t: ReturnType<typeof useT>): SideLine[] | null {
  if (!devices.lines) return null;
  const out: SideLine[] = [];
  const service = (row: ExecCredentialRow) => row.harnesses.map(serviceName).join(', ');
  for (const row of devices.lines) {
    if (row.kind === 'key') {
      const key = keys.find((k) => k.id === row.id);
      if (key) out.push({ row, group: 'key', name: key.title, note: '' });
    } else if (row.mine !== true || !row.harnesses.some(open)) continue;
    else if (row.kind === 'pool' && row.poolName) {
      const on = devices.devicesOfRow(row);
      out.push({ row, group: 'pool', name: row.poolName, note: [service(row), on && on.length > 0 && deviceNames(on, devices.thisDeviceId, t)].filter(Boolean).join(' · ') });
    } else if (row.kind === 'local' && row.operatorId) {
      // 등록을 푼 기기의 줄은 세지 않는다 — 어느 기기인지 말할 수 없다.
      const name = devices.deviceName(row.operatorId);
      if (name === null) continue;
      out.push({ row, group: 'local', name: name || t('aiConn.unnamedDevice'), note: `${service(row)} · ${t(whereKey(row, devices))}` });
    }
  }
  return out;
}

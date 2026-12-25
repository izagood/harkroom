import { useCallback, useEffect, useState } from 'react';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import type { SecretView } from '../../lib/api';
import { projectionBanner } from '../../lib/projectionBanner';
import { useAgo, useT } from '../../i18n/useT';
import { SettingsPage } from './primitives';
import { LoadError, Mark, SettingBox, SettingRow, Skeleton } from './rows';
import { ConnectorsSection } from './ConnectorsSection';
import { ProjectionUrl } from './ProjectionUrl';
import { McpServersSection } from './McpServersSettings';
import type { SectionId } from './sections';

/**
 * 설정 › 커뮤니티 › **외부 도구**(설정 10판). 에이전트가 바깥을 쓰게 하는 세 가지를 한 장에 둔다:
 *
 * 1. **도구(MCP)** — 이름은 커뮤니티가, 주소와 로그인은 기기가 갖는다.
 * 2. **API 연결** — 「비밀과 API」에서 옮겨 왔다. 키는 여전히 거기 있고, 여기서는 고르기만 한다.
 * 3. **변경 제안 연결(avcs)** — 관리자만. 투영 띠(`ProjectionBanner`)의 [설정 열기] 가 이 페이지를 지목한다.
 *
 * 누가 무엇을 하는지는 절마다 서버가 정한다: 도구 이름은 `agent.privileged`, API 연결은 **만든 사람**(지우기는
 * 관리자도), avcs 주소는 `requireAdmin`.
 */

/**
 * 투영이 지금 어떤 사정인가. 사정을 가르는 것은 `projectionBanner()` 한 벌이다 — 이 칸은 세 번째 판정자가 아니라
 * 세 번째 독자다. `null` 은 "정상" 이고, 그때만 이 칸이 자기 말을 쓴다.
 *
 * 관리자가 아니면 주소 칸은 없지만, **고장이 났을 때의 까닭은 보인다**: 화면 위쪽 띠가 멤버에게도 이 페이지를
 * 열어 주므로, 여기 한 마디도 없으면 열린 문 뒤가 빈다.
 */
function AvcsBox() {
  const t = useT();
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const status = useActiveStore((s) => s.projectionStatus);
  const error = useActiveStore((s) => s.projectionStatusError);
  const banner = projectionBanner({ status, error, ago: useAgo(), t });
  if (!isAdmin && (banner === null || !banner.strip)) return null;
  const off = banner?.testid === 'projection-unconfigured';
  return (
    <SettingBox title={t('integrations.projection')}>
      <SettingRow
        label={t('connection.projection')}
        note={banner && !off ? (
          <span>{banner.text}{banner.detail && <span className="ml-1 [overflow-wrap:anywhere]">{banner.detail}</span>}</span>
        ) : t('connection.projectionNote')}
      >
        <span data-testid="projection-row">
          {banner === null ? <Mark kind="ok">{t('connection.projectionRunning')}</Mark>
            : off ? <span className="text-meta text-fg-muted"><span aria-hidden>– </span>{t('projection.row.off')}</span>
              : <Mark kind="attention">{t('projection.row.trouble')}</Mark>}
        </span>
      </SettingRow>
      {isAdmin ? <ProjectionUrl /> : <p className="px-3.5 py-3 text-meta text-fg-muted">{t('projection.adminOnly')}</p>}
    </SettingBox>
  );
}

/**
 * API 연결 절은 **키로 고를 내 비밀 목록**이 있어야 선다 — 이름을 모르면 어느 키인지 말할 수 없다. 못 읽었으면
 * 빈 절 대신 그 사실과 [다시 시도] 를 세운다.
 */
function Connectors({ onOpenSection }: { onOpenSection?: (id: SectionId) => void }) {
  const t = useT();
  const [state, setState] = useState<{ enabled: boolean; secrets: SecretView[] } | 'loading' | 'error'>('loading');
  const load = useCallback(async () => {
    try { setState(await getController().listSecrets()); } catch { setState('error'); }
  }, []);
  useEffect(() => { void load(); }, [load]);
  if (state === 'loading') return <Skeleton label={t('secrets.loading')} rows={2} />;
  if (state === 'error') return <LoadError title={t('connectors.listFailed')} note={t('connectors.listFailedNote')} onRetry={() => { setState('loading'); void load(); }} />;
  return <ConnectorsSection secrets={state.secrets} enabled={state.enabled} onChanged={load} onOpenSecrets={onOpenSection && (() => onOpenSection('secrets'))} />;
}

export function IntegrationsSettings({ onOpenSection }: { onOpenSection?: (id: SectionId) => void } = {}) {
  const t = useT();
  return (
    <SettingsPage section="integrations" description={t('settings.desc.integrations')} layout="page">
      <McpServersSection />
      <Connectors onOpenSection={onOpenSection} />
      <AvcsBox />
    </SettingsPage>
  );
}

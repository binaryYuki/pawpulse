import type { ClusterStateName, UnitState } from '../api/types';
import { t } from '../i18n';
import { Badge, Dot, type Tone } from './ui/badge';

const unitMap = (): Record<UnitState, { tone: Tone; text: string }> => ({
  active: { tone: 'ok', text: t('Running', '运行中') },
  inactive: { tone: 'warn', text: t('Stopped', '已停止') },
  failed: { tone: 'bad', text: t('Failed', '失败') },
  not_installed: { tone: 'dim', text: t('Not installed', '未安装') },
  unsupported: { tone: 'dim', text: t('Unsupported', '不支持') },
});

export function UnitBadge({ state }: { state: UnitState }) {
  const u = unitMap()[state];
  return (
    <Badge tone={u.tone}>
      <Dot tone={u.tone} pulse={state === 'active'} />
      {u.text}
    </Badge>
  );
}

const clusterMap = (): Record<ClusterStateName, { tone: Tone; text: string }> => ({
  connecting: { tone: 'info', text: t('Connecting', '连接中') },
  synced: { tone: 'ok', text: t('Synced', '已同步') },
  failed: { tone: 'bad', text: t('Connection failed', '连接失败') },
});

export function ClusterBadge({ state }: { state: ClusterStateName }) {
  const c = clusterMap()[state];
  return (
    <Badge tone={c.tone}>
      <Dot tone={c.tone} pulse={state === 'connecting'} />
      {c.text}
    </Badge>
  );
}

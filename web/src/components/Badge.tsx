import type { ClusterStateName, UnitState } from '../api/types';
import { t } from '../i18n';

export type Tone = 'ok' | 'warn' | 'bad' | 'info' | 'dim';

export function Badge({ tone, icon, children }: { tone: Tone; icon: string; children: React.ReactNode }) {
  return (
    <span className={`badge badge-${tone}`}>
      <span aria-hidden="true">{icon}</span>
      {children}
    </span>
  );
}

const unitMap = (): Record<UnitState, { tone: Tone; icon: string; text: string }> => ({
  active: { tone: 'ok', icon: '●', text: t('Running', '运行中') },
  inactive: { tone: 'warn', icon: '○', text: t('Stopped', '已停止') },
  failed: { tone: 'bad', icon: '✗', text: t('Failed', '失败') },
  not_installed: { tone: 'dim', icon: '·', text: t('Not installed', '未安装') },
  unsupported: { tone: 'dim', icon: '·', text: t('Unsupported', '不支持') },
});

export function UnitBadge({ state }: { state: UnitState }) {
  const u = unitMap()[state];
  return <Badge tone={u.tone} icon={u.icon}>{u.text}</Badge>;
}

const clusterMap = (): Record<ClusterStateName, { tone: Tone; icon: string; text: string }> => ({
  connecting: { tone: 'info', icon: '…', text: t('Connecting', '连接中') },
  synced: { tone: 'ok', icon: '✓', text: t('Synced', '已同步') },
  failed: { tone: 'bad', icon: '✗', text: t('Connection failed', '连接失败') },
});

export function ClusterBadge({ state }: { state: ClusterStateName }) {
  const c = clusterMap()[state];
  return <Badge tone={c.tone} icon={c.icon}>{c.text}</Badge>;
}

import type { ClusterStateName, UnitState } from '../api/types';

export type Tone = 'ok' | 'warn' | 'bad' | 'info' | 'dim';

export function Badge({ tone, icon, children }: { tone: Tone; icon: string; children: React.ReactNode }) {
  return (
    <span className={`badge badge-${tone}`}>
      <span aria-hidden="true">{icon}</span>
      {children}
    </span>
  );
}

const UNIT: Record<UnitState, { tone: Tone; icon: string; text: string }> = {
  active: { tone: 'ok', icon: '●', text: '运行中' },
  inactive: { tone: 'warn', icon: '○', text: '已停止' },
  failed: { tone: 'bad', icon: '✗', text: '失败' },
  not_installed: { tone: 'dim', icon: '·', text: '未安装' },
  unsupported: { tone: 'dim', icon: '·', text: '不支持' },
};

export function UnitBadge({ state }: { state: UnitState }) {
  const u = UNIT[state];
  return <Badge tone={u.tone} icon={u.icon}>{u.text}</Badge>;
}

const CLUSTER: Record<ClusterStateName, { tone: Tone; icon: string; text: string }> = {
  connecting: { tone: 'info', icon: '…', text: '连接中' },
  synced: { tone: 'ok', icon: '✓', text: '已同步' },
  failed: { tone: 'bad', icon: '✗', text: '连接失败' },
};

export function ClusterBadge({ state }: { state: ClusterStateName }) {
  const c = CLUSTER[state];
  return <Badge tone={c.tone} icon={c.icon}>{c.text}</Badge>;
}

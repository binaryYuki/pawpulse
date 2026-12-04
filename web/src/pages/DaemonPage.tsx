import { useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import type { DaemonAction, LogUnit } from '../api/types';
import { UnitBadge } from '../components/Badge';
import { ConfirmDialog } from '../components/ConfirmDialog';
import { LogViewer } from '../components/LogViewer';
import { ErrorBox, KV, Loading, PageHead } from '../components/Page';
import { useOverview } from '../hooks';
import { pushToast } from '../store';

const ACTION_LABEL: Record<DaemonAction, string> = { start: '启动', stop: '停止', restart: '重启' };

export function DaemonPage() {
  const qc = useQueryClient();
  const q = useOverview();
  const [unit, setUnit] = useState<LogUnit>('daemon');
  const [confirm, setConfirm] = useState<DaemonAction | null>(null);

  const act = useMutation({
    mutationFn: (a: DaemonAction) => api.daemon(a),
    onSuccess: (_d, a) => {
      pushToast('success', `已${ACTION_LABEL[a]}守护进程`);
      void qc.invalidateQueries({ queryKey: ['overview'] });
    },
    onSettled: () => setConfirm(null),
  });

  const d = q.data?.daemon;
  const state = d?.state;
  const installed = state !== undefined && state !== 'not_installed' && state !== 'unsupported';

  return (
    <>
      <PageHead title="守护进程" desc="管理 pawpulse 守护进程（systemd 服务）并查看实时日志。" />
      {q.isPending && <Loading />}
      {q.isError && !q.data && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {d && (
        <section className="card" aria-labelledby="h-state">
          <h2 id="h-state">状态</h2>
          <div className="card-status">
            <UnitBadge state={d.state} />
          </div>
          <dl className="kvs">
            <KV k="详情">{d.detail ? <span className="mono">{d.detail}</span> : <span className="dim">—</span>}</KV>
            <KV k="版本"><span className="mono">{q.data?.version}</span></KV>
          </dl>
          {!installed && <p className="small warn"><span aria-hidden="true">! </span>{state === 'unsupported' ? '当前系统不支持用 systemd 管理守护进程。' : '守护进程尚未安装为系统服务，无法在这里控制。'}</p>}
          <div className="btn-row">
            <button type="button" className="btn" disabled={!installed || act.isPending || state === 'active'} onClick={() => act.mutate('start')}>
              启动
            </button>
            <button type="button" className="btn" disabled={!installed || act.isPending || state !== 'active'} onClick={() => setConfirm('stop')}>
              停止
            </button>
            <button type="button" className="btn" disabled={!installed || act.isPending} onClick={() => setConfirm('restart')}>
              重启
            </button>
            {act.isPending && !confirm && <span className="muted small">执行中…</span>}
          </div>
        </section>
      )}

      <section aria-labelledby="h-logs">
        <div className="section-head">
          <h2 id="h-logs">实时日志</h2>
          <div className="seg" role="group" aria-label="日志来源">
            {(['daemon', 'tunnel', 'panel'] as const).map((u) => (
              <button key={u} type="button" className="seg-btn" aria-pressed={unit === u} onClick={() => setUnit(u)}>
                {u === 'daemon' ? '守护进程' : u === 'tunnel' ? 'Tunnel' : '面板'}
              </button>
            ))}
          </div>
        </div>
        <LogViewer key={unit} unit={unit} />
      </section>

      <ConfirmDialog
        open={confirm !== null}
        title={confirm === 'stop' ? '停止守护进程' : '重启守护进程'}
        danger={confirm === 'stop'}
        confirmText={confirm === 'stop' ? '停止' : '重启'}
        busy={act.isPending}
        onConfirm={() => confirm && act.mutate(confirm)}
        onCancel={() => setConfirm(null)}
      >
        <p>
          {confirm === 'stop'
            ? '停止后将不再监控节点上的服务，也不会再向监控平台上报心跳，平台可能因此触发告警。确定停止吗？'
            : '重启期间心跳会短暂中断。确定重启吗？'}
        </p>
      </ConfirmDialog>
    </>
  );
}

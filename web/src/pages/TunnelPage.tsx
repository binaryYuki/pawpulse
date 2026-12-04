import { useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import { UnitBadge } from '../components/Badge';
import { ConfirmDialog } from '../components/ConfirmDialog';
import { Dash, ErrorBox, KV, Loading, PageHead } from '../components/Page';
import { useOverview } from '../hooks';
import { markTunnelClosed } from '../store';

export function TunnelPage() {
  const qc = useQueryClient();
  const q = useOverview();
  const [confirm, setConfirm] = useState(false);
  const off = useMutation({
    mutationFn: api.tunnelOff,
    onSuccess: async () => {
      markTunnelClosed(); // 渲染静态页并卸载所有页面（停止轮询）
      await qc.cancelQueries();
    },
    onSettled: () => setConfirm(false),
  });
  const t = q.data?.tunnel;
  return (
    <>
      <PageHead title="Tunnel" desc="通过 Cloudflare Tunnel 把这个面板暴露到公网。" />
      {q.isPending && <Loading />}
      {q.isError && !q.data && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {t && (
        <>
          <section className="card" aria-labelledby="h-t">
            <h2 id="h-t">当前状态</h2>
            <div className="card-status"><UnitBadge state={t.state} /></div>
            <dl className="kvs">
              <KV k="模式">
                {t.mode === 'token' ? '固定域名（token）' : t.mode === 'quick' ? '临时地址（quick）' : <Dash />}
              </KV>
              <KV k="公网地址">{t.url ? <span className="mono wrap">{t.url}</span> : <Dash />}</KV>
            </dl>
            {t.mode === 'quick' && <p className="small muted">quick 模式的地址在 tunnel 重启后会变化。</p>}
          </section>
          <section className="card card-danger" aria-labelledby="h-off">
            <h2 id="h-off">关闭 tunnel</h2>
            <p className="small muted">关闭后这个面板将无法通过公网访问。</p>
            <button type="button" className="btn btn-danger" onClick={() => setConfirm(true)} disabled={off.isPending}>
              关闭 tunnel
            </button>
          </section>
        </>
      )}
      <ConfirmDialog open={confirm} title="确认关闭 tunnel" danger confirmText="关闭 tunnel" busy={off.isPending} onConfirm={() => off.mutate()} onCancel={() => setConfirm(false)}>
        <p>
          关闭后这个面板将<strong>立即无法访问</strong>，只能在服务器上用 <code>sudo pawpulse tunnel on</code> 重新打开。
        </p>
      </ConfirmDialog>
    </>
  );
}

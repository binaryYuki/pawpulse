import { useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import { UnitBadge } from '../components/Badge';
import { ConfirmDialog } from '../components/ConfirmDialog';
import { Dash, ErrorBox, KV, Loading, PageHead } from '../components/Page';
import { useOverview } from '../hooks';
import { t } from '../i18n';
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
  const tun = q.data?.tunnel;
  return (
    <>
      <PageHead title="Tunnel" desc={t('Expose this panel to the internet through a Cloudflare Tunnel.', '通过 Cloudflare Tunnel 把这个面板暴露到公网。')} />
      {q.isPending && <Loading />}
      {q.isError && !q.data && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {tun && (
        <>
          <section className="card" aria-labelledby="h-t">
            <h2 id="h-t">{t('Status', '当前状态')}</h2>
            <div className="card-status"><UnitBadge state={tun.state} /></div>
            <dl className="kvs">
              <KV k={t('Mode', '模式')}>
                {tun.mode === 'token' ? t('Fixed domain (token)', '固定域名（token）') : tun.mode === 'quick' ? t('Temporary URL (quick)', '临时地址（quick）') : <Dash />}
              </KV>
              <KV k={t('Public URL', '公网地址')}>{tun.url ? <span className="mono wrap">{tun.url}</span> : <Dash />}</KV>
            </dl>
            {tun.mode === 'quick' && <p className="small muted">{t('The quick-mode URL changes when the tunnel restarts.', 'quick 模式的地址在 tunnel 重启后会变化。')}</p>}
          </section>
          <section className="card card-danger" aria-labelledby="h-off">
            <h2 id="h-off">{t('Close tunnel', '关闭 tunnel')}</h2>
            <p className="small muted">{t('Once closed, this panel can no longer be reached from the internet.', '关闭后这个面板将无法通过公网访问。')}</p>
            <button type="button" className="btn btn-danger" onClick={() => setConfirm(true)} disabled={off.isPending}>
              {t('Close tunnel', '关闭 tunnel')}
            </button>
          </section>
        </>
      )}
      <ConfirmDialog open={confirm} title={t('Close the tunnel?', '确认关闭 tunnel')} danger confirmText={t('Close tunnel', '关闭 tunnel')} busy={off.isPending} onConfirm={() => off.mutate()} onCancel={() => setConfirm(false)}>
        <p>
          {t('Once closed, this panel becomes ', '关闭后这个面板将')}<strong>{t('unreachable immediately', '立即无法访问')}</strong>{t('. You can only reopen it on the server with ', '，只能在服务器上用 ')}<code>sudo pawpulse tunnel on</code>{t('.', ' 重新打开。')}
        </p>
      </ConfirmDialog>
    </>
  );
}

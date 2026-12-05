import { useMutation, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { api } from '../api/client';
import { useOverview } from '../hooks';
import { pushToast } from '../store';
import { t } from '../i18n';
import { ClusterBadge, UnitBadge } from '../components/Badge';
import { Dash, ErrorBox, KV, Loading, Notice, PageHead } from '../components/Page';
import type { Overview, ScaledToZero, Sink } from '../api/types';

const SINK_LABEL: Record<Sink, string> = { betterstack: 'Better Stack', pulsetic: 'Pulsetic' };

export function OverviewPage() {
  const q = useOverview();
  const o = q.data;
  return (
    <>
      <PageHead
        title={t('Overview', '总览')}
        desc={t('Live status of the daemon, cluster connection and monitored Services. Refreshes every 5 seconds.', '守护进程、集群连接与纳管服务的实时状态，每 5 秒自动刷新。')}
        actions={q.isFetching && o ? <span className="muted small">{t('Refreshing…', '刷新中…')}</span> : undefined}
      />
      {q.isPending && <Loading />}
      {q.isError && !o && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {q.isError && o && <Notice tone="warn" icon="!">{t('Refresh failed. Showing the last data received.', '刷新失败，当前显示的是上一次的数据。')}</Notice>}
      {o && <OverviewBody o={o} />}
    </>
  );
}

function OverviewBody({ o }: { o: Overview }) {
  return (
    <>
      {o.targets_error && <Notice tone="bad" icon="✗">{t('Invalid targets config: ', 'targets 配置有误：')}{o.targets_error}</Notice>}
      {o.heartbeats_error && <Notice tone="bad" icon="✗">{t('Invalid heartbeats file: ', '心跳文件有误：')}{o.heartbeats_error}</Notice>}

      <div className="grid cards">
        <section className="card" aria-labelledby="h-daemon">
          <h2 id="h-daemon">{t('Daemon', '守护进程')}</h2>
          <div className="card-status">
            <UnitBadge state={o.daemon.state} />
            {o.daemon.detail && <span className="muted small mono">{o.daemon.detail}</span>}
          </div>
          <p className="small muted">{t('Version', '版本')} <span className="mono">{o.version}</span></p>
          <Link to="/daemon" className="card-link">{t('Manage daemon →', '管理守护进程 →')}</Link>
        </section>

        <section className="card" aria-labelledby="h-cluster">
          <h2 id="h-cluster">{t('Cluster connection', '集群连接')}</h2>
          <div className="card-status">
            <ClusterBadge state={o.cluster_state.state} />
          </div>
          {o.cluster_state.error && <p className="small err">{o.cluster_state.error}</p>}
          <dl className="kvs">
            <KV k={t('Cluster', '集群')}>{o.cluster ?? <Dash />}</KV>
            <KV k={t('Node', '节点')}>{o.node_name ? <span className="mono">{o.node_name}</span> : <Dash />}</KV>
          </dl>
        </section>

        <section className="card" aria-labelledby="h-tunnel">
          <h2 id="h-tunnel">Tunnel</h2>
          <div className="card-status">
            <UnitBadge state={o.tunnel.state} />
            {o.tunnel.mode && <span className="tag">{o.tunnel.mode === 'token' ? t('Fixed domain (token)', '固定域名 token') : t('Temporary (quick)', '临时 quick')}</span>}
          </div>
          {o.tunnel.url ? <p className="small mono wrap">{o.tunnel.url}</p> : <p className="small muted">{t('No public URL', '暂无公网地址')}</p>}
          <Link to="/tunnel" className="card-link">{t('Manage tunnel →', '管理 tunnel →')}</Link>
        </section>
      </div>

      <section className="card" aria-labelledby="h-files">
        <h2 id="h-files">{t('Config files', '配置文件')}</h2>
        <dl className="kvs">
          <KV k="kubeconfig">{o.kubeconfig ? <span className="mono wrap">{o.kubeconfig}</span> : <Dash />}</KV>
          <KV k="targets">{<span className="mono wrap">{o.targets_source}</span>}</KV>
          <KV k={t('Heartbeat URLs', '心跳 URL')}>{<span className="mono wrap">{o.heartbeats_file}</span>}</KV>
        </dl>
      </section>

      <section aria-labelledby="h-targets">
        <div className="section-head">
          <h2 id="h-targets">{t(`Monitored Services (${o.targets.length})`, `纳管服务（${o.targets.length}）`)}</h2>
          <Link to="/services" className="btn btn-sm">{t('Select Services', '选择服务')}</Link>
        </div>
        {o.targets.length === 0 ? (
          <div className="empty">
            {t('No Services are monitored yet. ', '还没有纳管任何服务。')}<Link to="/services">{t('Select Services', '去选择服务')}</Link>
          </div>
        ) : (
          <div className="table-wrap">
            <table>
              <caption className="sr-only">{t('Monitored Services', '纳管服务列表')}</caption>
              <thead>
                <tr>
                  <th scope="col">{t('Service', '服务')}</th>
                  <th scope="col">{t('Ready', '就绪')}</th>
                  <th scope="col">{t('Probe', '探测')}</th>
                  <th scope="col" className="num">down_after</th>
                  <th scope="col">{t('Scaled to zero', '缩到 0 时')}</th>
                  <th scope="col">{t('Heartbeat', '心跳')}</th>
                </tr>
              </thead>
              <tbody>
                {o.targets.map((tg) => (
                  <tr key={tg.service}>
                    <th scope="row" className="mono wrap">{tg.service}</th>
                    <td><Ready tg={tg} /></td>
                    <td className="mono small wrap">{tg.probe ?? <Dash />}</td>
                    <td className="num mono">{tg.down_after_secs}s</td>
                    <td><ZeroPolicy tg={tg} /></td>
                    <td>
                      <div className="chips">
                        {tg.sinks.map((s) => (
                          <span key={s.sink} className={`chip ${s.configured ? 'chip-ok' : 'chip-warn'}`}>
                            <span aria-hidden="true">{s.configured ? '✓' : '!'}</span>
                            {SINK_LABEL[s.sink]}
                            <span className="sr-only">{s.configured ? t('Configured', '已配置') : t('Not configured', '未配置')}</span>
                          </span>
                        ))}
                        {tg.sinks.length === 0 && <Dash />}
                      </div>
                      {tg.sinks.some((s) => !s.configured) && (
                        <Link to="/heartbeats" className="small">{t('Add URL', '去填写')}</Link>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </>
  );
}

const zeroLabel = (): Record<ScaledToZero, string> => ({ up: t('Reports healthy', '上报正常'), down: t('Reports failure', '上报异常') });

/**
 * 服务被 KEDA 空闲缩到 0 时上报正常还是异常。改动写进 targets 文件，10 秒内生效。
 * 这个设置只对由 KEDA 伸缩的服务起作用：其它服务没有 Pod 一律算异常，所以不给下拉框。
 */
function ZeroPolicy({ tg }: { tg: Overview['targets'][number] }) {
  if (tg.found === true && tg.keda === null) {
    return (
      <span className="dim small" title={t('This Service is not scaled by KEDA: with no Pods it is always reported as a failure', '这个服务不由 KEDA 伸缩：没有 Pod 时一律按异常上报')}>
        {t('N/A', '不适用')}
      </span>
    );
  }
  return <ZeroPolicySelect tg={tg} />;
}

function ZeroPolicySelect({ tg }: { tg: Overview['targets'][number] }) {
  const qc = useQueryClient();
  const set = useMutation({
    mutationFn: (value: ScaledToZero) => api.setScaledToZero({ service: tg.service, scaled_to_zero: value }),
    onSuccess: (_, value) => {
      pushToast('success', t(`${tg.service}: ${zeroLabel()[value]} when scaled to zero. Takes effect within 10 seconds.`, `${tg.service} 缩到 0 时${zeroLabel()[value]}，10 秒内生效`));
    },
    onSettled: () => qc.invalidateQueries({ queryKey: ['overview'] }),
  });
  // 请求在途时先显示用户刚选的值，避免被 5 秒一次的刷新弹回去。
  const value = set.isPending && set.variables ? set.variables : tg.scaled_to_zero;
  return (
    <select
      className="select-sm"
      aria-label={t(`${tg.service} status when scaled to zero`, `${tg.service} 缩到 0 时的上报`)}
      value={value}
      disabled={set.isPending}
      onChange={(e) => set.mutate(e.target.value as ScaledToZero)}
    >
      <option value="up">{t('Healthy', '正常')}</option>
      <option value="down">{t('Failure', '异常')}</option>
    </select>
  );
}

function Ready({ tg }: { tg: Overview['targets'][number] }) {
  if (tg.found === false) return <span className="err small"><span aria-hidden="true">✗ </span>{t('Service not found in the cluster', '集群中不存在此 Service')}</span>;
  if (tg.cluster_pods === 0 && (tg.keda === null || tg.zero_fault !== null)) {
    return (
      <span className="err small">
        <span aria-hidden="true">✗ </span>
        {t('No Pods · ', '没有 Pod · ')}{tg.zero_fault ?? t('not scaled by KEDA, reported as failure', '不由 KEDA 伸缩，按异常上报')}
      </span>
    );
  }
  if (tg.cluster_pods === 0) {
    return (
      <span className={`small ${tg.scaled_to_zero === 'down' ? 'warn' : 'muted'}`}>
        <span aria-hidden="true">○ </span>{t('Scaled to zero by KEDA · ', 'KEDA 已缩到 0 · ')}{zeroLabel()[tg.scaled_to_zero]}
      </span>
    );
  }
  if (tg.ready === null || tg.pods === null) return <span className="dim small">{t('Not synced', '未同步')}</span>;
  const pct = tg.pods === 0 ? 0 : Math.min(100, (tg.ready / tg.pods) * 100);
  const tone = tg.pods === 0 || tg.ready === 0 ? 'bad' : tg.ready < tg.pods ? 'warn' : 'ok';
  return (
    <div className="ready">
      <span className="mono">{tg.ready}/{tg.pods}</span>
      <span className={`bar bar-${tone}`} role="img" aria-label={t(`${tg.ready} of ${tg.pods} ready`, `就绪 ${tg.ready}，共 ${tg.pods}`)}>
        <span style={{ width: `${pct}%` }} />
      </span>
    </div>
  );
}

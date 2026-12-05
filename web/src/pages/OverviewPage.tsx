import { useMutation, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { api } from '../api/client';
import { useOverview } from '../hooks';
import { pushToast } from '../store';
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
        title="总览"
        desc="守护进程、集群连接与纳管服务的实时状态，每 5 秒自动刷新。"
        actions={q.isFetching && o ? <span className="muted small">刷新中…</span> : undefined}
      />
      {q.isPending && <Loading />}
      {q.isError && !o && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {q.isError && o && <Notice tone="warn" icon="!">刷新失败，当前显示的是上一次的数据。</Notice>}
      {o && <OverviewBody o={o} />}
    </>
  );
}

function OverviewBody({ o }: { o: Overview }) {
  return (
    <>
      {o.targets_error && <Notice tone="bad" icon="✗">targets 配置有误：{o.targets_error}</Notice>}
      {o.heartbeats_error && <Notice tone="bad" icon="✗">心跳文件有误：{o.heartbeats_error}</Notice>}

      <div className="grid cards">
        <section className="card" aria-labelledby="h-daemon">
          <h2 id="h-daemon">守护进程</h2>
          <div className="card-status">
            <UnitBadge state={o.daemon.state} />
            {o.daemon.detail && <span className="muted small mono">{o.daemon.detail}</span>}
          </div>
          <p className="small muted">版本 <span className="mono">{o.version}</span></p>
          <Link to="/daemon" className="card-link">管理守护进程 →</Link>
        </section>

        <section className="card" aria-labelledby="h-cluster">
          <h2 id="h-cluster">集群连接</h2>
          <div className="card-status">
            <ClusterBadge state={o.cluster_state.state} />
          </div>
          {o.cluster_state.error && <p className="small err">{o.cluster_state.error}</p>}
          <dl className="kvs">
            <KV k="集群">{o.cluster ?? <Dash />}</KV>
            <KV k="节点">{o.node_name ? <span className="mono">{o.node_name}</span> : <Dash />}</KV>
          </dl>
        </section>

        <section className="card" aria-labelledby="h-tunnel">
          <h2 id="h-tunnel">Tunnel</h2>
          <div className="card-status">
            <UnitBadge state={o.tunnel.state} />
            {o.tunnel.mode && <span className="tag">{o.tunnel.mode === 'token' ? '固定域名 token' : '临时 quick'}</span>}
          </div>
          {o.tunnel.url ? <p className="small mono wrap">{o.tunnel.url}</p> : <p className="small muted">暂无公网地址</p>}
          <Link to="/tunnel" className="card-link">管理 tunnel →</Link>
        </section>
      </div>

      <section className="card" aria-labelledby="h-files">
        <h2 id="h-files">配置文件</h2>
        <dl className="kvs">
          <KV k="kubeconfig">{o.kubeconfig ? <span className="mono wrap">{o.kubeconfig}</span> : <Dash />}</KV>
          <KV k="targets">{<span className="mono wrap">{o.targets_source}</span>}</KV>
          <KV k="心跳 URL">{<span className="mono wrap">{o.heartbeats_file}</span>}</KV>
        </dl>
      </section>

      <section aria-labelledby="h-targets">
        <div className="section-head">
          <h2 id="h-targets">纳管服务（{o.targets.length}）</h2>
          <Link to="/services" className="btn btn-sm">选择服务</Link>
        </div>
        {o.targets.length === 0 ? (
          <div className="empty">
            还没有纳管任何服务。<Link to="/services">去选择服务</Link>
          </div>
        ) : (
          <div className="table-wrap">
            <table>
              <caption className="sr-only">纳管服务列表</caption>
              <thead>
                <tr>
                  <th scope="col">服务</th>
                  <th scope="col">就绪</th>
                  <th scope="col">探测</th>
                  <th scope="col" className="num">down_after</th>
                  <th scope="col">缩到 0 时</th>
                  <th scope="col">心跳</th>
                </tr>
              </thead>
              <tbody>
                {o.targets.map((t) => (
                  <tr key={t.service}>
                    <th scope="row" className="mono wrap">{t.service}</th>
                    <td><Ready t={t} /></td>
                    <td className="mono small wrap">{t.probe ?? <Dash />}</td>
                    <td className="num mono">{t.down_after_secs}s</td>
                    <td><ZeroPolicy t={t} /></td>
                    <td>
                      <div className="chips">
                        {t.sinks.map((s) => (
                          <span key={s.sink} className={`chip ${s.configured ? 'chip-ok' : 'chip-warn'}`}>
                            <span aria-hidden="true">{s.configured ? '✓' : '!'}</span>
                            {SINK_LABEL[s.sink]}
                            <span className="sr-only">{s.configured ? '已配置' : '未配置'}</span>
                          </span>
                        ))}
                        {t.sinks.length === 0 && <Dash />}
                      </div>
                      {t.sinks.some((s) => !s.configured) && (
                        <Link to="/heartbeats" className="small">去填写</Link>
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

const ZERO_LABEL: Record<ScaledToZero, string> = { up: '上报正常', down: '上报异常' };

/**
 * 服务被 KEDA 空闲缩到 0 时上报正常还是异常。改动写进 targets 文件，10 秒内生效。
 * 这个设置只对由 KEDA 伸缩的服务起作用：其它服务没有 Pod 一律算异常，所以不给下拉框。
 */
function ZeroPolicy({ t }: { t: Overview['targets'][number] }) {
  if (t.found === true && t.keda === null) {
    return (
      <span className="dim small" title="这个服务不由 KEDA 伸缩：没有 Pod 时一律按异常上报">
        不适用
      </span>
    );
  }
  return <ZeroPolicySelect t={t} />;
}

function ZeroPolicySelect({ t }: { t: Overview['targets'][number] }) {
  const qc = useQueryClient();
  const set = useMutation({
    mutationFn: (value: ScaledToZero) => api.setScaledToZero({ service: t.service, scaled_to_zero: value }),
    onSuccess: (_, value) => {
      pushToast('success', `${t.service} 缩到 0 时${ZERO_LABEL[value]}，10 秒内生效`);
    },
    onSettled: () => qc.invalidateQueries({ queryKey: ['overview'] }),
  });
  // 请求在途时先显示用户刚选的值，避免被 5 秒一次的刷新弹回去。
  const value = set.isPending && set.variables ? set.variables : t.scaled_to_zero;
  return (
    <select
      className="select-sm"
      aria-label={`${t.service} 缩到 0 时的上报`}
      value={value}
      disabled={set.isPending}
      onChange={(e) => set.mutate(e.target.value as ScaledToZero)}
    >
      <option value="up">正常</option>
      <option value="down">异常</option>
    </select>
  );
}

function Ready({ t }: { t: Overview['targets'][number] }) {
  if (t.found === false) return <span className="err small"><span aria-hidden="true">✗ </span>集群中不存在此 Service</span>;
  if (t.cluster_pods === 0 && (t.keda === null || t.zero_fault !== null)) {
    return (
      <span className="err small">
        <span aria-hidden="true">✗ </span>
        没有 Pod · {t.zero_fault ?? '不由 KEDA 伸缩，按异常上报'}
      </span>
    );
  }
  if (t.cluster_pods === 0) {
    return (
      <span className={`small ${t.scaled_to_zero === 'down' ? 'warn' : 'muted'}`}>
        <span aria-hidden="true">○ </span>KEDA 已缩到 0 · {ZERO_LABEL[t.scaled_to_zero]}
      </span>
    );
  }
  if (t.ready === null || t.pods === null) return <span className="dim small">未同步</span>;
  const pct = t.pods === 0 ? 0 : Math.min(100, (t.ready / t.pods) * 100);
  const tone = t.pods === 0 || t.ready === 0 ? 'bad' : t.ready < t.pods ? 'warn' : 'ok';
  return (
    <div className="ready">
      <span className="mono">{t.ready}/{t.pods}</span>
      <span className={`bar bar-${tone}`} role="img" aria-label={`就绪 ${t.ready}，共 ${t.pods}`}>
        <span style={{ width: `${pct}%` }} />
      </span>
    </div>
  );
}

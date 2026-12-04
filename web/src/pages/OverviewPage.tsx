import { Link } from '@tanstack/react-router';
import { useOverview } from '../hooks';
import { ClusterBadge, UnitBadge } from '../components/Badge';
import { Dash, ErrorBox, KV, Loading, Notice, PageHead } from '../components/Page';
import type { Overview, Sink } from '../api/types';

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

function Ready({ t }: { t: Overview['targets'][number] }) {
  if (t.found === false) return <span className="err small"><span aria-hidden="true">✗ </span>集群中不存在此 Service</span>;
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

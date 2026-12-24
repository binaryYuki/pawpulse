import { useMutation, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { api } from '../api/client';
import { useOverview } from '../hooks';
import { pushToast } from '../store';
import { t } from '../i18n';
import { ArrowRight, Boxes, Check, CircleX, Cloud, FileCog, Info, ListChecks, Moon, Server, TriangleAlert } from 'lucide-react';
import { cn } from '../lib/cn';
import { ClusterBadge, UnitBadge } from '../components/Badge';
import { Dash, Empty, ErrorBox, KV, KVList, Loading, Mono, Notice, PageHead, Spinner } from '../components/Page';
import { Badge } from '../components/ui/badge';
import { Button } from '../components/ui/button';
import { Card, CardHeader } from '../components/ui/card';
import { Select } from '../components/ui/form';
import { RowTh, Table, Td, Th, Tr } from '../components/ui/table';
import { Tooltip } from '../components/ui/tooltip';
import type { Overview, ScaledToZero, Sink } from '../api/types';

const SINK_LABEL: Record<Sink, string> = { betterstack: 'Better Stack', pulsetic: 'Pulsetic', gatus: 'Gatus' };

export function OverviewPage() {
  const q = useOverview();
  const o = q.data;
  return (
    <>
      <PageHead
        title={t('Overview', '总览')}
        desc={t('Live status of the daemon, cluster connection and monitored Services. Refreshes every 5 seconds.', '守护进程、集群连接与纳管服务的实时状态，每 5 秒自动刷新。')}
        actionsClassName="max-sm:hidden"
        actions={
          o ? (
            <span className={cn('inline-flex items-center gap-1.5 text-[12.5px] text-fg-2 transition-opacity', q.isFetching ? 'opacity-100' : 'opacity-0')} aria-hidden={!q.isFetching}>
              <Spinner className="size-3.5" />
              {t('Refreshing…', '刷新中…')}
            </span>
          ) : undefined
        }
      />
      {q.isPending && <Loading />}
      {q.isError && !o && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {q.isError && o && <Notice tone="warn">{t('Refresh failed. Showing the last data received.', '刷新失败，当前显示的是上一次的数据。')}</Notice>}
      {o && <OverviewBody o={o} />}
    </>
  );
}

function CardLink({ to, children }: { to: '/daemon' | '/tunnel'; children: React.ReactNode }) {
  return (
    <Link to={to} className="mt-auto inline-flex items-center gap-1 pt-1 text-[13px] font-medium">
      {children}
      <ArrowRight className="size-3.5" aria-hidden="true" />
    </Link>
  );
}

function OverviewBody({ o }: { o: Overview }) {
  return (
    <>
      {o.targets_error && <Notice tone="bad">{t('Invalid targets config: ', 'targets 配置有误：')}{o.targets_error}</Notice>}
      {o.heartbeats_error && <Notice tone="bad">{t('Invalid heartbeats file: ', '心跳文件有误：')}{o.heartbeats_error}</Notice>}

      <div className="grid gap-4 md:grid-cols-3">
        <Card aria-labelledby="h-daemon">
          <CardHeader id="h-daemon" icon={<Server aria-hidden="true" />} title={t('Daemon', '守护进程')}>
            <UnitBadge state={o.daemon.state} />
          </CardHeader>
          <KVList>
            <KV k={t('Version', '版本')}><Mono>v{o.version}</Mono></KV>
            <KV k={t('Details', '详情')}>{o.daemon.detail ? <Mono className="text-fg-2">{o.daemon.detail}</Mono> : <Dash />}</KV>
          </KVList>
          <CardLink to="/daemon">{t('Manage daemon', '管理守护进程')}</CardLink>
        </Card>

        <Card aria-labelledby="h-cluster">
          <CardHeader id="h-cluster" icon={<Boxes aria-hidden="true" />} title={t('Cluster connection', '集群连接')}>
            <ClusterBadge state={o.cluster_state.state} />
          </CardHeader>
          {o.cluster_state.error && <p className="text-[12.5px] text-bad [overflow-wrap:anywhere]">{o.cluster_state.error}</p>}
          <KVList>
            <KV k={t('Cluster', '集群')}>{o.cluster ?? <Dash />}</KV>
            <KV k={t('Node', '节点')}>{o.node_name ? <Mono>{o.node_name}</Mono> : <Dash />}</KV>
          </KVList>
        </Card>

        <Card aria-labelledby="h-tunnel">
          <CardHeader id="h-tunnel" icon={<Cloud aria-hidden="true" />} title="Tunnel">
            <UnitBadge state={o.tunnel.state} />
          </CardHeader>
          <KVList>
            <KV k={t('Mode', '模式')}>
              {o.tunnel.mode ? (o.tunnel.mode === 'token' ? t('Fixed domain (token)', '固定域名 token') : t('Temporary (quick)', '临时 quick')) : <Dash />}
            </KV>
            <KV k={t('Public URL', '公网地址')}>{o.tunnel.url ? <Mono>{o.tunnel.url}</Mono> : <span className="text-fg-2">{t('No public URL', '暂无公网地址')}</span>}</KV>
          </KVList>
          <CardLink to="/tunnel">{t('Manage tunnel', '管理 tunnel')}</CardLink>
        </Card>
      </div>

      <Card aria-labelledby="h-files">
        <CardHeader id="h-files" icon={<FileCog aria-hidden="true" />} title={t('Config files', '配置文件')} />
        <KVList>
          <KV k="kubeconfig">{o.kubeconfig ? <Mono>{o.kubeconfig}</Mono> : <Dash />}</KV>
          <KV k="targets"><Mono>{o.targets_source}</Mono></KV>
          <KV k={t('Heartbeat URLs', '心跳 URL')}><Mono>{o.heartbeats_file}</Mono></KV>
        </KVList>
      </Card>

      <section aria-labelledby="h-targets" className="mt-1 flex flex-col gap-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="h-targets" className="flex items-center gap-2 text-[15px] font-semibold">
            {t('Monitored Services', '纳管服务')}
            <span className="rounded-full bg-surface-2 px-2 py-px text-xs font-medium text-fg-2">{o.targets.length}</span>
          </h2>
          <Button asChild size="sm">
            <Link to="/services">
              <ListChecks aria-hidden="true" />
              {t('Select Services', '选择服务')}
            </Link>
          </Button>
        </div>
        {o.targets.length === 0 ? (
          <Empty>
            {t('No Services are monitored yet. ', '还没有纳管任何服务。')}<Link to="/services">{t('Select Services', '去选择服务')}</Link>
          </Empty>
        ) : (
          <Table minWidth={760}>
            <caption className="sr-only">{t('Monitored Services', '纳管服务列表')}</caption>
            <thead>
              <tr>
                <Th>{t('Service', '服务')}</Th>
                <Th>{t('Ready', '就绪')}</Th>
                <Th>{t('Probe', '探测')}</Th>
                <Th className="text-right">down_after</Th>
                <Th>{t('Scaled to zero', '缩到 0 时')}</Th>
                <Th>{t('Heartbeat', '心跳')}</Th>
              </tr>
            </thead>
            <tbody>
              {o.targets.map((tg) => (
                <Tr key={tg.service}>
                  <RowTh><Mono>{tg.service}</Mono></RowTh>
                  <Td><Ready tg={tg} /></Td>
                  <Td>{tg.probe ? <Mono className="text-[12.5px] text-fg-2">{tg.probe}</Mono> : <Dash />}</Td>
                  <Td className="text-right font-mono tabular-nums">{tg.down_after_secs}s</Td>
                  <Td><ZeroPolicy tg={tg} /></Td>
                  <Td>
                    <div className="flex flex-wrap items-center gap-1.5">
                      {tg.sinks.map((s) => (
                        <Badge key={s.sink} tone={s.configured ? 'ok' : 'warn'} size="sm">
                          {s.configured ? <Check aria-hidden="true" /> : <TriangleAlert aria-hidden="true" />}
                          {SINK_LABEL[s.sink]}
                          <span className="sr-only">{s.configured ? t('Configured', '已配置') : t('Not configured', '未配置')}</span>
                        </Badge>
                      ))}
                      {tg.sinks.length === 0 && <Dash />}
                      {tg.sinks.some((s) => !s.configured) && (
                        <Link to="/heartbeats" className="text-[12.5px]">{t('Add URL', '去填写')}</Link>
                      )}
                    </div>
                  </Td>
                </Tr>
              ))}
            </tbody>
          </Table>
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
      <Tooltip content={t('This Service is not scaled by KEDA: with no Pods it is always reported as a failure', '这个服务不由 KEDA 伸缩：没有 Pod 时一律按异常上报')}>
        <span tabIndex={0} className="inline-flex cursor-help items-center gap-1 rounded text-[12.5px] text-dim">
          {t('N/A', '不适用')}
          <Info className="size-3.5" aria-hidden="true" />
        </span>
      </Tooltip>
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
    <Select
      aria-label={t(`${tg.service} status when scaled to zero`, `${tg.service} 缩到 0 时的上报`)}
      value={value}
      disabled={set.isPending}
      onValueChange={(v) => { if (v !== value) set.mutate(v); }}
      options={[
        { value: 'up', label: t('Healthy', '正常') },
        { value: 'down', label: t('Failure', '异常') },
      ]}
    />
  );
}

function Ready({ tg }: { tg: Overview['targets'][number] }) {
  if (tg.found === false) {
    return (
      <span className="inline-flex items-start gap-1.5 text-[12.5px] text-bad">
        <CircleX className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
        {t('Service not found in the cluster', '集群中不存在此 Service')}
      </span>
    );
  }
  if (tg.cluster_pods === 0 && (tg.keda === null || tg.zero_fault !== null)) {
    return (
      <span className="inline-flex items-start gap-1.5 text-[12.5px] text-bad">
        <CircleX className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
        <span>{t('No Pods · ', '没有 Pod · ')}{tg.zero_fault ?? t('not scaled by KEDA, reported as failure', '不由 KEDA 伸缩，按异常上报')}</span>
      </span>
    );
  }
  if (tg.cluster_pods === 0) {
    return (
      <span className={cn('inline-flex items-start gap-1.5 text-[12.5px]', tg.scaled_to_zero === 'down' ? 'text-warn' : 'text-fg-2')}>
        <Moon className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
        <span>{t('Scaled to zero by KEDA · ', 'KEDA 已缩到 0 · ')}{zeroLabel()[tg.scaled_to_zero]}</span>
      </span>
    );
  }
  if (tg.ready === null || tg.pods === null) return <span className="text-[12.5px] text-dim">{t('Not synced', '未同步')}</span>;
  const pct = tg.pods === 0 ? 0 : Math.min(100, (tg.ready / tg.pods) * 100);
  const tone = tg.pods === 0 || tg.ready === 0 ? 'bg-bad' : tg.ready < tg.pods ? 'bg-warn' : 'bg-ok';
  return (
    <div className="flex items-center gap-2">
      <span className="min-w-[3ch] font-mono tabular-nums">{tg.ready}/{tg.pods}</span>
      <span className="inline-block h-1.5 w-16 overflow-hidden rounded-full bg-line-2" role="img" aria-label={t(`${tg.ready} of ${tg.pods} ready`, `就绪 ${tg.ready}，共 ${tg.pods}`)}>
        <span className={cn('block h-full rounded-full transition-[width]', tone)} style={{ width: `${pct}%` }} />
      </span>
    </div>
  );
}

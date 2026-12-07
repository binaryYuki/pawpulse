import { Link } from '@tanstack/react-router';
import { Activity, ArrowRight, Box, Boxes, CircleCheck, CircleX, Cpu, History, Layers, ListChecks, MemoryStick, Network, ShieldCheck, TriangleAlert, Waypoints, Zap } from 'lucide-react';
import type { Dashboard, TargetStatus } from '../api/types';
import { ClusterBadge, UnitBadge } from '../components/Badge';
import { DashboardTabs } from '../components/dashboard/DashboardTabs';
import { Meter, Ring } from '../components/dashboard/Gauges';
import { CHIP, Count, gib } from '../components/dashboard/parts';
import { ServiceMap } from '../components/dashboard/ServiceMap';
import { Timeline } from '../components/dashboard/Timeline';
import { STATUS_ORDER, statusMeta } from '../components/dashboard/status';
import { Empty, ErrorBox, Loading, Mono, Notice, PageHead, Spinner } from '../components/Page';
import { Badge } from '../components/ui/badge';
import { Card, CardHeader } from '../components/ui/card';
import { useDashboard } from '../hooks';
import { t } from '../i18n';
import { cn } from '../lib/cn';

export function DashboardPage() {
  const q = useDashboard();
  const d = q.data;
  return (
    <>
      <PageHead
        title={t('Dashboard', '仪表盘')}
        desc={t(
          'What this node sees right now: monitored Services, their backends and where heartbeats go. Refreshes every 5 seconds.',
          '本节点此刻看到的全貌：纳管服务、它们的后端，以及心跳报到哪里。每 5 秒自动刷新。',
        )}
        actionsClassName="max-sm:hidden"
        actions={
          d ? (
            <span className={cn('inline-flex items-center gap-1.5 text-[12.5px] text-fg-2 transition-opacity', q.isFetching ? 'opacity-100' : 'opacity-0')} aria-hidden={!q.isFetching}>
              <Spinner className="size-3.5" />
              {t('Refreshing…', '刷新中…')}
            </span>
          ) : undefined
        }
      />
      <DashboardTabs />
      {q.isPending && <Loading />}
      {q.isError && !d && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {q.isError && d && <Notice tone="warn">{t('Refresh failed. Showing the last data received.', '刷新失败，当前显示的是上一次的数据。')}</Notice>}
      {d && <Body d={d} />}
    </>
  );
}

function Body({ d }: { d: Dashboard }) {
  const counts = Object.fromEntries(STATUS_ORDER.map((s) => [s, 0])) as Record<TargetStatus, number>;
  for (const tg of d.targets) counts[tg.status] += 1;
  return (
    <>
      {d.targets_error && <Notice tone="bad">{t('Invalid targets config: ', 'targets 配置有误：')}{d.targets_error}</Notice>}
      {d.cluster_state.state === 'failed' && (
        <Notice tone="bad">{t('Cannot reach the cluster: ', '连不上集群：')}{d.cluster_state.error}</Notice>
      )}
      <Hero d={d} counts={counts} />
      <div className="grid items-start gap-4 xl:grid-cols-3">
        <div className="flex min-w-0 flex-col gap-4 xl:col-span-2">
          <Card aria-labelledby="h-map">
            <CardHeader id="h-map" icon={<Waypoints aria-hidden="true" />} title={t('Service map', '服务拓扑')}>
              <span className="text-[12.5px] text-dim">
                {t(`${d.targets.length} Services · ${d.targets.reduce((n, tg) => n + tg.cluster_pods, 0)} Pods`, `${d.targets.length} 个服务 · ${d.targets.reduce((n, tg) => n + tg.cluster_pods, 0)} 个 Pod`)}
              </span>
            </CardHeader>
            {d.targets.length === 0 ? (
              <Empty>
                {t('No Services are monitored yet. ', '还没有纳管任何服务。')}<Link to="/services">{t('Select Services', '去选择服务')}</Link>
              </Empty>
            ) : (
              <ServiceMap targets={d.targets} />
            )}
          </Card>

          <Card aria-labelledby="h-timeline">
            <CardHeader id="h-timeline" icon={<History aria-hidden="true" />} title={t('Status timeline', '状态时间线')}>
              <span className="text-[12.5px] text-dim">{t(`last ${Math.round(d.timeline.window_secs / 60)} min`, `最近 ${Math.round(d.timeline.window_secs / 60)} 分钟`)}</span>
            </CardHeader>
            {d.targets.length === 0 ? (
              <Empty>{t('The timeline fills in once Services are monitored.', '纳管服务之后，这里会画出它们的状态变化。')}</Empty>
            ) : (
              <Timeline timeline={d.timeline} services={d.targets.map((tg) => tg.service)} />
            )}
            <p className="text-xs text-dim">
              {t(
                'Sampled every 15 seconds by the panel and kept in memory only, so it starts over when the panel restarts. This is the live view without the down_after grace period: the daemon reports down only after a Service stays unhealthy that long.',
                '由面板每 15 秒采样一次，只存在内存里，面板重启后从头开始。这里是不带 down_after 容忍时间的实时视图：服务持续异常超过 down_after，守护进程才会上报 Down。',
              )}
            </p>
          </Card>
        </div>
        <Attention d={d} />
      </div>
    </>
  );
}

// ---------------------------------------------------------------------------
// 顶部：身份、环形占比、节点负载、数量条
// ---------------------------------------------------------------------------

function Hero({ d, counts }: { d: Dashboard; counts: Record<TargetStatus, number> }) {
  const metas = statusMeta();
  const local = localPods(d);
  const synced = d.cluster_state.state === 'synced';
  const quiet = counts.idle + counts.elsewhere + counts.unknown;
  return (
    <section aria-label={t('Summary', '概况')} className="overflow-hidden rounded-xl border border-line bg-surface shadow-card">
      <div className="grid lg:grid-cols-[minmax(0,1.05fr)_minmax(0,1.5fr)_minmax(0,1fr)] lg:divide-x lg:divide-line max-lg:divide-y max-lg:divide-line">
        <div className="flex min-w-0 flex-col gap-2.5 p-4 sm:p-5">
          <div className="flex items-center gap-2 text-[13px] text-fg-2">
            <Boxes className="size-4 text-dim" aria-hidden="true" />
            {t('Kubernetes cluster', 'Kubernetes 集群')}
          </div>
          <div className="text-lg leading-snug font-semibold [overflow-wrap:anywhere]">{d.cluster ?? t('Unnamed cluster', '未命名集群')}</div>
          <div className="text-[12.5px] text-fg-2">
            {t('Node ', '节点 ')}<Mono>{d.node_name ?? '—'}</Mono>
            <span className="text-dim"> · PawPulse v{d.version}</span>
            {d.totals && <span className="text-dim"> · {t(`${d.totals.namespaces} namespaces`, `${d.totals.namespaces} 个命名空间`)}</span>}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <ClusterBadge state={d.cluster_state.state} />
            <span className="inline-flex items-center gap-1.5 text-[12.5px] text-dim">
              {t('Daemon', '守护进程')}
              <UnitBadge state={d.daemon.state} />
            </span>
          </div>
          <Alerts d={d} counts={counts} synced={synced} />
        </div>

        <div className="grid grid-cols-3 items-start gap-2 p-4 sm:p-5">
          <Ring
            caption={t('Monitored Services', '纳管服务')}
            total={d.targets.length}
            segments={[
              { key: 'up', value: counts.up, stroke: metas.up.stroke, label: metas.up.label },
              { key: 'degraded', value: counts.degraded, stroke: metas.degraded.stroke, label: metas.degraded.label },
              { key: 'down', value: counts.down, stroke: metas.down.stroke, label: metas.down.label },
              { key: 'quiet', value: quiet, stroke: 'stroke-dim', label: t('Not reporting', '不上报') },
            ]}
          >
            <Tally Icon={CircleCheck} tone="text-ok" n={counts.up} label={metas.up.label} />
            {counts.degraded > 0 && <Tally Icon={TriangleAlert} tone="text-warn" n={counts.degraded} label={metas.degraded.label} />}
            {counts.down > 0 && <Tally Icon={CircleX} tone="text-bad" n={counts.down} label={metas.down.label} />}
            {quiet > 0 && <span>{t(`${quiet} idle / elsewhere`, `${quiet} 空闲或不在本节点`)}</span>}
          </Ring>
          <Ring
            caption={t('Pods on this node', '本节点 Pod')}
            total={synced ? local.pods : null}
            segments={[
              { key: 'ready', value: local.ready, stroke: 'stroke-ok', label: t('ready', '就绪') },
              { key: 'not', value: local.pods - local.ready, stroke: 'stroke-bad', label: t('not ready', '未就绪') },
            ]}
          >
            {synced && (
              <>
                <span>{t(`${local.ready} ready`, `${local.ready} 就绪`)}</span>
                {local.pods > local.ready && <span className="font-medium text-bad">{t(`${local.pods - local.ready} not ready`, `${local.pods - local.ready} 未就绪`)}</span>}
              </>
            )}
          </Ring>
          <Ring
            caption={t('Cluster backend Pods', '全集群后端 Pod')}
            total={d.totals?.pods ?? null}
            segments={
              d.totals
                ? [
                    { key: 'ready', value: d.totals.pods_ready, stroke: 'stroke-ok', label: t('ready', '就绪') },
                    { key: 'not', value: d.totals.pods - d.totals.pods_ready, stroke: 'stroke-bad', label: t('not ready', '未就绪') },
                  ]
                : []
            }
          >
            {d.totals && (
              <>
                <span>{t(`${d.totals.pods_ready} ready`, `${d.totals.pods_ready} 就绪`)}</span>
                {d.totals.pods > d.totals.pods_ready && <span className="font-medium text-bad">{t(`${d.totals.pods - d.totals.pods_ready} not ready`, `${d.totals.pods - d.totals.pods_ready} 未就绪`)}</span>}
              </>
            )}
          </Ring>
        </div>

        <NodeLoad node={d.node} />
      </div>
      <Counts d={d} />
    </section>
  );
}

/**
 * 本节点上属于纳管服务的 Pod。一个 Pod 可以同时挂在几个 Service 后面，按名字去重；
 * 某个服务的 Pod 明细被截断时（超过 30 个），没列出的那部分按它自己的计数补上。
 */
function localPods(d: Dashboard): { ready: number; pods: number } {
  const seen = new Map<string, boolean>();
  let extra = { ready: 0, pods: 0 };
  for (const tg of d.targets) {
    const ns = tg.service.split('/')[0];
    const listed = tg.pod_list.filter((p) => p.local);
    for (const p of listed) seen.set(`${ns}/${p.name}`, p.ready);
    extra = { pods: extra.pods + tg.pods - listed.length, ready: extra.ready + tg.ready - listed.filter((p) => p.ready).length };
  }
  return { pods: seen.size + extra.pods, ready: [...seen.values()].filter(Boolean).length + extra.ready };
}

function Tally({ Icon, tone, n, label }: { Icon: typeof CircleCheck; tone: string; n: number; label: string }) {
  return (
    <span className="inline-flex items-center gap-1 tabular-nums">
      <Icon className={cn('size-3.5', tone)} aria-hidden="true" />
      {n}
      <span className="sr-only">{label}</span>
    </span>
  );
}

/** 最该先看的几件事，每条都能点到处理它的地方。 */
function Alerts({ d, counts, synced }: { d: Dashboard; counts: Record<TargetStatus, number>; synced: boolean }) {
  const missing = d.targets.reduce((n, tg) => n + tg.sinks.filter((s) => !s.configured).length, 0);
  const chips: React.ReactNode[] = [];
  if (counts.down > 0) {
    chips.push(
      <a key="down" href="#attention" className={cn(CHIP, 'border-bad/40 bg-bad/10 text-bad hover:bg-bad/20')}>
        <CircleX aria-hidden="true" />
        {t(`${counts.down} unhealthy`, `${counts.down} 个服务异常`)}
      </a>,
    );
  }
  if (counts.degraded > 0) {
    chips.push(
      <a key="degraded" href="#attention" className={cn(CHIP, 'border-warn/40 bg-warn/10 text-warn hover:bg-warn/20')}>
        <TriangleAlert aria-hidden="true" />
        {t(`${counts.degraded} degraded`, `${counts.degraded} 个部分就绪`)}
      </a>,
    );
  }
  if (d.targets.length > 0 && d.daemon.state !== 'active') {
    chips.push(
      <Link key="daemon" to="/daemon" className={cn(CHIP, 'border-warn/40 bg-warn/10 text-warn hover:bg-warn/20')}>
        <TriangleAlert aria-hidden="true" />
        {t('Daemon not running: nothing is reported', '守护进程没在运行：没有上报')}
      </Link>,
    );
  }
  if (missing > 0) {
    chips.push(
      <Link key="urls" to="/heartbeats" className={cn(CHIP, 'border-warn/40 bg-warn/10 text-warn hover:bg-warn/20')}>
        <TriangleAlert aria-hidden="true" />
        {t(`${missing} heartbeat URLs missing`, `${missing} 条心跳 URL 未配置`)}
      </Link>,
    );
  }
  if (chips.length === 0 && synced && d.targets.length > 0) {
    chips.push(
      <span key="ok" className={cn(CHIP, 'border-ok/35 bg-ok/10 text-ok')}>
        <ShieldCheck aria-hidden="true" />
        {t('All monitored Services are fine', '纳管的服务都正常')}
      </span>,
    );
  }
  return chips.length ? <div className="mt-1 flex flex-wrap gap-1.5">{chips}</div> : null;
}

function NodeLoad({ node }: { node: Dashboard['node'] }) {
  const cpu = node.load && node.cpus ? (node.load[0] / node.cpus) * 100 : null;
  const used = node.mem_total !== null && node.mem_available !== null ? node.mem_total - node.mem_available : null;
  const mem = used !== null && node.mem_total ? (used / node.mem_total) * 100 : null;
  const { pressure } = node;
  const none = cpu === null && mem === null && pressure.cpu === null && pressure.memory === null && pressure.io === null;
  return (
    <div className="flex min-w-0 flex-col gap-3 p-4 sm:p-5">
      <div className="flex items-center gap-2 text-[13px] font-semibold tracking-wide text-fg-2">
        <Activity className="size-4 text-dim" aria-hidden="true" />
        {t('This node', '本节点负载')}
      </div>
      {none ? (
        <p className="text-[12.5px] text-dim">{t('Node load is read from /proc and is only available on Linux.', '节点负载从 /proc 读取，只在 Linux 上可用。')}</p>
      ) : (
        <>
          <div className="flex items-start gap-2">
            <Cpu className="mt-0.5 size-4 shrink-0 text-dim" aria-hidden="true" />
            <div className="min-w-0 flex-1">
              <Meter
                label={t('CPU load', 'CPU 负载')}
                detail={node.load && node.cpus ? t(`${node.load[0].toFixed(2)} / ${node.cpus} cores`, `${node.load[0].toFixed(2)} / ${node.cpus} 核`) : undefined}
                percent={cpu}
              />
              {node.load && (
                <div className="mt-1 font-mono text-xs text-dim tabular-nums">
                  1m {node.load[0].toFixed(2)} · 5m {node.load[1].toFixed(2)} · 15m {node.load[2].toFixed(2)}
                </div>
              )}
            </div>
          </div>
          <div className="flex items-start gap-2">
            <MemoryStick className="mt-0.5 size-4 shrink-0 text-dim" aria-hidden="true" />
            <div className="min-w-0 flex-1">
              <Meter
                label={t('Memory', '内存')}
                detail={used !== null && node.mem_total ? `${gib(used)} / ${gib(node.mem_total)} GiB` : undefined}
                percent={mem}
              />
            </div>
          </div>
          {(pressure.cpu !== null || pressure.memory !== null || pressure.io !== null) && (
            <div>
              <div className="mb-1 text-xs text-dim" title={t('Share of the last 10 seconds in which some task was stalled waiting for the resource (PSI some avg10)', '最近 10 秒里有任务因为等这种资源而停顿的时间占比（PSI some avg10）')}>
                {t('Pressure (stalled time, last 10 s)', '压力（最近 10 秒的停顿占比）')}
              </div>
              <div className="grid grid-cols-3 gap-3">
                <Meter compact label="CPU" percent={pressure.cpu} />
                <Meter compact label={t('Memory', '内存')} percent={pressure.memory} />
                <Meter compact label="IO" percent={pressure.io} />
              </div>
            </div>
          )}
        </>
      )}
    </div>
  );
}

/** 全集群的数量条。集群没同步完时只留右边的入口。 */
function Counts({ d }: { d: Dashboard }) {
  const totals = d.totals;
  return (
    <div className="flex flex-wrap items-center gap-x-6 gap-y-2 border-t border-line bg-surface-2/30 px-4 py-3 sm:px-5">
      {totals ? (
        <>
          <Count Icon={Layers} n={totals.namespaces} label={t('Namespaces', '命名空间')} />
          <Count Icon={Network} n={totals.services} label="Services" sub={t(`${d.targets.length} monitored`, `纳管 ${d.targets.length}`)} />
          {Object.entries(totals.workloads).map(([kind, n]) => <Count key={kind} Icon={Box} n={n} label={`${kind}s`} />)}
          {totals.keda > 0 && <Count Icon={Zap} n={totals.keda} label={t('scaled by KEDA', '由 KEDA 伸缩')} />}
        </>
      ) : (
        <span className="text-fg-2">{t('Cluster totals appear once the first sync completes.', '集群首次同步完成后，这里显示全集群的数量。')}</span>
      )}
      <Link to="/services" className="ml-auto inline-flex items-center gap-1 font-medium whitespace-nowrap">
        <ListChecks className="size-4" aria-hidden="true" />
        {t('Select Services', '选择服务')}
        <ArrowRight className="size-3.5" aria-hidden="true" />
      </Link>
    </div>
  );
}

// ---------------------------------------------------------------------------
// 需要关注
// ---------------------------------------------------------------------------

function Attention({ d }: { d: Dashboard }) {
  const bad = d.issues.some((i) => i.severity === 'bad');
  const tone = bad ? 'bad' : 'warn';
  return (
    <Card id="attention" aria-labelledby="h-attention" className={cn('scroll-mt-24 gap-0 p-0 sm:p-0', d.issues.length > 0 && (bad ? 'border-bad/40' : 'border-warn/40'))}>
      <CardHeader
        id="h-attention"
        className="border-b border-line px-4 py-3 sm:px-5"
        icon={d.issues.length > 0 ? <TriangleAlert aria-hidden="true" className={bad ? '!text-bad' : '!text-warn'} /> : <ShieldCheck aria-hidden="true" />}
        title={t('Needs attention', '需要关注')}
      >
        {d.issues_total > 0 && <Badge tone={tone}>{d.issues_total}</Badge>}
      </CardHeader>
      {d.issues.length === 0 ? (
        <div className="flex flex-col items-center gap-2 px-4 py-10 text-center">
          <span className="inline-flex size-11 items-center justify-center rounded-full bg-ok/12 text-ok" aria-hidden="true">
            <ShieldCheck className="size-5" />
          </span>
          <div className="font-medium">{d.totals ? t('Nothing needs attention', '没有需要处理的问题') : t('Waiting for the cluster', '等待集群同步')}</div>
          <p className="max-w-[34ch] text-[12.5px] text-fg-2">
            {d.totals
              ? t('Every Service that has Pods has all of them ready.', '所有有 Pod 的 Service，后端都已就绪。')
              : t('Problems are listed here once the first sync completes.', '首次同步完成后，这里列出有问题的服务。')}
          </p>
        </div>
      ) : (
        <ul className="max-h-[640px] overflow-y-auto" tabIndex={0} aria-label={t('Services that need attention', '需要关注的服务')}>
          {d.issues.map((issue) => {
            const Icon = issue.severity === 'bad' ? CircleX : TriangleAlert;
            return (
              <li key={issue.service} className="flex items-start gap-2.5 border-b border-line px-4 py-2.5 last:border-b-0 sm:px-5">
                <Icon className={cn('mt-0.5 size-4 shrink-0', issue.severity === 'bad' ? 'text-bad' : 'text-warn')} aria-hidden="true" />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <span className="truncate font-mono text-[13px] font-medium" title={issue.service}>{issue.service}</span>
                    {issue.workload && <span className="shrink-0 rounded border border-line-2 px-1 py-px text-[11px] text-fg-2">{issue.workload.split('/')[0]}</span>}
                  </div>
                  <div className="text-[12.5px] text-fg-2 [overflow-wrap:anywhere]">
                    <span className="sr-only">{issue.severity === 'bad' ? t('Unhealthy: ', '异常：') : t('Warning: ', '警告：')}</span>
                    {issue.text}
                  </div>
                </div>
                <span className={cn('shrink-0 text-xs', issue.monitored ? 'font-medium text-fg-2' : 'text-dim')}>
                  {issue.monitored ? t('monitored', '已纳管') : t('not monitored', '未纳管')}
                </span>
              </li>
            );
          })}
        </ul>
      )}
      {d.issues_total > d.issues.length && (
        <div className="border-t border-line px-4 py-2.5 text-[12.5px] text-dim sm:px-5">
          {t(`+${d.issues_total - d.issues.length} more not shown`, `还有 ${d.issues_total - d.issues.length} 条未显示`)}
        </div>
      )}
    </Card>
  );
}

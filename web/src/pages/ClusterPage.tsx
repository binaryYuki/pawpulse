import { Activity, Boxes, CalendarClock, CircleCheck, CircleX, Cpu, Database, Globe, LayoutGrid, Layers, MemoryStick, Network, Server, ShieldCheck, SquareStack, Timer, TriangleAlert } from 'lucide-react';
import type { ClusterNode, ClusterOverview, PodState } from '../api/types';
import { DashboardTabs } from '../components/dashboard/DashboardTabs';
import { Meter, Ring } from '../components/dashboard/Gauges';
import { CHIP, Count, cores, gib, shortAge } from '../components/dashboard/parts';
import { Empty, ErrorBox, Loading, Mono, Notice, PageHead, Spinner } from '../components/Page';
import { Badge } from '../components/ui/badge';
import { Card, CardHeader } from '../components/ui/card';
import { useCluster } from '../hooks';
import { t } from '../i18n';
import { cn } from '../lib/cn';

export function ClusterPage() {
  const q = useCluster();
  const c = q.data;
  return (
    <>
      <PageHead
        title={t('Dashboard', '仪表盘')}
        desc={t(
          'Everything in the cluster, whether or not PawPulse monitors it: nodes, Pods, workloads and warning events. Refreshes every 10 seconds.',
          '整个集群的全貌，不管是否由 PawPulse 纳管：节点、Pod、工作负载和告警事件。每 10 秒自动刷新。',
        )}
        actionsClassName="max-sm:hidden"
        actions={
          c ? (
            <span className={cn('inline-flex items-center gap-1.5 text-[12.5px] text-fg-2 transition-opacity', q.isFetching ? 'opacity-100' : 'opacity-0')} aria-hidden={!q.isFetching}>
              <Spinner className="size-3.5" />
              {t('Refreshing…', '刷新中…')}
            </span>
          ) : undefined
        }
      />
      <DashboardTabs />
      {q.isPending && <Loading text={t('Listing cluster resources…', '正在读取集群资源…')} />}
      {q.isError && !c && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {q.isError && c && <Notice tone="warn">{t('Refresh failed. Showing the last data received.', '刷新失败，当前显示的是上一次的数据。')}</Notice>}
      {c && <Body c={c} />}
    </>
  );
}

function Body({ c }: { c: ClusterOverview }) {
  return (
    <>
      <Denied c={c} />
      <Hero c={c} />
      <div className="grid items-start gap-4 xl:grid-cols-3">
        <div className="flex min-w-0 flex-col gap-4 xl:col-span-2">
          <PodMap c={c} />
          <Nodes c={c} />
          <div className="grid items-start gap-4 lg:grid-cols-2">
            <Namespaces c={c} />
            <Events c={c} />
          </div>
        </div>
        <UnhealthyList c={c} />
      </div>
    </>
  );
}

/** 没能列出来的资源：没权限的给出补权限的办法，其它故障原样列出。 */
function Denied({ c }: { c: ClusterOverview }) {
  const forbidden = c.denied.filter((d) => d.forbidden);
  const failed = c.denied.filter((d) => !d.forbidden);
  return (
    <>
      {forbidden.length > 0 && (
        <Notice tone="info">
          {t('The kubeconfig the panel uses may not list: ', '面板使用的 kubeconfig 没有权限列出：')}
          <Mono>{forbidden.map((d) => d.kind).join(', ')}</Mono>
          {t('. Those parts are left blank. To grant read-only access, run ', '。这些部分留空显示。要补上只读权限，执行 ')}
          <code>kubectl apply -f deploy/host/rbac-cluster-view.yaml</code>
          {t('.', '。')}
        </Notice>
      )}
      {failed.length > 0 && (
        <Notice tone="warn">
          {t('Could not list: ', '读取失败：')}
          {failed.map((d) => `${d.kind} (${d.error})`).join(', ')}
        </Notice>
      )}
    </>
  );
}

// ---------------------------------------------------------------------------
// 顶部
// ---------------------------------------------------------------------------

function Hero({ c }: { c: ClusterOverview }) {
  const pods = c.pods;
  // 环上只算还在的 Pod；已正常结束的（Job 的 Pod）另外用文字说明。
  const live = pods ? pods.total - pods.completed : null;
  const other = pods ? pods.starting + pods.terminating : 0;
  const warnings = c.events?.warnings ?? 0;
  return (
    <section aria-label={t('Summary', '概况')} className="overflow-hidden rounded-xl border border-line bg-surface shadow-card">
      <div className="grid lg:grid-cols-[minmax(0,1.05fr)_minmax(0,1.5fr)_minmax(0,1fr)] lg:divide-x lg:divide-line max-lg:divide-y max-lg:divide-line">
        <div className="flex min-w-0 flex-col gap-2.5 p-4 sm:p-5">
          <div className="flex items-center gap-2 text-[13px] text-fg-2">
            <Boxes className="size-4 text-dim" aria-hidden="true" />
            {t('Kubernetes cluster', 'Kubernetes 集群')}
          </div>
          <div className="text-lg leading-snug font-semibold [overflow-wrap:anywhere]">{c.cluster ?? t('Unnamed cluster', '未命名集群')}</div>
          <div className="text-[12.5px] text-fg-2">
            {c.kubernetes ? <>Kubernetes <Mono>{c.kubernetes}</Mono></> : t('Kubernetes version unknown', 'Kubernetes 版本未知')}
            {c.namespaces !== null && <span className="text-dim"> · {t(`${c.namespaces} namespaces`, `${c.namespaces} 个命名空间`)}</span>}
          </div>
          <div className="mt-1 flex flex-wrap gap-1.5">
            {warnings > 0 && (
              <a href="#events" className={cn(CHIP, 'border-warn/40 bg-warn/10 text-warn hover:bg-warn/20')}>
                <TriangleAlert aria-hidden="true" />
                {t(`${warnings}${c.events?.truncated ? '+' : ''} warning events`, `${warnings}${c.events?.truncated ? '+' : ''} 条告警事件`)}
              </a>
            )}
            {c.unhealthy_total > 0 && (
              <a href="#unhealthy" className={cn(CHIP, 'border-bad/40 bg-bad/10 text-bad hover:bg-bad/20')}>
                <CircleX aria-hidden="true" />
                {t(`${c.unhealthy_total} unhealthy workloads`, `${c.unhealthy_total} 个不健康的工作负载`)}
              </a>
            )}
            {warnings === 0 && c.unhealthy_total === 0 && c.denied.length === 0 && (
              <span className={cn(CHIP, 'border-ok/35 bg-ok/10 text-ok')}>
                <ShieldCheck aria-hidden="true" />
                {t('No warnings, nothing unhealthy', '没有告警，也没有不健康的工作负载')}
              </span>
            )}
          </div>
        </div>

        <div className="grid grid-cols-3 items-start gap-2 p-4 sm:p-5">
          <Ring
            caption="Pods"
            total={live}
            segments={
              pods
                ? [
                    { key: 'ok', value: pods.ok, stroke: 'stroke-ok', label: t('ready', '就绪') },
                    { key: 'not_ready', value: pods.not_ready, stroke: 'stroke-warn', label: t('not ready', '未就绪') },
                    { key: 'failing', value: pods.failing, stroke: 'stroke-bad', label: t('failing', '故障') },
                    { key: 'other', value: other, stroke: 'stroke-info', label: t('starting or terminating', '启动或终止中') },
                  ]
                : []
            }
          >
            {pods && (
              <>
                <Tally Icon={CircleCheck} tone="text-ok" n={pods.ok} label={t('ready', '就绪')} />
                {pods.not_ready > 0 && <Tally Icon={TriangleAlert} tone="text-warn" n={pods.not_ready} label={t('not ready', '未就绪')} />}
                {pods.failing > 0 && <Tally Icon={CircleX} tone="text-bad" n={pods.failing} label={t('failing', '故障')} />}
                {pods.completed > 0 && <span>{t(`+${pods.completed} completed`, `另有 ${pods.completed} 个已结束`)}</span>}
              </>
            )}
          </Ring>
          <Ring
            caption="Deployments"
            total={c.deployments?.total ?? null}
            segments={
              c.deployments
                ? [
                    { key: 'ok', value: c.deployments.healthy, stroke: 'stroke-ok', label: t('available', '可用') },
                    { key: 'bad', value: c.deployments.total - c.deployments.healthy, stroke: 'stroke-bad', label: t('unavailable', '不可用') },
                  ]
                : []
            }
          >
            {c.deployments && (
              <>
                <span>{t(`${c.deployments.healthy} available`, `${c.deployments.healthy} 可用`)}</span>
                {c.deployments.total > c.deployments.healthy && (
                  <span className="font-medium text-bad">{t(`${c.deployments.total - c.deployments.healthy} unavailable`, `${c.deployments.total - c.deployments.healthy} 不可用`)}</span>
                )}
              </>
            )}
          </Ring>
          <Ring
            caption={t('Nodes', '节点')}
            total={c.nodes?.total ?? null}
            segments={
              c.nodes
                ? [
                    { key: 'ok', value: c.nodes.ready, stroke: 'stroke-ok', label: t('ready', '就绪') },
                    { key: 'bad', value: c.nodes.total - c.nodes.ready, stroke: 'stroke-bad', label: t('not ready', '未就绪') },
                  ]
                : []
            }
          >
            {c.nodes && (
              <>
                <span>{t(`${c.nodes.ready} ready`, `${c.nodes.ready} 就绪`)}</span>
                {c.nodes.total > c.nodes.ready && <span className="font-medium text-bad">{t(`${c.nodes.total - c.nodes.ready} not ready`, `${c.nodes.total - c.nodes.ready} 未就绪`)}</span>}
              </>
            )}
          </Ring>
        </div>

        <Utilization c={c} />
      </div>

      <div className="flex flex-wrap items-center gap-x-6 gap-y-2 border-t border-line bg-surface-2/30 px-4 py-3 sm:px-5">
        <Count Icon={Database} n={c.statefulsets?.total ?? null} label="StatefulSets" sub={c.statefulsets ? t(`${c.statefulsets.healthy} ready`, `${c.statefulsets.healthy} 就绪`) : undefined} />
        <Count Icon={SquareStack} n={c.daemonsets?.total ?? null} label="DaemonSets" sub={c.daemonsets ? t(`${c.daemonsets.healthy} ready`, `${c.daemonsets.healthy} 就绪`) : undefined} />
        <Count Icon={Network} n={c.services} label="Services" />
        <Count Icon={Globe} n={c.ingresses} label="Ingresses" />
        <Count Icon={Timer} n={c.jobs?.total ?? null} label="Jobs" sub={c.jobs ? t(`${c.jobs.active} active`, `${c.jobs.active} 运行中`) : undefined} />
        <Count Icon={CalendarClock} n={c.cronjobs?.total ?? null} label="CronJobs" sub={c.cronjobs ? t(`${c.cronjobs.active} active`, `${c.cronjobs.active} 运行中`) : undefined} />
      </div>
    </section>
  );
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

function pct(part: number | null, whole: number | null): number | null {
  return part !== null && whole ? (part / whole) * 100 : null;
}

function Utilization({ c }: { c: ClusterOverview }) {
  const cap = c.capacity;
  return (
    <div className="flex min-w-0 flex-col gap-3 p-4 sm:p-5">
      <div className="flex items-center gap-2 text-[13px] font-semibold tracking-wide text-fg-2">
        <Activity className="size-4 text-dim" aria-hidden="true" />
        {t('Resource utilization', '资源用量')}
      </div>
      {!cap ? (
        <p className="text-[12.5px] text-dim">{t('Needs permission to list nodes.', '需要列出节点的权限。')}</p>
      ) : (
        <>
          <div className="flex items-start gap-2">
            <Cpu className="mt-0.5 size-4 shrink-0 text-dim" aria-hidden="true" />
            <div className="flex min-w-0 flex-1 flex-col gap-2">
              {cap.cpu_used_m !== null && (
                <Meter label={t('CPU used', 'CPU 已用')} detail={t(`${cores(cap.cpu_used_m)} / ${cores(cap.cpu_allocatable_m)} cores`, `${cores(cap.cpu_used_m)} / ${cores(cap.cpu_allocatable_m)} 核`)} percent={pct(cap.cpu_used_m, cap.cpu_allocatable_m)} />
              )}
              <Meter
                label={t('CPU requested', 'CPU 已申请')}
                detail={cap.cpu_requested_m !== null ? t(`${cores(cap.cpu_requested_m)} / ${cores(cap.cpu_allocatable_m)} cores`, `${cores(cap.cpu_requested_m)} / ${cores(cap.cpu_allocatable_m)} 核`) : undefined}
                percent={pct(cap.cpu_requested_m, cap.cpu_allocatable_m)}
              />
            </div>
          </div>
          <div className="flex items-start gap-2">
            <MemoryStick className="mt-0.5 size-4 shrink-0 text-dim" aria-hidden="true" />
            <div className="flex min-w-0 flex-1 flex-col gap-2">
              {cap.mem_used !== null && (
                <Meter label={t('Memory used', '内存已用')} detail={`${gib(cap.mem_used)} / ${gib(cap.mem_allocatable)} GiB`} percent={pct(cap.mem_used, cap.mem_allocatable)} />
              )}
              <Meter
                label={t('Memory requested', '内存已申请')}
                detail={cap.mem_requested !== null ? `${gib(cap.mem_requested)} / ${gib(cap.mem_allocatable)} GiB` : undefined}
                percent={pct(cap.mem_requested, cap.mem_allocatable)}
              />
            </div>
          </div>
          {cap.cpu_used_m === null && (
            <p className="text-xs text-dim">{t('Actual usage needs metrics-server; showing what Pods request.', '实际用量需要 metrics-server；这里显示的是 Pod 的申请量。')}</p>
          )}
        </>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Pod 分布
// ---------------------------------------------------------------------------

function podStates(): Record<Exclude<PodState, 'completed'>, { label: string; cell: string }> {
  return {
    failing: { label: t('Failing', '故障'), cell: 'bg-bad' },
    not_ready: { label: t('Not ready', '未就绪'), cell: 'bg-warn' },
    starting: { label: t('Starting', '启动中'), cell: 'bg-info' },
    terminating: { label: t('Terminating', '终止中'), cell: 'bg-dim' },
    ok: { label: t('Ready', '就绪'), cell: 'bg-ok/75' },
  };
}

/** 每个 Pod 一个小方块，按所在节点分组。有问题的排在每组最前面，一眼能看到哪台节点上出事。 */
function PodMap({ c }: { c: ClusterOverview }) {
  const states = podStates();
  const shown = c.pod_grid.reduce((n, g) => n + g.pods.length, 0);
  const present = (Object.keys(states) as Array<keyof typeof states>).filter((s) => c.pod_grid.some((g) => g.pods.some((p) => p.state === s)));
  return (
    <Card aria-labelledby="h-podmap">
      <CardHeader id="h-podmap" icon={<LayoutGrid aria-hidden="true" />} title={t('Pods by node', 'Pod 分布')}>
        {c.pods && (
          <span className="text-[12.5px] text-dim">
            {t(`${shown} Pods on ${c.pod_grid.filter((g) => g.node !== null).length} nodes`, `${c.pod_grid.filter((g) => g.node !== null).length} 个节点上的 ${shown} 个 Pod`)}
          </span>
        )}
      </CardHeader>
      {!c.pods ? (
        <Empty>{t('Needs permission to list Pods.', '需要列出 Pod 的权限。')}</Empty>
      ) : shown === 0 ? (
        <Empty>{t('No running Pods.', '没有在运行的 Pod。')}</Empty>
      ) : (
        <>
          <div className="grid gap-2.5 sm:grid-cols-2 2xl:grid-cols-3">
            {c.pod_grid.map((g) => {
              const troubled = g.pods.filter((p) => p.state !== 'ok').length;
              return (
                <section key={g.node ?? ''} className="rounded-lg border border-dashed border-line-2 bg-surface-2/25 p-2.5">
                  <h3 className="flex items-baseline justify-between gap-2 pb-2">
                    <span className="truncate font-mono text-[12.5px]" title={g.node ?? undefined}>{g.node ?? t('Not scheduled', '未调度')}</span>
                    <span className="shrink-0 text-xs text-dim tabular-nums">
                      {g.pods.length}
                      {troubled > 0 && <span className="font-medium text-bad"> · {t(`${troubled} not ok`, `${troubled} 个异常`)}</span>}
                    </span>
                  </h3>
                  <div
                    className="flex flex-wrap gap-[3px]"
                    role="img"
                    aria-label={t(`${g.pods.length} Pods, ${troubled} not ok`, `${g.pods.length} 个 Pod，其中 ${troubled} 个异常`)}
                  >
                    {g.pods.map((p) => (
                      <span
                        key={`${p.namespace}/${p.name}`}
                        title={`${p.namespace}/${p.name} · ${states[p.state as keyof typeof states]?.label ?? p.state}`}
                        className={cn('size-3 rounded-[3px]', states[p.state as keyof typeof states]?.cell ?? 'bg-line-2')}
                      />
                    ))}
                  </div>
                </section>
              );
            })}
          </div>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-1 text-xs text-dim">
            {present.map((s) => (
              <span key={s} className="inline-flex items-center gap-1.5">
                <span className={cn('inline-block size-2.5 rounded-[3px]', states[s].cell)} aria-hidden="true" />
                {states[s].label}
              </span>
            ))}
            <span>{t('Hover a square for the Pod name. Problems are listed by name on the right.', '悬停方块看 Pod 名。有问题的在右侧按名字列出。')}</span>
            {c.pod_grid_hidden > 0 && <span>{t(`${c.pod_grid_hidden} more not drawn`, `还有 ${c.pod_grid_hidden} 个没画出来`)}</span>}
          </div>
        </>
      )}
    </Card>
  );
}

// ---------------------------------------------------------------------------
// 节点
// ---------------------------------------------------------------------------

function Nodes({ c }: { c: ClusterOverview }) {
  return (
    <Card aria-labelledby="h-nodes">
      <CardHeader id="h-nodes" icon={<Server aria-hidden="true" />} title={t('Nodes', '节点')}>
        {c.nodes && <span className="text-[12.5px] text-dim">{t(`${c.nodes.ready} of ${c.nodes.total} ready`, `${c.nodes.total} 个中 ${c.nodes.ready} 个就绪`)}</span>}
      </CardHeader>
      {!c.nodes ? (
        <Empty>{t('Needs permission to list nodes.', '需要列出节点的权限。')}</Empty>
      ) : (
        <ul className="flex flex-col divide-y divide-line">
          {c.node_items.map((n) => <NodeRow key={n.name} n={n} />)}
        </ul>
      )}
    </Card>
  );
}

function NodeRow({ n }: { n: ClusterNode }) {
  const cpu = n.cpu_used_m ?? n.cpu_requested_m;
  const mem = n.mem_used ?? n.mem_requested;
  const used = n.cpu_used_m !== null;
  return (
    <li className="grid gap-x-5 gap-y-2 py-2.5 first:pt-0 last:pb-0 md:grid-cols-[minmax(0,1.3fr)_minmax(0,1fr)_minmax(0,1fr)_5.5rem] md:items-center">
      <div className="min-w-0">
        <div className="flex items-center gap-2">
          {n.ready ? <CircleCheck className="size-4 shrink-0 text-ok" aria-hidden="true" /> : <CircleX className="size-4 shrink-0 text-bad" aria-hidden="true" />}
          <span className="truncate font-mono text-[13px] font-medium" title={n.name}>{n.name}</span>
          <span className="sr-only">{n.ready ? t('ready', '就绪') : t('not ready', '未就绪')}</span>
        </div>
        <div className="mt-1 flex flex-wrap items-center gap-1.5 pl-6 text-xs text-dim">
          {n.roles.map((r) => <span key={r} className="rounded border border-line-2 px-1 py-px text-[11px] text-fg-2">{r}</span>)}
          {n.kubelet && <span className="font-mono">{n.kubelet}</span>}
          {!n.ready && <Badge tone="bad" size="sm">NotReady</Badge>}
          {n.unschedulable && <Badge tone="warn" size="sm">{t('cordoned', '已封锁调度')}</Badge>}
          {n.pressures.map((p) => <Badge key={p} tone="warn" size="sm">{p}</Badge>)}
        </div>
      </div>
      <Meter
        label={used ? t('CPU used', 'CPU 已用') : t('CPU requested', 'CPU 已申请')}
        detail={cpu !== null && n.cpu_allocatable_m ? `${cores(cpu)} / ${cores(n.cpu_allocatable_m)}` : undefined}
        percent={pct(cpu, n.cpu_allocatable_m)}
      />
      <Meter
        label={used ? t('Memory used', '内存已用') : t('Memory requested', '内存已申请')}
        detail={mem !== null && n.mem_allocatable ? `${gib(mem)} / ${gib(n.mem_allocatable)} GiB` : undefined}
        percent={pct(mem, n.mem_allocatable)}
      />
      <div className="text-[12.5px] text-fg-2 md:text-right">
        <span className="font-mono tabular-nums text-fg">{n.pods ?? '—'}</span>
        {n.pods_allocatable !== null && <span className="text-dim"> / {n.pods_allocatable}</span>} Pods
      </div>
    </li>
  );
}

// ---------------------------------------------------------------------------
// 命名空间、事件
// ---------------------------------------------------------------------------

function Namespaces({ c }: { c: ClusterOverview }) {
  const max = Math.max(1, ...c.by_namespace.map((n) => n.pods));
  return (
    <Card aria-labelledby="h-ns">
      <CardHeader id="h-ns" icon={<Layers aria-hidden="true" />} title={t('Pods by namespace', '各命名空间的 Pod')} />
      {c.by_namespace.length === 0 ? (
        <Empty>{c.pods ? t('No Pods.', '没有 Pod。') : t('Needs permission to list Pods.', '需要列出 Pod 的权限。')}</Empty>
      ) : (
        <ul className="flex flex-col gap-2">
          {c.by_namespace.map((n) => (
            <li key={n.namespace} className="grid grid-cols-[minmax(0,9rem)_minmax(0,1fr)_auto] items-center gap-x-3">
              <span className={cn('truncate text-[12.5px]', n.namespace ? 'font-mono' : 'text-dim')} title={n.namespace || undefined}>
                {n.namespace || t('others', '其余')}
              </span>
              {/* 一条里两段：正常的和有问题的，中间留 2px 底色。 */}
              <span className="flex h-2 gap-[2px]" aria-hidden="true">
                {n.pods > n.troubled && <span className="rounded-full bg-info" style={{ width: `${((n.pods - n.troubled) / max) * 100}%` }} />}
                {n.troubled > 0 && <span className="min-w-[3px] rounded-full bg-bad" style={{ width: `${(n.troubled / max) * 100}%` }} />}
              </span>
              <span className="text-right font-mono text-[12.5px] tabular-nums">
                {n.pods}
                {n.troubled > 0 && <span className="font-sans font-medium text-bad"> · {t(`${n.troubled} not ok`, `${n.troubled} 异常`)}</span>}
              </span>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}

function Events({ c }: { c: ClusterOverview }) {
  const ev = c.events;
  return (
    <Card id="events" aria-labelledby="h-events" className="scroll-mt-24 gap-0 p-0 sm:p-0">
      <CardHeader id="h-events" className="border-b border-line px-4 py-3 sm:px-5" icon={<TriangleAlert aria-hidden="true" />} title={t('Warning events', '告警事件')}>
        {ev && ev.warnings > 0 && <Badge tone="warn">{ev.warnings}{ev.truncated ? '+' : ''}</Badge>}
      </CardHeader>
      {!ev ? (
        <div className="p-4 sm:p-5"><Empty>{t('Needs permission to list events.', '需要列出事件的权限。')}</Empty></div>
      ) : ev.items.length === 0 ? (
        <div className="p-4 sm:p-5"><Empty>{t('No warning events. Kubernetes keeps events for about an hour.', '没有告警事件。Kubernetes 的事件只保留一小时左右。')}</Empty></div>
      ) : (
        <ul className="max-h-[420px] overflow-y-auto" tabIndex={0} aria-label={t('Recent warning events', '最近的告警事件')}>
          {ev.items.map((e, i) => (
            <li key={i} className="border-b border-line px-4 py-2.5 last:border-b-0 sm:px-5">
              <div className="flex items-center gap-2">
                <span className="shrink-0 font-mono text-[12.5px] font-medium text-warn">{e.reason}</span>
                <span className="min-w-0 truncate font-mono text-[12.5px] text-fg-2" title={`${e.kind} ${e.namespace ? `${e.namespace}/` : ''}${e.name}`}>
                  {e.kind}/{e.name}
                </span>
                <span className="ml-auto shrink-0 text-xs text-dim tabular-nums">
                  {e.count > 1 && `×${e.count} · `}
                  {e.last_seen !== null ? t(`${shortAge(c.fetched_at - e.last_seen)} ago`, `${shortAge(c.fetched_at - e.last_seen)} 前`) : ''}
                </span>
              </div>
              <p className="mt-0.5 line-clamp-2 text-[12.5px] text-fg-2 [overflow-wrap:anywhere]" title={e.message}>{e.message}</p>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}

// ---------------------------------------------------------------------------
// 不健康的工作负载
// ---------------------------------------------------------------------------

function UnhealthyList({ c }: { c: ClusterOverview }) {
  const bad = c.unhealthy.some((u) => u.severity === 'bad');
  return (
    <Card id="unhealthy" aria-labelledby="h-unhealthy" className={cn('scroll-mt-24 gap-0 p-0 sm:p-0', c.unhealthy.length > 0 && (bad ? 'border-bad/40' : 'border-warn/40'))}>
      <CardHeader
        id="h-unhealthy"
        className="border-b border-line px-4 py-3 sm:px-5"
        icon={c.unhealthy.length > 0 ? <TriangleAlert aria-hidden="true" className={bad ? '!text-bad' : '!text-warn'} /> : <ShieldCheck aria-hidden="true" />}
        title={t('Unhealthy workloads', '不健康的工作负载')}
      >
        {c.unhealthy_total > 0 && <Badge tone={bad ? 'bad' : 'warn'}>{c.unhealthy_total}</Badge>}
      </CardHeader>
      {c.unhealthy.length === 0 ? (
        <div className="flex flex-col items-center gap-2 px-4 py-10 text-center">
          <span className="inline-flex size-11 items-center justify-center rounded-full bg-ok/12 text-ok" aria-hidden="true">
            <ShieldCheck className="size-5" />
          </span>
          <div className="font-medium">{t('Nothing unhealthy', '没有不健康的工作负载')}</div>
          <p className="max-w-[36ch] text-[12.5px] text-fg-2">
            {c.denied.length > 0
              ? t('Among the resources the panel is allowed to list.', '仅限面板有权限列出的那些资源。')
              : t('Every node is ready and every workload has its replicas.', '节点都就绪，工作负载的副本都齐。')}
          </p>
        </div>
      ) : (
        <ul className="max-h-[900px] overflow-y-auto" tabIndex={0} aria-label={t('Unhealthy workloads', '不健康的工作负载')}>
          {c.unhealthy.map((u) => {
            const Icon = u.severity === 'bad' ? CircleX : TriangleAlert;
            return (
              <li key={`${u.kind}/${u.namespace ?? ''}/${u.name}`} className="flex items-start gap-2.5 border-b border-line px-4 py-2.5 last:border-b-0 sm:px-5">
                <Icon className={cn('mt-0.5 size-4 shrink-0', u.severity === 'bad' ? 'text-bad' : 'text-warn')} aria-hidden="true" />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <span className="shrink-0 rounded border border-line-2 px-1 py-px text-[11px] text-fg-2">{u.kind}</span>
                    <span className="truncate font-mono text-[13px] font-medium" title={u.name}>{u.name}</span>
                  </div>
                  <div className="text-[12.5px] text-fg-2 [overflow-wrap:anywhere]">
                    <span className="sr-only">{u.severity === 'bad' ? t('Unhealthy: ', '异常：') : t('Warning: ', '警告：')}</span>
                    {u.reason}
                    {u.namespace && <span className="text-dim"> · {u.namespace}</span>}
                  </div>
                </div>
                {u.age_secs !== null && (
                  <span className="shrink-0 text-xs text-dim tabular-nums" title={t('Age of the object', '对象创建至今')}>{shortAge(u.age_secs)}</span>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {c.unhealthy_total > c.unhealthy.length && (
        <div className="border-t border-line px-4 py-2.5 text-[12.5px] text-dim sm:px-5">
          {t(`+${c.unhealthy_total - c.unhealthy.length} more not shown`, `还有 ${c.unhealthy_total - c.unhealthy.length} 条未显示`)}
        </div>
      )}
    </Card>
  );
}

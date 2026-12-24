import { Link } from '@tanstack/react-router';
import { Check, Moon, TriangleAlert, Zap } from 'lucide-react';
import type { DashboardTarget, Sink } from '../../api/types';
import { t } from '../../i18n';
import { cn } from '../../lib/cn';
import { Dash } from '../Page';
import { Badge } from '../ui/badge';
import { Tooltip } from '../ui/tooltip';
import { splitService, statusMeta } from './status';

const SINK_LABEL: Record<Sink, string> = { betterstack: 'Better Stack', pulsetic: 'Pulsetic', gatus: 'Gatus' };

/** 两列之间的箭头。纯装饰：关系已经由同一行的左右顺序和表头说明。 */
function Arrow() {
  return (
    <svg width="24" height="12" viewBox="0 0 24 12" className="hidden shrink-0 text-line-2 md:block" aria-hidden="true">
      <path d="M1 6h19M16.5 2.5 20.5 6l-4 3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

const COLS = 'md:grid md:grid-cols-[minmax(0,1.6fr)_24px_minmax(0,1fr)_24px_minmax(0,0.9fr)_24px_minmax(0,0.9fr)] md:items-center md:gap-x-1.5';

/** 图例里的示意圆点，和下面 Pod 的画法一致。 */
function Swatch({ className }: { className: string }) {
  return <span className={cn('inline-block size-2.5 rounded-full', className)} aria-hidden="true" />;
}

/**
 * 服务拓扑：每个纳管服务一行，从左到右是这条监控链路——
 * Service → 工作负载 → 后端 Pod → 心跳上报到哪里。按命名空间分组。
 */
export function ServiceMap({ targets }: { targets: DashboardTarget[] }) {
  const groups = new Map<string, DashboardTarget[]>();
  for (const tg of targets) {
    const ns = splitService(tg.service).namespace;
    groups.set(ns, [...(groups.get(ns) ?? []), tg]);
  }
  return (
    <div className="flex flex-col gap-3">
      <div className={cn('hidden px-3 text-xs font-semibold text-dim', COLS)} aria-hidden="true">
        <span>Service</span>
        <span />
        <span>{t('Workload', '工作负载')}</span>
        <span />
        <span>{t('Backend Pods', '后端 Pod')}</span>
        <span />
        <span>{t('Heartbeat to', '心跳上报')}</span>
      </div>
      {[...groups].map(([ns, items]) => (
        <section key={ns} aria-label={t(`Namespace ${ns}`, `命名空间 ${ns}`)} className="rounded-lg border border-dashed border-line-2 bg-surface-2/25 p-2">
          <h3 className="px-1 pb-1.5 font-mono text-xs text-dim">{ns}</h3>
          <ul className="flex flex-col gap-1.5">
            {items.map((tg) => <Row key={tg.service} tg={tg} />)}
          </ul>
        </section>
      ))}
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-1 text-xs text-dim">
        <span className="inline-flex items-center gap-1.5"><Swatch className="bg-ok" />{t('ready, on this node', '就绪，在本节点')}</span>
        <span className="inline-flex items-center gap-1.5"><Swatch className="border-[1.5px] border-ok" />{t('ready, on another node', '就绪，在其它节点')}</span>
        <span className="inline-flex items-center gap-1.5"><Swatch className="rounded-[3px] bg-bad" />{t('not ready (square)', '未就绪（方形）')}</span>
      </div>
    </div>
  );
}

function Row({ tg }: { tg: DashboardTarget }) {
  const meta = statusMeta()[tg.status];
  const { name } = splitService(tg.service);
  const [kind, workload] = tg.workload ? tg.workload.split('/', 2) : [null, null];
  const hidden = tg.cluster_pods - tg.pod_list.length;
  return (
    <li className={cn('flex flex-col gap-2 rounded-lg border border-l-[3px] border-line bg-surface px-2.5 py-2', meta.border, COLS)}>
      <Tooltip content={`${meta.label} · ${tg.reason ?? meta.hint}`}>
        <span tabIndex={0} className="flex min-w-0 items-center gap-2 rounded">
          <meta.Icon className={cn('size-4 shrink-0', meta.text)} aria-hidden="true" />
          <span className="min-w-0">
            <span className="block truncate font-mono text-[13px] font-medium">{name}</span>
            <span className={cn('line-clamp-2 text-xs', tg.status === 'up' ? 'text-dim' : meta.text)}>
              {meta.label}
              {tg.reason && <span className="text-dim"> · {tg.reason}</span>}
            </span>
          </span>
        </span>
      </Tooltip>
      <Arrow />
      <span className="flex min-w-0 items-center gap-1.5">
        {kind ? (
          <>
            <span className="shrink-0 rounded border border-line-2 px-1 py-px text-[11px] text-fg-2">{kind}</span>
            <span className="truncate font-mono text-[12.5px] text-fg-2" title={workload ?? undefined}>{workload}</span>
          </>
        ) : (
          <Dash />
        )}
        {tg.keda && (
          <Tooltip content={t('Scaled by KEDA', '由 KEDA 伸缩')}>
            <span tabIndex={0} className="inline-flex shrink-0 rounded text-violet" aria-label={t('Scaled by KEDA', '由 KEDA 伸缩')}>
              <Zap className="size-3.5" aria-hidden="true" />
            </span>
          </Tooltip>
        )}
      </span>
      <Arrow />
      <Pods tg={tg} hidden={hidden} />
      <Arrow />
      <span className="flex min-w-0 flex-wrap items-center gap-1.5">
        {tg.sinks.map((s) => (
          <Badge key={s.sink} tone={s.configured ? 'ok' : 'warn'} size="sm">
            {s.configured ? <Check aria-hidden="true" /> : <TriangleAlert aria-hidden="true" />}
            {SINK_LABEL[s.sink]}
            <span className="sr-only">{s.configured ? t('URL configured', '已配置 URL') : t('URL not configured', '未配置 URL')}</span>
          </Badge>
        ))}
        {tg.sinks.some((s) => !s.configured) && <Link to="/heartbeats" className="text-xs">{t('Add URL', '去填写')}</Link>}
      </span>
    </li>
  );
}

function Pods({ tg, hidden }: { tg: DashboardTarget; hidden: number }) {
  if (tg.status === 'unknown') return <span className="text-[12.5px] text-dim">{t('Not synced', '未同步')}</span>;
  if (tg.cluster_pods === 0) {
    return (
      <span className="inline-flex items-center gap-1.5 text-[12.5px] text-dim">
        {tg.status === 'idle' && <Moon className="size-3.5" aria-hidden="true" />}
        {t('No Pods', '没有 Pod')}
      </span>
    );
  }
  const summary = t(
    `${tg.cluster_ready} of ${tg.cluster_pods} Pods ready in the cluster, ${tg.ready} of ${tg.pods} on this node`,
    `全集群就绪 ${tg.cluster_ready}/${tg.cluster_pods}，本节点 ${tg.ready}/${tg.pods}`,
  );
  return (
    <span className="flex min-w-0 items-center gap-2">
      <span className="font-mono text-[12.5px] tabular-nums" title={summary}>
        {tg.cluster_ready}/{tg.cluster_pods}
      </span>
      <span className="flex min-w-0 flex-wrap items-center gap-1" role="img" aria-label={summary}>
        {tg.pod_list.map((p) => (
          <span
            key={p.name}
            title={`${p.name} · ${p.ready ? t('ready', '就绪') : t('not ready', '未就绪')} · ${p.local ? t('this node', '本节点') : t('another node', '其它节点')}${p.restarts ? ` · ${t(`${p.restarts} restarts`, `重启 ${p.restarts} 次`)}` : ''}`}
            className={cn(
              'size-2.5',
              p.ready ? 'rounded-full' : 'rounded-[3px]',
              p.local ? (p.ready ? 'bg-ok' : 'bg-bad') : cn('border-[1.5px]', p.ready ? 'border-ok' : 'border-bad'),
            )}
          />
        ))}
        {hidden > 0 && <span className="text-xs text-dim">+{hidden}</span>}
      </span>
      {tg.oom_killed && <Badge tone="warn" size="sm">OOM</Badge>}
    </span>
  );
}

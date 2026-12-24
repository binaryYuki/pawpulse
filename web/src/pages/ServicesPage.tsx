import { useMemo, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { api } from '../api/client';
import type { Sink } from '../api/types';
import { t } from '../i18n';
import { ClusterBadge } from '../components/Badge';
import { RefreshCw, Save, Search, TriangleAlert } from 'lucide-react';
import { cn } from '../lib/cn';
import { Dash, Empty, ErrorBox, Loading, Mono, Notice, PageHead } from '../components/Page';
import { Button } from '../components/ui/button';
import { Checkbox, Input } from '../components/ui/form';
import { RowTh, Table, Td, Th, Tr } from '../components/ui/table';

function sameSet(a: Set<string>, b: Set<string>): boolean {
  if (a.size !== b.size) return false;
  for (const x of a) if (!b.has(x)) return false;
  return true;
}

export function ServicesPage() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: ['services'], queryFn: api.services, staleTime: 0 });
  const [picked, setPicked] = useState<Set<string> | null>(null);
  const [sinks, setSinks] = useState<Set<Sink>>(new Set<Sink>(['betterstack']));
  const [filter, setFilter] = useState('');
  const [saved, setSaved] = useState<number | null>(null);

  const items = q.data?.items;
  const base = useMemo(() => new Set((items ?? []).filter((i) => i.selected).map((i) => i.service)), [items]);
  const current = picked ?? base;
  const dirty = picked !== null && !sameSet(picked, base);

  const save = useMutation({
    mutationFn: () => api.saveTargets({ services: [...current].sort(), sinks: [...sinks] }),
    onSuccess: async (r) => {
      setSaved(r.count);
      setPicked(null);
      await qc.invalidateQueries({ queryKey: ['services'] });
      void qc.invalidateQueries({ queryKey: ['overview'] });
      void qc.invalidateQueries({ queryKey: ['heartbeats'] });
    },
  });

  const shown = useMemo(() => {
    const f = filter.trim().toLowerCase();
    return (items ?? []).filter((i) => !f || i.service.toLowerCase().includes(f) || i.workload.toLowerCase().includes(f));
  }, [items, filter]);

  function toggle(service: string) {
    setSaved(null);
    const next = new Set(current);
    if (next.has(service)) next.delete(service);
    else next.add(service);
    setPicked(next);
  }

  function toggleSink(s: Sink) {
    setSinks((prev) => {
      const next = new Set(prev);
      if (next.has(s)) next.delete(s);
      else next.add(s);
      return next;
    });
  }

  const selectable = shown.filter((i) => !i.missing_readiness_probe);
  const allShownChecked = selectable.length > 0 && selectable.every((i) => current.has(i.service));

  function toggleAllShown() {
    setSaved(null);
    const next = new Set(current);
    for (const i of selectable) {
      if (allShownChecked) next.delete(i.service);
      else next.add(i.service);
    }
    setPicked(next);
  }

  return (
    <>
      <PageHead title={t('Services', '选择服务')} desc={t('Pick the cluster Services to monitor. Only Services with a readinessProbe can be monitored.', '选择要纳管的集群 Service。只有配置了 readinessProbe 的服务才能纳管。')} actions={q.data && <ClusterBadge state={q.data.cluster_state.state} />} />
      {q.isPending && <Loading text={t('Reading Services from the cluster…', '正在读取集群中的 Service…')} />}
      {q.isError && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {q.data && q.data.cluster_state.state !== 'synced' && (
        <Notice tone={q.data.cluster_state.state === 'failed' ? 'bad' : 'info'}>
          {q.data.cluster_state.state === 'failed'
            ? t(`Cluster connection failed: ${q.data.cluster_state.error ?? 'unknown reason'}`, `集群连接失败：${q.data.cluster_state.error ?? '未知原因'}`)
            : t('Connecting to the cluster. The list may be incomplete; refresh in a moment.', '正在连接集群，列表可能不完整，请稍后刷新。')}
        </Notice>
      )}
      {saved !== null && (
        <Notice tone="ok">
          {t(`Saved (${saved} in total). The daemon picks it up within 10 seconds. Next, `, `已保存（共 ${saved} 个），守护进程 10 秒内自动生效。建议接着去 `)}<Link to="/heartbeats">{t('add heartbeat URLs', '填写心跳 URL')}</Link>{t('.', '。')}
        </Notice>
      )}

      {q.data && (
        <>
          <div className="flex gap-2">
            <label className="relative block min-w-0 flex-1">
              <span className="sr-only">{t('Search Services', '搜索服务')}</span>
              <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-dim" aria-hidden="true" />
              <Input type="search" className="pl-9" placeholder={t('Search Services or workloads…', '搜索服务或工作负载…')} value={filter} onChange={(e) => setFilter(e.target.value)} autoComplete="off" />
            </label>
            <Button onClick={() => void q.refetch()} disabled={q.isFetching}>
              <RefreshCw className={q.isFetching ? 'animate-spin' : undefined} aria-hidden="true" />
              <span className="max-sm:sr-only">{q.isFetching ? t('Refreshing…', '刷新中…') : t('Refresh list', '刷新列表')}</span>
            </Button>
          </div>

          {q.data.items.length === 0 ? (
            <Empty>{t('No Services found in the cluster.', '集群里没有发现任何 Service。')}</Empty>
          ) : (
            <Table minWidth={780}>
              <caption className="sr-only">{t('Cluster Services', '集群 Service 列表')}</caption>
              <thead>
                <tr>
                  <Th className="w-11">
                    <Checkbox aria-label={t('Select all selectable Services in the current list', '全选当前列表中可选的服务')} checked={allShownChecked} onCheckedChange={toggleAllShown} disabled={selectable.length === 0} />
                  </Th>
                  <Th>{t('Service', '服务')}</Th>
                  <Th>{t('Ports', '端口')}</Th>
                  <Th className="text-right">Pods</Th>
                  <Th>{t('Workload', '工作负载')}</Th>
                  <Th>{t('Suggested probe', '建议探测')}</Th>
                </tr>
              </thead>
              <tbody>
                {shown.map((i) => {
                  const checked = current.has(i.service);
                  const disabled = i.missing_readiness_probe && !checked;
                  return (
                    <Tr key={i.service} className={cn(checked && 'bg-pink/6 hover:bg-pink/9', disabled && 'text-fg-2')}>
                      <Td className="w-11">
                        <Checkbox id={`svc-${i.service}`} checked={checked} disabled={disabled} onCheckedChange={() => toggle(i.service)} aria-label={t(`Monitor ${i.service}`, `纳管 ${i.service}`)} />
                      </Td>
                      <RowTh>
                        <label htmlFor={`svc-${i.service}`} className={cn('font-mono text-[0.93em] break-words', !disabled && 'cursor-pointer')}>{i.service}</label>
                        {i.missing_readiness_probe && (
                          <div className="mt-0.5 flex items-center gap-1 text-[12.5px] font-normal text-warn">
                            <TriangleAlert className="size-3.5 shrink-0" aria-hidden="true" />
                            {t('No readinessProbe, cannot be monitored', '未配 readinessProbe，不能纳管')}
                          </div>
                        )}
                      </RowTh>
                      <Td className="font-mono text-[12.5px] whitespace-nowrap">{i.ports.length ? i.ports.map((p) => (p.port === p.target_port ? p.port : `${p.port}→${p.target_port}`)).join(', ') : <Dash />}</Td>
                      <Td className="text-right font-mono tabular-nums">{i.pods}</Td>
                      <Td>{i.workload === '-' ? <Dash /> : <Mono className="text-[12.5px]">{i.workload}</Mono>}</Td>
                      <Td>{i.probe ? <Mono className="text-[12.5px]">{i.probe}</Mono> : <Dash />}</Td>
                    </Tr>
                  );
                })}
                {shown.length === 0 && (
                  <tr><td colSpan={6} className="px-4 py-8 text-center text-fg-2">{t(`No Services match "${filter}"`, `没有匹配「${filter}」的服务`)}</td></tr>
                )}
              </tbody>
            </Table>
          )}

          <div className={cn('sticky bottom-3 z-10 flex flex-wrap items-center justify-between gap-x-5 gap-y-3 rounded-xl border bg-surface px-4 py-3 shadow-pop transition-colors', dirty ? 'border-pink/50' : 'border-line-2')}>
            <fieldset className="flex flex-wrap items-center gap-x-4 gap-y-2">
              <legend className="float-left mr-4 text-[13px] leading-6 text-fg-2">{t('Default sinks for new entries', '新条目的默认 sink')}</legend>
              <label className="inline-flex cursor-pointer items-center gap-2"><Checkbox checked={sinks.has('betterstack')} onCheckedChange={() => toggleSink('betterstack')} /> Better Stack</label>
              <label className="inline-flex cursor-pointer items-center gap-2"><Checkbox checked={sinks.has('pulsetic')} onCheckedChange={() => toggleSink('pulsetic')} /> Pulsetic</label>
              <label className="inline-flex cursor-pointer items-center gap-2"><Checkbox checked={sinks.has('gatus')} onCheckedChange={() => toggleSink('gatus')} /> Gatus</label>
            </fieldset>
            <div className="ml-auto flex items-center gap-3.5">
              <span className={dirty ? 'text-warn' : 'text-fg-2'} aria-live="polite">
                {t(`${current.size} selected`, `已选 ${current.size} 个`)}{dirty ? t(' · unsaved changes', ' · 有未保存的改动') : ''}
              </span>
              <Button variant="primary" onClick={() => save.mutate()} disabled={save.isPending || !dirty || sinks.size === 0}>
                <Save aria-hidden="true" />
                {save.isPending ? t('Saving…', '保存中…') : t('Save', '保存')}
              </Button>
            </div>
          </div>
          {sinks.size === 0 && <p className="text-[12.5px] text-warn">{t('Select at least one default sink.', '请至少选择一个默认 sink。')}</p>}
        </>
      )}
    </>
  );
}

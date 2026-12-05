import { useMemo, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { api } from '../api/client';
import type { Sink } from '../api/types';
import { t } from '../i18n';
import { ClusterBadge } from '../components/Badge';
import { Dash, ErrorBox, Loading, Notice, PageHead } from '../components/Page';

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
        <Notice tone={q.data.cluster_state.state === 'failed' ? 'bad' : 'info'} icon={q.data.cluster_state.state === 'failed' ? '✗' : '…'}>
          {q.data.cluster_state.state === 'failed'
            ? t(`Cluster connection failed: ${q.data.cluster_state.error ?? 'unknown reason'}`, `集群连接失败：${q.data.cluster_state.error ?? '未知原因'}`)
            : t('Connecting to the cluster. The list may be incomplete; refresh in a moment.', '正在连接集群，列表可能不完整，请稍后刷新。')}
        </Notice>
      )}
      {saved !== null && (
        <Notice tone="ok" icon="✓">
          {t(`Saved (${saved} in total). The daemon picks it up within 10 seconds. Next, `, `已保存（共 ${saved} 个），守护进程 10 秒内自动生效。建议接着去 `)}<Link to="/heartbeats">{t('add heartbeat URLs', '填写心跳 URL')}</Link>{t('.', '。')}
        </Notice>
      )}

      {q.data && (
        <>
          <div className="toolbar">
            <label className="field grow">
              <span className="sr-only">{t('Search Services', '搜索服务')}</span>
              <input type="search" placeholder={t('Search Services or workloads…', '搜索服务或工作负载…')} value={filter} onChange={(e) => setFilter(e.target.value)} autoComplete="off" />
            </label>
            <button type="button" className="btn" onClick={() => void q.refetch()} disabled={q.isFetching}>
              {q.isFetching ? t('Refreshing…', '刷新中…') : t('Refresh list', '刷新列表')}
            </button>
          </div>

          {q.data.items.length === 0 ? (
            <div className="empty">{t('No Services found in the cluster.', '集群里没有发现任何 Service。')}</div>
          ) : (
            <div className="table-wrap">
              <table>
                <caption className="sr-only">{t('Cluster Services', '集群 Service 列表')}</caption>
                <thead>
                  <tr>
                    <th scope="col" className="check-col">
                      <input type="checkbox" aria-label={t('Select all selectable Services in the current list', '全选当前列表中可选的服务')} checked={allShownChecked} onChange={toggleAllShown} disabled={selectable.length === 0} />
                    </th>
                    <th scope="col">{t('Service', '服务')}</th>
                    <th scope="col">{t('Ports', '端口')}</th>
                    <th scope="col" className="num">Pods</th>
                    <th scope="col">{t('Workload', '工作负载')}</th>
                    <th scope="col">{t('Suggested probe', '建议探测')}</th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map((i) => {
                    const checked = current.has(i.service);
                    const disabled = i.missing_readiness_probe && !checked;
                    return (
                      <tr key={i.service} className={checked ? 'row-selected' : undefined}>
                        <td className="check-col">
                          <input type="checkbox" id={`svc-${i.service}`} checked={checked} disabled={disabled} onChange={() => toggle(i.service)} aria-label={t(`Monitor ${i.service}`, `纳管 ${i.service}`)} />
                        </td>
                        <th scope="row" className="mono wrap">
                          <label htmlFor={`svc-${i.service}`}>{i.service}</label>
                          {i.missing_readiness_probe && (
                            <div className="small warn">
                              <span aria-hidden="true">! </span>{t('No readinessProbe, cannot be monitored', '未配 readinessProbe，不能纳管')}
                            </div>
                          )}
                        </th>
                        <td className="mono small">{i.ports.length ? i.ports.map((p) => (p.port === p.target_port ? p.port : `${p.port}→${p.target_port}`)).join(', ') : <Dash />}</td>
                        <td className="num mono">{i.pods}</td>
                        <td className="mono small wrap">{i.workload === '-' ? <Dash /> : i.workload}</td>
                        <td className="mono small wrap">{i.probe ?? <Dash />}</td>
                      </tr>
                    );
                  })}
                  {shown.length === 0 && (
                    <tr><td colSpan={6} className="empty-cell">{t(`No Services match "${filter}"`, `没有匹配「${filter}」的服务`)}</td></tr>
                  )}
                </tbody>
              </table>
            </div>
          )}

          <div className="savebar">
            <fieldset className="sinks">
              <legend>{t('Default sinks for new entries', '新条目的默认 sink')}</legend>
              <label className="check"><input type="checkbox" checked={sinks.has('betterstack')} onChange={() => toggleSink('betterstack')} /> Better Stack</label>
              <label className="check"><input type="checkbox" checked={sinks.has('pulsetic')} onChange={() => toggleSink('pulsetic')} /> Pulsetic</label>
            </fieldset>
            <div className="savebar-right">
              <span className={dirty ? 'warn' : 'muted'} aria-live="polite">
                {t(`${current.size} selected`, `已选 ${current.size} 个`)}{dirty ? t(' · unsaved changes', ' · 有未保存的改动') : ''}
              </span>
              <button type="button" className="btn btn-primary" onClick={() => save.mutate()} disabled={save.isPending || !dirty || sinks.size === 0}>
                {save.isPending ? t('Saving…', '保存中…') : t('Save', '保存')}
              </button>
            </div>
          </div>
          {sinks.size === 0 && <p className="small warn">{t('Select at least one default sink.', '请至少选择一个默认 sink。')}</p>}
        </>
      )}
    </>
  );
}

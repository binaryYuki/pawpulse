import { useId, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import type { Heartbeats, Sink } from '../api/types';
import { ConfirmDialog } from '../components/ConfirmDialog';
import { ErrorBox, Loading, Notice, PageHead } from '../components/Page';

type Item = Heartbeats['items'][number];
type SinkRow = Item['sinks'][number];

const SINK_LABEL: Record<Sink, string> = { betterstack: 'Better Stack', pulsetic: 'Pulsetic' };

export function HeartbeatsPage() {
  const q = useQuery({ queryKey: ['heartbeats'], queryFn: api.heartbeats, staleTime: 0 });
  const items = q.data?.items ?? [];
  const used = items.filter((i) => i.in_targets);
  const unused = items.filter((i) => !i.in_targets);
  return (
    <>
      <PageHead title="心跳 URL" desc="为每个服务填写各监控平台的心跳地址。已保存的地址只显示打码后的形式。" />
      {q.isPending && <Loading />}
      {q.isError && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {q.data?.error && <Notice tone="bad" icon="✗">心跳文件有误：{q.data.error}</Notice>}
      {q.data && (
        <>
          {q.data.metrics.configured && (
            <Notice tone="info" icon="i">
              指标上报已配置{q.data.metrics.host ? <>，目标主机 <span className="mono">{q.data.metrics.host}</span></> : null}。
            </Notice>
          )}
          {used.length === 0 && unused.length === 0 && <div className="empty">还没有纳管任何服务，请先到「选择服务」页勾选。</div>}
          {used.map((it) => (
            <ServiceCard key={it.service} item={it} />
          ))}
          {unused.length > 0 && (
            <section aria-labelledby="h-unused">
              <h2 id="h-unused" className="section-title">未使用</h2>
              <p className="muted small">这些条目存在于心跳文件里，但已不在 targets 中。可以清除。</p>
              {unused.map((it) => (
                <ServiceCard key={it.service} item={it} unused />
              ))}
            </section>
          )}
        </>
      )}
    </>
  );
}

function ServiceCard({ item, unused }: { item: Item; unused?: boolean }) {
  return (
    <section className={`card hb-card${unused ? ' card-muted' : ''}`} aria-label={item.service}>
      <h3 className="mono wrap">{item.service}</h3>
      <ul className="hb-list">
        {item.sinks.map((s) => (
          <li key={s.sink}>
            <SinkRowView service={item.service} row={s} unused={unused} />
          </li>
        ))}
        {item.sinks.length === 0 && <li className="muted small">没有任何 sink 记录</li>}
      </ul>
    </section>
  );
}

function SinkRowView({ service, row, unused }: { service: string; row: SinkRow; unused?: boolean }) {
  const qc = useQueryClient();
  const id = useId();
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState('');
  const [confirmClear, setConfirmClear] = useState(false);

  const mut = useMutation({
    mutationFn: (url: string | null) => api.setHeartbeat({ service, sink: row.sink, url }),
    onSuccess: async () => {
      setValue(''); // 不在前端保留完整 URL
      setEditing(false);
      setConfirmClear(false);
      await qc.invalidateQueries({ queryKey: ['heartbeats'] });
      void qc.invalidateQueries({ queryKey: ['overview'] });
    },
  });

  const showInput = !row.configured || editing;

  function submit(e: React.FormEvent) {
    e.preventDefault();
    const url = value.trim();
    if (url) mut.mutate(url);
  }

  return (
    <div className="hb-row">
      <div className="hb-sink">
        <span className="hb-name">{SINK_LABEL[row.sink]}</span>
        {row.required && !row.configured && <span className="chip chip-warn"><span aria-hidden="true">!</span>需要填写</span>}
        {row.configured && <span className="chip chip-ok"><span aria-hidden="true">✓</span>已配置</span>}
      </div>
      {showInput ? (
        <form className="hb-form" onSubmit={submit}>
          <label htmlFor={id} className="sr-only">{`${service} 的 ${SINK_LABEL[row.sink]} 心跳 URL`}</label>
          <input
            id={id}
            type="url"
            autoComplete="off"
            spellCheck={false}
            autoCapitalize="off"
            placeholder="https://…"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            required
            className="mono"
          />
          <button type="submit" className="btn btn-primary" disabled={mut.isPending || !value.trim()}>
            {mut.isPending ? '保存中…' : '保存'}
          </button>
          {editing && (
            <button type="button" className="btn" onClick={() => { setEditing(false); setValue(''); }}>
              取消
            </button>
          )}
        </form>
      ) : (
        <div className="hb-form">
          <code className="masked">{row.masked ?? '（已配置）'}</code>
          <button type="button" className="btn btn-sm" onClick={() => setEditing(true)}>修改</button>
          <button type="button" className="btn btn-sm btn-danger-ghost" onClick={() => setConfirmClear(true)}>清除</button>
        </div>
      )}
      <ConfirmDialog
        open={confirmClear}
        title="清除心跳 URL"
        danger
        confirmText="清除"
        busy={mut.isPending}
        onConfirm={() => mut.mutate(null)}
        onCancel={() => setConfirmClear(false)}
      >
        <p>
          确定清除 <span className="mono">{service}</span> 的 {SINK_LABEL[row.sink]} 心跳 URL 吗？
          {!unused && ' 清除后该服务将不再向这个平台上报心跳。'}
        </p>
      </ConfirmDialog>
    </div>
  );
}

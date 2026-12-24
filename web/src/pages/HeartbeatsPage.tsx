import { useId, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import type { Heartbeats, Sink } from '../api/types';
import { t } from '../i18n';
import { ConfirmDialog } from '../components/ConfirmDialog';
import { Check, Pencil, Trash2, TriangleAlert } from 'lucide-react';
import { cn } from '../lib/cn';
import { Empty, ErrorBox, Loading, Mono, Notice, PageHead } from '../components/Page';
import { Badge } from '../components/ui/badge';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { Input } from '../components/ui/form';

type Item = Heartbeats['items'][number];
type SinkRow = Item['sinks'][number];

const SINK_LABEL: Record<Sink, string> = { betterstack: 'Better Stack', pulsetic: 'Pulsetic', gatus: 'Gatus' };

export function HeartbeatsPage() {
  const q = useQuery({ queryKey: ['heartbeats'], queryFn: api.heartbeats, staleTime: 0 });
  const items = q.data?.items ?? [];
  const used = items.filter((i) => i.in_targets);
  const unused = items.filter((i) => !i.in_targets);
  const gatusWanted = used.some((i) => i.sinks.some((s) => s.sink === 'gatus' && s.required));
  return (
    <>
      <PageHead title={t('Heartbeat URLs', '心跳 URL')} desc={t('Enter the heartbeat URL for each monitoring platform, per Service. Saved URLs are only shown masked.', '为每个服务填写各监控平台的心跳地址。已保存的地址只显示打码后的形式。')} />
      {q.isPending && <Loading />}
      {q.isError && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      {q.data?.error && <Notice tone="bad">{t('Invalid heartbeats file: ', '心跳文件有误：')}{q.data.error}</Notice>}
      {q.data && (
        <>
          {q.data.metrics.configured && (
            <Notice tone="info">
              {t('Metrics reporting is configured', '指标上报已配置')}{q.data.metrics.host ? <>{t(', target host ', '，目标主机 ')}<Mono>{q.data.metrics.host}</Mono></> : null}{t('.', '。')}
            </Notice>
          )}
          {gatusWanted && !q.data.gatus.configured && (
            <Notice tone="warn">
              {t('The gatus sink also needs the token of the external endpoints: add ', 'gatus sink 还要外部端点的 token：在心跳文件里加上 ')}<Mono>gatus.token</Mono>{t(' to the heartbeats file.', '。')}
            </Notice>
          )}
          {used.length === 0 && unused.length === 0 && <Empty>{t('No Services are monitored yet. Select some on the Services page first.', '还没有纳管任何服务，请先到「选择服务」页勾选。')}</Empty>}
          {used.map((it) => (
            <ServiceCard key={it.service} item={it} />
          ))}
          {unused.length > 0 && (
            <section aria-labelledby="h-unused" className="mt-2 flex flex-col gap-3">
              <div>
                <h2 id="h-unused" className="text-[15px] font-semibold">{t('Unused', '未使用')}</h2>
                <p className="text-[12.5px] text-fg-2">{t('These entries are in the heartbeats file but no longer in targets. You can clear them.', '这些条目存在于心跳文件里，但已不在 targets 中。可以清除。')}</p>
              </div>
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
  const missing = item.sinks.filter((s) => s.required && !s.configured).length;
  return (
    <Card className={cn('gap-0 p-0 sm:p-0', unused && 'border-dashed bg-transparent shadow-none')} aria-label={item.service}>
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line px-4 py-3 sm:px-5">
        <h3 className="font-mono text-[13.5px] font-semibold [overflow-wrap:anywhere]">{item.service}</h3>
        {missing > 0 && <Badge tone="warn" size="sm"><TriangleAlert aria-hidden="true" />{t(`${missing} URL missing`, `缺 ${missing} 个地址`)}</Badge>}
      </div>
      <ul className="divide-y divide-line">
        {item.sinks.map((s) => (
          <li key={s.sink} className="px-4 py-3 sm:px-5">
            <SinkRowView service={item.service} row={s} unused={unused} />
          </li>
        ))}
        {item.sinks.length === 0 && <li className="px-4 py-3 text-[12.5px] text-fg-2 sm:px-5">{t('No sink records', '没有任何 sink 记录')}</li>}
      </ul>
    </Card>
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
    <div className="grid items-center gap-x-4 gap-y-2 md:grid-cols-[200px_minmax(0,1fr)]">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-semibold">{SINK_LABEL[row.sink]}</span>
        {row.required && !row.configured && <Badge tone="warn" size="sm">{t('Required', '需要填写')}</Badge>}
        {row.configured && <Badge tone="ok" size="sm"><Check aria-hidden="true" />{t('Configured', '已配置')}</Badge>}
      </div>
      {showInput ? (
        <form className="flex min-w-0 flex-wrap items-center gap-2" onSubmit={submit}>
          <label htmlFor={id} className="sr-only">{t(`${SINK_LABEL[row.sink]} heartbeat URL for ${service}`, `${service} 的 ${SINK_LABEL[row.sink]} 心跳 URL`)}</label>
          <Input
            id={id}
            type="url"
            autoComplete="off"
            spellCheck={false}
            autoCapitalize="off"
            placeholder="https://…"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            required
            autoFocus={editing}
            className="min-w-[200px] flex-1 basis-full font-mono text-[13px] sm:basis-0"
          />
          <Button type="submit" variant="primary" disabled={mut.isPending || !value.trim()}>
            {mut.isPending ? t('Saving…', '保存中…') : t('Save', '保存')}
          </Button>
          {editing && (
            <Button onClick={() => { setEditing(false); setValue(''); }}>
              {t('Cancel', '取消')}
            </Button>
          )}
        </form>
      ) : (
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="min-w-0 flex-1 basis-full font-mono text-[13px] text-fg-2 [overflow-wrap:anywhere] sm:basis-0">{row.masked ?? t('(configured)', '（已配置）')}</span>
          <Button size="sm" onClick={() => setEditing(true)}>
            <Pencil aria-hidden="true" />
            {t('Edit', '修改')}
          </Button>
          <Button size="sm" variant="danger-ghost" onClick={() => setConfirmClear(true)}>
            <Trash2 aria-hidden="true" />
            {t('Clear', '清除')}
          </Button>
        </div>
      )}
      <ConfirmDialog
        open={confirmClear}
        title={t('Clear heartbeat URL', '清除心跳 URL')}
        danger
        confirmText={t('Clear', '清除')}
        busy={mut.isPending}
        onConfirm={() => mut.mutate(null)}
        onCancel={() => setConfirmClear(false)}
      >
        <p>
          {t(`Clear the ${SINK_LABEL[row.sink]} heartbeat URL for `, '确定清除 ')}<Mono>{service}</Mono>{t('?', ` 的 ${SINK_LABEL[row.sink]} 心跳 URL 吗？`)}
          {!unused && t(' This Service will stop reporting heartbeats to this platform.', ' 清除后该服务将不再向这个平台上报心跳。')}
        </p>
      </ConfirmDialog>
    </div>
  );
}

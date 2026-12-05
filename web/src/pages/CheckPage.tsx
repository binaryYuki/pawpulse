import { useEffect, useRef } from 'react';
import { useMutation } from '@tanstack/react-query';
import { api } from '../api/client';
import type { CheckLevel } from '../api/types';
import { CircleCheck, CircleX, Info, RotateCw, TriangleAlert } from 'lucide-react';
import { t } from '../i18n';
import { cn } from '../lib/cn';
import { Badge } from '../components/ui/badge';
import { Button } from '../components/ui/button';
import { Card, CardHeader } from '../components/ui/card';
import { ErrorBox, Loading, Notice, PageHead } from '../components/Page';

const levelMap = (): Record<CheckLevel, { Icon: typeof Info; label: string; icon: string; text: string }> => ({
  ok: { Icon: CircleCheck, label: t('Passed', '通过'), icon: 'text-ok', text: '' },
  info: { Icon: Info, label: t('Info', '信息'), icon: 'text-dim', text: 'text-fg-2' },
  warn: { Icon: TriangleAlert, label: t('Warning', '警告'), icon: 'text-warn', text: 'text-warn' },
  fail: { Icon: CircleX, label: t('Failed', '失败'), icon: 'text-bad', text: 'text-bad' },
});

export function CheckPage() {
  const run = useMutation({ mutationFn: api.check });
  const started = useRef(false);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    run.mutate();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const r = run.data;
  const LEVEL = levelMap();
  return (
    <>
      <PageHead
        title={t('Preflight', '体检')}
        desc={t('Checks kubeconfig, cluster connection, config files, heartbeat URLs and Service status.', '检查 kubeconfig、集群连接、配置文件、心跳地址与服务状态。')}
        actions={
          <Button variant="primary" onClick={() => run.mutate()} disabled={run.isPending}>
            <RotateCw className={run.isPending ? 'animate-spin' : undefined} aria-hidden="true" />
            {run.isPending ? t('Running…', '体检中…') : t('Run preflight', '运行体检')}
          </Button>
        }
      />
      {run.isPending && <Loading text={t('Running preflight, this may take a few seconds…', '正在体检，可能需要几秒…')} />}
      {run.isError && <ErrorBox error={run.error} onRetry={() => run.mutate()} />}
      {r && !run.isPending && (
        <>
          {r.failed === 0 ? (
            <Notice tone="ok">{t('All checks passed', '全部通过')}</Notice>
          ) : (
            <Notice tone="bad">{t(`${r.failed} failed`, `${r.failed} 项失败`)}</Notice>
          )}
          {r.sections.map((s) => {
            const bad = s.items.filter((it) => it.level === 'fail').length;
            const warn = s.items.filter((it) => it.level === 'warn').length;
            return (
              <Card key={s.title} aria-label={s.title}>
                <CardHeader title={s.title}>
                  <span className="flex gap-1.5">
                    {bad > 0 && <Badge tone="bad" size="sm">{t(`${bad} failed`, `${bad} 项失败`)}</Badge>}
                    {warn > 0 && <Badge tone="warn" size="sm">{t(`${warn} warning${warn === 1 ? '' : 's'}`, `${warn} 项警告`)}</Badge>}
                  </span>
                </CardHeader>
                <ul className="grid gap-1.5">
                  {s.items.map((it, i) => {
                    const lv = LEVEL[it.level];
                    return (
                      <li key={i} className="grid grid-cols-[16px_minmax(0,1fr)] items-start gap-2.5">
                        <lv.Icon className={cn('mt-[3px] size-4', lv.icon)} aria-hidden="true" />
                        <span className={cn('[overflow-wrap:anywhere]', lv.text)}>
                          <span className="sr-only">{lv.label}{t(': ', '：')}</span>
                          {it.text}
                        </span>
                      </li>
                    );
                  })}
                </ul>
              </Card>
            );
          })}
        </>
      )}
    </>
  );
}

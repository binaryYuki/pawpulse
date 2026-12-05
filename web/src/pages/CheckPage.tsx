import { useEffect, useRef } from 'react';
import { useMutation } from '@tanstack/react-query';
import { api } from '../api/client';
import type { CheckLevel } from '../api/types';
import { t } from '../i18n';
import { ErrorBox, Loading, Notice, PageHead } from '../components/Page';

const levelMap = (): Record<CheckLevel, { icon: string; label: string }> => ({
  ok: { icon: '✓', label: t('Passed', '通过') },
  info: { icon: '·', label: t('Info', '信息') },
  warn: { icon: '!', label: t('Warning', '警告') },
  fail: { icon: '✗', label: t('Failed', '失败') },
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
          <button type="button" className="btn btn-primary" onClick={() => run.mutate()} disabled={run.isPending}>
            {run.isPending ? t('Running…', '体检中…') : t('Run preflight', '运行体检')}
          </button>
        }
      />
      {run.isPending && <Loading text={t('Running preflight, this may take a few seconds…', '正在体检，可能需要几秒…')} />}
      {run.isError && <ErrorBox error={run.error} onRetry={() => run.mutate()} />}
      {r && !run.isPending && (
        <>
          {r.failed === 0 ? (
            <Notice tone="ok" icon="✓">{t('All checks passed', '全部通过')}</Notice>
          ) : (
            <Notice tone="bad" icon="✗">{t(`${r.failed} failed`, `${r.failed} 项失败`)}</Notice>
          )}
          {r.sections.map((s) => (
            <section key={s.title} className="card" aria-label={s.title}>
              <h2>{s.title}</h2>
              <ul className="checks">
                {s.items.map((it, i) => (
                  <li key={i} className={`check-item lv-${it.level}`}>
                    <span className="lv-icon" aria-hidden="true">{LEVEL[it.level].icon}</span>
                    <span className="sr-only">{LEVEL[it.level].label}{t(': ', '：')}</span>
                    <span className="check-text">{it.text}</span>
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </>
      )}
    </>
  );
}

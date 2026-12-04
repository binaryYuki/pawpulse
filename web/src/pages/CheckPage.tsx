import { useEffect, useRef } from 'react';
import { useMutation } from '@tanstack/react-query';
import { api } from '../api/client';
import type { CheckLevel } from '../api/types';
import { ErrorBox, Loading, Notice, PageHead } from '../components/Page';

const LEVEL: Record<CheckLevel, { icon: string; label: string }> = {
  ok: { icon: '✓', label: '通过' },
  info: { icon: '·', label: '信息' },
  warn: { icon: '!', label: '警告' },
  fail: { icon: '✗', label: '失败' },
};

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
  return (
    <>
      <PageHead
        title="体检"
        desc="检查 kubeconfig、集群连接、配置文件、心跳地址与服务状态。"
        actions={
          <button type="button" className="btn btn-primary" onClick={() => run.mutate()} disabled={run.isPending}>
            {run.isPending ? '体检中…' : '运行体检'}
          </button>
        }
      />
      {run.isPending && <Loading text="正在体检，可能需要几秒…" />}
      {run.isError && <ErrorBox error={run.error} onRetry={() => run.mutate()} />}
      {r && !run.isPending && (
        <>
          {r.failed === 0 ? (
            <Notice tone="ok" icon="✓">全部通过</Notice>
          ) : (
            <Notice tone="bad" icon="✗">{r.failed} 项失败</Notice>
          )}
          {r.sections.map((s) => (
            <section key={s.title} className="card" aria-label={s.title}>
              <h2>{s.title}</h2>
              <ul className="checks">
                {s.items.map((it, i) => (
                  <li key={i} className={`check-item lv-${it.level}`}>
                    <span className="lv-icon" aria-hidden="true">{LEVEL[it.level].icon}</span>
                    <span className="sr-only">{LEVEL[it.level].label}：</span>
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

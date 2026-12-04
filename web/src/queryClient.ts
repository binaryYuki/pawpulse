import { MutationCache, QueryCache, QueryClient } from '@tanstack/react-query';
import { ApiError } from './api/client';
import { pushToast } from './store';

function report(error: unknown): void {
  if (error instanceof ApiError && error.status === 401) return; // 由全局 401 处理
  pushToast('error', error instanceof Error ? error.message : '发生未知错误');
}

export const queryClient = new QueryClient({
  queryCache: new QueryCache({ onError: report }),
  mutationCache: new MutationCache({ onError: report }),
  defaultOptions: {
    queries: { retry: false, refetchOnWindowFocus: false, staleTime: 2000 },
  },
});

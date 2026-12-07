import { useQuery } from '@tanstack/react-query';
import { api } from './api/client';

export function useOverview() {
  return useQuery({
    queryKey: ['overview'],
    queryFn: api.overview,
    refetchInterval: 5000,
    staleTime: 0,
  });
}

export function useDashboard() {
  return useQuery({
    queryKey: ['dashboard'],
    queryFn: api.dashboard,
    refetchInterval: 5000,
    staleTime: 0,
  });
}

/** 整个集群的概况。服务端缓存 10 秒，这里也按 10 秒刷新。 */
export function useCluster() {
  return useQuery({
    queryKey: ['cluster'],
    queryFn: api.cluster,
    refetchInterval: 10000,
    staleTime: 0,
  });
}

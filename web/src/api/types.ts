// API 契约类型。服务引用一律是 "命名空间/名称" 字符串。

export type UnitState = 'active' | 'inactive' | 'failed' | 'not_installed' | 'unsupported';
export type Sink = 'betterstack' | 'pulsetic' | 'gatus';
export type ClusterStateName = 'connecting' | 'synced' | 'failed';
/** 服务缩到 0（全集群没有后端 Pod）时上报正常（up）还是异常（down）。 */
export type ScaledToZero = 'up' | 'down';

export interface ClusterState {
  state: ClusterStateName;
  error: string | null;
}

export interface Overview {
  version: string;
  cluster: string | null;
  node_name: string | null;
  kubeconfig: string | null;
  targets_source: string;
  heartbeats_file: string;
  daemon: { state: UnitState; detail: string | null };
  cluster_state: ClusterState;
  targets_error: string | null;
  heartbeats_error: string | null;
  targets: Array<{
    service: string;
    probe: string | null;
    down_after_secs: number;
    scaled_to_zero: ScaledToZero;
    sinks: Array<{ sink: Sink; configured: boolean }>;
    found: boolean | null;
    ready: number | null;
    pods: number | null;
    /** 全集群的后端 Pod 数；0 即已缩到 0。未同步或 Service 不存在时为 null。 */
    cluster_pods: number | null;
    /** 负责伸缩它的 KEDA ScaledObject 名；不由 KEDA 伸缩（或没检测到 KEDA）时为 null。 */
    keda: string | null;
    /** 由 KEDA 伸缩、但按 KEDA 的状态此刻不该没有 Pod 时的原因。 */
    zero_fault: string | null;
  }>;
  tunnel: { mode: 'token' | 'quick' | null; state: UnitState; url: string | null };
}

export interface Services {
  cluster_state: ClusterState;
  items: Array<{
    service: string;
    ports: Array<{ port: number; target_port: number }>;
    pods: number;
    workload: string;
    probe: string | null;
    missing_readiness_probe: boolean;
    selected: boolean;
  }>;
}

export interface SaveTargetsBody {
  services: string[];
  sinks: Sink[];
}

export interface SetScaledToZeroBody {
  service: string;
  scaled_to_zero: ScaledToZero;
}

export interface Heartbeats {
  error: string | null;
  items: Array<{
    service: string;
    in_targets: boolean;
    sinks: Array<{ sink: Sink; required: boolean; configured: boolean; masked: string | null }>;
  }>;
  metrics: { configured: boolean; host: string | null };
  gatus: { configured: boolean };
}

export interface SetHeartbeatBody {
  service: string;
  sink: Sink;
  url: string | null;
}

export type CheckLevel = 'ok' | 'info' | 'warn' | 'fail';

export interface CheckReport {
  failed: number;
  sections: Array<{ title: string; items: Array<{ level: CheckLevel; text: string }> }>;
}

export type DaemonAction = 'start' | 'stop' | 'restart';
export type LogUnit = 'daemon' | 'tunnel' | 'panel' | 'upgrade';

export interface UpgradeInfo {
  /** 面板自己的版本，不带 v。 */
  current: string;
  /** 最新发布的 tag；查询失败或使用镜像地址时为 null。 */
  latest: string | null;
  available: boolean;
  /** 上一次从面板发起的升级的状态。 */
  state: 'idle' | 'running' | 'failed';
  error: string | null;
}

export interface LogsPage {
  lines: string[];
  cursor: string | null;
}

/**
 * 仪表盘里一个纳管服务此刻的状态。这是面板按当前快照算的，没有守护进程的 down_after 容忍：
 * down 表示持续 down_after 后会上报 Down，不代表已经上报。
 */
export type TargetStatus = 'up' | 'degraded' | 'down' | 'idle' | 'elsewhere' | 'unknown';

export interface DashboardTarget {
  service: string;
  status: TargetStatus;
  reason: string | null;
  /** 本节点：就绪数 / Pod 数。 */
  ready: number;
  pods: number;
  /** 全集群：就绪数 / Pod 数。 */
  cluster_ready: number;
  cluster_pods: number;
  restarts: number;
  oom_killed: boolean;
  /** 形如 "Deployment/web"。 */
  workload: string | null;
  keda: boolean;
  /** 全集群的后端 Pod，本节点的排前面；最多 30 个，总数看 cluster_pods。 */
  pod_list: Array<{ name: string; ready: boolean; local: boolean; restarts: number }>;
  sinks: Array<{ sink: Sink; configured: boolean }>;
}

export interface TimelineSegment {
  /** 这段状态首末两次采样的 Unix 秒。 */
  from: number;
  to: number;
  status: TargetStatus;
}

export interface Dashboard {
  version: string;
  cluster: string | null;
  node_name: string | null;
  cluster_state: ClusterState;
  daemon: { state: UnitState; detail: string | null };
  targets_error: string | null;
  /** 面板所在节点的负载；读不到的项（非 Linux、没有 PSI）为 null。 */
  node: {
    cpus: number | null;
    load: [number, number, number] | null;
    mem_total: number | null;
    mem_available: number | null;
    /** PSI some avg10，0–100。 */
    pressure: { cpu: number | null; memory: number | null; io: number | null };
  };
  /** 全集群的数量；集群没同步完时为 null。Pod 只统计挂在 Service 后面的。 */
  totals: {
    namespaces: number;
    services: number;
    pods: number;
    pods_ready: number;
    workloads: Record<string, number>;
    keda: number;
  } | null;
  targets: DashboardTarget[];
  issues: Array<{ service: string; severity: 'bad' | 'warn'; monitored: boolean; text: string; workload: string | null }>;
  /** 截断前的条数。 */
  issues_total: number;
  /** 各纳管服务最近一小时的状态。只存在面板进程的内存里，面板重启后从头开始。 */
  timeline: {
    now: number;
    window_secs: number;
    step_secs: number;
    series: Array<{ service: string; segments: TimelineSegment[] }>;
  };
}

/** 集群视图里 Pod 的状态。 */
export type PodState = 'ok' | 'not_ready' | 'failing' | 'starting' | 'terminating' | 'completed';

export interface ClusterNode {
  name: string;
  ready: boolean;
  unschedulable: boolean;
  roles: string[];
  kubelet: string | null;
  /** 为真的压力状况，例如 MemoryPressure。 */
  pressures: string[];
  /** CPU 一律是毫核，内存是字节。 */
  cpu_allocatable_m: number | null;
  mem_allocatable: number | null;
  pods_allocatable: number | null;
  pods: number | null;
  cpu_requested_m: number | null;
  mem_requested: number | null;
  /** 实际用量，要装了 metrics-server。 */
  cpu_used_m: number | null;
  mem_used: number | null;
}

/**
 * 整个集群的概况，不管是否由 PawPulse 纳管。
 * 没能列出来的那几类为 null（不是 0），原因在 denied 里。
 */
export interface ClusterOverview {
  cluster: string | null;
  kubernetes: string | null;
  fetched_at: number;
  denied: Array<{ kind: string; forbidden: boolean; error: string }>;
  namespaces: number | null;
  services: number | null;
  ingresses: number | null;
  nodes: { total: number; ready: number } | null;
  node_items: ClusterNode[];
  pods: { total: number; ok: number; not_ready: number; failing: number; starting: number; terminating: number; completed: number; restarts: number } | null;
  /** healthy：副本全部就绪的个数。 */
  deployments: { total: number; healthy: number } | null;
  statefulsets: { total: number; healthy: number } | null;
  daemonsets: { total: number; healthy: number } | null;
  jobs: { total: number; active: number; failed: number } | null;
  cronjobs: { total: number; active: number; suspended: number } | null;
  capacity: {
    cpu_allocatable_m: number;
    mem_allocatable: number;
    cpu_requested_m: number | null;
    mem_requested: number | null;
    cpu_used_m: number | null;
    mem_used: number | null;
  } | null;
  /** Pod 最多的几个命名空间；namespace 为空串的一项是其余的合计。 */
  by_namespace: Array<{ namespace: string; pods: number; troubled: number }>;
  /** 按节点分组的 Pod；node 为 null 的一组是还没调度上的。已结束的 Pod 不在里面。 */
  pod_grid: Array<{ node: string | null; pods: Array<{ namespace: string; name: string; state: PodState }> }>;
  pod_grid_hidden: number;
  unhealthy: Array<{ kind: string; namespace: string | null; name: string; reason: string; severity: 'bad' | 'warn'; age_secs: number | null }>;
  unhealthy_total: number;
  events: {
    warnings: number;
    truncated: boolean;
    items: Array<{ reason: string; kind: string; namespace: string | null; name: string; message: string; count: number; last_seen: number | null }>;
  } | null;
}

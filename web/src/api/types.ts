// API 契约类型。服务引用一律是 "命名空间/名称" 字符串。

export type UnitState = 'active' | 'inactive' | 'failed' | 'not_installed' | 'unsupported';
export type Sink = 'betterstack' | 'pulsetic';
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

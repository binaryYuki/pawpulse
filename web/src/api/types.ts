// API 契约类型。服务引用一律是 "命名空间/名称" 字符串。

export type UnitState = 'active' | 'inactive' | 'failed' | 'not_installed' | 'unsupported';
export type Sink = 'betterstack' | 'pulsetic';
export type ClusterStateName = 'connecting' | 'synced' | 'failed';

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
    sinks: Array<{ sink: Sink; configured: boolean }>;
    found: boolean | null;
    ready: number | null;
    pods: number | null;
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
export type LogUnit = 'daemon' | 'tunnel' | 'panel';

export interface LogsPage {
  lines: string[];
  cursor: string | null;
}

# PawPulse 宿主机部署教程（二进制 + systemd）

[English](host.en.md) | 简体中文

把 PawPulse 直接装在集群节点上，由 systemd 管理。不需要镜像仓库，也不需要在集群里部署任何工作负载。想用 DaemonSet 的话看 [DaemonSet 部署教程](deploy.zh-CN.md)。

> **验证范围**：本教程的流程在"k3s 容器 + 带 systemd 的 Debian 容器"里完整跑通过（安装脚本、只读 kubeconfig、`discover`、`check`、守护进程上报心跳与 `/fail`、升级、卸载），接收端是本地的假心跳服务。还没有在生产集群上跑过，也没有向 Better Stack / Pulsetic 发过真实请求；容器里的节点访问不到 Pod IP，所以"就绪数为零时探测 Pod"这一步只验证了它会运行并把失败原因带进 `/fail`。

## 和 DaemonSet 的区别

| | 宿主机（systemd） | DaemonSet |
|---|---|---|
| 交付物 | 发布页的二进制 | 自己构建、推送的镜像 |
| targets | 节点上的 `/etc/pawpulse/targets.yaml` | ConfigMap |
| 心跳 URL | 节点上的 `/etc/pawpulse/heartbeats.yaml` | Secret |
| 新节点 | 每个节点装一次 | 自动调度 |
| 集群挂了的时候 | 进程还在，恢复后继续 | 取决于 kubelet |

节点多、已经有 gitops 流程时 DaemonSet 更省事；节点少、不想维护镜像仓库时用宿主机方式。

## 准备

| 需要 | 说明 |
|---|---|
| Linux + systemd 的集群节点 | amd64 或 arm64 |
| 节点上能访问集群的 kubeconfig | k3s server 节点自带 `/etc/rancher/k3s/k3s.yaml`；agent 节点见第 2 步 |
| Better Stack 和/或 Pulsetic 账号 | 用来创建心跳 |

每个节点上的 agent 只评估**后端 Pod 在本节点上**的服务，所以要监控的服务跑在哪些节点，就要在哪些节点上安装。

## 1. 安装

在节点上执行：

```sh
curl -fsSL https://github.com/binaryYuki/pawpulse/releases/latest/download/install.sh \
  | sh -s -- --cluster my-cluster --lang cn
```

它做了这些事：

1. 下载当前架构的二进制，核对 `SHA256SUMS`，装到 `/usr/local/bin/pawpulse`；
2. 执行 `pawpulse service install --cluster my-cluster`：
   - 写 `/etc/pawpulse/pawpulse.env`（守护进程的配置）、`targets.yaml` 和 `heartbeats.yaml` 的模板；
   - 写 `/etc/systemd/system/pawpulse.service`，`enable` 并启动。

可选参数：`--version v0.2.0`（指定版本）、`--node-name <名称>`、`--kubeconfig <路径>`。下载 GitHub 慢的环境可以把发布包放到内网，用环境变量 `PAWPULSE_BASE_URL=https://mirror.example/pawpulse` 指过去。

不想用管道执行脚本的话，手动来也一样：

```sh
curl -fsSLO https://github.com/binaryYuki/pawpulse/releases/latest/download/pawpulse-linux-amd64.tar.gz
curl -fsSLO https://github.com/binaryYuki/pawpulse/releases/latest/download/SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
tar -xzf pawpulse-linux-amd64.tar.gz
sudo ./pawpulse service install --cluster my-cluster
```

**节点名**：agent 靠节点名判断哪些 Pod 在本节点上。缺省取小写主机名，这也是 kubelet 的缺省行为；如果 `kubectl get nodes` 里的名字和主机名不一样，安装时加 `--node-name`。填错的后果是 agent 认为本节点没有任何 Pod、什么都不报也不报错，`pawpulse check` 会查出来。

**kubeconfig**：不指定时按顺序查找 `/etc/pawpulse/kubeconfig`、k3s、rke2、kubeadm、microk8s 的管理员 kubeconfig。文件的属主必须是 root（守护进程去掉了全部 capability，读不了别人的 0600 文件），不是的话安装会直接报错并给出修复命令。

## 2. 只读 kubeconfig（agent 节点，或不想用管理员凭据时）

k3s 的 agent 节点上没有管理员 kubeconfig；即使在 server 节点上，也没必要让监控进程拿着管理员权限。在能用 `kubectl` 的机器上执行：

```sh
kubectl apply -f deploy/host/rbac.yaml

# 参数是"节点上"访问 apiserver 的地址：
#   k3s server 节点  https://127.0.0.1:6443
#   k3s agent 节点   https://127.0.0.1:6444
scripts/host-kubeconfig.sh https://127.0.0.1:6444 > kubeconfig
```

这个 ServiceAccount 只能 list/watch `services`、`pods`、`endpointslices`，以及 KEDA 的 `scaledobjects`、`interceptorroutes`（用来识别空闲缩到 0，没装 KEDA 时不起作用）。把生成的文件拷到节点：

```sh
sudo install -D -m 600 -o root -g root kubeconfig /etc/pawpulse/kubeconfig
```

然后再执行第 1 步（它会优先使用 `/etc/pawpulse/kubeconfig`）。已经装过的话：`sudo pawpulse service install --kubeconfig /etc/pawpulse/kubeconfig`。文件里有 token，本地副本用完删除；要吊销就删掉 Secret `pawpulse/pawpulse-host-token`。

## 3. 选择要监控的服务

```sh
sudo pawpulse discover -o /etc/pawpulse/targets.yaml
```

空格勾选、回车确认。守护进程每 10 秒检查一次这个文件，保存后自动生效，不用重启。

- 标着 `✗ 未配 readinessProbe，不能纳管` 的服务选了会报错，先给工作负载补上 readinessProbe。
- 文件可以手工改（`probe`、`down_after`、`scaled_to_zero`、`sinks`），字段含义见 [README](../README.md#配置)。再次运行 `discover` 时已有条目原样保留。
- 多个节点用同一份 targets 即可：每个节点只会评估后端在自己身上的那些。在一个节点上生成，再分发到其它节点。

`discover` 默认使用守护进程的那份 kubeconfig（包括只读的）；要换一份就加 `--kubeconfig <路径>`。注意 `-o` 是要写入的 targets 文件，不是 kubeconfig。

## 4. 创建心跳并填入 URL

为每个 target、每个 sink 各建一个心跳。Better Stack 建议 period 60 秒、grace 90 秒（agent 每 60 秒上报一次）。如果一个服务的后端分布在多个节点上、而你希望每个节点单独告警，就为每个节点各建一个心跳。

```sh
sudo vi /etc/pawpulse/heartbeats.yaml
```

```yaml
heartbeats:
  mx-space/mx-server:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>
    pulsetic: <PULSETIC_HEARTBEAT_URL>
metrics:                # 可选
  betterstack:
    host: <INGESTING_HOST>
    token: <SOURCE_TOKEN>
```

键必须和 targets 里的 `service` 一致。文件权限保持 0600；60 秒内自动生效。

## 5. 体检

```sh
sudo pawpulse check
```

它会检查：环境文件、集群名、节点名是否和集群对得上、targets 与心跳文件是否有效、每个 target 的每个 sink 是否都有 URL、apiserver 是否可达、target 的 Service 是否存在。有失败项时以非零状态退出。

## 6. 确认在工作

```sh
pawpulse                    # 首页：守护进程状态、配置、各服务就绪情况
pawpulse service status
pawpulse service logs       # 跟随日志，Ctrl-C 退出
```

日志里每个 target 应该有一条 `启动探测 task` 和一条 `健康状态变化 health=Up`；Better Stack / Pulsetic 上对应的心跳在一分钟内从 Pending 变成 Up。

建议做一次故障演练，两种情况表现不同：

- **Pod 还在但都不就绪**（例如依赖挂了导致 readinessProbe 失败）：`down_after`（默认 90 秒）之后 Better Stack 收到 `/fail`，原因形如 `timeout after 2s in 2.00s; ready 0/2; restarts 0`；Pulsetic 则是停止收到心跳。恢复就绪后立即恢复。
- **Pod 被调度到了别的节点**：本节点的 agent 不再评估它，也不再发心跳，由 Pod 所在节点的 agent 接手；那个节点上没有 agent 时，告警来自心跳超时。所以心跳的 grace 不要设得太长。
- **缩到 0 副本**（全集群没有这个服务的 Pod，例如 KEDA 空闲缩容）：默认算正常，心跳照常发，不会告警。要把它当故障，执行 `sudo pawpulse target set <ns/name> --scaled-to-zero down`（或在面板「总览」里改），之后缩到 0 持续 `down_after` 就会收到 `/fail`，原因是 `scaled to zero: service has no backend pods`。

## 日常操作

| 要做的事 | 怎么做 |
|---|---|
| 增删 target | 重新运行 `sudo pawpulse discover -o /etc/pawpulse/targets.yaml`，补上心跳 URL，`sudo pawpulse check` |
| 改集群名、节点名、日志级别 | 编辑 `/etc/pawpulse/pawpulse.env`，然后 `sudo pawpulse service restart` |
| 升级 | `sudo pawpulse upgrade`（先看有没有新版本：`pawpulse upgrade --check`）。它下载并校验最新发布的二进制，替换后重启在跑的守护进程和面板，已有配置原样保留。内网或镜像站：设置 `PAWPULSE_BASE_URL`，含义与安装脚本相同。也可以照旧重新执行第 1 步的安装命令。多节点要逐台执行 |
| 停止 / 启动 | `sudo pawpulse service stop` / `start` |
| 卸载 | `sudo pawpulse service uninstall`；加 `--purge` 连同 `/etc/pawpulse` 和二进制一起删除。记得在 Better Stack / Pulsetic 上暂停或删除心跳 |

不想每次都 SSH 上来改配置，可以打开 [Web 管理面板](panel.zh-CN.md)（`sudo pawpulse tunnel`）。

agent 重启或升级时不会发 `/fail`，重启后重新观察到状态才上报，所以短暂重启不会误报。

## 排错

| 现象 | 可能原因 |
|---|---|
| `service install` 报找不到 kubeconfig | 节点上没有管理员 kubeconfig（agent 节点），按第 2 步生成只读的 |
| `service install` 或 `check` 报"属主不是 root" | 按提示 `sudo chown root:root <文件>` |
| 服务反复重启，日志里是读取 kubeconfig 失败 | 同上，或 kubeconfig 路径写错了 |
| 一切正常但没有任何心跳 | 节点名和集群里的不一致（`pawpulse check` 会报）；或该服务的后端不在这个节点上 |
| 日志里有 `forbidden` | kubeconfig 的权限不够，核对 `deploy/host/rbac.yaml` 是否已 apply |
| 启动 60 秒后日志报首次同步未完成 | 节点连不上 kubeconfig 里的 apiserver 地址 |
| target 报 Down，原因以 `no readinessProbe configured` 开头 | 后端工作负载没配 readinessProbe |
| 改了 targets 不生效 | 新内容校验失败，旧配置仍在生效。看日志，或运行 `sudo pawpulse check` |
| 心跳发不出去 | 节点出站 443 被拦，或 URL 填错 |
| 启用了 NetworkPolicy 的集群里，原因里的探测总是超时 | 宿主机进程发起的连接来源是节点 IP，目标 namespace 需要放行来自节点的流量。默认模式下探测不参与判定，只影响失败原因的文字 |

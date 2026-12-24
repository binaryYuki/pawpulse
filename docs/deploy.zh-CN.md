# PawPulse 部署教程（DaemonSet）

[English](deploy.en.md) | 简体中文

> 不想维护镜像仓库的话，可以把二进制直接装在节点上由 systemd 管理，见[宿主机部署教程](host.zh-CN.md)。

从零把 PawPulse 以 DaemonSet 部署到一个集群。清单按 kustomize + Flux + SOPS 的 gitops 流程组织；不用 Flux 的话，把"提交并等待同步"换成 `kubectl apply -k` 即可。

> 本教程里的步骤没有在真实集群上完整走过一遍。第 8 步的验证不要跳过。

## 准备

| 需要 | 说明 |
|---|---|
| Kubernetes 集群 | 准入策略（第 9 步，可选）需要 1.30+ |
| `kubectl`、能访问集群的 kubeconfig | `discover` 需要 list/watch Service、Pod、EndpointSlice 的权限 |
| `pawpulse` 二进制 | 在本机跑 `discover`。用[安装脚本](../README.md#安装)，或 Rust 1.94+ 自行构建 |
| 镜像仓库 | 存放 PawPulse 镜像 |
| Better Stack 和/或 Pulsetic 账号 | 用来创建心跳 |
| SOPS + age（使用 gitops 时） | 加密心跳 Secret |

## 1. 构建并选择要监控的 Service

```sh
cargo build --release
./target/release/pawpulse discover --dry-run     # 先看一眼，不写文件
./target/release/pawpulse discover -o targets.yaml
```

交互界面里用空格勾选、回车确认。输出的 `targets.yaml` 是一份完整的 ConfigMap 清单（`pawpulse-targets`）。

- 列表里标着 `✗ 未配 readinessProbe，不能纳管` 的服务选了会报错。先给对应的工作负载补上 readinessProbe，再重新运行。
- 生成的内容可以手工调整（`probe`、`down_after`、`scaled_to_zero`、`sinks`），字段含义见 [README](../README.md#配置)。再次运行 `discover` 时已有条目原样保留。
- 多个集群各跑一次，各生成一份。

## 2. 创建心跳

每个 target、每个平台各建一个心跳，记下 URL。

- **Better Stack**：Uptime → Heartbeats → 新建。建议 period 60 秒、grace 90 秒（PawPulse 每 60 秒上报一次）。
- **Pulsetic**：新建心跳监控，周期同样按 60 秒设置。
- **指标（可选）**：在 Better Stack Telemetry 里创建一个 **Prometheus** 类型的 source，记下 ingesting host 和 source token。

> 多节点集群注意：每个节点上的 agent 都会向同一个心跳 URL 上报。某个节点判 Down 会触发 `/fail`，而其它节点仍在发 Up。如果一个 Service 的后端分布在多个节点上，要想清楚这是不是你要的告警语义。

## 3. 填写心跳 Secret

以 `deploy/base/secret.example.yaml` 为模板，在 gitops 仓库里为每个集群创建一份，把占位符换成第 2 步的真实值：

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: pawpulse-heartbeats
  namespace: pawpulse
type: Opaque
stringData:
  heartbeats.yaml: |
    heartbeats:
      mx-space/mx-server:
        betterstack: https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>
        pulsetic: <PULSETIC_HEARTBEAT_URL>
    metrics:                # 不上报指标就删掉这一段
      betterstack:
        host: <INGESTING_HOST>
        token: <SOURCE_TOKEN>
```

`heartbeats` 下的键必须和 targets 里的 `service` 完全一致。某个 target 在这里找不到对应地址时，agent 会记一条警告日志并跳过上报。心跳 URL 以平台界面上显示的为准，原样复制。

加密后再提交：

```sh
sops --encrypt --in-place heartbeats-<cluster>.secret.yaml
```

**不要提交明文。** 不用 SOPS 的话，直接 `kubectl apply -f` 这个文件，然后删掉本地明文。

## 4. 发布镜像

打 tag 时，`release.yml` 发布二进制，同时构建镜像并推到本仓库的 GitHub Container Registry：`ghcr.io/<owner>/<repo>`（全小写），用工作流自带的 `GITHUB_TOKEN`，不需要配置。包第一次推送后是私有的，要免登录拉取，在包的设置里改成 Public。

要改推别的镜像仓库，在 GitHub 仓库里配置：

| 类型 | 名称 | 示例 |
|---|---|---|
| 变量 | `IMAGE_REPOSITORY` | `registry.example.com/org/pawpulse` |
| 变量 | `REGISTRY_HOST` | `registry.example.com` |
| 密钥 | `REGISTRY_USERNAME`、`REGISTRY_PASSWORD` | |

然后给**已经合并进 `main`** 的提交打 tag（必须与 `Cargo.toml` 的版本号一致）：

```sh
git tag v0.2.0 && git push origin v0.2.0
```

`release.yml` 会依次检查：tag 的提交在 `main` 上、tag 与版本号一致、完整 CI 通过。都过才构建并推送 `linux/arm64` 和 `linux/amd64` 镜像，tag 为版本号（`0.1.0`）和 `sha-<短哈希>`，不推 `latest`。

也可以本地构建：

```sh
docker buildx build --platform linux/arm64,linux/amd64 \
  -t registry.example.com/org/pawpulse:0.1.0 --push .
```

## 5. 准备 overlay

`deploy/overlays/` 下每个集群一个目录，仓库里带了 `cluster1` 和 `lon1` 两个例子。复制一份并修改 `kustomization.yaml`：

```yaml
images:
  - name: pawpulse
    newName: registry.example.com/org/pawpulse   # 换成真实镜像地址
    newTag: 0.1.0                                # 固定版本号，不用 latest
patches:
  - target: { kind: DaemonSet, name: pawpulse }
    patch: |-
      ...
                  - name: CLUSTER
                    value: my-cluster            # 集群名，会成为指标标签
```

本地渲染检查：

```sh
kubectl kustomize deploy/overlays/my-cluster
```

镜像仓库是私有的且节点上没有预置凭据时，还要建一个 `kubernetes.io/dockerconfigjson` 类型的 Secret，并在 overlay 里给 ServiceAccount `pawpulse` 加 `imagePullSecrets`，否则 Pod 会停在 `ImagePullBackOff`。

## 6. NetworkPolicy（集群启用了网络策略时）

PawPulse 探测时直连 Pod IP。如果目标 namespace 有限制入站的 NetworkPolicy 而没放行 `pawpulse`，探测会超时。

按 `deploy/netpol/README.md` 的清单逐项核对：

- `pawpulse-ns.yaml`：把 `REPLACE_ME_NODE_CIDR` 换成节点网段，核对 apiserver 端口、Pod 网段、Service 网段。
- `allow-from-pawpulse.snippet.yaml`：**只并入已经有入站限制的 namespace**。给一个原本没有策略的 namespace 新建入站策略，会切断它其它所有入站流量。

集群没有启用 NetworkPolicy 就跳过这一步。

## 7. 部署

把这些放进 gitops 仓库并提交：

- `deploy/base` 和你的 overlay
- 第 1 步的 `targets.yaml`
- 第 3 步加密后的 Secret
- 第 6 步的 NetworkPolicy（如需要）

等 Flux 同步。不用 gitops 时：

```sh
kubectl apply -k deploy/overlays/my-cluster    # 会创建 namespace
kubectl apply -f heartbeats-my-cluster.secret.yaml
kubectl apply -f targets.yaml
```

**顺序**：DaemonSet 依赖 Secret `pawpulse-heartbeats`。Secret 不存在时 Pod 会一直停在 `ContainerCreating`，Secret 创建后自动恢复。

## 8. 验证

```sh
# 每个节点一个 Pod，全部 Running
kubectl -n pawpulse get ds,pod -o wide

# 日志里没有 forbidden，没有"心跳文件中没有该 service 的 URL"
kubectl -n pawpulse logs ds/pawpulse | head -50

# 内存低于 64Mi 的 limit
kubectl -n pawpulse top pod

# 权限检查：不应该能读 Secret
kubectl auth can-i --as=system:serviceaccount:pawpulse:pawpulse get secrets -A   # 应输出 no
```

然后确认：

1. Better Stack / Pulsetic 上的心跳在一两分钟内从 Pending 变成 Up。
2. **做一次故障演练**：挑一个不重要的 target，让它的 readinessProbe 失败（例如停掉它依赖的服务），约 90 秒后应该收到告警，原因里带 `ready 0/N`。恢复后心跳应回到 Up。手动把副本数缩到 0 同样会告警，原因是 `no backend pods: ...`；只有被 KEDA 空闲缩到 0 的服务默认算正常（见 [README](../README.md#keda-缩到-0)）。
3. 配了指标的话，在 Better Stack 里能查到 `pawpulse_target_health`。

## 9. 强制 readinessProbe（可选）

PawPulse 运行时已经会把没配 readinessProbe 的 target 报 Down。想更早拦住，还有两层：

- **CI 检查**：定期或在改 targets 时运行

  ```sh
  pawpulse discover --check --existing targets.yaml
  ```

- **集群准入策略**：`deploy/policy/require-readiness-probe.yaml`。默认只警告不拦截；清完存量、核对好豁免的 namespace 后再改成 `Deny`。步骤见 `deploy/policy/README.md`。

## 日常操作

| 要做的事 | 怎么做 |
|---|---|
| 增删 target | 重新运行 `pawpulse discover -o targets.yaml`（已有条目会预选），为新 target 建心跳并更新 Secret，提交。agent 自动加载，不用重启 |
| 改探测或容忍时间 | 直接编辑 `targets.yaml` 并提交 |
| 换心跳地址 | 更新 Secret。agent 最多 60 秒后生效（另加 kubelet 同步卷的延迟） |
| 升级 | 打新 tag，改 overlay 的 `newTag`，提交。滚动更新期间不会误报 Down |
| 卸载 | `kubectl delete -k deploy/overlays/my-cluster`。记得在 Better Stack / Pulsetic 上暂停或删除心跳，否则会因收不到心跳而告警 |

## 排错

| 现象 | 可能原因 |
|---|---|
| Pod 停在 `ContainerCreating` | Secret `pawpulse-heartbeats` 不存在 |
| Pod 停在 `ImagePullBackOff` | 镜像地址或 tag 不对，或私有仓库没配拉取凭据 |
| 日志里有 `forbidden` | ClusterRole / Role 没同步，或 ConfigMap 名字不是 `pawpulse-targets` |
| 心跳一直 Pending，日志无报错 | 该 target 的后端 Pod 不在任何有 agent 的节点上；或 Secret 里的键和 `service` 不一致 |
| 启动 60 秒后日志报首次同步未完成 | 连不上 apiserver，通常是 NetworkPolicy 没放行 |
| target 报 Down，原因以 `no readinessProbe configured` 开头 | 后端工作负载没配 readinessProbe，补上即可恢复 |
| target 报 Down，原因里探测超时但业务正常 | 目标 namespace 的 NetworkPolicy 没放行 `pawpulse`。注意默认模式下探测不参与判定，Down 的真正原因是就绪数为零 |
| 改了 ConfigMap 不生效 | 新内容校验失败，旧配置仍在生效。看日志里的错误信息 |
| 心跳发不出去 | 出站 443 被拦，或心跳 URL 填错 |

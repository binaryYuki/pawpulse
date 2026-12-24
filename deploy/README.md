# pawpulse 部署清单

本目录是"待人工拷进 gitops 仓库的清单"，本仓库不 apply、不向 gitops 仓库推送。

```
deploy/
  base/                   kustomize base：namespace、SA、ClusterRole、Role、DaemonSet
                          另含 targets.example.yaml、secret.example.yaml（示例，不在 resources 里）
  overlays/cluster1/      只 patch CLUSTER 和镜像 tag
  overlays/lon1/
  netpol/                 NetworkPolicy 片段，需人工并入现有策略（见 netpol/README.md）
  policy/                 准入策略：强制工作负载配置 readinessProbe（可选，见 policy/README.md）
  host/                   宿主机部署（二进制 + systemd）用的只读 ServiceAccount，配合
                          scripts/host-kubeconfig.sh 生成 kubeconfig（见 docs/host.zh-CN.md）
```

## 本地渲染与校验

```sh
kubectl kustomize deploy/overlays/cluster1
kubectl kustomize deploy/overlays/lon1 | grep 'value: lon1'
# 客户端 dry-run 仍需要能连上一个 apiserver 做 API 发现；kubeconfig 不可达时会超时
kubectl kustomize deploy/overlays/cluster1 | kubectl apply --dry-run=client -f -
```

## 从零上线

以下步骤由人执行。

1. **建心跳**（每个 target、每个平台各一个）
   - Better Stack：Uptime -> Heartbeats，period 60s、grace 90s（见 decisions Q5，以 API 校验为准）。
   - Pulsetic：手动创建心跳，记下 URL。
   - Better Stack 指标（T10 起）：创建 `platform: prometheus` 的 source，记下接入域名和 token。
2. **填 Secret**
   - 以 `base/secret.example.yaml` 为模板，在 gitops 仓库中为每个集群创建一份
     `heartbeats-<cluster>.secret.yaml`，把占位符换成真实值。key 是 `ns/service`，
     必须与 targets 里的 `service` 一致。
3. **SOPS 加密**
   - `sops --encrypt --in-place heartbeats-<cluster>.secret.yaml`，详见模板文件头部注释。
   - 删除明文，只提交加密后的文件。
4. **生成 targets ConfigMap**
   - 在能访问集群的机器上运行 `pawpulse discover`，把输出做成 ConfigMap `pawpulse-targets`
     （key `targets.yaml`，格式见 `base/targets.example.yaml`）。
   - 后端 Pod 没配 readinessProbe 的 Service 会被拒绝；先给业务补上探针。运行时遇到这种 target
     会报 Down。`pawpulse discover --check --existing <文件>` 可放进 CI 定期检查。
5. **推送镜像**（人工闸门）
   - 配置仓库变量 `IMAGE_REPOSITORY`、`REGISTRY_HOST` 和密钥后，打 tag `vX.Y.Z` 触发 `release.yml`。
   - 在两个 overlay 的 `kustomization.yaml` 里把 `newName` 换成真实镜像地址，`newTag` 设为该版本号。
6. **拷清单**
   - 把 `deploy/` 拷到 gitops 仓库的 `apps/shared`，加上第 2、4 步的 Secret 和 ConfigMap。
   - 按 `netpol/README.md` 并入 NetworkPolicy：先核对 CIDR，再给 `cap`、`safeline` 放行入站。
7. **Flux 同步**
   - 提交并等待 Flux reconcile。
8. **验证**

   ```sh
   kubectl -n pawpulse get ds,pod
   kubectl -n pawpulse logs ds/pawpulse | head -50      # 每个 target 有探测结果，无 RBAC forbidden
   kubectl -n pawpulse top pod                          # 内存约 20-30Mi，低于 64Mi limit
   kubectl auth can-i --as=system:serviceaccount:pawpulse:pawpulse get secrets -A   # no
   ```

   Better Stack / Pulsetic 上心跳应从 Pending 变为 Up。

## 镜像仓库是私有的时候

清单里没有配置拉取凭据。仓库私有而节点上又没有预置凭据时，Pod 会停在 `ImagePullBackOff`。二选一：

- 把镜像仓库设为公开；
- 建一个 `kubernetes.io/dockerconfigjson` 类型的 Secret（SOPS 加密后进 gitops 仓库），并在 overlay 里给 ServiceAccount `pawpulse` 加 `imagePullSecrets`。

## 资源创建顺序

DaemonSet 依赖 Secret `pawpulse-heartbeats`；Secret 不存在时 Pod 会一直停在 `ContainerCreating`。让 Flux 先同步 Secret，或把两者放在同一个 Kustomization 里。

## 设计要点

- RBAC 最小权限：ClusterRole 只有 `services`、`pods`、`endpointslices` 的 list/watch
  （`nodes/stats` get 等 kubelet 采集落地时再加）；Role 只能读 `pawpulse-targets` 这一个 ConfigMap，以及本命名空间的 DaemonSet 和 Pod 日志（给首页的 `s` / `l` 用）。没有 `*`、`secrets`、`nodes/proxy`。
- DaemonSet 无 `ports`、无 `hostNetwork`、无 `privileged`；根文件系统只读，丢弃全部 capabilities，
  UID 65532。
- 不挂载 `/proc`：容器内的 `/proc/loadavg`、`/proc/pressure`、`/proc/meminfo` 反映宿主机值，
  T10 实测不成立再改。
- 镜像 tag 固定，不使用 `latest`。overlay 里的镜像地址是占位，上线前替换。
- `base` 的 `CLUSTER` 默认值为 `REPLACE_ME`，每个 overlay 必须覆盖它。

# 准入策略：强制要求 readinessProbe

`require-readiness-probe.yaml` 让 apiserver 检查 Deployment、StatefulSet、DaemonSet：Pod 模板里
没有任何容器配 readinessProbe 的，创建和更新时会被标记。需要 Kubernetes 1.30+。

本目录不在任何 kustomization 里，是否启用、何时启用由人决定。

## 启用步骤

1. **核对豁免的 namespace**。清单里默认豁免 `kube-system`、`kube-public`、`kube-node-lease`、
   `pawpulse`（PawPulse 自己不监听端口，没有 readinessProbe）。Flux、CNI 等基础组件所在的
   namespace 按实际情况加进去。
2. **先用警告模式上线**（清单的默认值 `validationActions: [Warn, Audit]`）。此时不拦截任何
   发布，`kubectl apply` 会打印警告，审计日志里有记录。
3. **清存量**。找出不合规的工作负载并补上探针：

   ```sh
   kubectl get deploy,sts,ds -A -o json | jq -r '
     .items[]
     | select([.spec.template.spec.containers[] | has("readinessProbe")] | any | not)
     | "\(.kind) \(.metadata.namespace)/\(.metadata.name)"'
   ```

4. **改成拦截**：把 `validationActions` 改为 `[Deny]`。之后不合规的发布会被 apiserver 拒绝。

## 需要知道的

- 策略只看工作负载，不知道它是否在 Service 后面。纯后台任务（不接流量的 worker）也会被要求配
  探针；不想约束它们就把所在 namespace 加进豁免列表。
- 策略只在创建和更新时生效，不会动已经在跑的工作负载。存量由第 3 步和 PawPulse 运行时
  （没配探针的 target 报 Down）兜住。
- 直接创建的裸 Pod、Job、CronJob 不在范围内。
- `Deny` 模式下，Helm chart 或 operator 生成的不合规工作负载也会被拒绝，上线前先过一遍第 3 步。

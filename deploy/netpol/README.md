# NetworkPolicy 片段

这些文件**不会**被 `deploy/base` 或 overlay 引用，需要人工并入 gitops 仓库现有策略。

| 文件 | 用途 | 怎么用 |
|---|---|---|
| `pawpulse-ns.yaml` | agent 自己 namespace：拒绝全部入站，出站放行 DNS、apiserver、集群内网段、443 | 拷进 gitops 仓库，和 `deploy/base` 一起同步。**先核对其中的 CIDR 和 apiserver 端口** |
| `allow-from-pawpulse.snippet.yaml` | 目标 namespace（`cap`、`safeline`）放行来自 `pawpulse` namespace 的入站 | 把规则并入这些 namespace 现有的 NetworkPolicy，或新建一条 |

## 上线前必须核对

`pawpulse-ns.yaml`：

- [ ] `REPLACE_ME_NODE_CIDR` 换成节点 IP 段（`kubectl get nodes -o wide` 的 INTERNAL-IP）。
- [ ] apiserver 端口（k3s 为 6443）。
- [ ] Pod 网段和 Service 网段（k3s 默认 `10.42.0.0/16`、`10.43.0.0/16`）。
- [ ] 如果某个 target 的后端是 hostNetwork Pod 或集群外地址，它的地址不在 Pod 网段里，需要额外放行，否则探测超时并误报 Down。

`allow-from-pawpulse.snippet.yaml`：

- [ ] 先看目标 namespace 现有的策略：`kubectl get netpol -n <ns>`。
- [ ] **只有该 namespace 已经有限制入站的策略时才需要加放行规则。** 对一个原本没有任何入站策略的 namespace 新建 `podSelector: {}` 的 Ingress 策略，会把它从"全部放行"变成"只放行 pawpulse"，切断 ingress controller 和其它服务的入站。

## 为什么需要

agent 以 Pod IP 直连目标 Service 背后的 Pod。如果目标 namespace 有限制入站的 NetworkPolicy
而没放行 `pawpulse`，该 namespace 内所有 target 的探测都会超时，进而误报 Down。

## 验证

策略生效后看 agent 日志：`cap`、`safeline` 里的 target 都有探测结果且不超时。

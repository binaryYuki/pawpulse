# R1 评审：部署、镜像与安全（范围：T08 及清单与程序一致性）

评审方式：只读。读了 Dockerfile、.dockerignore、.github/workflows/*、deploy/ 全部文件，以及 src/runtime.rs（RunArgs、run、spawn_heartbeats_reload）、src/discovery/mod.rs、src/config.rs（spawn_config_watch）、src/collect/node.rs。没有采信 T08 自述。除 `kubectl kustomize`、grep 和 `docker image inspect/history` 外没有运行其他命令。未重建镜像，未访问集群。

## 验收复验

| 任务 | 命令 | 结果 |
|---|---|---|
| T08 | `kubectl kustomize deploy/overlays/cluster1`、`lon1` | 两个都渲染成功；lon1 有 `value: lon1`；env 按 name 合并，CLUSTER 只出现一次 |
| T08 | `grep -rn ':latest' deploy/ Dockerfile .github/` | 无 `:latest`。只有注释和 CI 检查脚本里提到 latest 这个词 |
| T08 | `grep -rniE 'heartbeat/[A-Za-z0-9]{8,}' deploy/` | 无输出，无明文 token |
| T08 | ClusterRole/DaemonSet 静态项 | 无 `*`、`secrets`、`nodes/proxy`；DaemonSet 无 `ports`、`hostNetwork`、`privileged` |
| T08 | `docker image inspect pawpulse:dev` | arm64、`USER 65532:65532`、ENTRYPOINT `/pawpulse`、CMD `run`、3 层、含 CA 证书。本地只有 arm64 这一份，**amd64 构建我没有复验** |
| T08 | `kubectl apply --dry-run=client` | 未运行（会访问集群，禁止） |

## 问题（按严重程度）

### [阻塞] 心跳 Secret 以 0440 且无 fsGroup 挂载，非 root 进程读不了
位置：deploy/base/daemonset.yaml:84（`defaultMode: 0440`），:25-30（pod securityContext 没有 `fsGroup`）　归属：platform

触发条件：按清单原样部署（Pod 以 uid/gid 65532 运行）。Secret 卷文件默认属主是 root:root；没设 `fsGroup` 时 group 不会改成 65532。0440 的 other 位为 0，uid 65532 既不是 owner 也不在 group，`open()` 返回 EACCES。渲染结果里 `defaultMode: 288`（即 0440），与此一致。

后果：`load_heartbeats` 失败。src/runtime.rs:511-514 只记 warn「心跳文件不可用，暂不上报心跳」，agent 继续运行、Pod 状态正常。Better Stack 的心跳一直收不到，几分钟后所有 target 报 Down，但 Pod 看起来健康，排查很困难。`stat` 不受 0440 影响，所以 mtime 重载不会触发修复。

确定程度：确定（Kubernetes 卷属主语义）。

建议改法：pod securityContext 加 `fsGroup: 65532`，保留 0440；或直接用默认 0644 / 0444。清单里加一句注释说明原因。

### [应修] ClusterRole 带了程序目前不用的 `nodes/stats get`
位置：deploy/base/clusterrole.yaml:16-19　归属：platform

触发条件：现在就部署。src/collect/kubelet.rs 只有一行占位（"T11 实现"），src 里没有任何地方调用 nodes 或 stats/summary；T11 还卡在 decisions Q3 的决策闸门，可能被取消。

后果：SA 凭据一旦泄露，可读取全集群所有节点 kubelet 的 stats，而 agent 并不使用这项权限。这违反"RBAC 恰好够用"。

确定程度：确定。

建议改法：T11 真正落地时再加这条规则。如果想提前备好，放进单独的 `clusterrole-kubelet.yaml`，不要放进 base。

### [应修] 私有仓库场景下没有 imagePullSecrets
位置：deploy/base/daemonset.yaml:40-42，deploy/base/serviceaccount.yaml　归属：platform

触发条件：release.yml:24-28 用 `REGISTRY_USERNAME/PASSWORD` 登录，说明目标仓库是带认证的；DaemonSet 和 SA 都没有 `imagePullSecrets`。

后果：节点没有预置凭据时，Pod 会 ImagePullBackOff，agent 起不来。`deploy/README.md` 的上线步骤里没有提到拉取凭据。

确定程度：取决于仓库是否公开。仓库是私有的话必现。

建议改法：在 SA 上加 `imagePullSecrets`，对应 Secret 也走 SOPS，并在 README 补一步；或者在 README 明确写"仓库须公开"。

### [应修] 目标 namespace 放行片段 B 在"没有任何入站策略"的 ns 里会造成全面断网
位置：deploy/netpol/allow-from-pawpulse.snippet.yaml:13-25；deploy/netpol/README.md:8　归属：platform

触发条件：把方式 B（独立 NetworkPolicy，`podSelector: {}`、`policyTypes: [Ingress]`）apply 进一个原本没有任何入站策略的 namespace，比如 cap 或 safeline 里某个其实没做限制的 ns。

后果：选中该 ns 全部 Pod 的 Ingress 策略一创建，这些 Pod 就从"全放行"变成"只放行 pawpulse"，ingress controller 和其他服务的入站都被切断。片段文件头部有"没有限制则无需处理"的提醒，但 netpol/README.md:8 写的是"或新建一条"，没有这个前提。

确定程度：确定（NetworkPolicy 语义）。

建议改法：README 明确写"仅当该 ns 已有选中这些 Pod 的 Ingress 策略时才用 B"，并要求先 `kubectl get netpol -n <ns>` 确认现状。

### [应修] agent 自己 ns 的出站策略：apiserver 规则的占位 CIDR 可能挡住 apiserver
位置：deploy/netpol/pawpulse-ns.yaml:22-29（10.0.0.0/8），:38-40　归属：platform

触发条件：节点 IP 不在 10.0.0.0/8（单节点 k3s 在 VPS 上，节点 IP 常是公网地址或 192.168/172.16 段）。k3s apiserver 监听节点 IP:6443，Pod 访问 `kubernetes` ClusterIP（10.43.0.1:443）后被 DNAT 到节点 IP:6443。多数 CNI（含 kube-router）对出站策略按 DNAT 后的目的地址匹配：10.43.0.0/16 规则只匹配 ClusterIP，节点 IP:6443 既不在 10/8，6443 端口也不被"任意地址 443"规则放行。

后果：策略生效后 agent 拿不到 apiserver，discovery 和 ConfigMap watch 永远不就绪，无探测、无心跳。

确定程度：需在集群验证（取决于 CNI 对 DNAT 后地址的处理，以及节点 IP 段）。

另外一处同类缺口：`10.42.0.0/16` 只放行 Pod 网段。如果有 target 的 EndpointSlice 地址是节点 IP（hostNetwork 的 Pod，如部署成 hostNetwork 的数据库）或集群外地址，探测会被出站策略挡住，表现为超时、误报 Down。

建议改法：
1. 占位 CIDR 改成显式的 `REPLACE_ME_NODE_CIDR/32` 之类，并在文件头部"先核对"清单里列出：节点 IP、apiserver 端口、Pod 网段、Service 网段。
2. README 说明 hostNetwork target 需要额外放行节点 IP。
3. 上线前在目标集群用 `kubectl logs` 确认无 apiserver 超时。

DNS 规则（kube-system 的 53/udp+tcp）本身没问题；Service 网段全端口放行覆盖 ClusterIP 探测；外部 443 规则（无 `to`）也覆盖 Better Stack / Pulsetic，同时放行了所有目的地的 443，范围偏宽但可接受。

### [应修] release 工作流没有门禁，所用 action 都是可变 tag
位置：.github/workflows/release.yml:9-12（触发）、:20、:22、:24、:31、:42；.github/workflows/ci.yml:25（`dtolnay/rust-toolchain@master`）、:30　归属：platform

触发条件与后果：
1. 任何人推 `v*` tag 即构建并推送镜像到注册表，不要求 CI 通过，也不要求 tag 指向 main 上的提交。带未测试代码的镜像会被发布。
2. 第三方 action 用 `@v3/@v5/@v6` 这类可变引用，ci.yml 的 `dtolnay/rust-toolchain@master` 更是指向分支。release 工作流持有 `REGISTRY_PASSWORD`，上游 action 被劫持就能拿到注册表凭据并向其推送镜像。
3. tag 与 Cargo.toml 版本不校验：推 `v0.2.0` 但 Cargo.toml 仍是 0.1.0，二进制日志里报 0.1.0（src/runtime.rs:410-413）。

确定程度：确定（以上都是工作流文件里能读到的事实）。

建议改法：release 增加"tag 提交必须在 main 上且 CI 通过"的检查步骤；至少给持有凭据的 release 工作流里的 action 固定 commit SHA（注释保留版本号）；加一步比对 tag 与 Cargo.toml 版本。

已核对为没有问题：`permissions: contents: read` 在两个工作流中都最小化；没有在 `run:` 里插值 github 上下文，没有脚本注入面（ci.yml:44 的 `$c` 是 shell 循环变量）；`flavor: latest=false` 且 tags 只有 semver 和 sha，不会推 latest。

### [建议] 工作流细节
- .github/workflows/release.yml:20、ci.yml:23/39：`actions/checkout` 默认保留 token，加 `persist-credentials: false`。
- CI 没有构建 Dockerfile，Dockerfile 回归要到 release 才暴露；可加一个只 build、不 push 的 job（至少 arm64）。
- 没有依赖漏洞扫描（cargo-audit / cargo-deny）、镜像扫描或 SBOM。
- build-push-action v6 默认会附带 provenance 证明，index 里会出现 `unknown/unknown` 平台条目；个别仓库或镜像扫描工具会不兼容，需要在目标仓库验证。

### [建议] Dockerfile 的供应链固定程度
位置：Dockerfile:15、:23、:26　归属：platform

`rust:1.94.1-bookworm` 只固定到 tag 没有固定 digest；`cmake`、`python3-pip` 来自 apt 未固定版本；pip 安装的 ziglang 和 cargo-zigbuild 固定了版本号但没有 hash。构建可复现性取决于上游不被改写。已核对没问题的部分：版本号显式固定、`--locked`、`ARG TARGETARCH` 声明在 stage 内、架构到 target 的映射对未知架构直接失败、最终层 scratch 加 CA 证书加 `USER 65532:65532`（数字 UID，scratch 无 passwd 也可用）、构建阶段用 `$BUILDPLATFORM` 不依赖 QEMU。aws-lc-sys 用 zig 交叉到 x86_64-musl 我没有复验，需 CI 或人工在 amd64 上构建一次确认。

### [建议] .dockerignore 的覆盖面
位置：.dockerignore:1-13　归属：platform

`.git/`、`.agents/`、`deploy/`、`target/` 都已排除。Dockerfile 只 COPY Cargo.toml、Cargo.lock、src，所以最终镜像里不会出现密钥或 .agents，这一点我确认过。但构建上下文会整体发给 builder（包括远程 builder 和缓存），以下不在忽略列表里：`.env*`、`*.pem`、`*.key`、kubeconfig、`.claude/`。另外 `*.secret.yaml`、`/targets.yaml`、`/heartbeats.yaml` 只匹配上下文根目录。`.gitignore` 里已有 `*.secret.yaml`（secret.example.yaml 注释属实），但同样缺 `.env*`、`*.pem`。建议补全，或改成白名单式 .dockerignore（`*` 然后 `!Cargo.toml`、`!Cargo.lock`、`!src`）。

### [建议] DaemonSet 与运行行为的几处小项
位置：deploy/base/daemonset.yaml　归属：platform

1. :81-84 Secret 卷不是 `optional`。Secret 不存在时 Pod 一直 ContainerCreating（事件里有明确的 secret not found）。程序本身能容忍文件缺失（src/runtime.rs:511-514 只 warn 并在文件出现后靠 mtime 重载），所以清单比程序更严格。这是可接受的取舍（缺 Secret 时更容易被发现），但最好在 README 里写明"必须先于 DaemonSet 同步 Secret"，Flux 里设依赖顺序。
2. :57-59 base 的 `CLUSTER=REPLACE_ME`：如果有人直接部署 base 而不是 overlay，指标 tag 会带上 `REPLACE_ME`，且 image 也是占位名而起不来。overlay 已覆盖，风险较低；可把 base 的 image 默认写成不可拉取的明确占位。
3. :64-69 requests 内存 16Mi 低于 README 预估的 20-30Mi 实际用量，Burstable 且驱逐优先级较低。监控 agent 在节点内存紧张时最先被驱逐，正好在最需要它的时候消失。可考虑 request 提到 32Mi，并设 `priorityClassName`（如 system-node-critical，需确认该集群的 ResourceQuota 允许）。
4. :32-38 tolerations 只覆盖 control-plane/master 的 NoSchedule。节点上如果有别的自定义污点，agent 在那些节点上不会运行。是否要 `operator: Exists` 全容忍，请按两个集群的实际污点决定。`node.kubernetes.io/not-ready`、`unreachable` 由 DaemonSet 控制器自动加，无需处理。
5. 没有探针：程序不监听端口，没有 liveness 可用；scratch 镜像也没有 shell，不能用 exec 探针。程序卡死的可观测性依赖外部心跳超时，这是设计上的选择，不算缺陷。
6. :12-15 更新策略 RollingUpdate maxUnavailable 1 没问题；单节点时旧 Pod 先终止再起新 Pod，空档秒级，小于心跳 grace 90s。

### [建议] discovery 订阅全集群所有 Pod，64Mi limit 可能不够
位置：src/discovery/mod.rs:55（`Api::<Pod>::all`）、:81（`watcher::Config::default()`）；deploy/base/daemonset.yaml:68-69　归属：platform（清单）/ 另一位评审（代码）

触发条件：集群 Pod 数量远多于设计时的 38 个 Service 规模，每个节点上的 agent 都缓存全部 Pod（虽然有 prune）。64Mi 被内存限制杀掉后会 OOMKilled 重启，期间无探测、无心跳。后续如果改为只 watch 本节点 Pod（`fields("spec.nodeName=...")`，现有 ClusterRole 的 list/watch pods 已够用），内存和 apiserver 压力都会下降。我没有拿到触发实例，所以只列为建议，请代码评审方判断。

## 清单与程序一致性核对（结论：通过，除上述问题外）

- **环境变量**：RunArgs 里的 `NODE_NAME`、`NODE_IP`、`POD_NAMESPACE`、`CLUSTER`、`HEARTBEATS_FILE`、`LOG_FORMAT` 与 DaemonSet 的 env 一一对应；`TARGETS_CONFIGMAP` 清单里没写，默认值 `pawpulse-targets` 与 ConfigMap 名一致；`POD_NAMESPACE` 默认 `pawpulse`。`NODE_IP` 用 `status.hostIP` 可解析为 `IpAddr`。
- **Secret**：名称 `pawpulse-heartbeats`、key `heartbeats.yaml`、目录挂载到 `/etc/pawpulse/secret`，与 contracts §4 和程序默认路径一致。是**目录挂载，没有 subPath**，所以 Secret 更新能传播到文件。程序用 `std::fs::metadata`（跟随符号链接）比较 mtime，kubelet 更新 Secret 会切换 `..data` 并生成新文件，mtime 会变，重载逻辑可工作。传播延迟约为 kubelet 同步周期加 60s 轮询，最多两三分钟。
- **ConfigMap**：targets ConfigMap 刻意不在 base 里（单独提供），文件缺失时 watcher 得到空列表，程序不会崩。
- **PodSecurity**：namespace 的 `enforce: restricted` 与 Pod 设置一致：非 root、`allowPrivilegeEscalation: false`、drop ALL、seccomp RuntimeDefault。我没发现会被 restricted 拒绝的字段；`readOnlyRootFilesystem` 与程序行为不冲突（程序只读 /proc、挂载的 Secret 和 SA token，不写盘）。
- **/proc**：node.rs 读 `/proc/loadavg`、`/proc/pressure/{cpu,memory,io}`、`/proc/meminfo`，清单没有挂 /proc，读取的是容器看到的内核值（loadavg、pressure 是主机级的；meminfo 在没有 lxcfs 时是宿主值）。文件缺失时程序只跳过对应指标，不会报错。
- **镜像**：无 `:latest`，无明文密钥，overlay 的镜像地址是 `registry.example.invalid` 占位且 tag 为 `0.1.0`。

## RBAC 逐请求核对

| 程序请求 | 位置 | 规则 | 结果 |
|---|---|---|---|
| list/watch services（全集群） | discovery/mod.rs:43 | ClusterRole `services` list,watch | 允许 |
| list/watch pods（全集群） | discovery/mod.rs:55 | ClusterRole `pods` list,watch | 允许 |
| list/watch endpointslices（全集群） | discovery/mod.rs:49 | ClusterRole `discovery.k8s.io/endpointslices` list,watch | 允许 |
| list/watch configmaps，带 `fieldSelector=metadata.name=pawpulse-targets`，范围为 pawpulse ns | config.rs:310-311 | Role `configmaps` `resourceNames: [pawpulse-targets]`，get,list,watch | 允许（见下） |

**关于 resourceNames 与 list/watch（逐条回答任务提的核心问题）**：Kubernetes apiserver 在解析请求时，如果 list/watch 请求的 `fieldSelector` 恰好是单个 `metadata.name=<值>` 的精确匹配，会把该名字填进授权属性的 name。因此 RBAC 的 `resourceNames` 能匹配这类请求，kube-rs 的 `.fields("metadata.name=pawpulse-targets")` 正好满足；没有带 fieldSelector 的 list/watch（例如 `kubectl get cm -n pawpulse`）才会被拒绝，这是预期行为。结论：现有 Role **够用，agent 能拿到配置**。确定程度：确定（apiserver 的请求解析行为，Kubernetes 1.x 长期存在）；但该规则对 selector 写法敏感（必须是 `metadata.name=` 且只有这一项），建议在集群里补一条正向验证。role.yaml:2-3 的注释措辞（"resourceNames 不能限制 list 的范围"）不准确：实际是限制了，selector 缺失时请求会被拒绝。

**多余权限**：
- `nodes/stats get`：见上，当前未使用，应删。
- Role 里的 `get`：程序只用 list+watch，没有 get 请求；影响极小，可删。
- 无 `secrets`、`*`、`nodes/proxy`；`nodes/stats` 本身也不会授予 nodes/proxy。
- 顺带的信息暴露：cluster-wide list pods 会把所有 Pod 的 spec 发给 agent，包括明文写在 env 里的值。这是设计固有的，只能靠只缓存需要的字段（已有 prune）和凭据保护来缓解，不属于清单缺陷。

建议在 README 验证步骤里补正向检查，例如 `kubectl -n pawpulse auth can-i list configmaps/pawpulse-targets --as=system:serviceaccount:pawpulse:pawpulse`，以及 `kubectl logs` 里确认首次同步后没有 forbidden。当前 README 验证只有 `get secrets -A` 为 no 这一条负向检查。

## 结论

**不通过**：必须先修阻塞项，即心跳 Secret 文件权限（加 `fsGroup: 65532` 或放宽 defaultMode）。该问题在标准集群上必现，且失败是静默的（Pod 健康、心跳全丢）。

修掉阻塞项后可转为**有条件通过**，必须同时处理以下几项再上线：
1. 去掉或延后 `nodes/stats` 权限（T11 实现时再加）。
2. 补 `imagePullSecrets` 或确认仓库公开。
3. 修正 netpol README：片段 B 的使用前提；pawpulse-ns.yaml 里的 apiserver CIDR 改成必须填的占位并列出需核对的项，上线前在集群验证 apiserver 与 hostNetwork target 的连通性。
4. release 工作流加门禁并固定持有凭据的 action 的 SHA。

其余"建议"项不阻塞。amd64 镜像构建、`kubectl apply --dry-run`、Secret 实际可读性、NetworkPolicy 对 apiserver 的效果都需要在 CI 或集群里人工验证，本次评审未覆盖。

# 决策、已核实事实、待确认问题

## 已核实（2026-12-03，来源：Better Stack 官方文档）

### F1. Better Stack 指标推送接口 —— 设计稿"待确认"第 1 条，已解决

文档：<https://betterstack.com/docs/logs/ingesting-data/http/metrics/>

- `POST https://$INGESTING_HOST/metrics`，`Authorization: Bearer $SOURCE_TOKEN`。
- `Content-Type` 三选一：`application/json`（单个对象或数组）、`application/x-ndjson`、`application/msgpack`。
- 成功返回 `202`；`403` = token 无效或该 source 不接收指标；`406` = body 解析失败；`413` = 超过 10 MiB。
- source 必须是 **Prometheus 平台**（创建 source 时 `platform: prometheus`），`$INGESTING_HOST` 是每个 source 自己的接入域名。
- 单条格式：

  ```json
  {"name":"pawpulse_probe_up","gauge":{"value":1},"tags":{"cluster":"cluster1","service":"mx-server"},"dt":1796300000}
  ```

  类型字段为 `gauge` / `counter` / `histogram` / `summary` 之一。`dt` 可省略（默认用接收时间），可用 Unix 秒/毫秒/纳秒或 RFC 3339 字符串。
- 计费按序列数算，tag 不能放高基数值（Pod IP、Pod 名都不要）。

结论：不需要 OTLP，也不需要暴露 `/metrics` 给外部抓取。T10 直接按这个格式实现。

### F2. Better Stack 心跳端点

文档：<https://betterstack.com/docs/uptime/cron-and-heartbeat-monitor/>

- 成功：请求 `https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>`。
- 失败：URL 后加 `/fail`。
- 带原因：文档给出的写法是 `curl -d "$output" .../heartbeat/<TOKEN>/<退出码>`，即 POST body + 退出码路径。
- 心跳在收到第一次请求前是 Pending，之后才开始计时。

`/fail` 带 body 的组合文档没有直接示例，见下面 Q4。

## 对设计稿的偏离

### D1. 心跳 Secret 不能用 `ns/service` 做 key

Kubernetes Secret 的 data key 只允许字母数字、`-`、`_`、`.`，不能有 `/`。改为 Secret 里只放一个 key `heartbeats.yaml`，内容是以 `ns/service` 为键的映射，以文件形式挂载。格式见 `contracts.md` §4。SOPS 加密整个文件值即可。

### D2. Sink trait 拆成两个方法并返回 Result

设计稿的 `report(target, state, samples)` 无法表达不属于任何 target 的节点级样本（load、PSI），也没有错误返回，重试逻辑无从写起。改为 `report_state` + `push_samples`，都返回 `Result`。见 `contracts.md` §3。

### D3. 需要一个额外的命名空间级 Role

设计稿的 ClusterRole 没有覆盖"watch 自己的 ConfigMap"。补一个 agent 所在 ns 的 Role：`configmaps` 的 get/list/watch，限定 `resourceNames: [pawpulse-targets]`。

### D4. 工作负载类型不查 ReplicaSet

Pod 的 ownerRef 是 ReplicaSet 时，直接按 Deployment 报告（名字去掉 pod-template-hash 后缀），不为此增加 `replicasets` 的 RBAC。`discover` 在本机跑、只用于展示，这个近似够用。

### D5. HTTP 探测不用 reqwest

reqwest 不暴露分阶段耗时。探测用 `tokio::net::TcpStream` 自己连（量连接耗时），再用 `hyper` 的低层 `client::conn::http1` 发请求（量 TTFB 和总耗时）。reqwest 只用于 sink 的出站 HTTPS。直连 IP 没有 DNS 阶段，`dns` 耗时字段为可选。

### D6. 产品名 PawPulse（2026-12-03，用户指定）

设计稿里的 `monitor-agent` 一律改为 PawPulse：crate 和二进制名 `pawpulse`，子命令 `pawpulse discover` / `pawpulse run`，Kubernetes 资源前缀与 namespace `pawpulse`，指标前缀 `pawpulse_`，配置目录 `/etc/pawpulse`。`design.md` 保留原文不改。本地仓库目录名仍是 `monitor-agent`。

### D7. R1 评审后的行为修正（2026-12-03）

- **健康只由 Ready 的 Pod 决定。** 本节点有 Ready 的 Pod 时只探测它们；未 Ready 的新 Pod、正在终止的旧 Pod 不参与判定，避免滚动更新误报 Down。一个 Ready 的 Pod 都没有时探测全部 Pod，该轮因 `ready == 0` 必然记为失败。（取代 T07 步骤 3 的"不论是否 ready 各探一次"。）
- **HTTP 探测以响应头为准。** timeout 内收到 200–399 的响应头即成功；body 最多再读 1s / 64KiB，读不完不算失败。
- **端口映射。** `ServiceView.ports` 改为 `Vec<ServicePort { port, target_port }>`；target 里写的是 Pod 端口，ClusterIP 探测用映射回的 Service 端口，找不到映射就跳过。`discover` 的 tcp 建议用 targetPort。
- **readinessProbe 的 scheme 会带进探测建议**（`SuggestedHttp { port, path, scheme }`）。
- 心跳 URL、metrics 的 host/token 解析时去掉首尾空白。
- 启动 60s 后发现层仍未完成首次同步时记一条 error。

### D8. 健康判定改为复用 kubelet 的 readiness 结果（2026-12-03，用户决定）

取代设计稿 §3 的"连续 N 次探测失败"模型，以及 D7 第一条。

- **Up/Down 由本节点就绪后端数决定。** 就绪 = Pod 的 `Ready` 条件为 True 且没有 `deletionTimestamp`。至少 1 个就绪即 Up，`ready/desired` 作为指标上报，部分故障（1/3）可见但不告警。
- **时间容忍而不是计数。** 不健康持续 `down_after`（默认 90s，可为 0）才判 Down；一次健康的评估立即恢复 Up。评估周期默认 15s。计时用单调时钟，不受系统时间跳变影响。
- **`probe` 可选，有两种模式：**
  - `on_failure`（默认）：只在就绪后端数为零时运行，探测全部本地 Pod，结果只写进 `/fail` 的原因，不参与判定，也不探测 ClusterIP。
  - `always`：每个 `interval` 运行，结果参与判定（只看 Ready 的 Pod），同时探测 ClusterIP 并产出 `pawpulse_probe_*` 指标。
- **`discover` 的默认输出：** `on_failure`（http 探针沿用 readinessProbe 的端口、路径、scheme，否则 tcp 打 targetPort）；没有端口 → 不写 probe。没配 readinessProbe 的服务见 D9。
- **配置格式变化：** `probe.fail_threshold` 移除（写了会报未知字段）；新增顶层 `down_after` 和 `probe.mode`。
- 首次同步完成前保持 Unknown、不上报；本节点没有该 Service 的 Pod 时不评估也不上报（与之前相同）。

没有采用的部分：用 EndpointSlice 的 `conditions.ready` 判定。现在直接读 Pod 的 Ready 条件，所以 `publishNotReadyAddresses` 的 Service 不受影响。kubelet 的 `/metrics/probes` 也没有接。

### D9. 强制要求后端配置 readinessProbe（2026-12-03，用户决定）

D8 把 Up/Down 交给 Pod 的 Ready 条件，没配 readinessProbe 的服务 Ready 只代表容器在跑。用户选择四层全部强制：

- **合规的定义：** Service 的每个后端 Pod 至少有一个容器配了 readinessProbe（任意类型）。
- **`discover` 拒绝纳管：** 选中的 Service（含已有条目）里有不合规的，整体报错、不写文件；不再自动写 `mode: always` 兜底。`discover --check` 只检查已有 targets 文件，有违规非零退出。没有后端 Pod 的 Service 无从判断，放行。
- **运行时判 Down：** 不合规按不健康处理，持续 `down_after` 后 `/fail`，原因以 `no readinessProbe configured on backend pods` 开头；容忍期内保持原状态，启动后从不报 Up。没有单个 target 的豁免开关。
- **运行时告警：** 状态变化时记一条 error 日志；每次评估上报 `pawpulse_target_readiness_probe`（1 合规，0 不合规）。
- **准入策略：** `deploy/policy/` 提供 ValidatingAdmissionPolicy，默认 `Warn, Audit`，改 `Deny` 由人决定。不在 kustomization 里。
- `mode: always` 保留为人工选项（额外验证业务接口），不能替代 readinessProbe。

### D10. 以二进制发布，新增宿主机部署方式（2026-12-03，用户决定）

起因：v0.1.0 的 release 卡在 `docker/login-action`（镜像仓库凭据是未完成的人工闸门），用户要求改为发布二进制、提供 systemd 守护进程，并在不带子命令时显示终端界面。

- **发布物改为二进制。** `release.yml` 构建 linux-amd64 / linux-arm64（musl 静态）和 darwin-arm64，连同 `SHA256SUMS`、`install.sh` 发到 GitHub Release，不需要任何密钥。镜像 job 保留但变为可选：只有设置了仓库变量 `IMAGE_REPOSITORY` 才运行。新增门禁：tag 必须等于 `Cargo.toml` 的版本号。
- **宿主机模式。** `pawpulse run` 新增 `TARGETS_FILE`（本地文件，10s 轮询 mtime 热加载，语义与 ConfigMap watch 相同）；`NODE_NAME` 改为可选，缺省取小写主机名。DaemonSet 方式不受影响，`deploy/` 原样保留。
- **`pawpulse service`**：生成 systemd 单元、`/etc/pawpulse/pawpulse.env` 和配置模板；重复执行即升级，已有配置保留。单元以 root 运行（节点 kubeconfig 只有 root 可读）但去掉全部 capability，因此读不了属主非 root 的 0600 文件，`service install` 和 `check` 会提前报错。
- **`pawpulse check`**：targets 与心跳文件交叉核对、用 Pod 的 `spec.nodeName` 反查节点名是否与集群一致（最小权限的 SA 没有 nodes 权限）、Service 是否存在。
- **`deploy/host/rbac.yaml` + `scripts/host-kubeconfig.sh`**：给宿主机进程用的只读 ServiceAccount 与长期 token，规则与 DaemonSet 的 ClusterRole 相同。
- **首页**（`src/cli/home.rs`，ratatui）：只读，展示守护进程、配置、集群三块状态和服务表；就绪数是全集群合计，不参与判定。非终端环境退回打印帮助。
- 版本号升到 0.2.0。

验证：在"k3s 容器 + 带 systemd 的 Debian 容器"里用只读 kubeconfig 跑通了安装脚本、discover、check、心跳 GET、`/fail` 带原因、升级、卸载（接收端是本地假服务）。没有覆盖：真实的 Better Stack / Pulsetic、amd64 与 macOS 的 CI 构建、节点到 Pod IP 的探测。

### D11. Web 管理面板与 Cloudflare Tunnel（2026-12-04，用户决定）

用户要求：`pawpulse tunnel` 提示输入 Cloudflare Tunnel 配置，经 tunnel 反代一个 TanStack 写的、覆盖命令行功能的管理面板；用命令行生成的一次性 token 登录；配置完可以关闭 tunnel；Node 只在前端有改动时才进 CI。

- **两个独立的 systemd 单元**，和监控守护进程分开：`pawpulse-panel`（`pawpulse panel`，拒绝监听回环以外的地址）与 `pawpulse-tunnel`（cloudflared，`DynamicUser`、无 capability）。面板要写 `/etc/pawpulse`、调 systemctl，所以保留 root 的 capability，文件系统除配置目录外只读。tunnel 对面板是 `Wants` 而不是 `Requires`：面板重启不连带换掉临时地址。
- **两种模式**：`token`（Cloudflare 账号的 tunnel token，存 `/etc/pawpulse/tunnel.env` 0600，经 `TUNNEL_TOKEN` 环境变量传给 cloudflared，不进单元文件和命令行；开机自启）和 `quick`（trycloudflare.com 临时地址，不自启）。cloudflared 没有可用的 Rust 实现，找不到时询问后从官方发布页下载；官方不提供校验和，只做了"能以 cloudflared 身份执行"的检查。
- **登录**：256 位随机 token，磁盘只存 SHA-256 和过期时间，10 分钟有效；校验通过后删除记录文件，删除成功的请求才算登录成功（并发提交只有一个能进）。token 放在链接的 `#` 后面，不进任何访问日志。会话在面板内存里，12 小时，最多 8 个。改状态的请求要求自定义请求头 + `SameSite=Strict` cookie。
- **面板不提供**安装、卸载和改 `pawpulse.env`。保存 targets / 心跳 URL 会重写整个文件（注释不保留）；已保存的心跳 URL 只回显打码后的值。
- **日志用带游标的轮询而不是 SSE**：实测 quick tunnel 不转发 SSE。
- **前端产物提交进仓库**（`web/dist`，文件名固定不带 hash，`include_bytes!` 编进二进制）。这样 `cargo build`、日常 CI、发布构建都不需要 Node；`web.yml` 只在 `web/**` 有改动时触发，检查类型、构建，并要求提交的 dist 与源码的构建结果一致。代价是仓库里有构建产物，改前端必须记得重新构建。发布门禁另外核对 `web/package.json` 与 `Cargo.toml` 版本一致。
- **CI 耗时**：`ci.yml` 对纯文档改动不触发；`release.yml` 的构建与 CI 并行，发布一步同时要求两者通过。
- `service uninstall` 会顺带停掉并移除面板和 tunnel 的单元；`service install`（升级）会 try-restart 面板。
- 版本号升到 0.3.0。

验证：在"k3s 容器 + 带 systemd 的 Debian 容器"里跑通了 `tunnel --quick`（真实下载 cloudflared、真实经 trycloudflare.com 访问）、一次性登录、选择服务、心跳 URL、体检、重启守护进程、日志、关闭 tunnel。没有覆盖：`token` 模式对真实 Cloudflare 账号、amd64、新的 `web.yml` 与改动后的 `release.yml` 在 GitHub 上的实际运行。

### D12. 缩到 0 时上报正常还是异常，按 target 可配（2026-12-04，用户决定）

起因：集群引入了 KEDA + HTTP Add-on，没人访问的服务会被缩到 0。按 D8，这时没有任何节点评估它，心跳停发，监控平台按超时告警——空闲缩容被当成了故障。

- **新字段 `scaled_to_zero: up | down`，默认 `up`**（用户指定默认正常）。`up`：缩到 0 时照常上报 Up；`down`：按不健康处理，持续 `down_after` 后报 Down，原因 `scaled to zero: service has no backend pods`。
- **"缩到 0"的定义：Service 存在，且全集群没有任何后端 Pod**（`ServiceView.total_pods == 0`，不按节点过滤）。Pod 都在别的节点上不算，仍按 D8 不评估。
- **缩到 0 时每个节点的 agent 都上报。** 没有哪个节点拥有一个不存在的 Pod；只让一个节点上报就得引入选主，不值得。代价是 N 个节点各发一份相同的心跳。
- 缩到 0 期间不探测、不判 readinessProbe 合规（没有 Pod 无从判断），也不上报 `pawpulse_target_readiness_probe`。被唤醒后新 Pod 还没就绪的那段时间由 `down_after` 容忍。
- **设置入口**：`pawpulse target set <ns/name> --scaled-to-zero up|down`（新子命令 `target`，另有 `list`）；面板「总览」服务表里的下拉框（`PUT /api/targets/scaled-to-zero`）。两者共用纯函数 `plan_scaled_to_zero`，写回时保持原文件的形式（纯 targets.yaml 或 ConfigMap 清单）。
- **没有做：读工作负载的副本数。** 那需要给 agent 加 `apps` 的 RBAC（两种部署方式的现有安装都要改），还要在没有 Pod 时把 Service 对回工作负载。后果是工作负载被删、Pod 因配额或准入策略建不出来时，和缩到 0 无法区分，默认会报正常。已写进 README 的已知限制。

行为变化：升级后，已纳管的服务缩到 0 不再因心跳超时而告警。依赖这一点的服务要显式设 `scaled_to_zero: down`。

> D13 修订了本条：策略只对由 KEDA 伸缩的 Service 起作用，"没有读副本数"的限制也由 KEDA 的状态补上了。

### D13. KEDA 支持做成自动启用的可选模块；没有 KEDA 时没有 Pod 就是故障（2026-12-04，用户决定）

起因：D12 按"全集群没有后端 Pod"认定缩到 0，分不出空闲缩容和故障（工作负载被删、Pod 建不出来、该唤醒没唤醒）。用户要求把 KEDA 支持做成插件：检测到 KEDA 才区分这些情况，没有 KEDA 时缩到 0 也算报错。

- **形态：内置模块 `discovery::keda`，不是外部插件，也没有开关。** 启动时及之后每 60 秒检测（对两种对象各 list 一条）；两种都读得到才启用，起两个 reflector。404（没装）、403（没权限，或没装又没授权，apiserver 分不出来）都按"没有 KEDA"处理，即失败时偏向报警。`check` 会说明开关状态。
- **判定改为三分**（`NoPods`）：不由 KEDA 伸缩 → 不健康；KEDA 空闲缩容 → 按 D12 的 `scaled_to_zero` 策略；由 KEDA 伸缩但状态说明不该为零 → 不健康，原因带 KEDA 一侧的说明。都经过 `down_after`。
- **Service 与 KEDA 的关联**（按用户集群的实际对象确认，HTTP Add-on 0.16）：`InterceptorRoute`（`http.keda.sh/v1beta1`）的 `spec.target.service` 指向 Service；同 namespace 里 trigger 的 `metadata.interceptorRoute` 等于路由名的 `ScaledObject` 负责伸缩。只有路由、没有 `ScaledObject` 的不算。
- **"不该为零"的条件**，依次：路由 `Ready=False`；`ScaledObject` `Ready=False`；（`Paused=True` 视为说得通）；`minReplicaCount > 0` 且没有 `idleReplicaCount: 0`；`Active=True`。
- **不读工作负载**，所以仍然不需要 `apps` 权限。新增的 RBAC 只有 `keda.sh/scaledobjects` 与 `http.keda.sh/interceptorroutes` 的 list/watch；不读 `TriggerAuthentication` 和 Secret。trigger 的 metadata 反序列化时只取 `interceptorRoute` 一个键，其余（可能含连接信息）不进内存。
- **没有做**：旧的 `HTTPScaledObject`（CRD 还在但 main 分支已移除，字段没能核实）；不经 HTTP Add-on 的 `ScaledObject`（没有 Pod 时无法不读工作负载就把 Service 对上去）。这两类服务没有 Pod 时报 Down。
- **interceptor 自动检查，不自动纳管**（用户问过为什么不在升级时自动纳管）：纳管需要一个只有用户能在监控平台上创建的心跳 URL，升级时悄悄改 targets 文件也不合适。改为在模块里直接看 interceptor 有没有就绪的 Pod（靠 chart 给它的 `ScaledObject` 打的 `app.kubernetes.io/name=http-add-on`、`component=interceptor` 两个 label 找到 Deployment，再按 ownerReference 数 Pod）；一个都没有时，所有由 KEDA 伸缩的服务缩到 0 都算异常，原因 `KEDA HTTP interceptor <ns>/<name> has no ready pods`。告警走各服务已有的心跳。
- **覆盖不到**：external scaler 自身坏了；interceptor 的自动伸缩被关掉（没有带 label 的 `ScaledObject`）。

行为变化（相对 D12）：不由 KEDA 伸缩的服务没有后端 Pod 时，由"报正常"变为"持续 `down_after` 后报 Down"，且每个节点都会发 `/fail`。升级的安装要重新 apply RBAC，否则 KEDA 支持不启用。

验证：纯函数与运行时用例（`tests/discovery_keda.rs` 等）覆盖了关联与判定；检测循环和 reflector 没有对真实集群跑过。

### D14. `pawpulse upgrade` 与面板的"升级版本"按钮（2026-12-05，用户要求）

- **命令**：`pawpulse upgrade [--check] [--version <tag>] [--force] [--no-restart]`。与 `install.sh` 同一条路：下载当前平台的 tar.gz 和 `SHA256SUMS`，校验一致才继续；新二进制先跑 `--version` 确认自报版本与 tag 相符，再拷到目标旁边 `rename` 覆盖。之后 `systemctl try-restart` 在跑的守护进程和面板。
- **最新版本**读 `releases/latest` 的重定向，不走有频率限制的 GitHub API。不带 `--version` 时只在确实更新时才装（不会自动降级）。支持 `PAWPULSE_BASE_URL`，此时事先不知道版本，下载后按新二进制自报的版本比较。
- **解压用系统的 `tar`**，只解出 `pawpulse` 一个成员，没有为此引入 tar/gzip 依赖。
- **面板**：`GET /api/upgrade`（当前版本、最新版本、上次升级的状态；最新版本缓存 10 分钟）、`POST /api/upgrade`。面板的单元是 `ProtectSystem=strict`，写不了 `/usr/local/bin`，升级过程还要重启面板自己，所以用 `systemd-run --unit=pawpulse-upgrade` 起一个临时单元在沙箱外执行 `pawpulse upgrade`；日志页可以看这个单元的日志。**接口不接受版本号或下载地址**：面板被人拿到也只能装官方最新版。
- 容器部署（检测到 `KUBERNETES_SERVICE_HOST`）拒绝执行：二进制在镜像里。

验证：在 macOS 上对 GitHub 跑了 `--check`，对本地 HTTP 镜像跑了"版本相同不改动 / `--force` 替换 / 校验和不符中止"。没有验证：Linux 上重启单元的那一步、面板经 `systemd-run` 发起的整条链路。

### D15. 界面中英双语，默认英文（2026-12-05，用户要求）

用户要求：增加英文版本并允许切换；装中文版要带 `--lang cn`，或者事后 `pawpulse set language`。

- **默认英文。** 这是对已有安装的行为变化：升级后界面变成英文，要中文需执行一次 `sudo pawpulse set language cn`。
- **语言来源**，先找到的生效：环境变量 `PAWPULSE_LANG` → 全机设置 `/etc/pawpulse/lang` → 用户设置 `~/.config/pawpulse/lang` → 英文。全机设置单独一个文件，不放进 `pawpulse.env`：后者是否存在代表"装没装守护进程"，`service install` 也只在它不存在时才写入 CLUSTER 等初值。
- **`pawpulse set language <en|cn>`**：能写 `/etc/pawpulse` 就写全机设置，否则写用户设置并提示。守护进程和面板在启动时读一次，在运行的要重启。
- **`install.sh --lang <en|cn>`**：脚本自己的提示也跟着换，装完调用 `pawpulse set language`。
- **文案的写法**：两种语言并排写在用到它的地方，`t!("English", "中文")` / `tf!(…)`（`src/i18n`）。没有引入资源文件或 i18n 库：文案量不大，并排放便于对照。命令行帮助是例外：clap 的帮助来自文档注释（英文），中文按英文原文查表（`i18n::help_cn`），有测试保证每一条都查得到。
- **面板**：服务端语言通过无需登录的 `GET /api/lang` 给出；浏览器里可以另选（存 `localStorage`，只影响当前浏览器，切换时整页刷新）。接口返回的错误信息跟随服务端语言。
- **不翻译**：上报给监控平台的失败原因、指标名、日志字段名、配置文件的键。代码注释仍是中文。
- 测试里断言中文文案的用例开头调用 `i18n::set(Lang::Cn)`；语言是进程级的，测试并行运行，所以测试里不设英文。

## 待确认（需要人来验证或决定）

### Q1. Pulsetic 是否有创建心跳的 API、是否有显式失败端点

现状：按设计稿，手动建心跳，down 时停止 ping 等它超时。T06 按这个实现，不阻塞。
如果以后确认有失败端点，只需改 `src/sink/pulsetic.rs`。

### Q2. k3s kubelet 10250 的证书能否用 SA 的 `ca.crt` 校验

只影响 T11。验证方法（人在 cluster1 上跑，需要一个绑了 `nodes/stats` get 权限的 SA）：

```sh
kubectl run kubelet-probe --rm -it --restart=Never --image=curlimages/curl \
  --overrides='{"spec":{"serviceAccountName":"<带权限的SA>"}}' -- sh -c '
  curl -sS -o /dev/null -w "%{http_code}\n" \
    --cacert /var/run/secrets/kubernetes.io/serviceaccount/ca.crt \
    -H "Authorization: Bearer $(cat /var/run/secrets/kubernetes.io/serviceaccount/token)" \
    https://<NODE_IP>:10250/stats/summary'
```

返回 200 即可用；TLS 报错则需要挂载 kubelet 的 CA，或退回走 apiserver 代理。把结果写回本节。

### Q3. Pod 占用是自己采还是装 Better Stack Collector

T11 的决策闸门。设计稿建议先装 Collector。人决定后把结论写回本节，T11 才启动或取消。

### Q4. Better Stack `/fail` 是否接受 POST body

文档只示范了"退出码路径 + body"。T06 的实现约定：down 时 `POST <url>/fail`，body 为原因文本。上线前用一个临时测试心跳验证事件里能看到 body；看不到就把路径改成 `<url>/1`（文档明确支持的形式）。路径后缀做成常量，改一处即可。

### Q5. Better Stack 心跳的 period / grace 取值

agent 每 60s ping 一次。建议心跳配置 period 60s、grace 90s（容忍一次丢失）。实际允许的取值以创建心跳时 API 的校验为准，由执行 T03 人工闸门的人确认。

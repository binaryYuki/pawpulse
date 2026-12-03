# R1 评审：Rust 代码部分（范围：T01 – T07、T10；src/ 与 tests/）

评审人：reviewer。只读评审，未改 src/、tests/、Cargo.toml。一次性复现测试 tests/zz_review_*.rs 已全部删除。
deploy/、Dockerfile、.github/ 不在本报告范围。

## 验收复验

| 任务 | 命令 | 结果 |
|---|---|---|
| 全部 | `cargo fmt --check` | 通过，exit 0，无输出 |
| 全部 | `cargo clippy --all-targets -- -D warnings` | 通过，exit 0，零警告 |
| 全部 | `cargo test` | 通过，exit 0；全部 test binary 的 `test result: ok`，0 failed、0 ignored |

`cargo test` 各 binary 通过数：lib 4、collect_node_parse 6、collect_probe_basic 13、collect_probe_tls 2、config_heartbeats 6、config_reload 4、config_targets 15、discover_tests 8、discovery_index 7、runtime_tests 8、sink_heartbeat_tests 11、sink_metrics_tests 10、state_rules 14。

静态检查：`src/` 非测试代码里没有 `unwrap()`、`expect(`、裸索引、`panic!`（grep 确认，只有 `model.rs` 的单测里有 unwrap）。

## 问题

### [应修] 非 Ready / 正在终止 / 刚启动的 Pod 也参与"最差值"，滚动更新时会误报 Down
位置：src/runtime.rs:318-322（对全部有 IP 的本地 Pod 探测）、338-340（取 worst 喂状态机）、src/state.rs:22；源于 tasks/T07.md 步骤 3 的写法　归属：lead（契约/T07 设计）
- 触发条件：Deployment 滚动更新，本节点上同一 Service 有一个旧 Pod 在正常服务，另一个新 Pod 尚未 Ready（启动慢，或镜像有问题在 CrashLoop）；或旧 Pod 收到 SIGTERM 后关了监听端口、但还在 terminationGracePeriod 内（Pod 仍在 EndpointSlice 里，且有 IP）。
- 结果：不 Ready 的 Pod 探测必然失败，`worse()` 让失败压过成功，状态机连续收到 `ok=false`。连续 `fail_threshold` 次（默认 3 × 30s = 90s；interval 设 10s 时仅 30s）后进入 Down，POST `/fail`。此时用户流量走的是 Ready 的 Pod，服务实际可用，但 Better Stack 产生事件。滚动更新本身就会触发。
- 状态：推断（读代码得出）。`worst_pod_decides` 只测了"一个 Pod 探测失败"，没有覆盖"Pod 未 Ready"。
- 建议：判定失败只看 `ready == true` 的 Pod，未 Ready 的 Pod 只产出指标样本；或 `PodView` 加 `terminating`（deletionTimestamp 在 prune 后仍保留）并排除。`ready == 0` 的失败规则已经覆盖"没有 Ready Pod"的情形。需要 lead 在契约里明确，并改 T07 的这条步骤。

### [应修] HTTP 探测把"读 body"算进 timeout，慢 body / 流式响应被判失败，且 reason 误导
位置：src/collect/probe.rs:42-46（整个流程包在 timeout 里）、140-167（响应头收到后继续读 body）；src/state.rs:60-62（reason 优先用状态码）　归属：collector
- 触发条件：服务端在 timeout 内返回了 `200` 响应头，但 body 迟迟不结束（chunked 慢响应、SSE、`/health` 返回流）。
- 结果：契约 §2 的成功定义是"在 timeout 内收到响应且状态码在 200–399"，此情形应判成功；实现判 `ok=false`，error 为 `timeout after 1s`，`http_status` 却是 `Some(200)`。Down 时 reason 变成 `http 200 in 1.00s; ready 1/1; restarts 0`，读者会看到"200 却 Down"，无法定位原因。
- 状态：已复现。一次性测试里服务端发完 `HTTP/1.1 200` 头加一个 chunk 后挂起，得到 `ok=false status=Some(200) err="timeout after 1s"`；`step`（阈值 1）得到 `reason = "http 200 in 1.00s; ready 1/1; restarts 0"`。
- 建议：收到响应头并记下 ttfb 后，状态码在 200–399 即判成功；body 的读取单独设一个短上限（如 1s，到期或超过 64KiB 就丢弃连接），不影响结果。同时 `format_reason` 在 `!ok` 且 error 是 timeout 时优先显示 error。

### [应修] discover 的 tcp 建议用 Service 端口，ClusterIP 探测也用同一个端口，端口映射不一致时永久失败
位置：src/cli/discover.rs:67-69（`view.ports.first()`）；src/runtime.rs:317、325-330（ClusterIP 探测用 `target.probe.port()`）；src/discovery/index.rs:97-104（`ports` 取的是 Service 的 `port`）　归属：discovery / lead
- 触发条件 A：Service `port: 80 → targetPort: 8080`，Pod 没有 `readinessProbe.httpGet`。`discover` 建议 `tcp :80`；Pod 端点探测是直连 Pod IP，Pod 只监听 8080，连接被拒 → target 一上线就 Down。
- 触发条件 B：`suggested_http` 路径给的是容器端口（已复现：Service 443→8443 时建议 `http :8443/healthz`，正确）。但运行时对 ClusterIP 也用 8443 探测，ClusterIP 上只有 Service 端口 443，`pawpulse_probe_up{endpoint=clusterip}` 恒为 0，且每轮都要等满 5s timeout。
- 状态：A 为读代码确认（建议端口来源是 `view.ports`，探测对象是 Pod IP），B 的"取 targetPort 作建议"已复现、ClusterIP 端口错位为推断。
- 建议：`ServiceView` 带上 `(service_port, target_port)` 映射。`discover` 的 tcp 建议用 targetPort（命名端口按 Pod 容器端口解析）。ClusterIP 探测用映射回的 Service 端口。ServiceView 在 `model.rs`，需 lead 变更契约。

### [应修] readinessProbe 为 HTTPS 时，discover 生成的 target 用明文 http
位置：src/cli/discover.rs:60-66（`scheme: Scheme::Http` 写死）、src/discovery/index.rs:196-226（`suggested_http` 只带 `(u16, String)`，丢了 `http.scheme`）　归属：discovery / lead
- 触发条件：Pod 的 `readinessProbe.httpGet.scheme: HTTPS`（常见于自带 TLS 的服务）。
- 结果：生成 `probe: { type: http, port: 8443, path: /healthz }`，对 TLS 端口发明文请求，被服务端关闭或返回 400 → 永久 Down。
- 状态：已复现。fixture：readinessProbe 带 `scheme: HTTPS`，`suggest_probe` 返回 `Http { port: 8443, path: "/healthz", scheme: Http }`。
- 建议：`suggested_http` 增加 scheme（model 变更，lead），`suggest_probe` 据此给 `Scheme::Https`。

### [建议] 上报并发无序：重试中的旧 Down 可能晚于新 Up 到达
位置：src/runtime.rs:382-388（每条上报、每个 sink 各 `inflight.spawn`，互相不排序）；src/sink/mod.rs:72-112（单次重试最长约 47s）　归属：lead
- 触发条件：Better Stack 对 `/fail` 返回 5xx（或超时），重试退避 1s/2s/4s 期间目标已恢复，`Up` 的 GET 立即成功；随后旧的 `POST /fail` 重试才成功。
- 结果：Better Stack 在服务已恢复后又收到 `/fail`，产生一次多余事件，直到下一轮 60s 的 Up 才自愈。
- 状态：推断（概率不高）。
- 建议：每个 (target, sink) 保持一个"最新状态"槽，新状态到来时 abort 同 target 同 sink 的在途重试。

### [建议] 发现层首次同步永远不完成时，run 没有任何明确信号
位置：src/discovery/mod.rs:104-112（`wait_until_ready` 无超时）、src/runtime.rs:190（`snapshot == None` 时静默不动）　归属：discovery / lead
- 触发条件：RBAC 缺 `endpointslices` 或 `pods` 的 list/watch（部署清单写错）。
- 结果：`drive` 每次退避记一条 warn，但 agent 进程保持"运行"，没有任何 target 被探测，没有心跳；就绪探针/重启也不会触发。
- 状态：推断。
- 建议：runtime 在启动 60s 后仍无首个快照就记 error（或退出让 K8s 重启并暴露问题）。

### [建议] Pod reflector 缓存全集群 Pod
位置：src/discovery/mod.rs:54-58　归属：discovery
- 当 `node_name` 为 `Some` 时，Pod watcher 可以加 `spec.nodeName=<node>` 字段选择器，只缓存本节点 Pod，降低 DaemonSet 每个实例的内存和 apiserver 流量（设计目标常驻 20–30Mi）。注意 `index.rs` 的 Pod 查找对非本节点 Pod 会缺失，但 `local_pods` 本来就只留本节点 Pod，`workload`/`suggested_http` 来自所有后端 Pod，改后可能退化（只用本节点 Pod 的信息），需要一并评估。

### [建议] target 的任何字段变化都会重置状态
位置：src/runtime.rs:202-209（`**t == r.target` 不等就 abort 重启）　归属：lead
- 配置改了 `sinks` 或 `interval` 后，该 target 的 task 重启，状态回到 `Unknown`，连续失败计数清零；已处于 Down 的 target 要再失败 N 次才重新报 Down。属于边缘行为，写进文档即可。

### [建议] 指标 flush 不是取消安全的
位置：src/sink/metrics.rs:162-171（先 `drain` 出批次，再 `await` 发送）　归属：sinks
- flush 的 future 若在发送期间被 drop，已取出的批次既不在缓冲里也不计入 `dropped`。当前生产代码中只有 `runtime.rs:458 metrics_task.abort()`（进程退出时）会触发，影响很小，所以只列建议。
- 建议：改为先 clone 出批次，成功后再从缓冲里移除；或在注释里写明约束。

### [建议] metrics 的 token / host 未做 trim
位置：src/config.rs:224-231、src/sink/metrics.rs:44-51　归属：discovery（config）
- token 末尾带换行（YAML 块标量 `|` 很容易出现）时，`bearer_auth` 生成非法 header，请求构造失败，日志只有"请求失败"，每 15s 保留重发，直到样本过期；难以排查。建议解析时 `trim()`。

### [建议] 测试覆盖缺口（行为未被断言）
- tests/runtime_tests.rs 的 `Deps.samples` 全部为 `None`，`cluster_ip` 全部为 `None`：probe 样本、`availability_to_samples`、ClusterIP 探测、`try_send` 满队列丢弃这几条路径零覆盖。
- `worst_pod_decides` 只覆盖"探测失败"，没有 Pod 未 Ready 的用例（见第一条应修）。
- 无集群测试覆盖：`config::spawn_config_watch`（只测了抽出来的 `apply_targets_yaml`）、`discovery::spawn_discovery` / `drive` / `publish_loop`、`runtime::run`（装配、信号、心跳文件重载 `spawn_heartbeats_reload`）、`cli::discover::run`。下面是我对这些代码的静态审读结论。

## 无集群测试覆盖的代码：静态审读结论

- `config.rs spawn_config_watch`：kube 5.0 的 `watcher::Config::default()` 默认 `ListWatch`，事件序列 `Init → InitApply* → InitDone`，`Apply`/`InitApply` 都被处理；`Delete` 与 watcher 错误只记日志、保留旧值，符合 T01。`.default_backoff()` 用法正确。未发现问题。
- `discovery/mod.rs`：`reflector` 的 store 在 `InitDone` 才原子交换，relist 期间不会读到半成品；`wait_until_ready` 用法正确；`Event::modify(prune)` 在写入 store 之前执行；`Notify` 的 permit 机制不会丢唤醒；`send_if_modified` 用 `Arc<HashMap>` 深比较，没变化不发布。未发现竞态。唯一问题是上面两条建议（无限等待、全集群 Pod）。
- `runtime.rs run_with`：JoinHandle abort 后 `report_tx` 随任务一起 drop，上报器正常收尾；5s 宽限正确；退出时不发 `/fail`；单个 target 的 panic 由 30s 巡检重启；持锁不跨 await（`std::sync::Mutex` 只在同步段内）。`run()` 装配：reqwest 10s 超时、`aws_lc_rs` 在 `main` 里安装一次，无问题。
- `cli/discover.rs run()`：`timeout(...).context(...)??` 的嵌套 Result 处理正确；写文件前回读自检有效；`select` 缺省时 `--existing` 条目被取消选中即删除，符合 T03。问题见上面 tcp 端口与 HTTPS 两条。

## 密钥与稳健性审读（未发现问题）

- `SecretString` 的 `Debug`/`Display` 打码；`load_heartbeats`/`parse_heartbeats` 的 serde 错误不回显内容（只给行列号）；`SinkError` 与 `describe_reqwest_error` 不含 URL；metrics 用 `bearer_auth`，token 不进日志。
- 所有出站请求有超时（心跳 10s、指标 10s，探测用 `target.timeout`）；指标缓冲有 10_000 条与 5 分钟上限；`probe` 的 body 读取上限 64KiB；上报通道（256）与样本通道（1024）都是有界的，满了丢弃而不阻塞探测。
- 一个 sink 或一个 target 出错不会拖垮其它：上报按 sink 并发 spawn，探测按 target 独立 task；指标推送在独立的 `metrics_loop`，慢速不会阻塞探测。

## 结论

**有条件通过**。三条质量门槛全部通过，无阻塞项。上线前必须先修 4 条"应修"：

1. 未 Ready / 终止中的 Pod 不得参与失败判定（会在每次滚动更新时误报 Down）。
2. HTTP 探测收到合法响应头后不应因 body 慢而判失败，并修正 reason（已复现）。
3. `discover` 的 tcp 建议端口与 ClusterIP 探测端口需要区分 Service 端口与 targetPort（需要 lead 改 `ServiceView`）。
4. `discover` 要保留 readinessProbe 的 HTTPS scheme（已复现，同样需要 lead 改 model）。

第 3、4 条涉及 `src/model.rs`，只能由 lead 动。

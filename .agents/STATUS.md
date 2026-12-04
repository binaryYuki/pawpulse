# 任务看板

只有 lead 更新本文件。状态取值：待办 / 进行中 / 待评审 / 完成 / 阻塞 / 取消。
"完成"的条件：lead 亲自复跑了任务卡的验收命令并通过。

| 任务 | 标题 | 负责 | 波次 | 依赖 | 状态 | 报告 |
|---|---|---|---|---|---|---|
| T00 | 脚手架与共享类型 | lead | 0 | — | 完成（未提交 git） | |
| T01 | 配置解析与热加载 | discovery | 1 | T00 | 完成（ConfigMap watch 未经集群验证） | reports/T01.md |
| T02 | 集群发现索引 | discovery | 1 | T00 | 完成（reflector 未经集群验证） | reports/T02.md |
| T04 | HTTP / TCP 探测 | collector | 1 | T00 | 完成 | reports/T04.md |
| T05 | 健康状态机 | collector | 1 | T00 | 完成 | reports/T05.md |
| T06 | 心跳 sink | sinks | 1 | T00 | 完成（Q4 待人工验证） | reports/T06.md |
| T08 | 镜像、CI 与部署清单 | platform | 1 | T00 | 完成（`kubectl apply --dry-run=client` 未能运行：kubeconfig 的集群不可达；CI 未在 GitHub 上跑过） | reports/T08.md |
| T03 | discover 子命令 | lead 代做 | 2 | T01 T02 | 完成（未对真实集群试跑） | |
| T07 | run 运行时装配 | lead | 2 | T01 T02 T04 T05 T06 | 完成（未在集群内试跑） | |
| R1 | 评审 M1+M2（T00–T08） | reviewer | 2 末 | T03 T07 T08 | 完成：1 个阻塞项、8 条应修，已修 9 条中的 8 条（CI 门禁未改）；修复后未复审 | reports/R1-code.md、R1-deploy.md |
| T09 | 替换 heartbeat CronJob | platform | 3 | T07 T08 R1 | 待办 | |
| T10 | 指标 sink 与节点负载 | sinks + collector | 3 | T07 R1 | 代码完成并已接线（提前到 Wave 1 做；待建 source 后验证） | reports/T05.md、T06.md |
| R2 | 评审 M4（T10） | reviewer | 3 末 | T10 | 待办 | |
| T11 | kubelet 占用采集 | collector | 4 | T10 Q2 Q3 | 待办 | |

## 人工闸门

agent 到这里必须停下等人。完成后由人或 lead 在此打勾。

- [ ] **T03 后**：在 Better Stack、Pulsetic 建心跳；填 `heartbeats.yaml` 并 SOPS 加密（`decisions.md` Q5）
- [ ] **T06 后**：用临时测试心跳验证 `/fail` 带 body（`decisions.md` Q4）
- [ ] **T08 后**：（仅 DaemonSet 方式需要，见 D10）配置 CI 推镜像的凭据；把 `deploy/` 拷进 gitops 仓库 `apps/shared`；并入 `cap`、`safeline` 的 NetworkPolicy 放行规则
- [ ] **T09**：并行观察 ≥ 24h；决定 `pg_isready` 降级是否接受；删 CronJob；处理旧心跳 `blog-api-cdg1`
- [ ] **T10 前**：在 Better Stack 建 Prometheus 平台的 Telemetry source，token 进 Secret
- [ ] **T11 前**：决定 Collector 还是自采（Q3）；验证 kubelet 证书（Q2）

## 变更记录

- 2026-12-03：由 `design.md` 拆解建立。
- 2026-12-03：产品定名 PawPulse。T00–T07、T10 代码完成，`cargo test` 108 通过，clippy 无警告。未提交 git。
- 2026-12-03：R1 完成并修复，见 decisions D7。`cargo test` 115 通过。修复后未重建镜像。
- 2026-12-03：按用户决定重做健康判定（decisions D8）：就绪后端数 + `down_after`，probe 可选且默认只在失败时运行。release 加发布门禁（tag 在 main 上 + CI 全过），内存 requests 提到 32Mi。改动后未经独立复审。
- 2026-12-03：强制要求后端配置 readinessProbe（decisions D9）：discover 拒绝纳管 + `--check`、运行时判 Down 与 `pawpulse_target_readiness_probe` 指标、`deploy/policy/` 准入策略（默认只警告，未在集群上验证）。
- 2026-12-03：按用户决定改为发布二进制并新增宿主机部署（decisions D10）：`service` / `check` 子命令、首页 TUI、`TARGETS_FILE`、安装脚本、只读 kubeconfig。版本 0.2.0，`cargo test` 145 通过。宿主机流程已在 k3s 容器 + systemd 容器里跑通，新的 release 工作流未在 GitHub 上跑过。改动经过一轮独立审查并已修复其发现。
- 2026-12-04：`discover` 在 k3s 节点上找不到 kubeconfig 的问题修复（自动查找 + `--kubeconfig`，`-o` 误指向别的文件时拒绝覆盖）；release 工作流在 Release 已存在时改为补传。
- 2026-12-04：按用户决定新增 Web 管理面板与 `pawpulse tunnel`（decisions D11）。版本 0.3.0。`token` 模式未用真实 Cloudflare 账号验证。

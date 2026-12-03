# pawpulse 多 agent 开发组

把 `design.md` 拆成 6 个角色、12 张任务卡、5 个波次。每张任务卡自带输入、可写文件范围和验收命令，可以直接交给一个 agent 执行。

## 目录

| 文件 | 用途 | 谁能改 |
|---|---|---|
| `design.md` | 原始设计稿（需求来源） | 人 |
| `decisions.md` | 对设计稿的偏离、已核实的事实、仍待确认的问题 | lead、人 |
| `contracts.md` | 冻结的接口：目录归属、共享类型、配置/Secret 格式、指标名 | 仅 lead |
| `roles/*.md` | 角色定义（可直接当子代理的 system prompt） | 人 |
| `tasks/T*.md` | 任务卡 | 仅 lead |
| `STATUS.md` | 任务看板 | 仅 lead |
| `reports/T*.md` | 各 agent 的交付报告（执行时创建） | 任务负责人 |

## 角色

| 角色 | 负责 | 可写范围 | Claude Code 子代理类型 |
|---|---|---|---|
| `lead` | 脚手架、共享类型、运行时装配、合并、看板 | `Cargo.toml`、`src/{main,lib,model,runtime}.rs`、`.agents/` | 主会话自己担任 |
| `discovery` | 配置解析、ConfigMap watch、集群发现、`discover` 子命令 | `src/config.rs`、`src/discovery/`、`src/cli/` | `rust-pro` |
| `collector` | HTTP/TCP 探测、状态机、节点负载、kubelet 采集 | `src/collect/`、`src/state.rs` | `rust-pro` |
| `sinks` | Better Stack / Pulsetic 心跳、Better Stack 指标 | `src/sink/` | `rust-pro` |
| `platform` | Dockerfile、CI、DaemonSet/RBAC/NetworkPolicy 清单 | `Dockerfile`、`.github/`、`deploy/` | `kubernetes-architect` |
| `reviewer` | 只读评审 + 按验收命令复验 | `reports/R*.md` | `code-reviewer` |

可写范围互不重叠，所以同一波次的 agent 可以在同一个工作树里并行；想更保险就给每个 agent 开独立 worktree。

## 波次与依赖

```
Wave 0   T00 脚手架+共享类型 (lead)                       ← 串行，其余全部依赖它
            │
Wave 1   T01 配置      T02 发现索引     T04 探测      T05 状态机    T06 心跳sink   T08 镜像+清单
         (discovery)   (discovery)      (collector)   (collector)   (sinks)        (platform)
            │              │               │             │             │
Wave 2   T03 discover CLI (discovery) ─────┴─── T07 run 装配 (lead) ───┘
            │                                      │
            └──────────────── R1 评审 (reviewer) ──┘          ← 里程碑 M1+M2
Wave 3   T09 替换 CronJob (platform，人工闸门)    T10 指标 sink + 节点负载 (sinks+collector)
Wave 4   T11 kubelet 占用 (collector，先过决策闸门)
```

对应设计稿的实现顺序：M1 = T00–T03，M2 = T04–T08，M3 = T09，M4 = T10，M5 = T11。

同一角色在同一波次有两张卡时（discovery 的 T01/T02，collector 的 T04/T05），可以开两个实例并行，文件不重叠。

## 怎么跑

### 方式 A：让 Claude Code 主会话当 lead（推荐）

在本仓库打开 Claude Code，逐波次说：

```
你是 .agents/roles/lead.md 定义的 lead。执行 Wave 0（T00），验收通过后停下汇报。
```

```
执行 Wave 1：为 T01 T02 T04 T05 T06 T08 各起一个子代理并行执行，子代理类型按 .agents/README.md 的角色表。
每个子代理的提示词用下面的"任务提示词模板"。全部返回后跑一遍 cargo check 和 cargo test，更新 STATUS.md。
```

之后的波次同理。想一次跑完一个波次并自动评审，可以说"use a workflow 执行 Wave 1 并让 reviewer 复验"。

### 方式 B：手动给任意 agent 派单

对任何能读写本仓库的 agent（Claude Code、Codex 等），贴这段：

```
你在 pawpulse 仓库里担任 <角色>。按顺序读：
1. .agents/roles/<角色>.md
2. .agents/contracts.md
3. .agents/decisions.md
4. .agents/tasks/<T编号>.md
然后只执行这一张任务卡。只改任务卡"可写文件"里列出的路径。
完成后运行任务卡的验收命令，把结果写进 .agents/reports/<T编号>.md（格式见角色文件）。
验收不过就如实写失败输出，不要改验收标准，也不要改 contracts.md。
```

这就是任务提示词模板。

### 方式 C：注册成 Claude Code 项目子代理

`roles/*.md` 带 frontmatter，格式与 `.claude/agents/` 兼容：

```sh
mkdir -p .claude && ln -s ../.agents/roles .claude/agents
```

之后可以直接说"用 collector 子代理执行 T04"。

## 全组规则

1. **只在本仓库内工作。** 不碰 `/opt/catyuki-gitops`，不对任何集群执行写操作（`kubectl apply/delete/patch`），不在 Better Stack / Pulsetic 上创建或修改资源。这些都是人工闸门，见各任务卡的"人工闸门"一节。
2. **密钥不落盘。** 心跳 URL、source token、API token 不写进仓库、报告或日志。测试用 `wiremock` 起本地假服务。
3. **契约只有 lead 能改。** 发现 `contracts.md` 不够用或有错，在报告的"契约变更请求"里写明，继续用现有契约把能做的做完。
4. **验收命令是完成的定义。** 没跑就写没跑，失败就贴输出。
5. **不依赖集群也能测。** 所有逻辑的单元测试不得需要真实集群；需要集群的验证单独列在任务卡的"集群验证（人工）"里。
6. **依赖版本现查。** 用 `cargo add` 取当前稳定版，不凭记忆写版本号；`kube`/`k8s-openapi` 的 API 以 docs.rs 当前版本为准。

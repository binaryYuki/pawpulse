# Web 管理面板与 Cloudflare Tunnel

[English](panel.en.md) | 简体中文

命令行能做的日常操作（看状态、选服务、填心跳 URL、体检、启停守护进程、看日志），面板里都能做。面板只监听本机回环地址，要从外面访问有两条路：

- **Cloudflare Tunnel**（`pawpulse tunnel`）：不用开任何入站端口，适合手边没有 SSH 的时候；
- **SSH 端口转发**：完全不经公网。

面板是可选的，监控守护进程不依赖它。配置完就可以关掉。

> **验证范围**：登录、访问控制、各页面的读写、`tunnel` 的安装 / 开关 / 卸载，以及临时地址模式（`--quick`）经真实的 Cloudflare 网络访问，都在"k3s 容器 + 带 systemd 的 Debian 容器"里跑通过。**固定域名模式（Cloudflare 账号的 tunnel token）没有用真实账号测过**，只验证了生成的单元和配置。

## 打开

在已经装好 PawPulse 的节点上（见[宿主机部署教程](host.zh-CN.md)）：

```sh
sudo pawpulse tunnel
```

向导会问用哪种方式：

| | 固定域名 | 临时地址 |
|---|---|---|
| 需要 | Cloudflare 账号，域名托管在 Cloudflare | 什么都不需要 |
| 地址 | 你自己配的域名 | 随机的 `*.trycloudflare.com`，每次打开都变 |
| 开机自启 | 是 | 否 |
| 适合 | 长期使用，前面再加 Cloudflare Access | 配一次就关 |

**固定域名**需要先在 Cloudflare 后台准备：

1. [Zero Trust 后台](https://one.dash.cloudflare.com) → Networks → Tunnels → Create a tunnel，类型选 Cloudflared；
2. 保存后页面给出一条安装命令，里面那串 `eyJ…` 就是 token（整条命令粘给向导也行）；
3. 在 Public Hostname 里加一条：域名自选，Service 填 `HTTP`、`127.0.0.1:7781`。

节点上没有 `cloudflared` 时，向导会询问是否从 Cloudflare 的官方发布页下载到 `/usr/local/bin/cloudflared`。官方不提供校验和文件，完整性依赖到 github.com 的 TLS；介意的话自己装好再运行向导。

向导结束时打印一条**一次性登录链接**：

```
https://pawpulse.example.com/login#3f9c…
```

- 只显示这一次，磁盘上只存它的哈希；
- 只能用一次，10 分钟内没用就作废；
- 登录后浏览器拿到一个 12 小时的会话。面板重启或关闭后会话全部失效。

脚本里可以跳过提问：

```sh
sudo pawpulse tunnel --quick --yes
sudo pawpulse tunnel --token-file ./token.txt --hostname pawpulse.example.com
```

## 日常命令

| 命令 | 作用 |
|---|---|
| `sudo pawpulse tunnel token` | 再生成一条一次性登录链接（会顶掉上一条没用的） |
| `pawpulse tunnel status` | 模式、公网地址、两个单元的状态 |
| `sudo pawpulse tunnel off` | 关闭 tunnel 和面板，公网入口立即消失；配置保留 |
| `sudo pawpulse tunnel on` | 重新打开，并给出新的登录链接 |
| `sudo pawpulse tunnel off --purge` | 关闭并删除 tunnel 配置（含 Cloudflare token）和两个单元 |
| `pawpulse tunnel logs` | cloudflared 的日志 |

面板的 Tunnel 页面里也有"关闭 tunnel"按钮，效果等同于 `tunnel off`：点完面板自己也会停。

## 不走公网：SSH 端口转发

```sh
sudo pawpulse panel &                 # 或者用 tunnel 向导配好之后只启动面板：sudo systemctl start pawpulse-panel
sudo pawpulse tunnel token            # 没有 tunnel 时给出的是本机链接
ssh -L 7781:127.0.0.1:7781 <服务器>   # 在自己电脑上执行，然后打开那条链接
```

## 面板里有什么

| 页面 | 对应的命令 |
|---|---|
| 总览 | `pawpulse` 首页 |
| 仪表盘 · 纳管服务 | 没有对应命令：纳管服务的状态占比、本节点负载、服务拓扑（Service → 工作负载 → Pod → 心跳去向）、最近一小时的状态时间线、需要关注的服务 |
| 仪表盘 · 整个集群 | 没有对应命令：整个集群的概况，不管是否纳管——节点、全部 Pod（按节点分布）、Deployment / StatefulSet / DaemonSet / Job、资源用量、告警事件、不健康的工作负载 |
| 选择服务 | `pawpulse discover` |
| 心跳 URL | 编辑 `heartbeats.yaml` |
| 体检 | `pawpulse check` |
| 守护进程 | `pawpulse service start / stop / restart / logs`，以及「升级版本」＝`pawpulse upgrade` |
| Tunnel | `pawpulse tunnel status / off` |

「整个集群」要比守护进程多一些只读权限。用 `deploy/host/rbac.yaml` 那份只读身份时，它默认只能看 Service 和 Pod，节点、工作负载、事件这些部分会留空并提示没有权限；要补上就执行 `kubectl apply -f deploy/host/rbac-cluster-view.yaml`（全是只读的 list，不含 secrets）。用管理员 kubeconfig 时不需要。节点的实际 CPU / 内存用量来自 metrics-server，没装时只显示 Pod 的申请量。数据是打开页面时才去取的，结果缓存 10 秒。

有意不放进面板的：安装、卸载（`service install` / `uninstall`）和改 `pawpulse.env`。这些要么需要重装单元，要么是破坏性的，只留在命令行。

「升级版本」只能升级到官方仓库的最新发布：接口不接受版本号或下载地址，下载内容要通过 SHA-256 校验。升级在面板之外的临时单元（`pawpulse-upgrade`）里执行，完成后守护进程和面板都会重启，面板需要重新登录；失败时版本不变，日志在「守护进程」页的「升级」一栏。

两点和手工编辑不同：

- 面板保存 targets 或心跳 URL 时会**重写整个文件，注释不会保留**。targets 里手写的 `probe`、`down_after` 等字段原样保留。「总览」的服务表里可以逐个设置服务被 KEDA 空闲缩到 0 时上报正常还是异常（`scaled_to_zero`），同样是重写文件；不由 KEDA 伸缩的服务这一列显示「不适用」，它们没有 Pod 时一律报异常。
- 已保存的心跳 URL 在面板里只显示打码后的样子（主机名加末尾 4 个字符），不能再读出原文，只能覆盖或清除。

## 安全

- 面板进程拒绝监听回环以外的地址。
- 每个改动状态的请求都要求自定义请求头，会话 cookie 是 `HttpOnly`、`SameSite=Strict`，经 tunnel 时带 `Secure`。
- 登录 token 放在链接的 `#` 之后，不会被发到服务器，也就不会出现在 Cloudflare 或任何代理的访问日志里。
- cloudflared 以 systemd 的临时无特权用户运行，没有任何 capability；Cloudflare 的 tunnel token 存在 `/etc/pawpulse/tunnel.env`（root、0600），由 systemd 读入后再降权。
- 面板以 root 运行，因为它要写 `/etc/pawpulse`、调用 `systemctl`；文件系统除 `/etc/pawpulse` 外只读。它和监控守护进程是两个独立的单元，后者的加固不受影响。
- **拿到面板会话的人可以改监控配置、停掉监控。** 固定域名模式下建议在 Cloudflare 上再加一条 Access 策略（例如邮箱验证），登录 token 作为第二道；不用的时候 `tunnel off`。

## 排错

| 现象 | 可能原因 |
|---|---|
| 打开链接提示"无效、已经用过或已过期" | 链接只能用一次、10 分钟有效；`sudo pawpulse tunnel token` 重新生成 |
| 固定域名打开是 Cloudflare 的 502 / 1033 | Public Hostname 的 Service 没指向 `http://127.0.0.1:7781`，或 tunnel 没连上（`pawpulse tunnel logs`） |
| 临时地址的链接打不开（无法解析域名） | 地址刚分配时 DNS 还没生效，等几十秒再刷新；如果是你的电脑缓存了"域名不存在"，换个网络或等缓存过期 |
| 向导卡在"等待 Cloudflare 分配临时地址" | 节点出不了网，或 trycloudflare 暂时不可用；看 `pawpulse tunnel logs` |
| 面板里集群状态一直是"连接失败" | 面板用的是守护进程那份 kubeconfig；`sudo pawpulse check` 看具体原因 |
| "选择服务"保存时报 targets 来自 ConfigMap | 这个节点的守护进程没配 `TARGETS_FILE`（DaemonSet 的用法），面板只管理本地文件 |

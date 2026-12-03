#!/bin/sh
# PawPulse 安装脚本：下载当前平台的发布二进制，校验 SHA-256，安装到 /usr/local/bin。
#
#   curl -fsSL https://github.com/binaryYuki/pawpulse/releases/latest/download/install.sh | sh
#
# 在集群节点上可以一步装好守护进程（等同于装完再执行 `pawpulse service install`）：
#
#   curl -fsSL .../install.sh | sh -s -- --cluster <集群名>
#
# 选项：
#   --version <tag>      安装指定版本（如 v0.2.0），缺省为最新发布
#   --bin-dir <目录>     安装目录，缺省 /usr/local/bin
#   --cluster <名称>     装完后安装并启动 systemd 服务（仅 Linux）
#   --node-name <名称>   与 --cluster 一起用：节点名，缺省取主机名
#   --kubeconfig <路径>  与 --cluster 一起用：访问集群用的 kubeconfig
#
# 环境变量：
#   PAWPULSE_BASE_URL    从这个地址下载（镜像站或内网），目录下要有 tar.gz 和 SHA256SUMS

set -eu

REPO="binaryYuki/pawpulse"

say() { printf '%s\n' "$*" >&2; }
die() { say "错误：$*"; exit 1; }

have() { command -v "$1" >/dev/null 2>&1; }

# 用 curl 或 wget 下载 $1 到 $2。
fetch() {
    if have curl; then
        # 官方地址只允许 https（含重定向）；自定义地址可能是 file:// 或内网 http，不限制。
        case "$1" in
            https://*) curl -fsSL --proto '=https' --tlsv1.2 --retry 3 -o "$2" "$1" ;;
            *) curl -fsSL --retry 3 -o "$2" "$1" ;;
        esac
    elif have wget; then
        wget -q -O "$2" "$1"
    else
        die "需要 curl 或 wget"
    fi
}

sha256_of() {
    if have sha256sum; then
        sha256sum "$1" | cut -d' ' -f1
    elif have shasum; then
        shasum -a 256 "$1" | cut -d' ' -f1
    else
        die "需要 sha256sum 或 shasum 来校验下载内容"
    fi
}

# 以 root 身份执行：已经是 root 就直接执行，否则用 sudo。
as_root() {
    if [ "$(id -u)" -eq 0 ]; then
        "$@"
    elif have sudo; then
        sudo "$@"
    else
        die "需要 root 权限执行：$*（没有找到 sudo，请切换到 root 后重试）"
    fi
}

main() {
    version="latest"
    bin_dir="/usr/local/bin"
    cluster=""
    node_name=""
    kubeconfig=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --version | --bin-dir | --cluster | --node-name | --kubeconfig)
                [ $# -ge 2 ] || die "$1 需要一个值"
                case "$2" in
                    --*) die "$1 需要一个值（写法是 $1 <值>，不支持 $1=<值>）" ;;
                esac
                case "$1" in
                    --version) version="$2" ;;
                    --bin-dir) bin_dir="$2" ;;
                    --cluster) cluster="$2" ;;
                    --node-name) node_name="$2" ;;
                    --kubeconfig) kubeconfig="$2" ;;
                esac
                shift 2
                ;;
            -h | --help)
                say "用法：install.sh [--version <tag>] [--bin-dir <目录>]"
                say "                  [--cluster <名称> [--node-name <名称>] [--kubeconfig <路径>]]"
                say "环境变量 PAWPULSE_BASE_URL 可指定下载地址。详见脚本开头的注释。"
                exit 0
                ;;
            *) die "未知参数 $1（带值的选项写成 --选项 <值>）" ;;
        esac
    done

    case "$(uname -s)" in
        Linux) os="linux" ;;
        Darwin) os="darwin" ;;
        *) die "不支持的系统 $(uname -s)（只有 Linux 和 macOS 的发布包）" ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) arch="amd64" ;;
        aarch64 | arm64) arch="arm64" ;;
        *) die "不支持的架构 $(uname -m)" ;;
    esac
    if [ "$os" = "darwin" ] && [ "$arch" = "amd64" ]; then
        die "没有 Intel Mac 的发布包，请用 cargo build --release 从源码构建"
    fi
    if [ -n "$cluster" ] && [ "$os" != "linux" ]; then
        die "--cluster 会安装 systemd 服务，只能在 Linux 上用"
    fi

    asset="pawpulse-$os-$arch.tar.gz"
    if [ -n "${PAWPULSE_BASE_URL:-}" ]; then
        base="${PAWPULSE_BASE_URL%/}"
        [ "$version" = "latest" ] || say "注意：设置了 PAWPULSE_BASE_URL，--version 不起作用"
        case "$base" in
            https://* | file://*) ;;
            *) say "注意：$base 不是 https，校验和只能防下载损坏，防不了内容被篡改" ;;
        esac
    elif [ "$version" = "latest" ]; then
        base="https://github.com/$REPO/releases/latest/download"
    else
        base="https://github.com/$REPO/releases/download/$version"
    fi

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    # 被中断时退出（随后由 EXIT 清理），而不是清理完接着往下跑。
    trap 'exit 130' INT TERM

    say "下载 $base/$asset"
    fetch "$base/$asset" "$tmp/$asset" || die "下载失败：$base/$asset"
    fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "下载校验和失败：$base/SHA256SUMS"

    expected=$(awk -v f="$asset" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
    [ -n "$expected" ] || die "SHA256SUMS 里没有 $asset"
    actual=$(sha256_of "$tmp/$asset")
    [ "$expected" = "$actual" ] || die "校验和不一致（期望 $expected，实际 $actual），已中止"
    say "校验和一致"

    tar -xzf "$tmp/$asset" -C "$tmp"
    [ -f "$tmp/pawpulse" ] || die "压缩包里没有 pawpulse"
    chmod 755 "$tmp/pawpulse"

    # 先放到目标旁边再 mv：升级时不会覆盖正在运行的二进制。
    dest="$bin_dir/pawpulse"
    if [ -w "$bin_dir" ]; then
        cp "$tmp/pawpulse" "$dest.new"
        mv -f "$dest.new" "$dest"
    else
        say "写入 $bin_dir 需要 root 权限"
        as_root mkdir -p "$bin_dir"
        as_root cp "$tmp/pawpulse" "$dest.new"
        as_root mv -f "$dest.new" "$dest"
    fi
    say "已安装 $("$dest" --version) 到 $dest"

    if [ -n "$cluster" ]; then
        set -- service install --cluster "$cluster"
        [ -z "$node_name" ] || set -- "$@" --node-name "$node_name"
        [ -z "$kubeconfig" ] || set -- "$@" --kubeconfig "$kubeconfig"
        as_root "$dest" "$@"
    elif [ "$os" = "linux" ]; then
        say ""
        say "下一步（在集群节点上）：sudo pawpulse service install --cluster <集群名>"
        say "或者直接运行 pawpulse 打开首页。"
    else
        say ""
        say "运行 pawpulse 打开首页，或 pawpulse discover 选择要监控的服务。"
    fi
}

# 整个脚本下载完才执行：管道中途断开时不会跑半截。
main "$@"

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
#   --lang <en|cn>       界面语言，缺省 en（英文）。装中文版：--lang cn。
#                        装好以后也可以随时切换：pawpulse set language cn
#
# 环境变量：
#   PAWPULSE_BASE_URL    从这个地址下载（镜像站或内网），目录下要有 tar.gz 和 SHA256SUMS
#   PAWPULSE_LANG        本脚本自己的提示用哪种语言（en / cn）；--lang 优先

set -eu

REPO="binaryYuki/pawpulse"

# 脚本提示的语言：--lang 解析出来之前先看环境变量。
LANG_CHOICE="en"
case "${PAWPULSE_LANG:-}" in
    cn | zh*) LANG_CHOICE="cn" ;;
esac

say() { printf '%s\n' "$*" >&2; }
# msg <英文> <中文>：按当前语言取一条。
msg() {
    if [ "$LANG_CHOICE" = "cn" ]; then
        printf '%s' "$2"
    else
        printf '%s' "$1"
    fi
}
die() { say "$(msg "error: $1" "错误：$2")"; exit 1; }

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
        die "curl or wget is required" "需要 curl 或 wget"
    fi
}

sha256_of() {
    if have sha256sum; then
        sha256sum "$1" | cut -d' ' -f1
    elif have shasum; then
        shasum -a 256 "$1" | cut -d' ' -f1
    else
        die "sha256sum or shasum is required to verify the download" "需要 sha256sum 或 shasum 来校验下载内容"
    fi
}

# 以 root 身份执行：已经是 root 就直接执行，否则用 sudo。
as_root() {
    if [ "$(id -u)" -eq 0 ]; then
        "$@"
    elif have sudo; then
        sudo "$@"
    else
        die "root is required to run: $* (sudo not found; switch to root and retry)" "需要 root 权限执行：$*（没有找到 sudo，请切换到 root 后重试）"
    fi
}

main() {
    version="latest"
    bin_dir="/usr/local/bin"
    cluster=""
    node_name=""
    kubeconfig=""
    lang=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --version | --bin-dir | --cluster | --node-name | --kubeconfig | --lang)
                [ $# -ge 2 ] || die "$1 needs a value" "$1 需要一个值"
                case "$2" in
                    --*) die "$1 needs a value (write $1 <value>; $1=<value> is not supported)" "$1 需要一个值（写法是 $1 <值>，不支持 $1=<值>）" ;;
                esac
                case "$1" in
                    --version) version="$2" ;;
                    --bin-dir) bin_dir="$2" ;;
                    --cluster) cluster="$2" ;;
                    --node-name) node_name="$2" ;;
                    --kubeconfig) kubeconfig="$2" ;;
                    --lang)
                        case "$2" in
                            en | EN | english) lang="en" ;;
                            cn | CN | zh | zh-CN | zh_CN | chinese) lang="cn" ;;
                            *) die "--lang must be en or cn (got $2)" "--lang 只能是 en 或 cn（收到 $2）" ;;
                        esac
                        # 之后的提示就用选定的语言。
                        LANG_CHOICE="$lang"
                        ;;
                esac
                shift 2
                ;;
            -h | --help)
                say "$(msg "Usage: install.sh [--version <tag>] [--bin-dir <dir>] [--lang <en|cn>]" "用法：install.sh [--version <tag>] [--bin-dir <目录>] [--lang <en|cn>]")"
                say "$(msg "                   [--cluster <name> [--node-name <name>] [--kubeconfig <path>]]" "                  [--cluster <名称> [--node-name <名称>] [--kubeconfig <路径>]]")"
                say "$(msg "--lang cn installs the Chinese interface (default: English)." "--lang cn 安装中文界面（缺省英文）。")"
                say "$(msg "PAWPULSE_BASE_URL overrides the download location. See the comments at the top of the script." "环境变量 PAWPULSE_BASE_URL 可指定下载地址。详见脚本开头的注释。")"
                exit 0
                ;;
            *) die "unknown argument $1 (options take their value as --option <value>)" "未知参数 $1（带值的选项写成 --选项 <值>）" ;;
        esac
    done

    case "$(uname -s)" in
        Linux) os="linux" ;;
        Darwin) os="darwin" ;;
        *) die "unsupported system $(uname -s) (releases exist for Linux and macOS only)" "不支持的系统 $(uname -s)（只有 Linux 和 macOS 的发布包）" ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) arch="amd64" ;;
        aarch64 | arm64) arch="arm64" ;;
        *) die "unsupported architecture $(uname -m)" "不支持的架构 $(uname -m)" ;;
    esac
    if [ "$os" = "darwin" ] && [ "$arch" = "amd64" ]; then
        die "there is no release for Intel Macs; build from source with cargo build --release" "没有 Intel Mac 的发布包，请用 cargo build --release 从源码构建"
    fi
    if [ -n "$cluster" ] && [ "$os" != "linux" ]; then
        die "--cluster installs a systemd service and only works on Linux" "--cluster 会安装 systemd 服务，只能在 Linux 上用"
    fi

    asset="pawpulse-$os-$arch.tar.gz"
    if [ -n "${PAWPULSE_BASE_URL:-}" ]; then
        base="${PAWPULSE_BASE_URL%/}"
        [ "$version" = "latest" ] || say "$(msg "note: PAWPULSE_BASE_URL is set, so --version has no effect" "注意：设置了 PAWPULSE_BASE_URL，--version 不起作用")"
        case "$base" in
            https://* | file://*) ;;
            *) say "$(msg "note: $base is not https; the checksum only catches a corrupted download, not tampering" "注意：$base 不是 https，校验和只能防下载损坏，防不了内容被篡改")" ;;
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

    say "$(msg "Downloading $base/$asset" "下载 $base/$asset")"
    fetch "$base/$asset" "$tmp/$asset" || die "download failed: $base/$asset" "下载失败：$base/$asset"
    fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "could not download the checksums: $base/SHA256SUMS" "下载校验和失败：$base/SHA256SUMS"

    expected=$(awk -v f="$asset" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
    [ -n "$expected" ] || die "SHA256SUMS has no entry for $asset" "SHA256SUMS 里没有 $asset"
    actual=$(sha256_of "$tmp/$asset")
    [ "$expected" = "$actual" ] || die "checksum mismatch (expected $expected, got $actual); aborted" "校验和不一致（期望 $expected，实际 $actual），已中止"
    say "$(msg "Checksum OK" "校验和一致")"

    tar -xzf "$tmp/$asset" -C "$tmp"
    [ -f "$tmp/pawpulse" ] || die "the archive does not contain pawpulse" "压缩包里没有 pawpulse"
    chmod 755 "$tmp/pawpulse"

    # 先放到目标旁边再 mv：升级时不会覆盖正在运行的二进制。
    dest="$bin_dir/pawpulse"
    if [ -w "$bin_dir" ]; then
        cp "$tmp/pawpulse" "$dest.new"
        mv -f "$dest.new" "$dest"
    else
        say "$(msg "Writing to $bin_dir requires root" "写入 $bin_dir 需要 root 权限")"
        as_root mkdir -p "$bin_dir"
        as_root cp "$tmp/pawpulse" "$dest.new"
        as_root mv -f "$dest.new" "$dest"
    fi
    say "$(msg "Installed $("$dest" --version) to $dest" "已安装 $("$dest" --version) 到 $dest")"

    # 记下界面语言。写全机设置需要 root（守护进程和面板也读它）；不是 root 且不装服务时，
    # 让 pawpulse 自己决定写到哪里（没有权限就写当前用户的设置）。
    if [ -n "$lang" ]; then
        if [ "$(id -u)" -eq 0 ] || [ -n "$cluster" ]; then
            as_root "$dest" set language "$lang"
        else
            "$dest" set language "$lang"
        fi
    fi

    if [ -n "$cluster" ]; then
        set -- service install --cluster "$cluster"
        [ -z "$node_name" ] || set -- "$@" --node-name "$node_name"
        [ -z "$kubeconfig" ] || set -- "$@" --kubeconfig "$kubeconfig"
        as_root "$dest" "$@"
    elif [ "$os" = "linux" ]; then
        say ""
        say "$(msg "Next (on a cluster node): sudo pawpulse service install --cluster <name>" "下一步（在集群节点上）：sudo pawpulse service install --cluster <集群名>")"
        say "$(msg "Or just run pawpulse to open the home screen." "或者直接运行 pawpulse 打开首页。")"
    else
        say ""
        say "$(msg "Run pawpulse to open the home screen, or pawpulse discover to choose the Services to monitor." "运行 pawpulse 打开首页，或 pawpulse discover 选择要监控的服务。")"
    fi
}

# 整个脚本下载完才执行：管道中途断开时不会跑半截。
main "$@"

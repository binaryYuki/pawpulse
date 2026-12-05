#!/bin/sh
# 用 deploy/host/rbac.yaml 创建的只读 ServiceAccount 生成一份 kubeconfig，输出到 stdout。
#
#   kubectl apply -f deploy/host/rbac.yaml
#   scripts/host-kubeconfig.sh [apiserver 地址] > kubeconfig
#
# apiserver 地址缺省取当前 kubectl context 的。注意它必须是**节点上**能访问的地址：
#   k3s server 节点   https://127.0.0.1:6443
#   k3s agent 节点    https://127.0.0.1:6444（agent 自带的本地负载均衡）
# 输出里有 token，等同于密钥：拷到节点后权限设为 0600，本地副本用完删除。

set -eu
# 输出通常被重定向到文件，里面有 token：让这个文件一创建就只有自己能读。
umask 077

# msg <英文> <中文>：提示语言跟随 PAWPULSE_LANG（缺省英文）。
msg() {
    case "${PAWPULSE_LANG:-}" in
        cn | zh*) printf '%s\n' "$2" ;;
        *) printf '%s\n' "$1" ;;
    esac
}

NAMESPACE="pawpulse"
SECRET="pawpulse-host-token"

server="${1:-$(kubectl config view --minify -o jsonpath='{.clusters[0].cluster.server}')}"
[ -n "$server" ] || {
    msg "cannot determine the apiserver address; pass it as the first argument" \
        "无法确定 apiserver 地址，请作为第一个参数传入" >&2
    exit 1
}

ca=$(kubectl -n "$NAMESPACE" get secret "$SECRET" -o jsonpath='{.data.ca\.crt}')
token=$(kubectl -n "$NAMESPACE" get secret "$SECRET" -o jsonpath='{.data.token}' | base64 -d)
if [ -z "$ca" ] || [ -z "$token" ]; then
    msg "Secret $NAMESPACE/$SECRET has no token yet; run kubectl apply -f deploy/host/rbac.yaml first" \
        "Secret $NAMESPACE/$SECRET 里还没有 token，先执行 kubectl apply -f deploy/host/rbac.yaml" >&2
    exit 1
fi

cat <<KUBECONFIG
apiVersion: v1
kind: Config
current-context: pawpulse
clusters:
  - name: cluster
    cluster:
      server: $server
      certificate-authority-data: $ca
users:
  - name: pawpulse-host
    user:
      token: $token
contexts:
  - name: pawpulse
    context:
      cluster: cluster
      user: pawpulse-host
KUBECONFIG

# syntax=docker/dockerfile:1.7
#
# pawpulse 多架构静态镜像。
#
# 交叉编译方案：cargo-zigbuild（zig 当 C 工具链）。
# - 构建阶段固定跑在构建机原生架构（$BUILDPLATFORM），目标架构由 $TARGETARCH 决定，
#   因此 arm64 / amd64 两个镜像都不依赖 QEMU 模拟编译，速度和缓存命中都更好。
# - rustls 默认的 aws-lc-rs provider 含 C 代码，交叉到 musl 需要 C 工具链和 cmake；
#   zig cc 自带各目标的 musl libc 头文件与链接器，省去单独安装交叉 gcc。
#
# 本地构建：docker buildx build --platform linux/arm64,linux/amd64 -t pawpulse:dev .

ARG RUST_VERSION=1.94.1

FROM --platform=$BUILDPLATFORM rust:${RUST_VERSION}-bookworm AS builder

ARG TARGETARCH
ARG CARGO_ZIGBUILD_VERSION=0.24.1
ARG ZIGLANG_VERSION=0.17.1

# cmake：aws-lc-sys 构建所需；cargo-zigbuild 的 pip 包会连带安装 ziglang。
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake python3-pip ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && pip install --no-cache-dir --break-system-packages \
      "ziglang==${ZIGLANG_VERSION}" "cargo-zigbuild==${CARGO_ZIGBUILD_VERSION}" \
 && rustup target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl

# TARGETARCH -> Rust target triple
RUN case "${TARGETARCH}" in \
      arm64) echo aarch64-unknown-linux-musl > /rust-target ;; \
      amd64) echo x86_64-unknown-linux-musl  > /rust-target ;; \
      *) echo "不支持的架构: ${TARGETARCH}" >&2; exit 1 ;; \
    esac

WORKDIR /src

# 依赖层：只拷 Cargo 清单，用空壳源码预编译全部依赖，源码改动不会使其失效。
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src \
 && echo 'fn main() {}' > src/main.rs \
 && : > src/lib.rs \
 && cargo zigbuild --release --locked --target "$(cat /rust-target)" \
 && rm -rf src

# 业务层
# 面板前端的构建产物提交在仓库里，由 include_bytes! 编进二进制，这里不需要 Node
COPY web/dist ./web/dist
COPY src ./src
RUN touch src/main.rs src/lib.rs \
 && cargo zigbuild --release --locked --target "$(cat /rust-target)" \
 && install -D "target/$(cat /rust-target)/release/pawpulse" /out/pawpulse

# 最终层：scratch + CA 证书（reqwest 的 rustls 使用系统根证书校验 Better Stack / Pulsetic）
FROM scratch
COPY --from=builder /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=builder /out/pawpulse /pawpulse
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
USER 65532:65532
ENTRYPOINT ["/pawpulse"]
CMD ["run"]

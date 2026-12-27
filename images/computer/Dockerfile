# syntax=docker/dockerfile:1
#
# lanting 远程电脑镜像 —— M3：容器内运行 `computerd`（PTY 终端 daemon）。
#
# 构建步骤（在仓库根目录执行）：
#   cargo build -p lanting-computerd --release
#   cp target/release/computerd images/computer/computerd
#   docker build -t lanting-computer:dev images/computer
#
# `computerd` 的二进制名是 `computerd`，由 `lanting-computerd` 包产出；
# 它必须与 Dockerfile 同目录（`images/computer/computerd`）才能被 COPY 进来，
# 该二进制是构建产物，不入库。
#
# 安全基线（**由编排层施加，镜像本身做不到**）：
#   * 容器以非 root 用户 lanting（uid 1000）运行，禁止提权；
#   * rootfs 只读（--read-only），可写路径只有 /workspace 与 /tmp 的挂载卷；
#   * cgroup 限额：CPU / 内存 / pids / 磁盘配额，按 space 计；
#   * 网络默认关闭（--network none），出口走白名单代理（egress 白名单）；
#   * 密钥不落地：真实凭据由宿主机代理注入，容器内只见占位符。
#   这些约束由 `crates/computer` 的 `DockerRuntime` 在创建容器时施加
#   （非 root、只读 rootfs、--network none、cgroup 限额、cap_drop ALL）。
#
# 注意：容器（runc）**不是**模型生成代码的安全边界，正式对外前必须按 M7
#       换成 microVM 隔离。这里的非 root 与只读 rootfs 只是抬高门槛。

FROM debian:bookworm-slim

# 基础工具：agent 的 shell / 文件 / 网络类工具依赖这些命令。
# 只装必需包、不装推荐包，并清掉 apt 列表以缩小镜像、保持可复现。
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        bash \
        ca-certificates \
        chromium \
        coreutils \
        curl \
        fonts-liberation \
        git \
        python3 \
    && rm -rf /var/lib/apt/lists/*

# 非 root 运行用户：uid/gid 固定为 1000，便于宿主机持久卷的属主映射。
RUN groupadd --gid 1000 lanting \
    && useradd --uid 1000 --gid 1000 --create-home --shell /bin/bash lanting

# 工作目录：编排层应把持久卷挂到这里，同时保持 rootfs 只读。
RUN mkdir -p /workspace && chown lanting:lanting /workspace
WORKDIR /workspace

ENV HOME=/home/lanting \
    LANG=C.UTF-8

# 之后的所有指令（含 ENTRYPOINT）都以非 root 身份执行。
USER lanting

# computerd 是跑在远程电脑内部的 daemon：PTY 终端（GET /terminal WebSocket，
# JSON 文本帧协议）+ GET /healthz。默认监听 0.0.0.0:7777，可用
# LANTING_COMPUTERD_ADDR 覆盖（编排层通常把它固定到内网地址）。
COPY computerd /usr/local/bin/computerd
EXPOSE 7777
ENTRYPOINT ["/usr/local/bin/computerd"]

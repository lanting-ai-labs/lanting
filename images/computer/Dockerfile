# syntax=docker/dockerfile:1
#
# lanting 远程电脑镜像 —— M0 只留骨架，真正可用的镜像在 M3（云电脑 MVP）落地。
#
# 构建上下文：images/computer/
#   docker build -t lanting-computer:dev images/computer
#
# 现状：本文件目前能正常构建，但里面没有任何 lanting 专属二进制 ——
#       `computerd`（PTY / fs / exec / 串流 agent）由
#       `cargo build -p computerd --release` 产出，该 crate 到 M3 才存在。
#
# 安全基线（**由编排层施加，镜像本身做不到**）：
#   * 容器以非 root 用户 lanting（uid 1000）运行，禁止提权；
#   * rootfs 只读（--read-only），可写路径只有 /workspace 与 /tmp 的挂载卷；
#   * cgroup 限额：CPU / 内存 / pids / 磁盘配额，按 space 计；
#   * 网络默认关闭（--network none），出口走白名单代理（egress 白名单）；
#   * 密钥不落地：真实凭据由宿主机代理注入，容器内只见占位符。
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
        coreutils \
        curl \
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

# --- M3 时启用 ---------------------------------------------------------------
# computerd 是跑在远程电脑内部的 daemon，负责 PTY / fs / exec 与串流 agent。
# 它由 `cargo build -p computerd --release` 产出，随后拷贝到
# images/computer/computerd 作为构建上下文的一部分，再取消下面两行的注释：
#
#   COPY computerd /usr/local/bin/computerd
#   ENTRYPOINT ["/usr/local/bin/computerd"]
#
# 现在该二进制不存在，所以只保留骨架入口，让镜像可构建、可起容器做连通性验证。
ENTRYPOINT ["/bin/bash", "-lc"]
CMD ["echo 'lanting computer image skeleton: computerd lands in M3' && exec sleep infinity"]

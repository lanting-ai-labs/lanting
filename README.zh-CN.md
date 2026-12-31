[English](README.md) | 简体中文

<p align="center">
  <img src="docs/assets/hero.png" alt="Lanting AI 工作空间界面，展示 Agent 知识检索与可执行的发布准备简报" width="100%">
</p>

# Lanting（兰亭）

**面向团队的开源、可自托管 AI 工作空间。**

Lanting 将多模型对话、Agent、MCP、知识库、长期记忆、远程电脑与审计治理整合到一个
可部署的工作空间中。Rust 服务端与一份 NSH TSX 客户端覆盖桌面、Web 与移动端。

[官网](https://lanting-ai-labs.github.io/lanting/) · [快速开始](#本地开发) · [自托管](docs/selfhosting.md) · [文档](#文档) · [发布版本](https://github.com/lanting-ai-labs/lanting/releases)

[![最新版本](https://img.shields.io/github/v/release/lanting-ai-labs/lanting?display_name=tag&sort=semver)](https://github.com/lanting-ai-labs/lanting/releases/latest)
[![CI](https://github.com/lanting-ai-labs/lanting/actions/workflows/ci.yml/badge.svg)](https://github.com/lanting-ai-labs/lanting/actions/workflows/ci.yml)
[![许可证：MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)

“兰亭”取自王羲之《兰亭集序》。“群贤毕至，少长咸集”对应多人、多 Agent 在同一空间协作；
“仰观宇宙之大，俯察品类之盛”对应在统一工作区中检索知识、调用工具并沉淀可追溯的结果。
品牌与命名原则见 [`docs/brand.md`](docs/brand.md)。

## 核心能力

- **对话与协作**：流式输出、停止生成、多模型选择、分支会话、消息反馈、草稿持久化、
  生成中队列、会话导出；输入框内置 `@智能体`、模型、思考强度和权限模式选择；模型与
  思考强度在同一选择器中展示和配置；工具调用与结果按调用 ID 配对，同一轮连续步骤聚合为
  默认折叠的执行区域，Shell 步骤展示命令、独立输出和成功/失败状态，思考、MCP App、
  来源和审批信息继续保留。
- **命令行客户端**：`lanting-cli` 复用桌面端的服务端配置与系统凭据库，支持流式对话、
  会话、空间、模型、项目、Agent、知识库、文件、任务、画布、MCP/Skill、插件、团队策略、
  连接器、云电脑与浏览器控制、审计，以及覆盖全部网关路由的通用 `api` 子命令。
- **Agent 与工具**：自定义 Agent、版本历史、Agent Store、MCP、Skill、HTTP Actions、
  生命周期 Hooks、子 Agent 团队、预算与级联取消；自定义 Webhook 连接器可将外部数据源
  的 JSON 载荷绑定到指定 Agent 并触发运行；支持请求批准、帮我批准和完全访问三种
  运行级权限模式。完全访问模式配合本机 `computerd` 可直接操作宿主机工作区。
- **模型配置**：团队与个人模型服务配置，支持 Base URL + Token、一键拉取模型、编辑
  上下文窗口/最大输出/多模态/工具/思考等能力；平台模型服务凭据从服务端支持的
  Provider 目录下拉选择；模型选择器统一展示并使用个人、团队与内置模型列表，所有模型
  选择位置均改为从模型配置读取。
- **项目与代码授权**：项目可关联 GitHub/GitLab 仓库地址，桌面端还可绑定仅保存在本机的
  项目文件夹，并在交互式运行中作为本机 `computerd` 的默认工作目录；个人授权页通过
  服务 URL 与 Token 统一管理 GitHub/GitLab。
- **插件扩展**：服务端下发的团队插件、用户自定义 JSON 清单与输入框命令、签名 `.nshpkg`
  扩展包的安装/更新/卸载，以及插件市场地址配置。
- **知识库与记忆**：对象存储上传、文档解析、结构感知分块、pgvector 与全文 RRF 检索、
  引用回链、用户/空间/项目记忆及来源追溯。
- **远程电脑**：Docker 与 Firecracker 运行时、PTY 终端、文件与命令执行、浏览器操作、
  直接浏览器控制面板、出口代理、环境模板、个人密钥库和 VPN 边界；自托管部署也可通过
  本机 `computerd` 挂载宿主机工作区。
- **文件与内容生产**：个人文件库、PDF/Office/音视频理解、图片/视频生成、助手文件产物、
  短期下载票据、可版本化画布、演示文稿、多人协作和公开 Sites。
- **团队治理**：OIDC、SAML、SCIM、PAT、Service Accounts、RBAC、PostgreSQL RLS、
  Legal Hold、合规导出、保留策略、配额、审计与实时 Webhook。
- **多端交付**：桌面、Web、Mobile 共用同一套客户端代码；桌面窗口默认居中并按常见屏幕
  尺寸自适应，关闭最后窗口会退出进程，支持签名包、OTA 与跨平台安装包。

完整能力清单见 [`docs/capabilities.md`](docs/capabilities.md)。

## 架构

```mermaid
flowchart LR
    subgraph clients["NSH 客户端"]
        desktop["Desktop"]
        web["Web"]
        mobile["Mobile"]
    end

    gateway["gateway<br/>HTTP / SSE / WebSocket"]

    subgraph data["数据层"]
        postgres[("PostgreSQL + pgvector")]
        redis[("Redis")]
        s3[("S3 / MinIO")]
    end

    worker["worker<br/>Agent 运行时"]
    computer["远程电脑<br/>computerd"]

    desktop --> gateway
    web --> gateway
    mobile --> gateway
    gateway --> postgres
    gateway --> redis
    gateway --> s3
    gateway --> worker
    worker --> postgres
    worker --> redis
    worker --> s3
    worker --> computer
```

服务端是唯一状态源。REST 管理控制面，SSE 承载 run 事件与断线续传，WebSocket 用于终端、
桌面串流与画布协作。多租户隔离由 PostgreSQL Row Level Security 强制执行，应用角色不能绕过。
详细设计见 [`docs/architecture.md`](docs/architecture.md) 与 [`docs/adr/`](docs/adr/)。

## 仓库结构

```text
.
├── crates/
│   ├── types/       # 共享领域类型与事件协议
│   ├── config/      # 环境变量配置
│   ├── store/       # PostgreSQL 迁移、RLS 与仓储
│   ├── auth/        # OIDC / SAML / PAT / Service Account 认证
│   ├── authz/       # 角色与动作授权
│   ├── provider/    # OpenAI / Anthropic / Gemini / OpenAI-compatible
│   ├── agent/       # run 执行、上下文规划、工具循环与审批
│   ├── knowledge/   # 摄取、分块、嵌入与混合检索
│   ├── tools/       # 内置工具、命令规则与外部集成
│   ├── skills/      # SKILL.md 解析与渐进披露
│   ├── mcp/         # MCP 客户端、资源与提示词桥接
│   ├── computer/    # 远程电脑生命周期与运行时
│   ├── computerd/   # 远程电脑内 PTY / fs / exec / browser daemon
│   ├── gateway/     # NSH 网关与 API
│   ├── server/      # API 服务入口
│   └── worker/      # run、摄取、摘要、审计外送与清理
├── apps/client/     # NSH 三端客户端
├── images/          # 远程电脑、出口代理、VPN 与串流镜像
├── scripts/         # 构建、发布与部署脚本
├── packages/schema/ # Rust 领域类型生成的 TypeScript 契约
├── deploy/          # Docker Compose 与 Helm
└── docs/            # 架构、能力、品牌、部署与安全文档
```

## 本地开发

### 1. 启动依赖

```bash
docker compose -f deploy/docker-compose.yml up -d
```

容器会按顺序初始化 PostgreSQL 角色、执行 `crates/store/migrations/*.sql` 并授权应用角色。

### 2. 配置环境

```bash
export LANTING_DATABASE_URL='postgres://lanting_app:lanting_app_dev_changeme@localhost:5432/lanting'
export LANTING_REDIS_URL='redis://localhost:6379'
export LANTING_DEV_TOKEN='dev-token'
export LANTING_MASTER_KEY="$(openssl rand -hex 32)"
```

`LANTING_DATABASE_URL` 必须使用受 RLS 约束的应用角色。`LANTING_MASTER_KEY` 只通过环境变量注入，
不要写入仓库；未配置时模型服务密钥与模型配置无法保存。模型服务地址、Token、模型清单和
工作区功能模型只在设置页配置，不再从部署环境变量读取。

### 3. 启动服务端

```bash
cargo run -p lanting-server
cargo run -p lanting-worker
cargo run -p lanting-computerd
```

### 4. 启动客户端

```bash
mise x nsh@0.11.1 -- nsh run apps/client --target linux
```

其他目标包括 `web`、`macos`、`windows`、`ios` 与 `android`。详见
[`apps/client/README.md`](apps/client/README.md)。

## 构建与发布

Rust workspace：

```bash
cargo build --workspace --release
cargo test --workspace
cargo clippy --all-targets -- -D warnings
```

客户端安装包：

```bash
LANTING_ALLOW_UNSIGNED=1 scripts/build-client-release.sh linux web
```

产物写入 `dist/client`。Linux 本地安装可使用：

```bash
scripts/install-client-linux.sh
```

推送符合 `vMAJOR.MINOR.PATCH[-prerelease]` 的 tag 会触发统一发布流程，自动构建服务端
工具包、GHCR 镜像、Linux/macOS/Windows 独立 `lanting-cli` 归档、桌面、Web 与移动端
安装包，生成 OTA 清单、校验文件和 GitHub Release。
完整流程与手动重跑方式见 [`docs/deployment.md`](docs/deployment.md)。

## 自托管

单机团队版使用仓库根目录的 `Dockerfile` 与 `deploy/compose.yaml`：

```bash
scripts/selfhost-env.sh deploy/selfhost.env
# 编辑 deploy/selfhost.env：填写管理员邮箱/初始密码，以及可选的 OIDC
docker compose --env-file deploy/selfhost.env -f deploy/compose.yaml up -d
docker compose --env-file deploy/selfhost.env -f deploy/compose.yaml \
  --profile bootstrap run --rm bootstrap
```

镜像同时包含 `lanting-server`、`lanting-worker`、`lanting-migrate`、`lanting-bootstrap`
和 NSH Web 客户端。OIDC、SAML、备份恢复与升级说明见
[`docs/selfhosting.md`](docs/selfhosting.md)。

自部署首次登录使用 `LANTING_ADMIN_EMAIL` / `LANTING_ADMIN_PASSWORD`。客户端会先要求修改
初始密码并完成工作区初始化；桌面客户端的服务端地址保存在独立的
`~/.config/lanting/client.json`（macOS/Windows 使用各自的应用配置目录），可在登录页或
设置 → 服务端中随时修改，无需重新编译。

登录页同时支持平台账号密码登录与 OIDC / SAML / 自定义 OAuth 登录；服务端配置了 OIDC
时仍可保留平台账号入口。自部署初始化后可在设置 → 服务端维护 OIDC / SAML 登录参数。

若希望“完全访问”模式直接操作宿主机，在运行 Podman/Docker 栈之前先构建并安装本机
`computerd`：

```bash
cargo build --release -p lanting-computerd
scripts/install-local-computerd.sh
```

安装脚本会生成 bearer token、写入 `~/.config/lanting/selfhost.env`，并以 systemd 用户服务
启动 `lanting-computerd`。daemon 默认监听 `0.0.0.0:7777`、工作区为 `$HOME`，因为 rootless
Podman 需要通过 `host.containers.internal` 访问宿主机。请用防火墙限制 7777 端口只对容器
网桥或本机开放；`LANTING_COMPUTERD_WORKSPACE` 可收紧可访问目录。

## 安全与合规

- 所有租户表启用并强制 PostgreSQL RLS；应用连接角色不是表所有者且无 `BYPASSRLS`。
- 模型服务密钥与模型配置 Token、PAT、OAuth Token、Webhook 密钥与环境密钥加密保存；
  接口只返回脱敏元数据。
- 模型生成的命令与写操作按工具策略进入人工审批；远程电脑默认无公网，出口由代理白名单控制。
- 支持 Legal Hold、合规检索与导出、审计外送、工作区 IP 允许列表、已验证域名和会话锁定。

上线前检查 [`docs/security-checklist.md`](docs/security-checklist.md)。

## 文档

- [`docs/brand.md`](docs/brand.md)：Lanting 名称、含义与设计原则
- [`docs/capabilities.md`](docs/capabilities.md)：完整能力手册
- [`docs/cli.md`](docs/cli.md)：CLI 安装、命令、流式对话与脚本化用法
- [`docs/architecture.md`](docs/architecture.md)：系统架构、数据模型与 API
- [`docs/selfhosting.md`](docs/selfhosting.md)：单机与团队自托管
- [`docs/deployment.md`](docs/deployment.md)：生产部署与升级
- [`docs/security-checklist.md`](docs/security-checklist.md)：安全基线
- [`docs/dependency-policy.md`](docs/dependency-policy.md)：依赖与许可证策略
- [`docs/adr/`](docs/adr/)：架构决策记录

## 许可证

MIT，见 [LICENSE](LICENSE)。

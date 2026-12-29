# lanting

类 ChatGPT 的开源平台：Rust workspace 实现的服务端 + NSH 客户端，支持会话、工具调用与远程电脑接入。

## 架构

```mermaid
flowchart LR
    subgraph clients["NSH 三端"]
        cli["NSH CLI"]
        desktop["NSH Desktop"]
        mobile["NSH Mobile"]
    end

    gateway["gateway<br/>HTTP / SSE"]

    subgraph data["数据层"]
        postgres[("PostgreSQL")]
        redis[("Redis")]
        s3[("S3 / 对象存储")]
    end

    worker["worker<br/>agent 运行时"]
    computer["远程电脑<br/>工具执行环境"]

    cli --> gateway
    desktop --> gateway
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

## 目录结构

```
.
├── crates/
│   ├── types/      # 共享领域类型（ID、消息、运行事件），跨 crate 契约
│   ├── config/     # 环境变量驱动的配置
│   ├── store/      # 持久化层与 SQL 迁移（migrations/）
│   ├── auth/       # 认证（OIDC / JWT）
│   ├── authz/      # 授权（租户 / 空间 / 项目权限）
│   ├── provider/   # 上游模型提供方适配
│   ├── agent/      # agent 运行时（运行循环、工具调用、审批）
│   ├── knowledge/  # 知识库摄取、分块、嵌入与混合检索
│   ├── tools/      # 工具规范、审批策略与远程电脑工具
│   ├── skills/     # SKILL.md 解析与渐进披露
│   ├── mcp/        # MCP stdio/HTTP 客户端与工具命名空间桥接
│   ├── computer/   # 云电脑生命周期、配额与 Docker 运行时
│   ├── computerd/  # 云电脑容器内的 PTY 终端 daemon
│   ├── gateway/    # NSH 网关（HTTP / SSE / WebSocket）
│   ├── server/     # 服务端可执行入口
│   └── worker/     # 后台 worker 可执行入口
├── apps/client/    # NSH 三端客户端
├── images/computer/ # 云电脑镜像构建文件
├── images/computer-selkies/ # M7 桌面串流镜像边界
├── scripts/        # 构建与发布脚本
├── packages/schema/ # 从 crates/types 生成的 TypeScript 契约
├── deploy/helm/lanting/ # API/worker 生产部署 chart
├── Cargo.toml      # workspace 清单与统一依赖版本
├── justfile        # 与 Makefile 等价的快捷任务入口
├── deny.toml       # 依赖许可证允许清单（ADR 0005 的门禁）
├── Makefile        # fmt / lint / test / build / check
└── .github/workflows/ci.yml
```

## 快速开始

下面四步在本地从零跑到客户端发消息。所有口令都是明显的占位值，**仅本地开发**。

1. 起依赖（Postgres + Redis + MinIO）：

```bash
docker compose -f deploy/docker-compose.yml up -d
```

容器首次初始化时按 `00-bootstrap_roles.sql` → `crates/store/migrations/*.sql`
（按文件名顺序，当前至 `0034_task_schedules.sql`）→
`99-grants.sql` 的顺序建角色、建表（含 RLS 策略）、授权。迁移目录是整目录挂载，
新增迁移会自动被带上。

2. 导出连接配置（`crates/config` 的默认值就是前两条，写出来是为了看清连的是谁）：

```bash
export LANTING_DATABASE_URL='postgres://lanting_app:lanting_app_dev_changeme@localhost:5432/lanting'
export LANTING_REDIS_URL='redis://localhost:6379'
export LANTING_DEV_TOKEN='dev-token'

# 可选（M1）：BYOK 主密钥。32 字节，用 openssl 现生成一个，只放在本地环境里
export LANTING_MASTER_KEY="$(openssl rand -hex 32)"
# 可选（M1）：每个 space 每 UTC 日的 run 上限；不设或 0 表示不限
export LANTING_QUOTA_MAX_RUNS_PER_DAY=0
# 可选（M3）：每个 space 同时存活的云电脑上限，默认 2
export LANTING_MAX_COMPUTERS_PER_SPACE=2
# 可选（M3）：网关连接 computerd 的 WebSocket 地址；{computer_id} 会替换成电脑 id
export LANTING_COMPUTERD_URL='ws://127.0.0.1:7777/terminal'
# 可选（M3）：网关 exec/fs 与 worker Command Hook 的 HTTP 地址，以及 daemon 工作区根目录
export LANTING_COMPUTERD_HTTP_URL='http://127.0.0.1:7777'
export LANTING_COMPUTERD_WORKSPACE='.'
# 可选（OIDC）：同时设置 issuer 与 audience 后关闭 dev token，改用 JWT + JWKS
# export LANTING_OIDC_ISSUER='http://localhost:8081'
# export LANTING_OIDC_AUDIENCE='lanting'
# export LANTING_OIDC_JWKS_URL='http://localhost:8081/oauth/v2/keys'
# 可选：每用户网关令牌桶，默认 50 req/s、burst 100
# export LANTING_RATE_LIMIT_RPS=50
# export LANTING_RATE_LIMIT_BURST=100
# export LANTING_TRUSTED_PROXY_CIDRS=10.0.0.0/8,192.168.0.0/16
# 可选：从目录导入 SKILL.md；或配置 HTTP MCP server 数组
# export LANTING_SKILLS_DIR='./skills'
# export LANTING_MCP_SERVERS='[{"name":"docs","url":"https://mcp.lanting.example/mcp"}]'
# 可选：云电脑运行时（docker 默认，microvm 启用 Firecracker）
# export LANTING_COMPUTER_RUNTIME=microvm
# export LANTING_FIRECRACKER_KERNEL=/var/lib/lanting/vmlinux
# export LANTING_FIRECRACKER_ROOTFS=/var/lib/lanting/rootfs.ext4
# 可选：一个 worker 处理的租户 UUID（逗号分隔）；不设时使用 dev principal 的租户
# export LANTING_WORKER_TENANT_IDS='tenant-a-uuid,tenant-b-uuid'
# 可选：目录外模型选择 provider；已知模型自动按目录选择
# export LANTING_DEFAULT_PROVIDER=openai
# 可选：space 没有 BYOK 时使用的部署级 provider 凭据
# export LANTING_ANTHROPIC_API_KEY='...'
# export LANTING_GEMINI_API_KEY='...'
# export LANTING_OPENAI_COMPAT_API_KEY='...'
# export LANTING_OPENAI_COMPAT_BASE_URL='http://localhost:11434/v1'
# 可选：Selkies 串流 sidecar 地址
# export LANTING_STREAM_URL='ws://127.0.0.1:8082/stream'
```

`LANTING_DATABASE_URL` 必须用应用角色 `lanting_app`：`lanting` 是集群超级用户，超级用户
会绕过 RLS，租户隔离会静默失效。`LANTING_DEV_TOKEN` 是 M0 的 dev bearer token
（默认 `dev-token`）；同时配置 OIDC issuer 与 audience 后会自动切换为 JWT + JWKS 校验。
客户端在设置页配置 issuer/client_id 后通过系统浏览器 + PKCE 登录：桌面使用
RFC 8252 loopback，移动/Web 使用 `lanting://auth/callback`。

`LANTING_MASTER_KEY` **不要写进仓库、不要复用别人生成的**：用 `openssl rand -hex 32`
（或 `openssl rand -base64 32`）自己生成 32 字节，只通过环境变量注入。不设它时服务照常
启动，但 **BYOK 被禁用**——`POST /credentials` 返回 `503 byok_disabled`，而不是把 API key
明文存表。换了主密钥，已存的凭据就无法解密，需要用户重新录入。

3. 起服务端、worker 与本地终端 daemon（各占一个终端；云电脑功能可选）：

```bash
cargo run -p lanting-server
cargo run -p lanting-worker
cargo run -p lanting-computerd
```

未配置 `LANTING_OPENAI_API_KEY` 时 worker 用离线 mock provider，run 会返回一条占位
回复，整条链路（入队 → SSE → 落库）不需要外网即可跑通。

4. 起客户端：

```bash
mise x nsh@0.10.0 -- nsh run apps/client --target macos
```

`nsh` 需通过 `mise x nsh@0.10.0 --` 调用；其它目标（`web` / `windows` / `linux` /
`ios` / `android`）同理，详见 `apps/client/README.md`。

## 自托管团队部署

单机团队版使用仓库根目录的 `Dockerfile` 和 `deploy/compose.yaml`：

```bash
scripts/selfhost-env.sh deploy/selfhost.env
# 编辑 deploy/selfhost.env，至少填写 OIDC 配置与 owner 邮箱
docker compose --env-file deploy/selfhost.env -f deploy/compose.yaml up -d
docker compose --env-file deploy/selfhost.env -f deploy/compose.yaml \
  --profile bootstrap run --rm bootstrap
```

镜像同时包含 `lanting-server`、`lanting-worker`、`lanting-migrate`、`lanting-bootstrap`
和 NSH Web 客户端；网关在 `/` 提供静态 Web，在 `/auth/config`、`/me`、`/spaces`、
`/members`、`/invitations` 提供团队引导 API。完整步骤、OIDC claim 要求、备份恢复
与升级见 [`docs/selfhosting.md`](docs/selfhosting.md)。

常用开发命令（或直接 `make <target>`）：

```bash
cargo test --workspace
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo build --workspace
```

没有数据库时 `crates/store` 的集成测试会打印跳过提示并返回，`cargo test` 保持
绿色；要跑真实的 RLS 探针，见 `crates/store/tests/rls_isolation.rs` 顶部注释
（`LANTING_TEST_DATABASE_URL` + `LANTING_TEST_APP_DATABASE_URL`）。

## 配置

`crates/config` 从环境变量读取配置，未设置时使用本地开发默认值，不包含任何密钥字面量。
可用变量：`LANTING_DATABASE_URL`、`LANTING_REDIS_URL`、`LANTING_BIND_ADDR`、`LANTING_OIDC_ISSUER`、
`LANTING_OIDC_AUDIENCE`、`LANTING_S3_ENDPOINT`、`LANTING_S3_REGION`、`LANTING_S3_BUCKET`、
`LANTING_S3_ACCESS_KEY`、`LANTING_S3_SECRET_KEY`、`LANTING_LOG_LEVEL`。

`crates/auth` 另外读取 dev 登录变量：`LANTING_DEV_TOKEN`（默认 `dev-token`）、
`LANTING_DEV_TENANT_ID` / `LANTING_DEV_SPACE_ID` / `LANTING_DEV_USER_ID`（缺省由 token
确定性派生）、`LANTING_DEV_ROLE`（默认 `owner`）。worker 按模型选择 provider；没有
space BYOK 时分别回退到 `LANTING_OPENAI_API_KEY`、`LANTING_ANTHROPIC_API_KEY`、
`LANTING_GEMINI_API_KEY` 或 `LANTING_OPENAI_COMPAT_API_KEY`（及各自的 `*_BASE_URL`）。

M1/M3 新增的变量由各自的 crate 直接读（不在 `crates/config` 里）：

| 变量 | 读取方 | 语义 |
|---|---|---|
| `LANTING_MASTER_KEY` | `crates/store`（`crypto`） | BYOK 主密钥，32 字节，写成 64 位 hex 或 base64。用 `openssl rand -hex 32` 生成，只通过环境变量注入。缺失或格式非法时 **BYOK 被禁用** |
| `LANTING_QUOTA_MAX_RUNS_PER_DAY` | `crates/agent`（`quota`），网关与 worker 都读 | 每个 space 每个 UTC 日允许的 run 数；不设或 `0` 表示不限（默认）。超限时 `POST /sessions/{id}/runs` 返回 `429 quota_exceeded` |
| `LANTING_DEFAULT_MODEL` | `crates/server` | 新建 run 使用的模型，缺省 `mock-model` |
| `LANTING_WORKER_TENANT_IDS` | `crates/worker` | 逗号分隔的租户 UUID；worker 按轮询顺序处理所有列出的租户。未设置时沿用 dev principal 的租户 |
| `LANTING_DEFAULT_PROVIDER` | `crates/worker`、`crates/gateway` | 模型不在目录中时使用的 provider；已知模型自动按目录选择，网关 Agent Builder 草稿也使用该回退 |
| `LANTING_OPENAI_API_KEY` / `LANTING_OPENAI_BASE_URL` | `crates/worker`、`crates/gateway` | worker 的 OpenAI 聊天/摄取与嵌入、网关知识库嵌入、语音与 Agent Builder 草稿；space BYOK 优先于部署级 key |
| `LANTING_ANTHROPIC_API_KEY` / `LANTING_ANTHROPIC_BASE_URL`、`LANTING_GEMINI_API_KEY` / `LANTING_GEMINI_BASE_URL`、`LANTING_OPENAI_COMPAT_API_KEY` / `LANTING_OPENAI_COMPAT_BASE_URL` | `crates/worker`、`crates/gateway` | 对应 provider 的部署级默认凭据与可选 base URL；worker 运行和网关 Agent Builder 草稿在 space 没有 BYOK 时使用 |
| `LANTING_MAX_COMPUTERS_PER_SPACE` | `crates/computer` | 每个 space 同时存活的云电脑上限，默认 `2`；超限时 `POST /computers` 返回 `409 computer_quota_exceeded` |
| `LANTING_COMPUTERD_ADDR` | `crates/computerd` | daemon 监听地址，默认 `0.0.0.0:7777` |
| `LANTING_COMPUTERD_URL` | `crates/gateway` | 网关连接 `computerd` 的 WebSocket URL，默认 `ws://127.0.0.1:7777/terminal`；URL 里的 `{computer_id}` 会替换成电脑 id |
| `LANTING_COMPUTERD_HTTP_URL` | `crates/gateway`、`crates/worker` | 网关调用 `exec/fs`、worker 执行 Command Hook 的 HTTP URL，默认 `http://127.0.0.1:7777`；支持 `{computer_id}` 模板 |
| `LANTING_COMPUTERD_WORKSPACE` | `crates/computerd` | 文件与命令操作的工作区根目录；容器内默认 `/workspace`，本机调试回退到当前目录 |
| `LANTING_OIDC_ISSUER` / `LANTING_OIDC_AUDIENCE` / `LANTING_OIDC_JWKS_URL` | `crates/auth` | 同时配置 issuer 与 audience 后启用 OIDC JWT 校验；JWKS 缓存 5 分钟。token 需要 `sub`、`email`，多租户时再提供 `tenant_id`；`space_id`/`role` 由数据库 membership 解析，不信任令牌中的这两个值 |
| `LANTING_OIDC_CLIENT_ID` | `crates/auth` | 客户端自动发现使用的公开 OIDC client id，默认 `lanting-client` |
| `LANTING_DEFAULT_TENANT_ID` | `crates/auth` | 单租户部署的兜底 tenant UUID；多租户 IdP 仍可在 access token 中提供 `tenant_id` |
| `LANTING_WEB_DIR` | `crates/gateway` | 可选的 NSH Web 静态目录；应用镜像默认 `/usr/share/lanting/web` |
| `LANTING_EXPERIMENTAL_FEATURES` | `crates/gateway` | 是否在 `/auth/config` 中向客户端开放云电脑与 Agent 团队入口；Compose 自托管默认 `false` |
| `LANTING_BOOTSTRAP_*` | `lanting-bootstrap` | 首次安装时创建租户、默认空间和 owner 邀请；不设置时不参与普通 server/worker 启动 |
| `LANTING_MAX_CONCURRENT_RUNS` | worker | 同时执行的 run 数（至少 2，保证父 run 等待子 run 时不会自锁） |
| `LANTING_COMPUTER_RUNTIME` | `crates/computer` | `docker`（默认）或 `microvm` / `firecracker` |
| `LANTING_FIRECRACKER_*` | `crates/computer` | Firecracker 二进制、kernel、rootfs 与 VM 工作目录 |
| `LANTING_MCP_SERVERS` | worker | 兼容旧部署的环境变量 MCP 列表；持久化注册优先从 `mcp_servers` 加载 |
| `LANTING_GITHUB_API_URL` | gateway / worker | GitHub REST API 基址，缺省 `https://api.github.com`；可指向 GitHub Enterprise 或测试端点 |
| `LANTING_SKILLS_DIR` | worker | 额外本地 Skill 仓库；持久化 Skill 也会自动加载 |
| `LANTING_RATE_LIMIT_RPS` / `LANTING_RATE_LIMIT_BURST` | `crates/gateway` | 每用户令牌桶的持续速率与突发容量，默认 `50` / `100`；超限返回 `429 rate_limited` |
| `LANTING_TRUSTED_PROXY_CIDRS` | `crates/gateway` | 可信反向代理 CIDR，逗号分隔；只有这些代理的 `X-Forwarded-For` 会被采用，未配置时使用 TCP 直连对端 |
| `LANTING_DOH_URL` | `crates/gateway` | 发布者域名验证使用的 DNS-over-HTTPS JSON 端点，默认 `https://cloudflare-dns.com/dns-query` |
| `LANTING_SEARXNG_URL` | `crates/worker` / `crates/tools` | 配置后向模型暴露 `web_search`，通过 SearXNG JSON API 搜索公开网页 |
| `LANTING_WEB_FETCH_HOSTS` | `crates/worker` / `crates/tools` | 逗号分隔的主机白名单；配置后暴露 `web_fetch`，支持精确主机与子域，响应限制 512 KB / 20k 字符 |

### 仓库指令

- `LANTING_PROJECT_DOC_FALLBACK_FILENAMES`：逗号分隔的备用文件名，在
  `AGENTS.override.md` 与 `AGENTS.md` 之后检查；拒绝路径分隔符和 `..`，最多 16 项。
- `LANTING_PROJECT_DOC_MAX_BYTES`：仓库指令最大字节数，默认 `32768`，允许 `1–262144`；
  超长内容按 UTF-8 边界截断。

### BYOK 凭据与 `503 byok_disabled`

`POST /credentials` 把 API key 用 ChaCha20-Poly1305 加密后只存密文（见
`docs/adr/0007-byok-credential-encryption.md`），密钥来自 `LANTING_MASTER_KEY`。
**没有配主密钥时 BYOK 是关闭状态**：`POST /credentials` 返回
`503 byok_disabled`，`GET /credentials` 仍可查询但不会有新凭据写入，绝不退回明文存储。
要让 BYOK 可用，先在启动服务端前导出主密钥：

```bash
export LANTING_MASTER_KEY="$(openssl rand -hex 32)"   # 本地开发用；生产走密钥管理
```

换主密钥等于让已存凭据全部失效（旧密文解不开），需要用户重新录入；本地数据卷里
的密文不会自动迁移。

### 每日 run 配额

`LANTING_QUOTA_MAX_RUNS_PER_DAY` 的口径是**每个 space 每个 UTC 日**的 run 数，直接数
`usage_records` 里当天的 `COUNT(DISTINCT run_id)`（`GET /usage` 的求和读的是同一张表）。
网关在建 run 之前查一次并回 `429 quota_exceeded`，worker 在领取下一个 run 之前再查
一次。计数只统计已经跑完并落库的 run，所以并发高峰期允许短时间轻微超出，详见
`docs/adr/0008-run-quota.md`。

设置 → 用量展示 `GET /usage/breakdown` 的聚合结果，可按近 7/30 天查看总量以及按
provider/model、UTC 日期和会话创建者拆分的 token 与 run 数。
设置 → 审计支持按 action 过滤并将审计事件导出为 JSON/CSV 后复制。

### 云电脑与终端

云电脑是租户和空间内的一等对象，生命周期为 `provisioning → ready → idle →
suspended → destroyed`。删除会停止容器但保留工作卷，重复删除保持幂等。网关提供
`/computers` 的创建、查询、删除，以及 `/computers/{id}/terminal` 的 WebSocket
终端透传。

Cloud Environments：`/environments` 保存可复用的非密钥环境配置，包括镜像、vCPU、内存、
install script、start script、最多 64 项非敏感环境变量、最多 32 个必需密钥名、发布状态和
`private` / `space` 可见范围，以及最多 64 个 `allowed_hosts` 出站域名模式。owner/admin 可查看
并管理全部配置，普通成员可管理自己的配置并使用已发布到空间的配置。`network_secrets` 是
`required_secrets` 的子集，只以 `NAME=placeholder:NAME` 注入容器，真实值由 egress proxy 经
签名令牌向网关 broker 获取并在明文 HTTP 头中代换；HTTPS 因端到端加密不做头代换。个人密钥通过
`/me/environment-secrets` 使用 `LANTING_MASTER_KEY` 加密保存，接口只返回名称和时间；共享
环境只声明 `required_secrets`，创建云电脑时仅解析调用者自己的密钥并注入其容器。
`POST /computers` 传入 `environment_id` 时会继承镜像、资源规格、环境变量和出站白名单，并在
新电脑 ready 后依次执行 install/start 脚本；缺少个人密钥返回 `409 missing_environment_secrets`，
脚本失败返回 `502 environment_setup_failed` 并删除刚创建的电脑。非空 `allowed_hosts` 会由
Docker runtime 使用 `LANTING_EGRESS_POLICY_SECRET` 签成绑定 computer ID 的代理令牌，egress
proxy 验签后只放行该环境的域名，并默认拒绝解析到私网、回环或链路本地地址的目标；代理和
runtime 必须共享 `LANTING_EGRESS_POLICY_SECRET`，并配置
`LANTING_COMPUTER_EGRESS_NETWORK` 与 `LANTING_COMPUTER_EGRESS_PROXY_URL`。代理通过
`LANTING_CREDENTIAL_BROKER_URL` 调用网关的 `POST /internal/egress/credentials`，该入口只接受
有效 HMAC 策略令牌和代理专属 Bearer 密钥，并返回 `Cache-Control: no-store`；容器只能看到
占位符和签名令牌，不能直接读取 broker 结果。配置 `vpn_secret` 时，runtime 为每台云电脑启动
独立 WireGuard egress sidecar（`LANTING_COMPUTER_VPN_IMAGE`，需要 `/dev/net/tun` 与
`NET_ADMIN`），工作负载只连接 sidecar 的签名策略代理，拿不到 WireGuard 配置；microVM runtime
会明确拒绝尚未支持的 VPN sidecar 组合。

`computerd` 是运行在云电脑镜像里的 PTY daemon，默认只提供 `/healthz` 与
`/terminal`。构建镜像前先把二进制复制到镜像目录（该构建产物已加入 `.gitignore`）：

```bash
cargo build -p lanting-computerd --release
cp target/release/computerd images/computer/computerd
docker build -t lanting-computer:dev images/computer
```

容器默认施加非 root、只读 rootfs、无网络、cgroup 限额、`cap_drop ALL` 与
`no-new-privileges`。容器不是强安全边界，正式处理不可信代码前仍需按
`docs/adr/0010-remote-computer.md` 切换到 microVM 隔离。

Agent 工具循环会向模型暴露 `computer_exec`、`computer_fs` 与 `browser`。`browser`
在云电脑内懒启动无头 Chromium，通过 CDP 打开页面、读取带 `ref` 的交互元素快照、点击、
输入、按键、滚动、前进后退并截图；需要审批的调用写入
`tool_approvals` 后进入 `waiting_approval`，客户端在对话页批准或拒绝后继续执行；
工具循环与工具调用数量均有硬预算，超限以 `budget_exceeded` 收尾。

知识库支持 `POST /documents/uploads` 生成 S3 SigV4 预签名 PUT URL，再以
`object_key` 登记文档；worker 下载对象并提取 PDF、DOCX、PPTX、XLSX、HTML 或纯文本，
随后进入分块、嵌入和 RRF 检索。`GET /chunks/{id}` 返回命中片段的原文位置与文本。

M4 工具能力：`/mcp-servers` 与 `/skills` 提供 space 级持久化管理和 UI；
HTTP/stdio MCP、工具白名单与审批策略由 worker 加载，工具名为
`mcp:<server>:<tool>`。HTTP MCP 可启用 OAuth：自动发现授权服务器、动态注册客户端、
PKCE 授权回调、加密保存 access/refresh token，worker 到期前自动刷新。同一用户可为同一
Server 连接多个命名账号、设置默认账号并单独断开；对话页“连接器”面板或 run 的
`mcp_accounts` 可选择本次使用的账号，worker 按 run 隔离工具缓存。设置页可新增账号、
切换默认、单独断开并刷新授权状态。MCP 工具结果中的 `structuredContent`、资源链接与图片块会被保留；
声明 `_meta.ui.resourceUri` 的工具会读取 `text/html;profile=mcp-app` 资源并在沙箱 WebView 中
完成 MCP Apps 握手、注入工具输入/结果和渲染 Widget；Widget 发起的 `tools/call` 经
`POST /mcp-apps/call` 由网关按 Server allowlist、审批策略与当前用户 OAuth/Bearer 执行；
`ask` 策略会先在宿主弹出确认对话框，`deny` 始终拒绝。
客户端工具卡片仍可展开查看结构化字段并打开资源。Skill 支持 Git 仓库/单个 `SKILL.md` 导入、渐进披露
`skill_load`、可视化编辑名称/描述/版本/指令正文/启停状态和签名 UI 扩展包；网关 `POST /mcp`
提供外部 JSON-RPC MCP 入口。
MCP 连接器同时发现 resources、resource templates 与 prompts，模型可通过
`mcp:<server>:resources` / `mcp:<server>:prompts` 列出并读取服务端公开内容；未实现这些可选能力的服务器仍可正常使用工具。

GitHub / Codex 工作流：设置 → 工具可连接 GitHub Personal Access Token；网关通过 GitHub
`/user` 验证账号，令牌用主密钥加密并按用户/空间隔离。worker 为 run 发起者注册
`github_read`（仓库搜索、分支、Issue、PR、变更文件与源码读取）和需审批的 `github_write`
（创建分支、原子多文件提交、创建/更新单文件、创建 PR、评论），Coding Agent 模板默认启用这两个工具，
支持从仓库理解、改代码到提交 PR 的完整工作流。

仓库指令：每次 run 启动前，worker 从已连接云电脑的工作区根目录依次读取
`AGENTS.override.md`、`AGENTS.md` 和 `LANTING_PROJECT_DOC_FALLBACK_FILENAMES` 配置的备用文件名，
把首个非空文件连同来源路径注入 system prompt；默认上限 32 KiB，可通过
`LANTING_PROJECT_DOC_MAX_BYTES` 调整到最多 256 KiB。没有云电脑或文件不存在时跳过，不影响 run；
用户 custom instructions 与项目 instructions 继续独立生效。

命令规则：云电脑工作区 `.codex/rules/*.rules` 可声明 `prefix_rule(...)`，支持字符串或候选列表
pattern、`allow` / `prompt` / `forbidden`、`justification` 与 `match` / `not_match` 自检。
worker 在 `computer_exec` 审批前加载规则，多个匹配规则按 `forbidden` > `prompt` > `allow`
取最严格结果；安全的 `&&` / `||` / `;` / `|` 命令链逐段评估，含变量、重定向、通配符、
子 shell 或其他高级 shell 语法的命令按整体 `bash -lc` 保守匹配。最多加载 64 个文件，
单文件 128 KiB、总计 512 KiB；非法或超限文件记录告警后忽略。

Managed Hooks：owner/admin 可在设置 → 工具配置 `SessionStart`、`UserPromptSubmit`、
`PreToolUse`、`PostToolUse`、`Stop` Hook，并选择 `mcp_tool` 或 `command` handler。MCP handler
指定 Server/Tool、正则 matcher、JSON 参数模板；Command handler 在已连接云电脑中通过
`computerd /exec` 执行，stdin 接收 Hook 事件 JSON，exit `0` 解析 stdout、exit `2` 用 stderr
作为阻断原因。worker 按事件并发执行匹配 Hook，支持工具输入改写、显式拒绝、工具结果替换、
附加模型上下文和 Stop 继续验证；其他错误或超时只记录不阻断，CRUD 操作记录审计。

M5 长期记忆：`/memories` 支持用户/空间/项目范围记忆的查看、创建、置顶、编辑和删除；
个人记忆仅对所属用户可见，空间/项目记忆对空间成员可见。run 上下文按置顶优先并用
pgvector 相似度召回；模型可在用户透露长期偏好时调用 `save_memory` 自动保存，用户消息含
`remember` 或“记住”时也会抽取为去重后的个人记忆。个人设置可分别开关“自动保存长期记忆”、
“引用已保存的记忆”和“引用历史对话”；
开启历史引用时会从同空间其他非临时会话检索相关文本片段并注入 system prompt。

M6 Agent 团队：`/agents` 管理可复用 Agent 定义；`spawn_agent` 与 `handoff` 工具在
同一 session 下创建带 `parent_run_id` 的子 run，并发出 `subrun.started` / `agent.handoff`
事件。父 run 顺序等待子 run，把结果回传并接收 `subrun.finished`；预算继承取父子
限制的较小值，执行器硬约束步数、token、wall time 与工具调用数。`GET /runs/{id}/tree`
和客户端团队树展示整棵子 run 树，取消父 run 会递归取消全部子 run。
Agent Builder 支持输入自然语言用途，由所选模型生成名称、描述、系统提示和开场白草稿并回填
表单继续编辑；也支持导入 OpenAPI 3 JSON/YAML 并展开本地 `$ref`，生成 `action:<operationId>` HTTP
工具，覆盖 path/query/header 参数、JSON body、Bearer/API Key/OAuth 2.1 鉴权；静态密钥与 OAuth client secret 加密保存，
OAuth access/refresh token 按当前用户隔离并在到期前自动刷新，写操作请求审批，Actions 随
Agent 版本保存和恢复。Agent Store 支持发布/下架、分类与标签、跨空间目录搜索/排序、详情和
幂等安装，并统计安装量与已安装副本的运行量；公开目录只保存元数据，完整定义仍在源租户 RLS
范围内读取，安装副本自动剥离密钥和知识集合绑定；用户可收藏或只看收藏，创建者可查看最近
7–90 天的按日安装与运行趋势。创建者可在“设置 → 个人 → 发布者资料”维护公开名称与网站，
配置 DNS TXT 后验证域名；Store 条目会同步域名与已验证标识，并提供免登录公开 HTML/JSON 页面，
Agents 页可直接复制或打开公开链接。

运行治理：每个通过授权的动作写入 `audit_events`；取消父 run 时递归取消所有非终态
子 run 并同步取消标记。

新会话首轮会自动生成主题标题：模型可通过 `set_chat_title` 生成简洁标题，未调用时使用
规范化后的首条用户输入兜底；条件更新保证不会覆盖用户已有标题，run 完成后客户端自动刷新侧栏。

会话历史：`GET /sessions/{id}/messages?limit=` 返回最近的持久化消息，客户端在刷新、
切换会话或 run 完成后恢复文本、推理与工具卡片；项目支持编辑指令与删除，删除后会话
保留并转到“全部项目”。侧栏会话行可直接移入项目或移出到“无项目”，批量模式支持多选移动；
移动根会话时会同步迁移隐藏分支，目标项目必须位于当前空间且对调用者可写。

PAT：`/api-keys` 可创建一次性返回明文、后续仅显示元数据的 space 级机器令牌，客户端
“设置 → API 密钥”支持创建与撤销；`/mcp` 同时接受 OIDC/dev bearer 和未撤销 PAT。

Service Accounts：owner/admin 可在“设置 → API 密钥”创建独立非人类身份并分配
`owner` / `admin` / `member` / `viewer` 角色。每个账号可创建 1–365 天有效期的
`lanting_sa_...` access token（明文仅返回一次），必须包含 `codex` scope，可附加其他 scopes；
支持单独撤销、停用与删除；
停用会立即撤销全部 live token，重新启用后必须创建新 token，删除会级联清理 shadow user、
membership 与 token。token 可用于普通 REST、SSE 与 `/mcp` 调用，run、usage 和 audit 归属于
该服务账号；成员列表与最后 owner 保护不把服务账号计作人类成员。

Import from another agent：设置 → 导入支持选择 Claude Code、Claude Cowork、Cursor、Lanting
或通用来源，粘贴标准化 JSON bundle 后先预览再导入。可导入 custom instructions、项目、
最多 50 个最近会话（每会话最多 500 条、总计 5000 条消息）、用户记忆、提示词/slash commands、
Skills、无密钥 MCP 配置、Hooks 与 Agents/subagents；已有同名项和重复内容不会覆盖，而是在结果中
计入 skipped。普通成员可导入个人与项目内容，Skills/MCP/Hooks 仅 owner/admin 可导入；MCP
连接不会接收 bearer/token/header 等密钥字段，导入后以 `needs_setup` 提示单独完成授权。

产品补齐：`PATCH /me` 支持显示名称与 `preferences`（默认模型、启动时打开归档箱），
`GET /sessions?limit=&offset=` 支持分页，`GET /sessions/{id}/export?format=markdown|json`
导出完整会话；知识库集合支持重命名，Agent 支持编辑描述、开场白、专属知识集合、提示、模型、
工具、Skill、预算与启用状态，并保存不可变版本历史供恢复；Agent 可生成可撤销分享链接，
其他用户可通过公开资料页安装为当前空间副本。
客户端支持保存多个账号并在 TopBar 或设置 → 团队中快速切换，桌面端按账号隔离 Keychain
令牌，切换账号自动刷新工作区；登出仅移除当前账号，其他账号仍可一键切回。

ChatGPT 对标补齐：会话搜索同时匹配标题与消息正文；侧栏“全局”入口通过 `GET /search` 统一搜索
会话、项目、页面、个人文件、知识库文件与知识片段，并可直接打开对应会话、项目、画布、文件库或知识库；
用户消息可编辑并从该点 fork
新分支重新生成，助手回答可赞/踩和复制；输入框支持文本文件与图片附件；会话可创建
回复完成后会异步预测下一条用户消息，输入框为空时显示建议条，桌面/Web 可按 `Tab`、
手机可按空格或点击一键填入后继续编辑，预测不消耗用量记录；会话可创建
可撤销的只读公开链接；登录用户可粘贴分享链接或 token，把公开文本导入当前空间的新会话并继续对话；临时会话不进入历史、不参与长期记忆并在 24 小时后清理；侧栏可
创建群聊并选择空间成员，群聊显示参与者、消息作者与最近消息已读人数；普通成员消息只保存讨论，
仅显式 `@ChatGPT` 时才创建 run，客户端每 4 秒刷新消息、作者与已读游标并自动推进当前用户的已读位置；TopBar “Pulse” 面板
聚合最近会话、长期记忆与待办生成每日摘要并记录已读；TopBar “通知”显示群聊新消息与
定时任务运行提醒，支持单条/全部已读并跳转会话；新通知同时通过 NSH `Notifications`
弹出系统通知并更新应用角标，点击通知可打开对应会话；TopBar “活动”聚合正在执行与
最近完成的运行、持续关注的定时任务和最近提醒，支持刷新并打开关联会话；配置
SearXNG 与网页主机白名单后可启用 `web_search` / `web_fetch`，输入框“搜索”入口以
`mode: "search"` 创建 run 并强制 Agent 先检索、再以 `[n]` 引用来源；“学习”入口以
`mode: "study"` 启用苏格拉底式辅导、主动回忆与小测验；“代码”入口以 `mode: "code"`
启用工作区检查、最小修改、测试与验证提示，连接 GitHub 后可读取仓库与 Issue/PR、创建分支、
提交文件并创建 Pull Request；“购物”入口以 `mode: "shopping"` 启用
多来源商品比较、价格/规格/运费/退货与引用提示；个人设置支持昵称、职业、更多关于你、
全局 `custom_instructions`、回复风格（友好/直接/高效/犀利）、朗读声音、听写语言、账号数据导出（不含密钥/令牌）与二次确认删除账号；
空间管理员还可在设置 → 策略配置工作区默认模型与统一指令；未显式选择模型的普通会话按
“单次请求 > Agent > 项目 > 工作区 > 部署默认”解析模型，定时任务按“任务覆盖 > 绑定会话/任务项目 >
工作区 > 部署默认”解析，统一指令会注入该空间内的每次 run；
长会话会先应用滚动摘要且只重放未摘要消息，模型调用前再按上下文窗口自动保留最新完整后缀；
发生省略时客户端显示 `context.compacted` 压缩提示；
连接云电脑后，助手可通过 `publish_file` 把 CSV、XLSX、PDF、DOCX、PPTX、ZIP 或图片发布到当前用户
个人文件库，并在回复中显示可下载文件卡片；下载使用 30–600 秒短期令牌，文件可在后续对话中继续引用；
输入框可直接挂载
PDF/DOCX/PPTX/XLSX 并在服务端同步提取文本；个人文件库支持把文本、图片、PDF/Office 和音频
经网关写入 S3，按用户隔离并跨会话通过 `file_id` 复用，客户端只访问网关而不直接访问对象存储；
输入框内的统一 `@` 上下文选择器可按光标选择 Agent、文件库文件、知识库集合或 MCP 账号，
选择结果以可移除芯片展示并映射到现有 `agent_id` / `attachments` / `mcp_accounts` /
`knowledge_collection_ids` 协议；群聊 `@ChatGPT` 保持为模型触发词，知识集合范围受空间、
项目 ACL 与 Agent 绑定校验，并限制 worker 的 `search_knowledge` 检索集合；
输入框“视频文件”支持上传 mp4/mov/m4v/webm/mkv/avi/mpeg/ogv（≤25 MB、≤10 分钟），
网关用 ffmpeg 抽取均匀视频帧并把音轨交给现有转写链路，帧与转写文本一起进入模型上下文；
文件库也支持视频跨会话复用；
设置页支持创建定时任务，用户明确要求时也可由助手通过需审批的 `schedule_task` 工具从对话创建，
通过 `list_tasks` 查询并用 `manage_task` 修改、暂停、恢复、立即运行或删除；worker 到期自动创建 run；
定时任务也可设为 `webhook` 类型，生成或轮换一次性展示的 Webhook URL，外部服务 POST JSON
即可触发任务并把 payload 注入提示词，撤销或暂停后立即停止触发；
定时任务可生成可撤销的公开分享链接，其他用户通过侧栏导入即可把任务模板克隆到当前空间，
导入会重新计算调度并过滤当前空间不允许的模型，Webhook 模板不会复制密钥；
助手消息可保存为带版本的持久化画布，客户端可编辑、查看历史版本、恢复旧版本、复制、删除，
画布可生成可撤销分享链接，其他用户可导入为新会话中的可编辑副本；Agent 可通过 `artifact` 工具创建或更新画布；配置 OpenAI 凭据后，Agent 可用
画布还可发布为稳定公开网站（`html` 语言按网页渲染，其他类型按安全文本页面渲染），
支持更新、下线、公开访问以及通过 `/sites/` 链接 Remix 为新会话与可编辑画布；
设置 → 个人可配置公开资料 slug、简介和精选 Sites，生成带 Open Graph 的公开资料页；公开页只展示显示名称、简介与 Site 摘要，不包含邮箱、会话或账号设置，关闭开关后链接立即失效；
设置 → 个人还可配置 4 位锁定会话 PIN（Argon2id 哈希与失败节流）；会话侧栏“锁定”会把会话及全部分支从普通历史、置顶、搜索和项目分享中隐藏，并撤销相关公开链接与通知。PIN 验证后签发 15 分钟内存令牌，PostgreSQL 限制性 RLS 将解锁状态传播到消息、运行、用量、画布、评论和草稿，关闭 PIN 会验证当前 PIN 后解锁全部本人会话；
`generate_image` 生成图片、用 `generate_video` 生成短视频，客户端“生图”“视频”入口会引导
模型调用，图片保存为助手图片、视频以令牌媒体地址持久化并在消息气泡内播放；生成记录会保存
上游任务标识，可用 `remix_video` 重混会话内最新视频，或用 `video_storyboard` 一次生成
2–4 个分镜片段。输入框“听写”使用同一 NSH `speech` 模块边说边写，保留已有草稿、允许继续手动编辑，停止时保留最终文本、取消时恢复听写前内容；听写语言可在个人设置中跟随系统或指定。语音模式下，客户端把说话实时转成文字并发送，回复由
网关 `POST /audio/speech` 按句排队合成，边生成边朗读；开启连续对话后朗读期间保持监听，
用户开口会立即打断播放并发送新语音，每条助手消息也可单独“朗读”。画布支持多人实时协作：同一 artifact
的 WebSocket 房间同步在线成员、光标与编辑，并发修改通过版本历史做字符级三方合并。
侧栏 Space 入口聚合当前空间的页面、媒体与文件：页面页签跨会话列出最近画布并可直接打开或新建，
媒体与文件页签复用现有媒体库和个人文件库。
画布支持评论、解决/重开与删除；评论中提及 `@ChatGPT` 会在原会话创建 run，让 Agent 通过
`artifact` 工具读取当前画布并应用修改。
画布支持演示文稿类型：新建时选择“演示文稿”，通过幻灯片计数器、上一页/下一页、添加/删除与
标题/正文编辑器维护结构化 `{slides:[{title,body}]}`，并复用版本、评论、分享与下载。
对话顶部可选择自定义助手（Agent/GPT）与推理强度；内置 Deep Research 助手通过
`deep_research` 工具多角度检索、抓取并输出来源可引用的研究报告；搜索/研究来源以可点击
卡片展示。输入框“音频”支持上传语音笔记或音频文件，网关调用 OpenAI 转写后注入上下文。
设置 → 策略可为当前空间配置会话保留天数，worker 定期清理过期非临时会话；留空表示永久保留。
同一页面可设置当前空间每日 run 配额（1–1,000,000，留空继承部署默认）；网关与 worker 都按该配额
拒绝或延后超限运行，还可单独设置每名成员的每日 run 上限；成员配额耗尽只阻止该成员，其他成员
仍可继续运行。
设置 → 个人的数据控制支持归档全部会话、取消归档全部和永久删除全部；全量操作仅覆盖当前空间内
本人创建的普通根会话，不会触碰临时会话、群聊、锁定会话或他人的会话，永久删除仍需二次确认并受
Legal Hold 保护。
owner/admin 可在设置 → 策略分别关闭 Agent Store 浏览/安装与发布权限；关闭浏览后客户端隐藏商店
入口但已安装 Agent 仍可使用，关闭发布会自动下架当前空间已公开的 Agent，并阻止后续发布或更新。
自动保存的长期记忆会记录来源会话，设置 → 记忆可一键回到原对话；手动记忆不绑定来源。
“改图”入口调用 `edit_image` 编辑会话最新图片；设置 → 媒体库集中查看生成的图片、视频与音频。
项目支持专属文件：在设置 → 知识库选择项目后创建集合/文档，项目会话内的 `search_knowledge`
与对话页知识库检索默认只查该项目文件。
项目支持可撤销的模板分享链接：公开页仅展示指令、默认模型、会话标题与文件名；登录用户
可在侧栏“导入”粘贴 `/project-shares/` 链接，将项目配置复制到当前空间。
项目支持空间可见或仅协作者可见；私有项目可添加只读/可编辑协作者，项目权限由 PostgreSQL
限制性 RLS 统一覆盖会话、运行、文件、记忆与画布。
编辑或重新生成消息会在同一会话内创建隐藏分支，通过消息区上方的 `分支 1/N` 切换器在
原回答与各变体之间切换，侧栏只保留根会话。
标题栏“提示词”打开提示词库，可把当前输入保存为提示词并在任意会话中一键复用。
企业目录可通过 SCIM 2.0 `/scim/v2` 同步用户与 Owner/Admin/Member/Viewer 角色组；
在设置中创建带 `scim` scope 的 owner/admin PAT 即可接入身份提供商，停用用户会立即
撤销空间访问与已有 PAT。
已验证工作区域名：owner/admin 在设置 → 策略添加域名并选择 `member` 或 `viewer`
自动加入角色，按页面给出的 `_lanting.<domain>` TXT 记录完成验证。后续 OIDC
`email_verified=true` 或签名 SAML 邮箱命中已验证域名时会自动加入当前空间，已有成员角色
不会被覆盖；移除域名策略只停止后续自动加入，不删除已经加入的成员。
工作区 IP 允许列表可在设置 → 策略填写最多 64 个 IPv4/IPv6 CIDR；留空不限制，
非空时认证请求必须来自允许网络。部署在反向代理后时，用
`LANTING_TRUSTED_PROXY_CIDRS` 指定可信代理，网关只采信这些代理追加的
`X-Forwarded-For`，并按从右到左剥离可信跳点，避免客户端伪造来源地址。
审计日志可实时外送到 SIEM Webhook：owner/admin 在设置 → 策略配置 HTTPS URL
并启用后，网关在同一事务内写入持久化 outbox，worker 使用一次性展示的
`lanting_whsec_...` 密钥生成带时间戳的 HMAC-SHA256 签名并投递；失败自动指数退避，
密钥可在页面轮换并发送测试事件。
企业合规可在设置 → 策略中启用 Legal Hold 并填写保全原因；保全期间保留策略与内容
删除入口会暂停。审计页可按关键词通过 `/compliance/export` 导出 JSONL 或 CSV 会话证据，
支持按时间、成员和会话过滤。
完整差异矩阵见
[`docs/chatgpt-parity.md`](docs/chatgpt-parity.md)。

当前仓库覆盖 M0–M7 的完整可运行骨架：多租户 RLS、OIDC/PAT、四类模型适配器、SSE
run 事件、知识库与 RRF 检索、云电脑与审批、MCP/Skill 管理面、记忆与滚动摘要、
Agent 团队预算/子 run、审计/配额、Firecracker 运行时边界、Selkies 串流页、桌面
Keychain + PKCE 登录，以及 NSH 签名包 OTA/三端发布脚本。详细状态见
`.openbitfun/plans/chatgpt-like-oss-platform.plan.md` 与 `docs/adr/`。

## 许可证

MIT，见 [LICENSE](LICENSE)。

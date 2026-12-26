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
│   ├── gateway/    # NSH 网关（HTTP / SSE）
│   ├── server/     # 服务端可执行入口
│   └── worker/     # 后台 worker 可执行入口
├── Cargo.toml      # workspace 清单与统一依赖版本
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

容器首次初始化时按 `00-bootstrap_roles.sql` → `0001_init.sql` → `99-grants.sql`
的顺序建角色、建表（含 RLS 策略）、授权。

2. 导出连接配置（`crates/config` 的默认值就是前两条，写出来是为了看清连的是谁）：

```bash
export LANTING_DATABASE_URL='postgres://lanting_app:lanting_app_dev_changeme@localhost:5432/lanting'
export LANTING_REDIS_URL='redis://localhost:6379'
export LANTING_DEV_TOKEN='dev-token'
```

`LANTING_DATABASE_URL` 必须用应用角色 `lanting_app`：`lanting` 是集群超级用户，超级用户
会绕过 RLS，租户隔离会静默失效。`LANTING_DEV_TOKEN` 是 M0 的 dev bearer token
（默认 `dev-token`，OIDC 在 M1 才接入）。

3. 起服务端与 worker（各占一个终端）：

```bash
cargo run -p server
cargo run -p worker
```

未配置 `LANTING_OPENAI_API_KEY` 时 worker 用离线 mock provider，run 会返回一条占位
回复，整条链路（入队 → SSE → 落库）不需要外网即可跑通。

4. 起客户端：

```bash
mise x nsh@0.10.0 -- nsh run apps/client --target macos
```

`nsh` 需通过 `mise x nsh@0.10.0 --` 调用；其它目标（`web` / `windows` / `linux` /
`ios` / `android`）同理，详见 `apps/client/README.md`。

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

`crates/auth` 另外读取 M0 的 dev 登录变量：`LANTING_DEV_TOKEN`（默认 `dev-token`）、
`LANTING_DEV_TENANT_ID` / `LANTING_DEV_SPACE_ID` / `LANTING_DEV_USER_ID`（缺省由 token
确定性派生）、`LANTING_DEV_ROLE`（默认 `owner`）。worker 还读 `LANTING_OPENAI_API_KEY`
与 `LANTING_OPENAI_BASE_URL`。

## 许可证

MIT，见 [LICENSE](LICENSE)。

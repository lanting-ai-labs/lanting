# lanting 系统架构

类 ChatGPT 的开源平台：**C/S 结构**，Rust 服务端持有全部状态，NSH 一份 TSX
代码产出桌面 / Web / Mobile 三端。多租户隔离用 Postgres RLS，自 M0 启用。
决策依据见 `docs/adr/`。

## 1. 组件总览

```mermaid
flowchart LR
    subgraph clients["NSH 客户端 · 一份 TSX 代码"]
        desktop["Desktop<br/>macOS · Windows · Linux"]
        web["Web<br/>静态站点"]
        mobile["Mobile<br/>iOS · Android"]
    end

    gateway["gateway (axum)<br/>REST + SSE"]

    subgraph data["数据层"]
        postgres[("PostgreSQL + pgvector<br/>runs 队列 + RLS 多租户")]
        redis[("Redis<br/>pub/sub + 取消位")]
        s3[("S3 / MinIO<br/>文件与制品")]
    end

    worker["worker<br/>agent 运行时"]
    computer["远程电脑容器<br/>computerd: PTY / fs / exec"]

    desktop --> gateway
    web --> gateway
    mobile --> gateway

    gateway --> postgres
    gateway -->|订阅事件通知 / 写取消位| redis
    gateway --> s3
    gateway -->|WSS 终端代理| computer

    worker -->|claim run（FOR UPDATE SKIP LOCKED）| postgres
    worker -->|PUBLISH 新事件 / 读取消位| redis
    worker --> s3
    worker -->|工具调用| computer
```

要点：

- **服务端是唯一真相源**。客户端只做渲染、事件订阅与本地缓存；重装、换端、
  断线都不丢状态。
- **事件流是 SSE，不是 WebSocket**。WebSocket 只留给云电脑的终端通道；
  NSH 没有 `EventSource`，SSE 由客户端自写的解析器读取（见 ADR 0001）。
- **队列就是 `runs` 表，没有额外的消息队列**。worker 用
  `SELECT … FOR UPDATE SKIP LOCKED` 选出最老的 `queued` run，并在同一条语句里
  置为 `streaming`，所以多个 worker 不会领到同一个 run。Redis 只做两件事：
  广播「某个 run 又落了新事件」的 pub/sub 通知（网关据此唤醒 SSE 流），以及
  承载取消标记 `run:{run_id}:cancel`；Redis 不可用时网关退化为轮询 `run_events`。
- **向量与业务数据同库**（pgvector），向量检索与业务数据共享同一层 RLS 隔离
  （见 ADR 0002）。
- **模型生成的代码不在服务端进程内执行**，一律落到远程电脑容器里。

## 2. crate 职责（对应 `crates/` 当前实际内容）

| crate | 类型 | 职责 | 当前状态（M0） |
|---|---|---|---|
| `types` | lib | 共享领域类型：ID newtype、`Message`、`Part`、`RunEvent` / `RunEventKind` / `RunStatus`、`EventSeq`；跨 crate 契约，serde 用 `snake_case` + 内部 `type` 标签 | 已实现，带单测 |
| `config` | lib | 环境变量驱动的配置（`LANTING_*`），全部字段有非密钥默认值；默认库连接指向应用角色 `lanting_app`；`Debug` 对 `s3_secret_key` 与连接串内嵌的口令一律打码 | 已实现，带单测 |
| `store` | lib | 持久化层：SQL 迁移（`crates/store/migrations/0001_init.sql`，11 张表 + 索引 + RLS 策略）、角色引导（`crates/store/sql/bootstrap_roles.sql`）与授权（`crates/store/sql/99-grants.sql`）、仓储模块（`tenants` / `spaces` / `sessions` / `messages` / `runs` / `run_steps` / `events`）；租户上下文 `TenantTx` 是唯一入口 | 已实现：迁移 + RLS + 仓储；静态 SQL 测试无库可跑，集成测试无库自跳过 |
| `auth` | lib | 认证：**M0 是 dev bearer token**（`LANTING_DEV_TOKEN`，默认 `dev-token`；租户 / 空间 / 用户可由环境变量给出，缺省由 token 确定性派生）；OIDC / JWT 校验、JWKS 拉取与缓存是 M1 的 TODO（`AuthState::authenticate` 是唯一接缝） | M0 已实现（dev token）；OIDC 待 M1 |
| `authz` | lib | 授权：`Role`（owner / admin / member / viewer）× `Action` 的判定矩阵 `can`；租户与空间隔离不在这里，由 RLS 负责 | 已实现，带单测 |
| `provider` | lib | 上游模型提供方适配：`ModelProvider` trait、规范 `StreamEvent`、增量 SSE 解析器 `SseParser`、OpenAI 兼容适配器 `OpenAiProvider`（解码与传输分离，用 `.sse` fixture 离线测试）、离线 `MockProvider` | 已实现：SSE 解析 + OpenAI 适配 + mock |
| `agent` | lib | run 执行器 `RunExecutor`：状态迁移、事件批量落库（100 ms 或 1 KB）、`run_events` 先落库再发布、每步检查取消、增量折叠为一条 assistant message；`RunStorage` 抽象 + `PgRunStorage` | 已实现：run 执行器；工具执行循环 / 审批尚未实现 |
| `gateway` | lib | NSH 网关：6 条路由（`/healthz`、`/sessions` GET/POST、`/sessions/{id}/runs`、`/runs/{id}/cancel`、`/runs/{id}/events`）、auth 提取器 + authz 检查、SSE 重放 + tail（Redis 唤醒，缺 Redis 时轮询）、CORS | 已实现：6 条路由 + SSE |
| `server` | bin | API 服务进程入口：读配置、连库、建 router、优雅退出；连不上库打印错误并以退出码 1 结束 | 已实现 |
| `worker` | bin | 后台 worker 进程入口：claim run、执行、写 `run_events`；Ctrl-C 等当前 run 收尾再退出 | 已实现 |

上表只列**已存在**的 crate。后续里程碑新增的 crate 落地时再补进来。

## 3. 目录结构

```text
.
├── crates/
│   ├── types/                  # 共享领域类型
│   ├── config/                 # 环境变量配置
│   ├── store/                  # 持久化层
│   │   ├── migrations/         # SQL 迁移（随 postgres 容器初始化执行）
│   │   └── sql/                # 角色引导 + 授权脚本（bootstrap_roles.sql / 99-grants.sql）
│   ├── auth/                   # 认证
│   ├── authz/                  # 授权
│   ├── provider/               # 模型提供方适配
│   ├── agent/                  # agent 运行时
│   ├── gateway/                # NSH 网关（HTTP / SSE）
│   ├── server/                 # API 进程二进制
│   └── worker/                 # worker 进程二进制
├── apps/
│   └── client/                 # NSH 应用（三端同一份 TSX）
├── deploy/                     # docker-compose（本地开发）
├── docs/                       # 架构与 ADR
│   ├── architecture.md
│   └── adr/
├── images/
│   └── computer/               # 远程电脑镜像（Dockerfile，M3 启用）
├── deny.toml                   # 依赖许可证允许清单（ADR 0005 的门禁）
├── .github/workflows/ci.yml    # fmt / clippy / 许可证 / test
├── Cargo.toml                  # workspace 清单与统一依赖版本
├── Makefile                    # fmt / lint / test / build / check
└── LICENSE                     # MIT
```

客户端在 `apps/client/`：三端同一份 TSX，`nsh run --target macos|windows|linux|web|ios|android`
产出桌面 / Web / Mobile。M0 已是**完整实现**而不是脚手架：左侧会话列表、右侧
`TextView` 流式消息（仅正在流式的那条开 `markdown` + `streaming`）、底部输入框与
发送 / 停止按钮；`src/api.ts` 封装 REST（`listSessions` / `createSession` /
`createRun` / `cancelRun`），`src/sse.ts` 是自写的 SSE 客户端（`from_seq` 续传、
指数退避重连、约 16 ms 的 delta 节流合并、`AbortController` 取消），
`App.test.tsx` 与 `src/sse.test.ts` 覆盖流式渲染与 SSE 解析。详见
`apps/client/README.md`。

## 4. 一次提问的完整时序

```mermaid
sequenceDiagram
    autonumber
    participant C as NSH 客户端 (TSX)
    participant G as gateway (axum)
    participant P as PostgreSQL
    participant R as Redis
    participant W as worker
    participant M as 模型提供方

    C->>G: POST /sessions/{id}/runs（Authorization: Bearer <dev token>）
    G->>G: auth 校验 dev bearer token → Principal(tenant, space, user, role)<br/>authz::can(role, Action::CreateRun)
    G->>P: BEGIN; set_config('app.tenant_id', …, true)
    G->>P: INSERT runs（status = 'queued'）
    G->>P: INSERT messages（role = 'user'，run_id = 本次 run）
    G->>P: COMMIT
    G-->>C: 201 Run（id / session_id / status / created_at 完整对象）

    C->>G: GET /runs/{run_id}/events?from_seq=0
    G-->>C: SSE 流：先重放 run_events 历史，再 tail（心跳 + 事件，id = seq）

    W->>P: claim：FOR UPDATE SKIP LOCKED 选中 queued 并置 streaming
    W->>P: 写 run.started
    W->>M: stream_chat（规范 parts）
    loop 每个增量
        M-->>W: delta chunk
        W->>P: 批量写 run_events（seq 单调递增，100 ms 或 1 KB 一批）
        W->>R: PUBLISH run:{run_id}
        R-->>G: 订阅到通知（唤醒）
        G->>P: 按 seq > last 读 run_events（租户上下文内）
        G-->>C: SSE event（id: seq）
        C->>C: 帧节流合并后 set，渲染增量
    end
    Note over W,P: M0 不执行工具：tool call 只落一条 tool.call 事件；<br/>工具循环 / 审批 / 远程电脑在后续里程碑
    W->>P: 折叠增量写入 assistant message，run 置 completed，写 run.completed
    W->>R: PUBLISH run:{run_id}
    G-->>C: SSE run.completed，关闭流

    Note over C,G: 取消：POST /runs/{id}/cancel 写 Redis 键 run:{run_id}:cancel（TTL 1 h）<br/>+ 进程内集合；worker 每步检查，命中后写 run.error{cancelled} 并置 cancelled
    Note over C,G: 断线 / 刷新 / 换端：<br/>重连带 from_seq=最后收到的 seq，<br/>服务端先重放历史再续流
```

链路里的硬约束：

1. **每个事务都带租户上下文**：`set_config('app.tenant_id', $1, true)` 只在当前
   事务生效，连接池里不会串租户（ADR 0002）。应用连的是 `lanting_app`——既不是
   表 owner 也不是超级用户，所以策略真的会被执行。
2. **队列是 `runs` 表本身**：`POST /sessions/{id}/runs` 只是往 `runs` 插一行
   `queued`（外加一条 user message），不往 Redis 投递任何任务；worker 用
   `FOR UPDATE SKIP LOCKED` 原子领取。Redis 只负责唤醒 SSE 与承载取消标记。
3. **事件先落库再发布**：网关只订阅、不持有状态，重启不掉消息，多副本天然
   一致（ADR 0003）。
4. **`seq` 即游标**：SSE 的 `id:` 就是 `seq`，`from_seq` 重放支撑三端同步与
   断线恢复。
5. **鉴权在 M0 是 dev bearer token**：`crates/auth` 用常量时间比较
   `LANTING_DEV_TOKEN`（默认 `dev-token`），租户 / 空间 / 用户缺省由 token 确定性
   派生；OIDC / JWKS 校验是 M1 的 TODO，接缝在 `AuthState::authenticate`。

## 5. 本地开发

```bash
docker compose -f deploy/docker-compose.yml up -d   # postgres + redis + minio
cargo run -p server                                 # 需要另一个终端再起 worker
cargo run -p worker
```

`deploy/docker-compose.yml` 里的口令是明显的占位值，仅用于本地开发；Zitadel
（OIDC）在 M0 可先不启用，登录走本地 dev 模式。

容器初始化时 `/docker-entrypoint-initdb.d` 按文件名顺序执行三个脚本：
`00-bootstrap_roles.sql`（建 `lanting_owner` / `lanting_app`）→ `0001_init.sql`
（建表 + RLS 策略）→ `99-grants.sql`（给 `lanting_app` 授权，`GRANT … ON ALL
TABLES` 必须在建表之后才不是空操作）。服务端与 worker 默认连 `lanting_app`
（`LANTING_DATABASE_URL` 的默认值），**不要改成超级用户 `lanting`**：超级用户会绕过
RLS，租户隔离会静默失效。完整步骤见 `README.md` 的「快速开始」。

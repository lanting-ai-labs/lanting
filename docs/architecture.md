# Lanting 系统架构

Lanting（兰亭）是一个面向团队的开源 AI 工作空间：**C/S 结构**，Rust 服务端持有全部状态，
NSH 一份 TSX 代码产出桌面 / Web / Mobile 三端。多租户隔离用 PostgreSQL RLS，自基础架构起启用。
名称来源与设计原则见 [`brand.md`](brand.md)，决策依据见 `docs/adr/`。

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

    worker -->|claim run / 摄取文档（FOR UPDATE SKIP LOCKED）| postgres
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
  （见 ADR 0002）。知识库的混合检索（向量余弦 + Postgres 全文，RRF 融合）也在
  同一条 SQL 里完成，没有额外的检索服务（见 ADR 0009）。
- **模型生成的代码不在服务端进程内执行**，一律落到远程电脑容器里。

## 2. crate 职责（对应 `crates/` 当前实际内容）

包名统一带 `lanting-` 前缀，目录名仍是 `crates/<name>`（如 `crates/types` → 包 `lanting-types`）。

| crate | 类型 | 职责 | 当前状态 |
|---|---|---|---|
| `lanting-types` | lib | 共享领域类型：ID newtype、`Message`、`Part`、`RunEvent` / `RunEventKind` / `RunStatus`、`EventSeq`；跨 crate 契约，serde 用 `snake_case` + 内部 `type` 标签 | 已实现，带单测 |
| `lanting-config` | lib | 环境变量驱动的配置（`LANTING_*`），全部字段有非密钥默认值；默认库连接指向应用角色 `lanting_app`；`Debug` 对 `s3_secret_key` 与连接串内嵌的口令一律打码 | 已实现，带单测；只覆盖基础连接配置，M1 新增的变量由各 crate 自己读（见 §2.2） |
| `lanting-store` | lib | 持久化层：SQL 迁移（`crates/store/migrations/`：`0001_init.sql` 11 张表 + 索引 + RLS 策略，`0002_projects_usage_credentials.sql` 新增 `usage_records` 与 `provider_credentials`，`0003_knowledge.sql` 新增 `collections` / `documents` / `chunks`，`0004_computers.sql` 新增 `computers`，`0078_model_configs.sql` 新增团队/个人 `model_configs`）、角色引导（`crates/store/sql/bootstrap_roles.sql`）与授权（`crates/store/sql/99-grants.sql`）、仓储模块（`tenants` / `spaces` / `projects` / `sessions` / `messages` / `runs` / `run_steps` / `events` / `usage` / `credentials` / `model_configs` / `collections` / `documents` / `chunks` / `computers`）、模型服务密钥与模型配置 Token 的 AEAD 信封加密 `crypto`（ChaCha20-Poly1305，密钥来自 `LANTING_MASTER_KEY`）；租户上下文 `TenantTx` 是唯一入口 | 已实现：迁移 + RLS + 仓储 + crypto；静态 SQL 测试无库可跑，集成测试无库自跳过 |
| `lanting-auth` | lib | 认证：dev bearer token、OIDC resource server、环境配置 SAML 2.0 SP 与 `lanting_sa_` opaque service-account token resolver。OIDC 校验 JWT 签名、`exp`/`iss`/`aud`/`sub` 并缓存 JWKS；SAML 使用纯 Rust `samael` 校验签名断言、条件、受众与请求关联，签发 8 小时 Lanting 会话令牌；空间和角色仍由数据库 membership resolver 解析 | 已实现，带 dev token、OIDC、SAML 验签/换票、service token、空间选择与 JWKS 缓存测试 |
| `lanting-authz` | lib | 授权：`Role` × 18 个 `Action` 判定矩阵；M5/M6 新增记忆与 Agent 读写权限，viewer 只读、member 及以上可写 | 已实现，含 4×18 矩阵测试 |
| `lanting-provider` | lib | 上游模型提供方适配：`ModelProvider` trait、规范 `StreamEvent`、增量 SSE 解析器 `SseParser`、**4 个适配器**（`openai` / `anthropic` / `gemini` / `openai-compat`，解码与传输分离，用 `.sse` fixture 离线测试）、能力矩阵 `capabilities_for`、模型目录 `known_models`、受支持 Provider 目录、工厂与缓存 `build_provider` / `ProviderRegistry`、离线 `MockProvider`（见 ADR 0006） | 已实现：4 个适配器 + 能力矩阵 + registry + mock |
| `lanting-agent` | lib | run 执行器：按 run 的模型、space 模型配置或模型服务密钥解析 provider；每次模型调用前按模型上下文与输出预算规划历史，只加载滚动摘要覆盖计数之后的消息并保留完整工具调用组，省略时发出 `context.compacted` 事件；多步工具循环、调用级审批、审批等待、取消/预算、用量落库；在首个模型请求前通过 `ProjectDocProvider` 注入仓库级 `AGENTS.md` 指令，并把工作区统一指令注入 system prompt；在 SessionStart、UserPromptSubmit、PreToolUse、PostToolUse、Stop 生命周期点执行 Hook 并合并附加上下文/拒绝/改写/继续指令；新会话通过 `set_chat_title` 生成标题并以首轮输入兜底；注入昵称、职业、更多关于你、自定义指令与回复风格；按置顶优先注入当前用户可见的长期记忆，通过 `save_memory` 和显式 `remember` / “记住”请求保存个人记忆；按 `save_memories` / `reference_saved_memories` / `reference_chat_history` 门控保存与引用；将 `agent_id` 传入 ToolContext 以选择 Agent Actions | 已实现，带 provider 解析、上下文预算、工具循环、审批、仓库指令、Hook 与记忆引用测试 |
| `lanting-knowledge` | lib | 知识库：S3 SigV4 预签名/下载、PDF/DOCX/PPTX/XLSX/HTML/文本提取、结构感知分块、批量嵌入、pgvector+全文 RRF 检索、摄取流水线与 Recall@K/MRR/p95 评估指标 | 已实现，带提取、预签名、检索与评估测试 |
| `lanting-tools` | lib | 工具规范与审批策略：`computer_exec/fs`、`publish_file`（从云电脑无损读取二进制并发布到个人文件库与对象存储）、`browser`（云电脑无头 Chromium 的打开/快照/点击/输入/按键/滚动/前进后退/截图）、GitHub `github_read`（仓库搜索/Issue/PR/分支/文件）与审批门控的 `github_write`（分支、原子多文件提交、单文件更新、PR/评论）、`.rules` `prefix_rule` 安全子集解析与复合命令评估、`skill_load`、`spawn_agent`、`handoff`、`artifact`、`set_chat_title`、`save_memory`、`schedule_task` / `list_tasks` / `manage_task`（六种调度、时区与项目继承、所有权校验、人工审批）、Agent HTTP `action:*`（URL 模板、path/query/header、JSON body、Bearer/API Key、禁重定向与 DNS/字面量私网拦截）、可配置 `web_search` / `web_fetch` / `deep_research`（多查询扇出 + 白名单页面抓取 + 去重证据摘要）；worker 另注册 `generate_image` / `edit_image` / `generate_video` / `remix_video` / `video_storyboard` 媒体工具；子 run 写入 `runs.parent_run_id`，审批策略持久化等待 | 已实现，带工具注册、命令规则、Skill、文件发布与子 run 测试 |
| `lanting-skills` | lib | `SKILL.md` frontmatter 解析、仓库目录导入、脚本/资产发现与只暴露 name/description 的渐进披露目录；`skill_load` 按需注入正文 | 已实现，带解析与目录测试 |
| `lanting-mcp` | lib | MCP JSON-RPC stdio/HTTP 客户端、工具/资源/提示词清单 TTL 缓存与三类 `list_changed` 失效、`mcp:<server>:<tool|resources|prompts>` 命名空间和 ToolExecutor 组合；resources/templates 与 prompts 游标分页、`resources/read`、`prompts/get`；解析结构化工具结果、资源链接、图片块与 `_meta.ui.resourceUri` MCP App HTML；OAuth 2.1 元数据发现、动态客户端注册、PKCE S256、授权 URL 构造、授权码换票与 refresh token 续期 | 已实现，带命名空间、结构化结果、MCP App 资源、资源/提示词桥接与 OAuth 协议测试 |
| `lanting-computer` | lib | 远程电脑生命周期：`ComputerRuntime` trait 同时提供 `DockerRuntime` 与 `FirecrackerRuntime`（microVM 配置、vCPU/内存限额、无网络接口、工作区保留）；`LANTING_COMPUTER_RUNTIME=microvm` 切换；`MemoryRuntime` 用于单测 | 已实现，带 Docker 安全基线、microVM 配置与生命周期测试 |
| `lanting-computerd` | bin | 跑在远程电脑容器里的 daemon：PTY WebSocket、工作区受限的 `exec`（可选 stdin，最长 600 秒）、目录/文件读写接口，拒绝路径穿越与越界 symlink；`POST /browser` 懒启动无头 Chromium 并通过 CDP 执行浏览器动作；默认监听 `0.0.0.0:7777` | 已实现，带帧、PTY、文件、exec stdin 与浏览器协议单测 |
| `lanting-gateway` | lib | NSH 网关：REST/SSE/公开分享路由（见 §5）、auth/authz（平台账号 + OIDC/SAML 同时可用）、PAT、Service Accounts 与可过期 token 生命周期、SCIM 2.0 目录同步、已验证工作区域名与自动加入、Legal Hold 与合规 eDiscovery 导出、限流、SSE、配额、模型服务密钥与受支持 Provider 目录、团队/个人模型配置与动态模型目录、知识库、云电脑/环境 profile/串流与浏览器控制、Webhook 数据源连接器、语音合成、画布实时协作（`collab` 房间 hub）、会话项目迁移与批量会话管理、Pulse 摘要、通知中心、账号数据导出/删除、Agent 会话扫描与不覆盖式导入、用量分析、审计导出、审批、MCP（含 OAuth 发起/回调/多账号与默认账号管理、run 级账号选择与 MCP App Widget 工具调用代理）、GitHub/GitLab Token 验证与加密连接管理、Managed Hook CRUD、记忆、反馈、Agent Builder 自然语言草稿、发布者资料/域名验证、公开账号资料与 Sites 展示、Argon2 PIN 锁定会话与 RLS 解锁传播、不可变版本历史 | 已实现：完整路由面 + 各子系统 |
| `lanting-server` | bin | API 服务进程入口：读配置、连库、建 router、优雅退出；连不上库打印错误并以退出码 1 结束；新 run 的默认模型取 `LANTING_DEFAULT_MODEL`（缺省 `mock-model`） | 已实现 |
| `lanting-worker` | bin | 后台 worker 进程入口，同一进程里跑三个循环（各自一个 task）：① run 循环——按配置的租户轮询，claim 时在同一条 SQL 内按候选 run 自己的 space 检查每日配额，逐 run 解析 provider（支持团队/个人模型配置 selector 与模型服务密钥）、space 级 MCP/Skill 与 ready 电脑（未找到且启用 `LANTING_LOCAL_COMPUTER_ENABLED` 时回退到内置本机 computer id），在首个模型请求前读取根级 `AGENTS.md` 仓库指令，为 `computer_exec` 读取 `.codex/rules/*.rules` 并按具体参数调整审批，按 run 的 `mcp_accounts` 或用户默认账号加载对应 OAuth 令牌，按 run 发起者解密 GitHub Token 注册仓库工具，并并发执行匹配的 Managed Hooks（MCP Tool 或经 `computerd /exec` 的 Command），执行并写 `run_events`；run 结束后按 `covered_messages` 之后的下一批最多 24 条消息更新滚动摘要，并按实际摘要数量推进覆盖游标；② 摄取循环——轮询各租户 `documents.status = 'pending'`，置 `indexing`、分块、嵌入、写 `chunks`、置 `ready`（失败写 `error`），空轮询退避 500 ms；③ 审计外送循环——领取 `audit_webhook_deliveries`，解密工作区签名密钥并 HMAC 签名投递，失败指数退避最多 8 次；另每 10 分钟清理临时会话、保留策略会话和 30 天前完成的审计投递；Ctrl-C 等当前 run、文档和投递收尾再退出 | 已实现：多租户轮询、上下文摘要推进、按 space/用户账号隔离工具与电脑、run 循环 + 文档摄取循环 + 审计外送循环 + 保留策略清理 |

上表与 `Cargo.toml` 的 workspace 成员一一对应。

### 2.1 数据表（`crates/store/migrations/`）

| 迁移 | 新增内容 |
|---|---|
| `0001_init.sql` | `tenants` / `users` / `spaces` / `memberships` / `api_keys` / `projects` / `sessions` / `runs` / `messages` / `run_steps` / `run_events` 共 11 张表 + 索引 + RLS 策略 |
| `0002_projects_usage_credentials.sql` | `usage_records`（每完成一个 run 一行，`/usage` 求和与配额计数都读它）、`provider_credentials`（只存密文 + nonce，见 ADR 0007），两张表都带 `tenant_id` 与 RLS 策略 |
| `0003_knowledge.sql` | `CREATE EXTENSION IF NOT EXISTS vector`，`collections`（同一 space 内 `name` 唯一）、`documents`（`status` ∈ `pending` / `indexing` / `ready` / `failed`，`error` 记失败原因，`content` 存待摄取的纯文本）、`chunks`（`chunk_index` 唯一、`embedding vector(1536)` 可空、`tsv` 生成列 `to_tsvector('english', content)`）；索引 `chunks_embedding_hnsw_idx`（HNSW，`vector_cosine_ops`）、`chunks_tsv_gin_idx`（GIN）、`documents_tenant_space_status_idx`；三张表 `ENABLE` + `FORCE ROW LEVEL SECURITY` + 与 `0002` 相同的策略谓词 |
| `0004_computers.sql` | `computers`（`id` / `tenant_id` / `space_id` / `owner_user_id` / `name` / `image` / `state` ∈ `provisioning` / `ready` / `idle` / `suspended` / `destroyed` / `cpu_limit` / `memory_mb` / `volume_key` / `expires_at` / `created_at` / `updated_at`）；索引 `computers_tenant_space_state_idx`（`tenant_id, space_id, state`）与 `computers_tenant_owner_idx`（`tenant_id, owner_user_id`）；`ENABLE` + `FORCE ROW LEVEL SECURITY` + 与 `0002` 相同的策略谓词 |
| `0005_tool_approvals.sql` | `tool_approvals`（`run_id`、`tool_call_id`、`tool_name`、`args`、`status`、`decided_by`）；同租户 `(tenant_id, run_id, tool_call_id)` 唯一；`ENABLE` + `FORCE ROW LEVEL SECURITY` |
| `0006_document_objects.sql` | `documents.object_key` 与 `(tenant_id, object_key)` 唯一索引，用于 S3 直传对象登记 |
| `0007_memories.sql` | `memories`（user/space/project scope、content、pinned）；置顶/更新时间、项目、用户索引；`ENABLE` + `FORCE ROW LEVEL SECURITY` |
| `0008_agents.sql` | `agents`（name、system_prompt、model、tools、skills、budget、enabled）；空间内名称唯一；`ENABLE` + `FORCE ROW LEVEL SECURITY` |
| `0009_audit_events.sql` | `audit_events`（action、resource、metadata）；按 tenant/space/time 与 tenant/user 建索引；`ENABLE` + `FORCE ROW LEVEL SECURITY` |
| `0010_pat_tokens.sql` | 全局 `pat_tokens`（token_hash 唯一、tenant/space/user、role、scopes、revoked_at），供外部 MCP 的 space 级机器身份查找 |
| `0011_integrations_agent_runtime.sql` | MCP server、Skill、space 设置、会话摘要与 Agent 运行字段 |
| `0012_memory_embeddings.sql` | 记忆向量列与 HNSW 索引 |
| `0013_workspace_identity.sql` | OIDC identity 与邀请生命周期 |
| `0014_user_preferences.sql` | `users.preferences jsonb`，保存默认模型、归档箱偏好与记忆/历史对话引用开关 |
| `0015_chatgpt_parity.sql` | `sessions.temporary` / `created_by_user_id`、全局 `session_shares`（只存 token hash）、按用户隔离的 `message_feedback` |
| `0016_scheduled_tasks.sql` | `scheduled_tasks`：周期提示词、启停、下次执行、最近 run，带 RLS 与到期扫描索引 |
| `0017_artifacts.sql` | `artifacts`：会话级文档/代码画布、版本号、来源 run/message，带 RLS 与更新时间索引 |
| `0018_generated_media.sql` | 全局 `generated_media`：生成视频/音频字节、MIME、大小与 token hash；消息只保存 `/media/{token}` |
| `0019_artifact_collab.sql` | `artifact_versions`：画布每次修订的标题/语言/内容/编辑者，带 RLS；回填现有画布的当前版本，供并发编辑三方合并 |
| `0020_media_library.sql` | `generated_media_tokens`：媒体库逐次签发的访问令牌 hash → media_id，保留 `generated_media.token_hash` 原消息 URL 有效 |
| `0021_project_knowledge.sql` | `collections.project_id` 绑定项目；空间级/项目级集合名称分别唯一；删除项目级联集合并清理其文档 |
| `0022_session_branches.sql` | `sessions.parent_session_id` / `branch_point_message_id` / `branch_point_index`：隐藏分支挂在根会话下，列表与搜索排除分支 |
| `0023_prompt_library.sql` | `prompt_templates`：按用户/空间保存提示词，带 RLS 与更新时间索引 |
| `0024_video_provider_metadata.sql` | `generated_media.provider` / `provider_id` / `model`：记录上游生成任务标识，供会话内视频 remix 与故事板继续生成，附按会话查询最新视频的索引 |
| `0025_mcp_oauth.sql` | `mcp_servers.oauth jsonb` 保存 OAuth 元数据与加密令牌；全局 `mcp_oauth_states` 保存一次性 state hash、PKCE verifier、redirect URI 与 10 分钟过期时间 |
| `0026_group_chats.sql` | `sessions.group_chat`、`messages.created_by_user_id` 与 `session_participants`（tenant/space/session/user/role，带 RLS 与唯一索引） |
| `0027_pulse.sql` | `pulse_digests`：按用户/空间保存标题、摘要、结构化 items、创建时间与已读时间，带 RLS 与 owner 索引 |
| `0028_notifications.sql` | `notifications`：按用户/空间保存 kind、title、body、link、已读时间，带 RLS、owner 索引与未读部分索引 |
| `0029_retention_policy.sql` | `space_settings.retention_days`：空间级会话保留天数（1–3650 或 NULL），供 worker 定期清理过期非临时会话 |
| `0030_scim_directory.sql` | `scim_users`：按 tenant/space/user 保存 SCIM externalId、userName、displayName、最后角色与激活状态，带 RLS 与更新时间索引；停用后保留记录供目录对账 |
| `0031_legal_hold.sql` | `space_settings.legal_hold_enabled` / `legal_hold_reason` / `legal_hold_updated_at`：空间级合规保全，暂停删除与保留策略清理，并记录最近变更时间 |
| `0032_agent_builder.sql` | `agents.description` / `conversation_starters` / `knowledge_collection_ids` / `version` 与不可变 `agent_versions` 快照表；回填现有 Agent 为 v1，带 RLS 与空间时间索引 |
| `0033_agent_shares.sql` | 全局 `agent_shares`：只存 256-bit 分享 token 的 SHA-256 摘要、可选过期时间与撤销时间，供公开 Agent 资料解析和跨空间安装 |
| `0034_task_schedules.sql` | `scheduled_tasks` 新增 `schedule_kind`、`timezone`、`run_time`、`weekdays`、`day_of_month`、`run_at`；允许一次性任务无间隔及执行后无下次时间 |
| `0035_run_actor.sql` | `runs.created_by_user_id`：记录群聊或普通会话中实际发起该 run 的用户，供按用户隔离的外部连接使用；旧 run 回退到会话创建者 |
| `0036_mcp_user_oauth.sql` | `mcp_user_oauth`：按 tenant/space/server/user 保存加密 OAuth access/refresh token 并强制 RLS；`mcp_servers.oauth` 仅保留客户端注册与授权服务器元数据，旧空间级令牌字段在迁移时清除 |
| `0037_memory_user_scope.sql` | 为用户级记忆增加 `(tenant_id, space_id, user_id)` 部分索引；列表、召回、更新和删除均只允许本人访问用户级记忆，空间/项目记忆仍按空间共享 |
| `0038_agent_actions.sql` | `agents.actions` 与 `agent_versions.actions`：随 Agent 及不可变版本保存密封的 HTTP Action 定义；密钥密文不进入公开分享或安装副本 |
| `0039_agent_action_oauth.sql` | `agent_action_oauth_tokens`：按 tenant/space/agent/action/user 保存加密 OAuth token 并强制 RLS；全局 `agent_action_oauth_states` 保存一次性 state hash、PKCE verifier、redirect URI 与 10 分钟过期时间 |
| `0040_agent_store.sql` | 全局 `agent_listings` 保存跨租户可发现的公开 Agent 元数据、分类标签、安装量与运行量；`agents.catalog_listing_id` 关联已安装副本，完整定义仍在源租户 RLS 内读取 |
| `0041_user_files.sql` | `user_files`：按 tenant/space/user 保存个人文件库元数据（名称、MIME、类型、大小、S3 key），带 RLS 与用户时间索引；二进制内容只存对象存储 |
| `0042_agent_store_analytics.sql` | 全局 `agent_listing_metrics` 按 listing/UTC 日累计安装与运行量；`agent_store_favorites` 按 tenant/user/listing 保存个人收藏并强制 RLS |
| `0043_builder_profiles.sql` | 全局 `builder_profiles` 保存发布者公开名称、网站、DNS 验证 token/时间；`agent_listings` 增加网站、域名和已验证标记快照 |
| `0044_space_run_quota.sql` | `space_settings.run_quota_per_day`：空间级每日 run 配额，NULL 继承部署默认，非空限制在 1–1,000,000 |
| `0045_project_shares.sql` | 全局 `project_shares`：只存 256-bit 项目分享 token 的 SHA-256 摘要、可选过期时间与撤销时间，供公开项目快照和跨空间模板导入 |
| `0046_artifact_shares.sql` | 全局 `artifact_shares`：只存 256-bit 画布分享 token 的 SHA-256 摘要、可选过期时间与撤销时间，供公开画布快照和跨空间导入 |
| `0047_project_collaboration.sql` | `projects.visibility` / `created_by_user_id` 与 `project_members`；限制性 RLS 将 `space` / `private` 权限传播到会话、运行、文件、记忆和画布 |
| `0048_memory_sources.sql` | `memories.source_session_id` / `source_message_id`：自动记忆可追溯来源对话，来源删除时 `SET NULL` |
| `0049_session_drafts.sql` | `session_drafts`：按 tenant/space/session/user 保存私有输入草稿，带 RLS、项目 ACL 与更新时间 |
| `0050_artifact_export_tokens.sql` | `artifact_export_tokens`：画布短期下载票据仅存 SHA-256 摘要，带过期与消费状态 |
| `0051_saml_sso.sql` | `saml_assertions` / `saml_auth_requests` / `saml_auth_codes`：SAML 断言重放缓存、一次性 RelayState 与 60 秒授权码 |
| `0052_user_file_video.sql` | 扩展 `user_files.kind` 约束以支持 `video`，供文件库跨会话复用视频理解附件 |
| `0053_artifact_comments.sql` | `artifact_comments`：按 tenant/space/artifact 保存画布评论、解决状态与作者，带 RLS 与私有项目 ACL 传播 |
| `0054_artifact_presentations.sql` | 扩展 `artifacts.kind` 约束以支持 `presentation`，幻灯片内容以结构化 JSON 保存并复用版本、分享、导出与协作 |
| `0055_task_webhooks.sql` | `scheduled_tasks` 支持无日程的 `webhook` 类型；全局 `task_webhooks` 仅存 256-bit Webhook token 的 SHA-256 摘要、撤销时间与最近触发时间，供免登录 Webhook 触发 |
| `0056_task_shares.sql` | 全局 `task_shares`：仅存 256-bit 任务分享 token 的 SHA-256 摘要、可选过期与撤销时间，供公开任务模板快照和跨空间导入 |
| `0057_sites.sql` | 全局 `sites`：保存 Canvas 发布站点的公开 slug、标题/描述、内容快照与画布版本，供稳定网址访问与 Remix |
| `0058_public_profiles.sql` | 全局 `public_profiles` 保存账号公开 slug、简介与公开开关；`public_profile_sites` 关联用户精选的已发布 Sites，Site 下线时级联移除展示 |
| `0059_locked_chats.sql` | `sessions.locked` / `locked_at`；全局 `locked_chat_pins` 保存 Argon2 PIN 哈希与失败节流状态，`locked_chat_unlocks` 仅存 15 分钟解锁令牌的 SHA-256 摘要；限制性 RLS 将会话锁定传播到消息、运行、事件、用量、画布、评论和草稿 |
| `0060_mcp_multi_account_oauth.sql` | `mcp_user_oauth_accounts`：按 tenant/space/server/user 保存多个命名 OAuth 账号、非敏感提示与默认标记，带 RLS、标签唯一和单默认部分唯一索引；旧 `mcp_user_oauth` 记录迁移为默认账号，`mcp_oauth_states` 增加连接 ID、标签与账号提示 |
| `0061_locked_chat_mutation.sql` | 更新 `app_locked_chat_access`：允许仓库层在事务内以 `app.locked_chat_mutation=on` 完成所有者锁会话写入，普通读取仍需有效解锁令牌，worker 继续使用受控 bypass |
| `0062_github_connections.sql` | `github_connections`：按 tenant/space/user 保存 GitHub 登录名、显示名、头像及主密钥密封的 access token；复合主键、强制 RLS，只允许当前用户查询和替换自己的连接 |
| `0063_agent_hooks.sql` | `agent_hooks`：按 tenant/space 保存受信任的 Managed MCP Hook 名称、事件、正则 matcher、MCP server/tool、JSON 参数模板、超时、启停与创建者，带 RLS 和事件查询索引 |
| `0064_agent_command_hooks.sql` | 为 `agent_hooks` 增加 `handler_type`（`mcp_tool` / `command`）与 `command`；允许 Command handler 不填 server/tool，并约束两种 handler 的目标字段与命令长度 |
| `0065_service_accounts.sql` | `users.is_service_account`；RLS 保护的 `service_accounts` 保存名称、角色、启用状态与 shadow user；全局 `service_account_tokens` 只保存 token SHA-256、scopes、到期/撤销时间与创建者，供认证前按 hash 查找 |
| `0066_environment_profiles.sql` | RLS 保护的 `environment_profiles`：按 tenant/space 保存名称、镜像、vCPU、内存、install/start script、最多 64 项非敏感环境变量、最多 32 个 `required_secrets` 名称、作为其子集的 `network_secrets`、可选 `vpn_secret` 名称、最多 64 个 `allowed_hosts` 出站模式、发布状态、private/space 可见范围与创建者；约束禁止 `private` 与 `published` 同时出现，不保存任何密钥值 |
| `0067_environment_secrets.sql` | 个人环境密钥库 `environment_secrets`：按 tenant/space/user 隔离，名称统一大写，只保存 `LANTING_MASTER_KEY` 加密后的 ciphertext/nonce；受 tenant RLS 保护，列表与响应不读取密文 |
| `0068_member_run_quota.sql` | `space_settings.member_run_quota_per_day`：可选成员级每日 run 配额（1–1,000,000）；NULL 表示成员不限额，网关与 worker 原子领取路径同时执行空间配额和成员配额 |
| `0069_workspace_domains.sql` | RLS 保护的 `workspace_domains`：按 tenant/space 保存租户内唯一的规范化邮箱域名、一次性 DNS TXT token、验证时间与 `member` / `viewer` 自动加入角色；认证解析器只消费已验证域名且不覆盖现有 membership |
| `0070_workspace_ip_allowlist.sql` | `space_settings.allowed_ip_cidrs`：最多 64 个规范化 CIDR，空列表表示不限制；认证中间件按直连对端和可信代理链执行工作区网络准入 |
| `0071_audit_webhook_streaming.sql` | RLS 保护的 `audit_webhooks` 保存加密签名密钥、端点与投递健康度；`audit_webhook_deliveries` 作为同事务 outbox 保存待投递审计事件、重试计划与终态 |
| `0072_agent_store_policy.sql` | `space_settings.agent_store_browsing_enabled` / `agent_store_publishing_enabled`：工作区级 Agent Store 浏览与发布控制 |
| `0073_workspace_defaults.sql` | `space_settings.default_model` / `workspace_instructions`：工作区默认模型与最多 8,000 字符的统一指令；默认模型在请求、Agent、项目之后作为 run 与定时任务的回退值 |
| `0074_file_exports.sql` | 全局 `file_export_tokens`：个人文件短期下载票据，仅存 token SHA-256，按 tenant/file 建索引并随文件删除级联失效 |
| `0075_group_chat_reads.sql` | RLS 保护的 `session_read_cursors`：每个群聊参与者一个单调已读位置，按 tenant/session/user 唯一，受会话所属项目限制性 ACL 约束并随消息、会话或用户删除级联清理 |
| `0076_space_hierarchy_local_auth.sql` | 空间父子关系与配置继承、自部署管理员本地密码凭据/会话、工作区插件描述与租户隔离 |
| `0077_workspace_plugin_manifest.sql` | `workspace_plugins.manifest jsonb`：自定义插件声明式清单（如输入框 `commands`），仅允许 JSON 对象 |
| `0078_model_configs.sql` | RLS 保护的 `model_configs`：团队/个人模型配置、加密 Token、Base URL 与模型能力 JSON；按 tenant/space/scope 与 tenant/user 建索引 |
| `0079_gitlab_connections.sql` | RLS 保护的 `gitlab_connections`：按用户保存加密 GitLab Token、登录名与头像，主键为 tenant/space/user |
| `0080_connectors.sql` | 复用 `scheduled_tasks` 保存自定义 Webhook 连接器：新增可选 `agent_id` 与 `source_kind`（`task` / `connector`），并为连接器列表建立租户空间索引 |
| `0081_project_sources_and_connection_urls.sql` | 项目增加可选 `repository_url`；GitHub/GitLab 连接增加规范化 `base_url`，保留原表与 RLS，兼容未传 URL 的旧客户端 |

迁移按**文件名顺序**执行，只在一个全新的数据卷上跑一次；新增迁移只要放进
`crates/store/migrations/` 就会被 `deploy/docker-compose.yml` 与 CI 自动带上。

### 2.2 环境变量（逐项对应读取它的 crate）

| 变量 | 读取方 | 说明 |
|---|---|---|
| `LANTING_DATABASE_URL` | `lanting-config` | 缺省 `postgres://lanting_app:lanting_app_dev_changeme@localhost:5432/lanting` |
| `LANTING_REDIS_URL` | `lanting-config` | 缺省 `redis://localhost:6379` |
| `LANTING_BIND_ADDR` | `lanting-config` | 缺省 `127.0.0.1:8080` |
| `LANTING_OIDC_ISSUER` / `LANTING_OIDC_AUDIENCE` / `LANTING_OIDC_JWKS_URL` | `lanting-auth` | 同时配置 issuer 与 audience 后启用 OIDC；未显式给 JWKS URL 时走标准 discovery |
| `LANTING_OIDC_CLIENT_ID` | `lanting-auth` | 客户端从 `/auth/config` 自动获取的公开 client id，缺省 `lanting-client` |
| `LANTING_DEFAULT_TENANT_ID` | `lanting-auth` | 单租户部署在 token 未携带 `tenant_id` 时使用的 tenant UUID |
| `LANTING_SAML_IDP_METADATA` / `LANTING_SAML_IDP_METADATA_FILE` | `lanting-auth` | IdP metadata XML 或其文件路径；与下面变量一起启用 SAML SSO |
| `LANTING_SAML_ENTITY_ID` / `LANTING_SAML_ACS_URL` | `lanting-auth` | SP entityID 与 Assertion Consumer Service URL |
| `LANTING_SAML_DEFAULT_TENANT_ID` / `LANTING_SAML_SESSION_SECRET` | `lanting-auth` | SAML 登录落到的 tenant 与至少 32 字节的会话签名密钥 |
| `LANTING_SAML_EMAIL_ATTRIBUTE` / `LANTING_SAML_DISPLAY_NAME_ATTRIBUTE` | `lanting-auth` | 邮箱与显示名称属性名，缺省 `email` / `displayName` |
| `LANTING_WEB_DIR` | `lanting-gateway` | 可选的 NSH Web 静态目录；应用镜像默认 `/usr/share/lanting/web` |
| `LANTING_PUBLIC_URL` | `lanting-gateway` | MCP 与 Agent Action OAuth 回调的公开基址；缺省由请求 `Host` / `X-Forwarded-Proto` 推导 |
| `LANTING_DOH_URL` | `lanting-gateway` | 发布者域名验证使用的 DNS-over-HTTPS JSON 端点；缺省 `https://cloudflare-dns.com/dns-query` |
| `LANTING_FFMPEG_BIN` / `LANTING_FFPROBE_BIN` | `lanting-gateway` | 视频理解使用的 ffmpeg / ffprobe 可执行文件；缺省从 `PATH` 查找 `ffmpeg` / `ffprobe` |
| `LANTING_COMPUTER_EGRESS_NETWORK` / `LANTING_COMPUTER_EGRESS_PROXY_URL` | `lanting-computer` | 云电脑连接的内部网络与 egress proxy URL；缺省 proxy 为 `http://lanting-egress:3128`，非空 `allowed_hosts` 必须配置内部网络 |
| `LANTING_COMPUTER_VPN_IMAGE` | `lanting-computer` | 可选 WireGuard VPN sidecar 镜像；配置 `vpn_secret` 时必须设置，runtime 会为每台云电脑启动并回收独立 sidecar |
| `LANTING_EGRESS_POLICY_SECRET` | `lanting-computer`、`lanting-gateway` broker 与 egress proxy | 至少 32 字节的共享密钥；用于签发/校验绑定 computer ID 的策略令牌，并作为 proxy-only broker Bearer 密钥 |
| `LANTING_CREDENTIAL_BROKER_URL` | egress proxy | 网络凭据 broker 地址；缺省 `http://server:8080/internal/egress/credentials`，只接受有效签名策略令牌和 proxy-only Bearer 密钥 |
| `LANTING_EXPERIMENTAL_FEATURES` | `lanting-gateway` | 控制 `/auth/config.features.experimental`；自托管 Compose 默认关闭云电脑与 Agent 团队入口 |
| `LANTING_RATE_LIMIT_RPS` / `LANTING_RATE_LIMIT_BURST` | `lanting-gateway` | 每用户令牌桶速率与突发容量，默认 `50` / `100`；超限回 `429 rate_limited` |
| `LANTING_TRUSTED_PROXY_CIDRS` | `lanting-gateway` | 允许提供 `X-Forwarded-For` 的反向代理 CIDR（逗号分隔）；未配置时始终使用 TCP 直连对端，配置后从右到左剥离可信跳点 |
| `LANTING_SEARXNG_URL` | `lanting-tools`（worker 构造工具时） | 配置后启用 `web_search`，通过 SearXNG JSON API 返回标题、链接与摘要 |
| `LANTING_WEB_FETCH_HOSTS` | `lanting-tools`（worker 构造工具时） | 逗号分隔的 `web_fetch` 主机白名单，支持精确主机和子域；响应限制 512 KB / 20k 字符 |
| `LANTING_S3_ENDPOINT`、`LANTING_S3_REGION`、`LANTING_S3_BUCKET`、`LANTING_S3_ACCESS_KEY`、`LANTING_S3_SECRET_KEY` | `lanting-config` | S3 兼容存储；`s3_secret_key` 不出现在 `Debug` 输出里 |
| `LANTING_LOG_LEVEL` | `lanting-config` | 缺省 `info` |
| `LANTING_DEV_TOKEN` | `lanting-auth` | 缺省 `dev-token` |
| `LANTING_DEV_TENANT_ID` / `LANTING_DEV_SPACE_ID` / `LANTING_DEV_USER_ID` | `lanting-auth` | 缺省由 token 确定性派生 |
| `LANTING_DEV_ROLE` | `lanting-auth` | 缺省 `owner` |
| `LANTING_MASTER_KEY` | `lanting-store::crypto` | 32 字节（64 位 hex 或 base64）；缺失 / 非法时 **模型服务密钥与模型配置禁用**，`POST /credentials` 返回 `503 byok_disabled`，`POST /model-configs` 返回 `503 model_config_disabled` |
| `LANTING_QUOTA_MAX_RUNS_PER_DAY` | `lanting-agent::quota`（网关与 worker 都读） | 每 space 每 UTC 日的 run 上限；未设 / `0` 为不限 |
| `LANTING_DEFAULT_MODEL` | `lanting-server` | 新 run 的模型；缺省 `mock-model` |
| `LANTING_WORKER_TENANT_IDS` | `lanting-worker` | 逗号分隔的租户 UUID 白名单；一个 worker 按轮询顺序处理这些租户的 run、文档与审计外送。未设置时沿用 dev principal 的单个租户 |
| `LANTING_DEFAULT_PROVIDER` | `lanting-worker` | 模型不在目录中时使用的 provider；已知模型按模型目录自动选择 |
| `LANTING_OPENAI_API_KEY` / `LANTING_OPENAI_BASE_URL` | `lanting-worker`（摄取/嵌入与 OpenAI 回退）、`lanting-gateway`（查询嵌入） | 未配 key 时 worker 的嵌入用离线 `MockProvider`，网关的 `/knowledge/search` 退化为纯全文检索；聊天 run 优先使用 space 模型服务密钥 |
| `LANTING_ANTHROPIC_API_KEY` / `LANTING_ANTHROPIC_BASE_URL`、`LANTING_GEMINI_API_KEY` / `LANTING_GEMINI_BASE_URL`、`LANTING_OPENAI_COMPAT_API_KEY` / `LANTING_OPENAI_COMPAT_BASE_URL` | `lanting-worker` | 对应 provider 的部署级默认凭据与可选 base URL；space 没有模型配置或模型服务密钥时回退到这些变量 |
| `LANTING_EMBEDDING_MODEL` | `lanting-knowledge`（worker 与网关都读） | 嵌入模型名，缺省 `text-embedding-3-small`；worker 写 `chunks` 与网关查查询向量必须用同一个模型 |
| `LANTING_EMBEDDING_DIM` | `lanting-knowledge`（worker 与网关都读） | 查询嵌入维度，缺省 `1536`，**必须与 `0003_knowledge.sql` 里的 `vector(1536)` 一致**；不一致时启动打 `warn` 日志（见 ADR 0009 的维度耦合代价） |
| `LANTING_MAX_COMPUTERS_PER_SPACE` | `lanting-computer`（网关构造 `ComputerManager` 时读取） | 每个 space 同时存活的电脑上限，缺省 `2`；非法值打 warning 后按缺省；`POST /computers` 超限回 `409 computer_quota_exceeded` |
| `LANTING_COMPUTERD_ADDR` | `lanting-computerd` | daemon 监听地址，缺省 `0.0.0.0:7777` |
| `LANTING_COMPUTERD_URL` | `lanting-gateway`（`WsTerminalConnector`） | 终端代理连接 `computerd` 的 WebSocket URL，缺省 `ws://127.0.0.1:7777/terminal`；URL 里的 `{computer_id}` 会替换成电脑 id |
| `LANTING_COMPUTERD_HTTP_URL` | `lanting-gateway`（`HttpComputerOps`）、`lanting-worker`（工具、Command Hooks、项目文档） | 网关与 worker 调用 `computerd` 的 `exec/fs` HTTP URL，默认 `http://127.0.0.1:7777`，支持 `{computer_id}`；自托管 Podman/Docker 指向 `http://host.containers.internal:7777` |
| `LANTING_COMPUTERD_TOKEN` | `lanting-computerd`、`lanting-gateway`、`lanting-worker`、`lanting-tools` | 可选 bearer token；设置后除 `/healthz` 外所有 `computerd` 接口都要求 `Authorization: Bearer` 或 `x-lanting-computer-token`。自托管安装脚本自动生成并同步到 server/worker |
| `LANTING_LOCAL_COMPUTER_ENABLED` | `lanting-worker` | 设为 `true` 时，如果 space 没有 ready 电脑，run 自动挂载内置本机 computer id，使 `computer_exec` / `computer_fs` / `browser` 可经 `LANTING_COMPUTERD_HTTP_URL` 操作宿主机工作区 |
| `LANTING_COMPUTERD_WORKSPACE` | `lanting-computerd` | 工作区根目录；容器默认 `/workspace`，本机安装脚本默认 `$HOME`，本机调试回退当前目录 |
| `LANTING_PROJECT_DOC_FALLBACK_FILENAMES` | `lanting-worker` | 逗号分隔的仓库指令备用文件名，位于 `AGENTS.override.md` / `AGENTS.md` 之后；最多 16 项，拒绝路径分隔符与 `..` |
| `LANTING_PROJECT_DOC_MAX_BYTES` | `lanting-worker` | 仓库指令最大字节数，默认 `32768`，允许 `1–262144`，超长内容按 UTF-8 边界截断 |
| `LANTING_SKILLS_DIR` | `lanting-worker` | 导入 `SKILL.md` 的本地仓库目录 |
| `LANTING_MCP_SERVERS` | `lanting-worker` | HTTP MCP server JSON 数组，元素为 `{name,url,bearer?}` |
| `LANTING_GITHUB_API_URL` | `lanting-gateway`、`lanting-worker` | GitHub REST API 基址，缺省 `https://api.github.com`；用于 GitHub Enterprise 或测试端点 |
| `LANTING_STREAM_URL` | `lanting-gateway` | 可选 Selkies 串流 sidecar WebSocket 地址，缺省 `ws://127.0.0.1:8082/stream` |
| `LANTING_TEST_DATABASE_URL` / `LANTING_TEST_APP_DATABASE_URL` | `lanting-store` 集成测试 | 仅测试用；未设置时 RLS 探针自跳过 |

除测试变量外，所有变量都是**可选**的：缺省即本地开发默认值，且仓库里没有任何
密钥字面量（主密钥只从环境变量读，见 ADR 0007）。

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
│   ├── knowledge/              # 知识库：分块 / 嵌入 / 混合检索 / 摄取流水线
│   ├── computer/               # 云电脑生命周期（ComputerRuntime / ComputerManager）
│   ├── computerd/              # 远程电脑内的 PTY daemon 二进制
│   ├── agent/                  # agent 运行时
│   ├── gateway/                # NSH 网关（HTTP / SSE / 终端 WebSocket 代理）
│   ├── server/                 # API 进程二进制
│   └── worker/                 # worker 进程二进制
├── apps/
│   └── client/                 # NSH 应用（三端同一份 TSX）
├── deploy/                     # docker-compose（本地开发）
├── docs/                       # 架构与 ADR
│   ├── architecture.md
│   └── adr/
├── images/
│   └── computer/               # 远程电脑镜像（Dockerfile，ENTRYPOINT = computerd）
├── packages/
│   └── schema/                 # crates/types 生成的 TypeScript 契约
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
`App.test.tsx` 与 `src/sse.test.ts` 覆盖流式渲染与 SSE 解析；`src/voice.ts` 的
`SpeechStream` / `SpeechPlayer` 负责分句流式朗读与连续监听，用户开口时清空播放队列并取消
当前 run。详见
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
    G->>P: 配额检查：COUNT(DISTINCT run_id) FROM usage_records<br/>（本 space、今日 UTC 窗口，租户上下文内）
    alt 已达 LANTING_QUOTA_MAX_RUNS_PER_DAY（0 为不限）
        G-->>C: 429 quota_exceeded（不建 run）
    else 未超限
        G->>P: BEGIN; set_config('app.tenant_id', …, true)
        G->>P: INSERT runs（status = 'queued'）
        G->>P: INSERT messages（role = 'user'，run_id = 本次 run）
        G->>P: COMMIT
        G-->>C: 201 Run（id / session_id / status / created_at 完整对象）
    end

    C->>G: GET /runs/{run_id}/events?from_seq=0
    G-->>C: SSE 流：先重放 run_events 历史，再 tail（心跳 + 事件，id = seq）

    W->>P: claim：FOR UPDATE SKIP LOCKED 按候选 run 自己的 space 检查今日配额<br/>选中 eligible queued 并置 streaming
    W->>P: 写 run.started
    W->>P: 按 run 的 space 加载 MCP/Skill 与 ready 电脑
    W->>P: 解析模型对应 provider；优先解密该 space 最新 BYOK，否则回退部署环境变量
    W->>M: stream_chat（规范 parts，按模型能力降级）
    loop 每个增量
        M-->>W: delta chunk
        W->>P: 批量写 run_events（seq 单调递增，100 ms 或 1 KB 一批）
        W->>R: PUBLISH run:{run_id}
        R-->>G: 订阅到通知（唤醒）
        G->>P: 按 seq > last 读 run_events（租户上下文内）
        G-->>C: SSE event（id: seq）
        C->>C: 帧节流合并后 set，渲染增量
    end
    Note over W,P: 有 tool call 时进入持久化审批与工具循环；<br/>工具结果写 tool.result 后回灌模型，直到完成或触达预算
    W->>P: 折叠增量写入 assistant message，run 置 completed，写 run.completed
    W->>P: 写 usage_records（provider / model / input_tokens / output_tokens）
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
5. **配额在建 run 之前查、在领取之前再查一次**：网关回 `429 quota_exceeded`，
   worker 超限就不 claim。口径是 `usage_records` 当日 `COUNT(DISTINCT run_id)`，
   两处共用 `Quota::day_window` 对「今天」的定义，所以并发下允许短时间轻微超出
   （ADR 0008）。
6. **用量只在 run 收尾时落一条 `usage_records`**：`GET /usage` 的求和与配额计数
   读的是同一张表，没有第二份计数。
7. **鉴权双模式**：未配置 OIDC 时，`crates/auth` 用常量时间比较
   `LANTING_DEV_TOKEN` 并派生 dev principal；配置 issuer + audience 后，校验
   OIDC JWT 的签名、`exp` / `iss` / `aud` / `sub`，JWKS 懒加载并缓存 5 分钟。
   所有受保护路由按用户走令牌桶限流，超限回 `429 rate_limited`。

### 4.1 知识库摄取与检索时序

摄取链路（M2）：

```mermaid
sequenceDiagram
    autonumber
    participant C as NSH 客户端 (TSX)
    participant G as gateway (axum)
    participant P as PostgreSQL
    participant W as worker（摄取循环）
    participant M as 嵌入模型

    C->>G: POST /documents {collection_id?, name, mime, content}
    G->>G: auth → authz::can(role, Action::WriteKnowledge)<br/>校验 name 非空、mime ∈ {text/plain, text/markdown, text/html}、content 非空
    G->>P: BEGIN; set_config('app.tenant_id', …) ; INSERT documents（status = 'pending'）
    G-->>C: 201 Document（status = pending）
    Note over C,G: 此时文档还搜不到；GET /documents 轮询 status

    W->>P: claim：FOR UPDATE SKIP LOCKED 选中 pending 并置 indexing
    W->>W: chunk_text(content, ChunkOptions) —— 结构感知分块 + 重叠窗口
    W->>M: embed（每批 ≤ 64 条，LANTING_EMBEDDING_MODEL）
    alt 全部成功
        M-->>W: 向量（维度 = LANTING_EMBEDDING_DIM，须为 1536）
        W->>P: DELETE 旧 chunks；INSERT chunks（content / page / char_offset / embedding / tsv 生成列）
        W->>P: UPDATE documents SET status = 'ready', error = NULL
    else 分块 / 嵌入 / 写库任一步失败
        W->>P: UPDATE documents SET status = 'failed', error = <截断到 500 字的错误>
    end
    Note over W,P: 空队列退避 500 ms；Ctrl-C 等当前文档收尾<br/>嵌入不可用时 documents 仍入库，只是停在 failed

    C->>G: GET /knowledge/search?q=&collection_id=&project_id=&top_k=
    G->>G: auth → authz::can(role, Action::ReadKnowledge)
    G->>M: embed([q])（未配 LANTING_OPENAI_API_KEY 或失败时跳过，退化为纯全文）
    G->>P: 一条 SQL：semantic CTE（embedding <=> $q，ROW_NUMBER）∪ fulltext CTE<br/>（tsv @@ websearch_to_tsquery('english', q)，ts_rank_cd）<br/>→ RRF：SUM(1.0 / (60 + rank))，按 score 倒序取 top_k
    G-->>C: SearchHit[]（chunk_id / document_id / document_name / content / page / char_offset / score）
```

检索链路的硬约束：

1. **融合在 SQL 里做，不在进程里做**：两路候选各自用窗口函数排名，再在同一个
   `GROUP BY` 里按 `1 / (60 + rank)` 求和（RRF，`k = 60`），所以分页、`top_k`
   和 `collection_id` 过滤都只有一处（ADR 0009）。
2. **`embedding` 允许为 NULL**：嵌入服务不可用时文档仍入库，只是停在 `failed`；
   向量列为 NULL 的行不会进入 semantic 路，只会被全文路捞到。
3. **查询向量与入库向量必须同模型同维度**：`LANTING_EMBEDDING_DIM` 与迁移里的
   `vector(1536)` 不一致时，worker 与网关启动都会打 `warn` 日志。
4. **`chunks` 与业务表同一层 RLS**：两条 CTE 都带 `tenant_id` + `space_id` 过滤，
   租户上下文由 `store.begin_tenant` 设定，没有绕过 RLS 的检索通道。

### 4.2 云电脑时序（创建 → 终端连接 → 回收）

```mermaid
sequenceDiagram
    autonumber
    participant C as NSH 客户端 (TSX)
    participant G as gateway (axum)
    participant P as PostgreSQL
    participant M as ComputerManager
    participant R as ComputerRuntime（Docker / Memory）
    participant D as computerd（电脑容器内）

    C->>G: POST /computers {name?, image?, cpu_limit?, memory_mb?}
    G->>G: auth → authz::can(role, Action::WriteComputer)
    G->>M: create(tenant, space, owner, input, now)
    M->>P: BEGIN; set_config('app.tenant_id', …)<br/>COUNT(*) FROM computers WHERE space_id = ? AND state <> 'destroyed'
    alt 已达到 LANTING_MAX_COMPUTERS_PER_SPACE（默认 2）
        M-->>G: ComputerError::QuotaExceeded
        G-->>C: 409 computer_quota_exceeded
    else 未超限
        M->>P: INSERT computers（state = 'provisioning'，volume_key，expires_at）
        M->>R: start(Spec{id, image, cpu_limit, memory_mb, volume_key})
        R-->>M: Handle（容器名 = 电脑 id）
        M->>P: UPDATE computers SET state = 'ready'
        G-->>C: 201 Computer = {id,name,state,image,cpu_limit,memory_mb,expires_at,created_at}
    end

    C->>G: GET /computers/{id}/terminal（Authorization: Bearer 或 ?token=）
    G->>G: auth → authz::can(role, Action::WriteComputer)
    G->>P: 租户上下文内 SELECT computers（RLS 下查不到即 404）
    G->>D: WebSocket 连接 LANTING_COMPUTERD_URL（代理 LANTING_COMPUTERD_ADDR，可带 LANTING_COMPUTERD_TOKEN）
    D->>D: spawn($SHELL 或 /bin/sh, cols, rows)，portable-pty
    C<->>G: {"type":"stdin"/"resize", ...} 文本帧
    G<->>D: 原样透传文本帧
    D-->>G: {"type":"stdout","data":"<base64 字节>"}
    G-->>C: 原样透传
    D-->>G: {"type":"exit","code":N}（shell 退出）

    Note over M,R: 回收：reap_expired(now) 扫描 space 的电脑<br/>expires_at <= now → 运行中的先 stop(keep_volume=true)，再置 destroyed<br/>state = idle 且超过空闲阈值 → stop(keep_volume=true) 并置 suspended
    Note over C,G: DELETE /computers/{id}：stop(handle, keep_volume=true) 并置 destroyed，<br/>保留 volume_key；重复删除是 no-op，恒回 204
```

云电脑链路的硬约束：

1. **电脑是一等对象**：状态机与配额在 `computers` 表上，不依附于 run；
   `destroyed` 是终态，行保留（幂等删除 + 审计），卷键 `volume_key` 保留。
2. **每次数据库访问都在租户事务里**：`PgComputerStore` 与其它仓储一样走
   `Store::begin_tenant`，`computers` 的 RLS 策略照常生效；终端连接前先用
   `get_computer` 在当前租户内确认归属，跨租户 id 是 404。
3. **容器运行时是 trait**：`DockerRuntime` 施加非 root / 只读 rootfs /
   `--network none` / cgroup 限额 / `cap_drop ALL`；`MemoryRuntime` 让生命周期
   单测不依赖 Docker daemon。容器**不是**安全边界，M7 换 microVM
   （ADR 0010）。
4. **终端是 PTY 字节流 + JSON 文本帧**：`stdin` / `stdout` 的 `data` 是
   base64 字节（控制序列与跨读 UTF-8 不截断），`resize` 校验 1..=1000；
   网关只透传不解析，服务端不渲染终端。

## 5. 网关路由（`crates/gateway`）

| 方法 | 路径 | 请求体 / 查询 | 响应 | authz |
|---|---|---|---|---|
| `GET` | `/healthz` | — | `{"status":"ok"}` | 无 |
| `GET` | `/readyz` | — | `{"status":"ready"}` | 无 |
| `GET` | `/auth/config` | — | `{mode, password_login, oidc?, saml?, features}` | 无 |
| `GET` | `/auth/saml/metadata` | — | SAML SP metadata XML | 无 |
| `GET` | `/auth/saml/login` | `?redirect_uri=&state=` | 302 到 IdP 或自动提交 POST 表单 | 无 |
| `POST` | `/auth/saml/acs` | `SAMLResponse` + `RelayState` 表单 | 302 到客户端回调并携带 `saml_code` / `state` | 无 |
| `POST` | `/auth/saml/exchange` | `{code}` | `{access_token, token_type, expires_in}` | 无（一次性 code） |
| `GET` / `PATCH` | `/me` | `{display_name?, preferences?}` | `{user_id,email,display_name,tenant_id,memberships,preferences}` | OIDC/dev identity |
| `POST` | `/imports/preview` | `{source, payload}` | 导入 counts、冲突、warning 与 `needs_setup`（无写入） | `WriteProject` |
| `POST` | `/imports` | `{source, payload}` | imported/skipped counts、新 ID 与待配置项（201） | `WriteProject`；Skills/MCP/Hooks 另需 `WriteTooling` |
| `POST` | `/imports/scan` | `{source, path?}` | 本机 Agent 会话扫描结果（不写入） | `WriteProject` |
| `POST` | `/imports/scan/import` | `{source, keys}` | 仅导入勾选会话的 imported/skipped counts（201） | `WriteProject` |
| `GET` / `PUT` | `/me/builder-profile` | `{display_name, website_url?}` | 发布者名称、网站、域名与验证记录 | authenticated |
| `POST` | `/me/builder-profile/verify` | — | 验证 DNS TXT 后的发布者资料 | authenticated |
| `GET` / `PUT` | `/me/public-profile` | `{slug, bio?, is_public?}` | 账号公开资料与可展示 Sites | authenticated |
| `PUT` / `DELETE` | `/me/public-profile/sites/{site_id}` | — | 添加或移除精选 Site 后的资料 | authenticated |
| `GET` | `/profiles/{slug}`、`/profiles/{slug}/json` | — | 公开资料 HTML / JSON | 无（仅公开资料） |
| `GET` / `PUT` / `DELETE` | `/me/locked-chat-pin` | `{current_pin?, pin}` | PIN 状态 / 设置或更换 / 关闭并解锁 | authenticated |
| `POST` | `/me/locked-chat/unlock` | `{pin}` | `{token, expires_at}`（15 分钟内存令牌） | authenticated |
| `GET` | `/sessions/locked` | `X-Lanting-Locked-Chat` | 已解锁的锁定会话列表 | `ReadSession` + unlock grant |
| `POST` | `/sessions/{id}/lock`、`/sessions/{id}/unlock` | unlock header for unlock | 锁定 / 解除锁定后的会话 | `WriteSession` |
| `GET` / `POST` | `/spaces` | `{name}` | membership / membership list | `ReadWorkspace` / `WriteWorkspace` |
| `PATCH` / `DELETE` | `/spaces/{id}` | `{name}` | space / 204 | `WriteWorkspace` |
| `GET` | `/members` | — | `Member[]` | `ReadMember` |
| `PATCH` / `DELETE` | `/members/{user_id}` | `{role}` | member / 204 | `WriteMember` |
| `GET` / `POST` | `/space/domains` | `{domain, auto_join_role:"member"\|"viewer"}` | 域名策略列表 / 待验证策略（201） | `ReadMember` / `WriteMember` |
| `POST` | `/space/domains/{id}/verify` | — | DNS TXT 验证后的策略 | `WriteMember` |
| `DELETE` | `/space/domains/{id}` | — | 204 | `WriteMember` |
| `GET` / `PUT` | `/space/audit-webhook` | `{enabled, url?}` | 当前审计外送配置 / 更新后的配置（首次创建或轮换时一次性返回密钥） | `ReadAudit` / `WriteTooling` |
| `POST` | `/space/audit-webhook/rotate-secret` | — | 新签名密钥仅返回一次 | `WriteTooling` |
| `POST` | `/space/audit-webhook/test` | — | 202，排队一个 `audit_webhook.test` 事件 | `WriteTooling` |
| `GET` | `/agent-store/policy` | — | `{browsing_enabled, publishing_enabled}` | `ReadAgent` |
| `PUT` | `/agents/{id}/store` | `{category, tags}` | 发布或更新目录条目 | `WriteAgent` + 发布策略 |
| `GET` / `POST` | `/invitations` | `{email,role}` | invitation list / one-time token | `InviteMember` |
| `DELETE` | `/invitations/{id}` | — | 204 | `InviteMember` |
| `POST` | `/invitations/{token}/accept` | — | `Me` | authenticated identity |
| `GET` | `/scim/v2/ServiceProviderConfig`、`/ResourceTypes`、`/Schemas` | — | SCIM 2.0 能力发现 | `scim` scope + owner/admin PAT |
| `GET` / `POST` | `/scim/v2/Users` | `{userName, externalId?, displayName?, active?}`；`?filter=&startIndex=&count=` | SCIM ListResponse / User（201） | `scim` scope + owner/admin PAT |
| `GET` / `PUT` / `PATCH` / `DELETE` | `/scim/v2/Users/{id}` | SCIM User / PatchOp | User / 204 | `scim` scope + owner/admin PAT |
| `GET` | `/scim/v2/Groups` | `?filter=&startIndex=&count=` | 四个固定角色组的 ListResponse | `scim` scope + owner/admin PAT |
| `GET` / `PUT` / `PATCH` | `/scim/v2/Groups/{id}` | Group / PatchOp | Group | `scim` scope + owner/admin PAT |
| `GET` | `/audit-events` | `?limit=` | `AuditEvent[]` | `ReadAudit`（owner/admin） |
| `GET` | `/compliance/conversations` | `?q=&from=&to=&user_id=&session_id=&limit=` | 合规检索结果（含完整消息、作者与保全状态） | `ReadAudit`（owner/admin） |
| `GET` | `/compliance/export` | 同上 + `format=json\|jsonl\|csv` | 附件下载并记录 `compliance.export` 审计 | `ReadAudit`（owner/admin） |
| `GET` | `/projects` | — | `Project[]` | `ReadProject` |
| `POST` | `/projects` | `{name, instructions?, default_model?, repository_url?, visibility?}` | `Project`（201）；仓库地址支持 HTTP(S)、SSH 与 `git@host:path`，拒绝内嵌凭据 | `WriteProject` |
| `PATCH` | `/projects/{id}` | 同上，任意子集 | `Project` | `WriteProject` |
| `DELETE` | `/projects/{id}` | — | 204（会话转为无项目） | `WriteProject` |
| `GET` / `POST` | `/projects/{id}/shares` | `{expires_in_hours?}` | 分享记录 / `{share, token, path}`（201） | `ReadProject` / `WriteProject` |
| `GET` | `/projects/{id}/members` | — | 所有者与协作者列表 | `ReadProject` |
| `PUT` / `DELETE` | `/projects/{id}/members/{user_id}` | `{role:"editor"\|"viewer"}` | 协作者 / 204 | `WriteProject` + 项目所有者 |
| `GET` | `/project-shares/{token}`、`/json` | — | 公开项目 HTML / 安全快照 | 无（token） |
| `POST` | `/project-shares/{token}/import` | — | 导入后的 `Project`（201） | `WriteProject` |
| `DELETE` | `/project-shares/{id}` | — | 已撤销分享记录 | `WriteProject` |
| `GET` | `/sessions` | `?project_id=&archived=&limit=&offset=` | `Session[]`（默认 50 条） | `ReadSession` |
| `POST` | `/sessions` | `{title?, project_id?, temporary?, group_chat?, participant_user_ids?}` | `Session`（201） | `CreateSession` |
| `POST` | `/sessions/bulk` | `{action, session_ids? \| all?, project_id?, target_project_id?, confirm?}` | `{action, affected}`；`move` 用 `target_project_id` UUID/`null` 移入或移出项目 | `WriteSession` |
| `GET` | `/sessions/search` | `?q=&project_id=&archived=&limit=&offset=` | `Session[]` | `ReadSession` |
| `GET` | `/search` | `?q=&limit=` | `{query, sessions, projects, artifacts, files, documents, knowledge}` | `ReadSession` |
| `PATCH` | `/sessions/{id}` | `{title?, pinned?, archived?, project_id?}` | `Session`；项目变更同步根会话与全部分支 | `WriteSession` |
| `DELETE` | `/sessions/{id}` | — | 204 | `WriteSession` |
| `GET` | `/sessions/{id}/draft` | — | 当前用户私有草稿 `{session_id, text, updated_at}` | `ReadSession` |
| `PUT` | `/sessions/{id}/draft` | `{text}`（空字符串清空，≤65,536 字符） | 更新后的私有草稿 | `WriteSession` |
| `GET` / `POST` | `/sessions/{id}/messages` | `GET`：`?limit=&before=<message_id>`；`POST`：与 run 相同的 `input` / `attachments` / 模型与模式字段 | `GET`：最近一页或锚点之前的 `Message[]`；`POST`：`{message, run}`，普通群聊消息只保存，显式 `@ChatGPT` 才创建 run（201） | `ReadSession` / `WriteSession`（触发 run 时另需 `CreateRun`） |
| `GET` / `POST` | `/sessions/{id}/reads` | `POST`：`{message_id}` | 群聊参与者已读游标列表 / 当前用户推进后的游标 | `ReadSession` |
| `GET` | `/sessions/{id}/export` | `?format=markdown\|json` | 完整会话文件（`text/markdown` 或 `application/json`） | `ReadSession` |
| `POST` | `/sessions/{id}/runs` | `{input:{type:"text", text}, model?, attachments?, agent_id?, reasoning_effort?, permission_mode?, mode?, mcp_accounts?, knowledge_collection_ids?, workspace_root?}`；`workspace_root` 仅用于桌面端绑定的本机项目目录 | `Run`（201）／`429 quota_exceeded`；知识集合按空间、项目 ACL 与 Agent 绑定校验；权限模式与本机工作目录写入 run budget 并由 Worker 校验执行 | `CreateRun` |
| `POST` | `/sessions/{id}/branches` | `{before_message_id?, input, model?, attachments?, agent_id?, reasoning_effort?, mode?, mcp_accounts?, knowledge_collection_ids?}` | `{session, run}`（201） | `CreateRun` |
| `GET` | `/sessions/{id}/family` | — | 根会话与全部隐藏分支（`SessionFamilyView[]`，根在前） | `ReadSession` |
| `GET` | `/sessions/{id}/feedback` | — | 当前用户的 `MessageFeedback[]` | `ReadSession` |
| `PUT` | `/messages/{id}/feedback` | `{rating:"up"\|"down"\|null, reason?}` | feedback / null | `WriteSession` |
| `GET` / `POST` | `/sessions/{id}/shares` | `{expires_in_hours?}` | share metadata / 一次性 token | `ReadSession` / `WriteSession` |
| `GET` / `DELETE` | `/shares/{id}` | — | 公开只读 HTML / 撤销结果 | public / `WriteSession` |
| `GET` | `/shares/{token}/json` | — | 隐私过滤后的公开 JSON | public |
| `POST` | `/shares/{token}/fork` | — | 导入当前空间的可继续会话（201） | `CreateSession` |
| `GET` | `/media/{token}` | — | 令牌保护的生成媒体字节（`Content-Type` 来自入库 MIME，`nosniff`） | public |
| `GET` | `/media` | `?session_id=&limit=` | 空间媒体库列表（每项带新签发 `/media/{token}` URL） | `ReadSession` |
| `GET` / `POST` | `/prompts` | `{title, body}` | 当前用户的提示词列表 / 新提示词（201） | `ReadSession` |
| `PATCH` / `DELETE` | `/prompts/{id}` | `{title?, body?}` | 更新后的提示词 / 204 | `ReadSession` |
| `POST` | `/audio/speech` | `{input, voice?, model?, format?, session_id?}` | 合成语音并返回 `{url, mime, model, voice}` | `ReadSession` |
| `GET` / `POST` | `/tasks` | `{name, prompt, schedule_kind, interval_minutes?, timezone?, run_time?, weekdays?, day_of_month?, run_at?, model?, project_id?, session_id?}` | 定时任务列表 / 新任务 | `ReadSession` / `WriteSession` |
| `PATCH` / `DELETE` | `/tasks/{id}` | 任意任务字段 | 更新后的任务 / 204 | `WriteSession` |
| `POST` | `/tasks/{id}/run-now` | — | 标记为立即到期 | `WriteSession` |
| `POST` / `DELETE` | `/tasks/{id}/webhook` | — | 创建/轮换 Webhook（一次性 token） / 撤销后的 Webhook 元数据 | `WriteSession` |
| `POST` | `/task-webhooks/{token}` | 可选 JSON payload（≤16 KiB） | `202 {"accepted":true}` | 无（token） |
| `GET` / `POST` | `/tasks/{id}/shares` | `{expires_in_hours?}` | 分享记录 / `{share, token, path}`（201） | `ReadSession` / `WriteSession` |
| `GET` | `/task-shares/{token}`、`/json` | — | 公开任务模板 HTML / JSON | 无（token） |
| `POST` | `/task-shares/{token}/import` | — | 导入后的任务（201） | `WriteSession` |
| `DELETE` | `/task-shares/{id}` | — | 已撤销分享记录 | `WriteSession` |
| `GET` / `POST` / `DELETE` | `/artifacts/{id}/site` | `{title?, description?}` | Site 元数据 / 发布或更新 / 204 下线 | `ReadSession` / `WriteSession` |
| `GET` | `/sites` | — | 当前空间已发布 Site 列表 | `ReadSession` |
| `GET` | `/sites/{slug}`、`/sites/{slug}/json` | — | 公开 Site HTML / JSON 快照 | 无（slug） |
| `POST` | `/sites/{slug}/remix` | — | 新会话与可编辑画布副本（201） | `WriteSession` |
| `GET` / `POST` | `/sessions/{id}/artifacts` | `{title, kind?, language?, content, message_id?}` | 画布列表 / 新画布 | `ReadSession` / `WriteSession` |
| `GET` / `PATCH` / `DELETE` | `/artifacts/{id}` | `{title?, language?, content?}` | 画布详情 / 新版本 / 204 | `ReadSession` / `WriteSession` |
| `GET` | `/artifacts/{id}/versions` | — | `ArtifactVersionView[]`（版本倒序） | `ReadSession` |
| `POST` | `/artifacts/{id}/versions/{version}/restore` | — | 恢复后的新 `Artifact` 版本 | `WriteSession` |
| `POST` | `/artifacts/{id}/exports` | `{format?, expires_in_seconds?}`（`original`/`json`，30–600 秒） | `ArtifactExport`（201，含文件名、MIME、下载路径与到期时间） | `ReadSession` |
| `GET` | `/artifact-exports/{token}` | — | `Content-Disposition: attachment` 画布文件或 JSON 备份 | 无（短期 bearer token） |
| `GET` / `POST` | `/artifacts/{id}/shares` | `{expires_in_hours?}` | 分享记录 / `{share, token, path}`（201） | `ReadSession` / `WriteSession` |
| `GET` | `/artifact-shares/{token}`、`/json` | — | 公开画布 HTML / JSON | 无（token） |
| `POST` | `/artifact-shares/{token}/import` | — | 新会话与可编辑画布副本（201） | `WriteSession` |
| `DELETE` | `/artifact-shares/{id}` | — | 已撤销分享记录 | `WriteSession` |
| `GET` | `/artifacts/{id}/collab` | WebSocket，`?token=` 或 Bearer | 协作房间帧：`sync` / `participants` / `presence` / `update` / `error` | `ReadSession` 连接，`WriteSession` 编辑 |
| `POST` | `/runs/{id}/cancel` | — | `Run`（幂等） | `CancelRun` |
| `GET` | `/runs/{id}/events` | `?from_seq=N` | `text/event-stream` | `ReadSession` |
| `GET` | `/runs/{id}/approvals` | — | `Approval[]` | `ReadSession` |
| `POST` | `/approvals/{id}` | `{decision: "approved"\|"denied"}` | `Approval` | `WriteSession` |
| `GET` | `/models` | `?all=true` | 内置 + 团队 + 个人模型列表（含能力矩阵、来源与配置 selector） | `ReadSession` |
| `GET` / `POST` | `/model-configs` | `{scope, name, provider?, base_url, token?, models}` | 团队/个人模型配置列表 / 新配置（201） | `ReadSession` / `WriteCredential`（团队）或 `CreateRun`（个人） |
| `PATCH` / `DELETE` | `/model-configs/{id}` | 配置字段；Token 留空表示保持不变 | 更新后的配置 / 204 | 同上 |
| `POST` | `/model-configs/fetch-models` | `{base_url, token?, config_id?}` | 从 OpenAI 兼容 `/models` 拉取的模型列表 | `ReadSession` |
| `GET` | `/usage` | `?from=&to=`（RFC 3339，缺省今日） | `{input_tokens, output_tokens, runs}` | `ReadUsage` |
| `GET` | `/credentials` | — | `Credential[]`（脱敏，永不含密钥） | `ReadCredential` |
| `POST` | `/credentials` | `{provider, label?, api_key}` | `Credential`（201）／`503 byok_disabled` | `WriteCredential` |
| `DELETE` | `/credentials/{id}` | — | 204（吊销，行保留） | `WriteCredential` |
| `GET` | `/collections` | `?project_id=` | `Collection[]` = `{id, project_id?, name, created_at}` | `ReadKnowledge` |
| `POST` | `/collections` | `{name, project_id?}` | `Collection`（201） | `WriteKnowledge` |
| `PATCH` | `/collections/{id}` | `{name}` | `Collection` | `WriteKnowledge` |
| `DELETE` | `/collections/{id}` | — | 204（文档保留，只解除归档） | `WriteKnowledge` |
| `GET` | `/documents` | `?collection_id=&project_id=` | `Document[]` = `{id, collection_id, name, mime, byte_size, status, error, created_at}` | `ReadKnowledge` |
| `POST` | `/documents` | `{collection_id?, name, mime, content}` | `Document`（201，`status = pending`）／`400 content_too_large` | `WriteKnowledge` |
| `POST` | `/documents/uploads` | `{name, mime, byte_size?}` | `{object_key, upload_url, expires_in}` | `WriteKnowledge` |
| `DELETE` | `/documents/{id}` | — | 204（连带删 `chunks`） | `WriteKnowledge` |
| `GET` | `/files` | `?kind=&limit=&offset=` | 当前用户个人文件库 | `ReadSession` |
| `POST` | `/files?name=&mime=` | raw file bytes | 上传文件到个人文件库（201） | `WriteSession` |
| `GET` | `/files/{id}` | — | 文件元数据 | `ReadSession` |
| `GET` | `/files/{id}/content` | — | 经网关代理的文件内容 | `ReadSession` |
| `DELETE` | `/files/{id}` | — | 删除个人文件及对象存储内容 | `WriteSession` |
| `GET` | `/knowledge/search` | `?q=&collection_id=&project_id=&top_k=` | `SearchHit[]` = `{chunk_id, document_id, document_name, content, page, char_offset, score}`／`400 query_too_long` | `ReadKnowledge` |
| `GET` | `/chunks/{id}` | — | `Citation` = `{chunk_id, document_id, document_name, content, page, char_offset}` | `ReadKnowledge` |
| `POST` | `/mcp` | JSON-RPC (`initialize` / `tools/list` / `tools/call`) | JSON-RPC response | 视调用工具而定 |
| `POST` | `/mcp-apps/call` | `{name, arguments, approved?}` | 原始 MCP `CallToolResult`（`ask` 需显式确认） | `CreateRun` |
| `GET` / `POST` | `/mcp-servers` | 注册信息 / `{name, transport, endpoint?, oauth_enabled?, oauth_client_id?}` | 当前用户的 MCP Server 与 `oauth_connections[]` / 新建 Server（201） | `ReadTooling` / `WriteTooling` |
| `PATCH` / `DELETE` | `/mcp-servers/{id}` | 注册信息子集 | 更新后的 Server / 204 | `WriteTooling` |
| `POST` | `/mcp-servers/{id}/oauth/start` | `{label?, account_hint?}` | OAuth authorization URL + expiry | `WriteTooling` |
| `GET` | `/mcp-servers/oauth/callback` | `?code=&state=` | public authorization-code callback | public |
| `PUT` | `/mcp-servers/{id}/oauth/{connection_id}/default` | — | 将指定账号设为默认并返回 Server | `WriteTooling` |
| `DELETE` | `/mcp-servers/{id}/oauth/{connection_id}` | — | 断开指定账号，必要时自动提升默认账号 | `WriteTooling` |
| `DELETE` | `/mcp-servers/{id}/oauth` | — | 断开当前用户全部 OAuth 账号 | `WriteTooling` |
| `GET` | `/github/connection` | — | 当前用户的 GitHub 登录名、显示名、头像与连接时间（不含 token） | `ReadTooling` |
| `PUT` | `/github/connection` | `{token, base_url?}` | 将站点或 API URL 规范化为 GitHub API 基址，验证 Token、加密保存并返回脱敏连接状态 | `WriteTooling` |
| `DELETE` | `/github/connection` | — | 删除当前用户保存的 GitHub Token | `WriteTooling` |
| `GET` / `POST` | `/hooks` | Hook 配置 / `{name, event, matcher?, handler_type?, server_name?, tool_name?, command?, input_template?, timeout_secs?, enabled?}` | 当前空间 Hook 列表 / 新建 Hook（201）；`handler_type` 缺省为 `mcp_tool` | `ReadTooling` / `WriteTooling` |
| `PUT` / `DELETE` | `/hooks/{id}` | 替换 Hook 配置 | 更新后的 Hook / 204 | `WriteTooling` |
| `GET` | `/memories` | — | `Memory[]` | `ReadMemory` |
| `POST` | `/memories` | `{scope, content, pinned?, project_id?}` | `Memory`（201） | `WriteMemory` |
| `PATCH` | `/memories/{id}` | `{content?, pinned?}` | `Memory` | `WriteMemory` |
| `DELETE` | `/memories/{id}` | — | 204 | `WriteMemory` |
| `GET` | `/agents` | — | `Agent[]` | `ReadAgent` |
| `POST` | `/agent-builder/draft` | `{description, model?}` | 可编辑 Agent 草稿（名称、描述、系统提示、开场白、模型） | `WriteAgent` |
| `POST` | `/agents` | `{name, description?, system_prompt?, model, tools?, skills?, budget?, conversation_starters?, knowledge_collection_ids?, actions?}` | `Agent`（201） | `WriteAgent` |
| `PATCH` | `/agents/{id}` | 同上任意子集 + `enabled?` | `Agent` | `WriteAgent` |
| `POST` | `/agent-actions/openapi` | `{openapi, base_url?}` | OpenAPI 3 JSON/YAML preview（展开本地 `$ref`） | `WriteAgent` |
| `POST` | `/agents/{id}/actions/{name}/oauth/start` | — | OAuth authorization URL + expiry | `WriteAgent` |
| `GET` | `/agent-actions/oauth/callback` | `?code=&state=` | public authorization-code callback | public |
| `DELETE` | `/agents/{id}/actions/{name}/oauth` | — | 断开当前用户的 Action OAuth 并返回 Agent | `WriteAgent` |
| `GET` / `PUT` / `DELETE` | `/agents/{id}/store` | `{category, tags?}` | 管理源 Agent 的 Store 发布状态 | `ReadAgent` / `WriteAgent` |
| `GET` | `/agent-store` | `?q=&category=&sort=&limit=&offset=` | 跨空间公开 Agent 目录 | `ReadAgent` |
| `GET` | `/agent-store/{id}` | — | 目录详情与当前空间安装状态 | `ReadAgent` |
| `GET` | `/agent-store/{id}/public` | — | 免登录公开 HTML 详情页 | public |
| `GET` | `/agent-store/{id}/public.json` | — | 免登录公开 JSON 元数据 | public |
| `POST` | `/agent-store/{id}/install` | — | 幂等安装目录 Agent 到当前空间 | `WriteAgent` |
| `PUT` / `DELETE` | `/agent-store/{id}/favorite` | — | 收藏或取消收藏目录 Agent | `ReadAgent` |
| `GET` | `/agents/{id}/store/analytics` | `?days=7..90` | 创建者按日安装/运行趋势与累计值 | `ReadAgent` |
| `GET` | `/agents/{id}/versions` | — | 不可变 `AgentVersion[]`（新到旧） | `ReadAgent` |
| `POST` | `/agents/{id}/versions/{version}/restore` | — | 恢复后生成的新 `Agent` 版本 | `WriteAgent` |
| `GET` / `POST` | `/agents/{id}/shares` | `{expires_in_hours?}` | 分享记录 / 一次性 token 与公开路径 | `ReadAgent` / `WriteAgent` |
| `GET` / `DELETE` | `/agent-shares/{id}` | 公开查询用 token；撤销用 share UUID | 非敏感 Agent HTML 资料页 / 撤销结果 | public / `WriteAgent` |
| `GET` | `/agent-shares/{token}/json` | — | 非敏感 Agent JSON 资料 | public |
| `POST` | `/agent-shares/{token}/install` | — | 安装到当前空间的新 `Agent`（201） | `WriteAgent` |
| `DELETE` | `/agents/{id}` | — | 204 | `WriteAgent` |
| `GET` | `/api-keys` | — | `Pat[]`（无明文） | `ReadCredential` |
| `POST` | `/api-keys` | `{name, scopes?}` | `Pat`（明文 token 仅此一次） | `WriteCredential` |
| `DELETE` | `/api-keys/{id}` | — | 204 | `WriteCredential` |
| `GET` / `POST` | `/service-accounts` | — / `{name, role?}` | 服务账号列表 / 新账号（201） | `ReadCredential` / `WriteCredential` |
| `GET` / `PATCH` / `DELETE` | `/service-accounts/{id}` | `{enabled}` | 服务账号 / 更新后账号 / 204 | `ReadCredential` / `WriteCredential` |
| `GET` / `POST` | `/service-accounts/{id}/tokens` | `{name, scopes?, ttl?}`（scopes 必须含 `codex`） | token 元数据列表 / 新 token（201，明文仅一次） | `ReadCredential` / `WriteCredential` |
| `DELETE` | `/service-accounts/{id}/tokens/{token_id}` | — | 已撤销 token 元数据 | `WriteCredential` |
| `GET` | `/computers` | — | `Computer[]` = `{id, name, state, image, cpu_limit, memory_mb, expires_at, created_at}` | `ReadComputer` |
| `GET` / `POST` | `/environments` | `{name, description?, image?, cpu_limit?, memory_mb?, install_script?, start_script?, env_vars?, required_secrets?, network_secrets?, vpn_secret?, allowed_hosts?, published?, visibility?}` | 当前可见环境 / 新环境（201） | `ReadComputer` / `WriteComputer` |
| `GET` / `PATCH` / `DELETE` | `/environments/{id}` | 环境字段子集 | 环境 / 更新后环境 / 204 | `ReadComputer` / `WriteComputer`（创建者或 owner/admin） |
| `GET` / `PUT` / `DELETE` | `/me/environment-secrets`、`/me/environment-secrets/{name}` | `{value}`（仅 PUT） | 名称/时间元数据，永不回显值 | `ReadComputer` / `WriteComputer` |
| `POST` | `/computers` | `{name?, image?, cpu_limit?, memory_mb?, environment_id?}` | `Computer`（201）／`409 computer_quota_exceeded`／`409 missing_environment_secrets`／`502 environment_setup_failed` | `WriteComputer` |
| `POST` | `/internal/egress/credentials` | `{token}`（runtime 签发的策略令牌） | `{values}`，`Cache-Control: no-store` | HMAC 策略令牌 + proxy-only Bearer 密钥（不走用户会话） |
| `GET` | `/computers/{id}` | — | `Computer` | `ReadComputer` |
| `DELETE` | `/computers/{id}` | — | 204（幂等，保留卷） | `WriteComputer` |
| `GET` | `/computers/{id}/terminal` | `?token=`（或 `Authorization: Bearer`） | WebSocket 升级，透传 `computerd` 的 JSON 文本帧 | `WriteComputer` |
| `GET` | `/computers/{id}/stream` | `?token=`（或 `Authorization: Bearer`） | WebSocket 升级，代理可选 Selkies sidecar | `ReadComputer` |
| `POST` | `/computers/{id}/exec` | `{command, cwd?, timeout_ms?}` | 命令输出与退出码 | `WriteComputer` |
| `GET` | `/computers/{id}/fs` | `?path=` | 目录条目 | `ReadComputer` |
| `GET` | `/computers/{id}/fs/read` | `?path=` | 文件文本（≤ 1 MiB） | `ReadComputer` |
| `PUT` | `/computers/{id}/fs/write` | `{path, content}` | 204 | `WriteComputer` |

失败统一回 `{"code": "...", "message": "..."}`：`429 quota_exceeded` 表示本 space
今日配额用尽，`503 byok_disabled` 表示部署没有配 `LANTING_MASTER_KEY`（BYOK 被禁用
而不是降级存明文，见 ADR 0007）。知识库路由的 400 码是 `empty_name` /
`unsupported_mime` / `empty_content` / `content_too_large` / `empty_query` /
`query_too_long`。云电脑路由的 `409 computer_quota_exceeded` 表示该 space 已达
`LANTING_MAX_COMPUTERS_PER_SPACE`（默认 2）；`400 invalid_computer_spec` 表示
`cpu_limit` / `memory_mb` 非正；`503 computer_runtime_unavailable` 表示容器
运行时不可用；终端路由在升级前完成鉴权与租户校验（401 / 403 / 404 先于
WebSocket 升级）。鉴权失败为 `401 unauthorized`，OIDC/JWKS 暂时不可用为
`503 auth_unavailable`，每用户令牌桶超限为 `429 rate_limited`。网关请求体
上限为 36 MiB（`MAX_REQUEST_BYTES`），足以承载 25 MiB 音频附件的 base64 编码、
图片附件和原始文件库上传；业务字段仍在
应用层做更严格的显式约束：
`POST /documents` 的 `content` 上限 `MAX_CONTENT_BYTES` = 1 MiB（字节，超了回
`400 content_too_large`），保证一次摄取的分块与嵌入量有界；`GET /knowledge/search`
的 `q` 上限 `MAX_QUERY_CHARS` = 512（字符，trim 之后计数，超了回
`400 query_too_long`），保证查询嵌入与 URL 长度有界。`POST /documents` 在 M2 只接受
`text/plain`、`text/markdown`、`text/html`（`; charset=…` 之类的参数会被忽略，
二进制格式需要先由客户端抽出纯文本）。`GET /documents` 的响应**不含 `content`**：
正文只在服务端待摄取，不回传客户端。对话附件每个 run 最多 8 个；文本附件单个
200k 字符、合计 500k 字符，图片 data URL 单个 4M 字符。

## 6. 本地开发

```bash
docker compose -f deploy/docker-compose.yml up -d   # postgres + redis + minio
cargo run -p lanting-server                         # 需要另一个终端再起 worker
cargo run -p lanting-worker
cargo run -p lanting-computerd                      # 远程电脑 / 本机执行 daemon
```

本机完整执行链路需要三个进程共享同一个 `LANTING_COMPUTERD_TOKEN`（可留空仅用于本地调试）：
worker 设置 `LANTING_COMPUTERD_HTTP_URL=http://127.0.0.1:7777` 与
`LANTING_LOCAL_COMPUTER_ENABLED=true`，gateway/server 设置同一 HTTP URL 与
`LANTING_COMPUTERD_URL=ws://127.0.0.1:7777/terminal`。启用后，“完全访问”模式会把
`computer_exec` / `computer_fs` / `browser` 路由到该 daemon；未启用且数据库里没有 ready
电脑时，工具返回 `no computer is attached to this run`。

`images/computer/Dockerfile` 的 `ENTRYPOINT` 是 `computerd`：构建镜像前先在仓库
根目录 `cargo build -p lanting-computerd --release`，把
`target/release/computerd` 拷到 `images/computer/computerd`，再
`docker build -t lanting-computer:dev images/computer`（该二进制是构建产物，
不入库）。

`deploy/docker-compose.yml` 里的口令是明显的占位值，仅用于本地开发；Zitadel
（OIDC）通过 `--profile sso` 可选启动，未启动时走本地 dev 模式。BYOK 要可用需先导出一个 32 字节的
`LANTING_MASTER_KEY`（生成方式见 `README.md`），不导出时 `/credentials` 返回 503。

容器初始化时 `/docker-entrypoint-initdb.d` 按文件名顺序执行：
`00-bootstrap_roles.sql`（建 `lanting_owner` / `lanting_app`）→
`crates/store/migrations/` 下的全部 `*.sql`（按文件名顺序，当前至
`0034_task_schedules.sql`），
建表/增列 + 索引 + RLS 策略；`0003` 还会
`CREATE EXTENSION IF NOT EXISTS vector`）→
`99-grants.sql`（给 `lanting_app` 授权，`GRANT … ON ALL TABLES` 必须在建表之后
才不是空操作）。迁移目录是整目录挂载，新增迁移不需要改 compose。服务端与 worker
默认连 `lanting_app`（`LANTING_DATABASE_URL` 的默认值），**不要改成超级用户
`lanting`**：超级用户会绕过 RLS，租户隔离会静默失效。完整步骤见 `README.md`
的「快速开始」。

### 6.1 M7 部署与串流基础

`deploy/helm/lanting` 提供 API/worker Deployment、Service、ConfigMap、Secret 与可选
Ingress，生产步骤见 `docs/deployment.md`。当前实现补充：

- `images/computer-selkies` 固定 Selkies 2.3.1 + Xvfb + GTK4 cairo；网关提供
  `/computers/{id}/desktop` 播放页，Web 直接使用，桌面/Mobile 通过 `WebView` 嵌入，
  页面按能力选择 WebCodecs 或 JPEG 回退；
- `mcp_servers`、`github_connections`、`agent_hooks`、`service_accounts`、`skills`、`space_settings`、`session_summaries` 持久化并通过 RLS，
  管理 API 与设置 UI 已接入；
- `runs` 绑定 `agent_id`，执行器读取 Agent 提示/工具/Skill 集合并硬约束预算；父 run
  等待子 run 回传结果，worker 至少两个并发槽位，`/runs/{id}/tree` 提供树视图；
- 客户端桌面使用系统凭据库（Keychain/Credential Manager/Secret Service），OIDC
  PKCE 使用 RFC 8252 loopback；移动/Web 使用 app scheme；
- `scripts/bootstrap-release-keys.sh`、`scripts/build-client-release.sh` 和
  `release-client.yml` 覆盖签名、`nsh publish`、`nsh update-manifest` 与三端打包；
- `lanting-knowledge --bin eval` 运行真实租户检索评估，`scripts/perf-baseline.sh`
  生成首字延迟/事件吞吐/客户端测试基线；
- 生产 Firecracker、Selkies GPU/真机和商店签名仍属于部署环境验收项，代码边界与
  自动化测试已在仓库内落地。

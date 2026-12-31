# lanting NSH 客户端

`apps/client` 是 lanting 的 NSH 客户端。当前覆盖流式会话、项目/会话管理、多模型、
知识库、云电脑/终端/桌面串流、记忆、Agent 团队、MCP/Skill 管理、space 模型策略、
OIDC PKCE 登录和插件扩展管理。

界面采用“青玉冷白”浅色/深色主题：冷白与浅青灰区分导航和内容，青玉色表达主要操作、
选中与焦点。桌面端提供可收起侧栏、单行顶栏、居中对话流和克制圆角输入器；移动端
使用会话抽屉和设置列表到单页内容的导航层级；输入框空白时提供语音入口，输入内容或
选择上下文后切换为发送。
桌面窗口默认 `1120×660`、最小 `900×600` 并在当前屏幕居中；关闭最后窗口或点击左下角
“退出”都会结束桌面进程。

## 视觉与页面规范

- 所有颜色来自 `nsh.json` 的主题 token，不按组件硬编码浅色或深色值。
- 基础间距为 8px，控件高度为 40–44px，基础圆角为 8px；输入区与弹层可使用 12px。
- 桌面侧栏宽 264px、顶栏高 56px，对话与输入区最大宽度 820px；设置导航宽 232px，
  设置内容最大宽度 880px。
- 页面先展示当前任务的主要内容与操作，再呈现次要说明。只有重复配置项、可选卡片和
  独立工具使用卡片，普通区块使用留白与分隔线。
- 登录页在桌面端使用品牌区与操作区左右布局，窄屏改为单列；设置页在窄屏使用列表和
  单页内容；表格、菜单和弹窗必须在窄屏保持可操作且不产生横向溢出。
- 正常、加载、空数据、无权限、离线、错误、禁用、提交中和成功状态使用一致语义。

## 运行与检查

在仓库根目录执行（只使用相对路径）：

```sh
mise x nsh@0.11.1 -- nsh run apps/client --target macos
mise x nsh@0.11.1 -- nsh run apps/client --target web
mise x nsh@0.11.1 -- nsh check apps/client
mise x nsh@0.11.1 -- nsh test apps/client
mise x nsh@0.11.1 -- nsh build apps/client
```

`nsh` 需通过 `mise x nsh@0.11.1 --` 调用；直接运行 `nsh` 会报 shim 未设版本。

## 目录说明

- `nsh.json`：应用清单、窗口默认尺寸/居中设置、`application.quitMode = lastWindowClosed` 与 `capabilities` 白名单。
- `icon.svg`：Lanting 应用图标（桌面/移动打包通过 `--icon` 使用）。
- `App.tsx`：入口模块，只做 `mount(App)`。
- `src/App.tsx`：应用编排。启动时加载 `GET /sessions`、`GET /projects`、`GET /models`、`GET /usage` 与本地记住的模型；维护当前会话、项目过滤、归档视图、错误条/状态条、运行订阅与清理；支持首页定时任务主视图；按窗口宽度在桌面双栏与移动三栏之间切换。
- `src/components/SessionSidebar.tsx`：侧栏。顶部「新会话」、「内容中心」、「定时任务」与「导入分享」入口（定时任务位于导入分享上方）；项目选择器与新建/编辑项目对话框，可关联 Git 仓库地址或桌面端本机文件夹；归档箱切换；会话 `List`（行内重命名、置顶/取消置顶、归档/取消归档、删除二次确认）；底部为左右分布的账号与设置入口，点击账号弹出切换账号、添加账号、关于 Lanting、退出登录和退出应用操作列表。添加账号进入独立登录流程，可取消并保持当前账号。
- `src/components/GlobalSearchPanel.tsx`：全局搜索对话框，按会话、项目、页面、文件与知识库分组展示 `GET /search` 结果，可跳转到会话、项目、Canvas、文件库或知识库。
- `src/components/SitePanel.tsx`：Canvas Sites 发布面板，支持发布/更新/下线、复制/打开公开网址；内容中心面板的“网站”页签列出已发布站点。
- `src/components/PublicProfilePanel.tsx`：公开资料设置面板，维护 slug、简介与公开开关，并从本人已发布 Sites 中选择展示项；支持复制/打开公开资料链接。
- `src/components/LockedChatPanel.tsx` / `LockedChatsPanel.tsx`：设置与更换 4 位锁定会话 PIN；侧栏“锁定”入口验证 PIN 后展示锁定会话，可打开、解除单个锁定或关闭整个 PIN。
- `src/components/SpacePanel.tsx`：空间内容中心（左侧入口名称为「内容中心」）。页面页签调用 `GET /artifacts?limit=` 跨会话列出画布页面并可直接打开或新建，媒体/文件页签复用 `MediaPanel` 与 `FileLibraryPanel`。
- `src/components/ProfilePanel.tsx`：个人资料与偏好设置，包含显示名称、默认模型、工具调用步数上限（默认不限制，也可选择 16/32/64/128 步）、称呼、回复风格、记忆与归档偏好；保存后同步到 `/me` 并随 run 发送 `max_steps`。
- `src/components/TopBar.tsx`：顶栏。边栏开关、当前空间切换、活动/通知/Pulse 入口；不再承载模型、Agent、账号或设置。
- `src/components/ChatPanel.tsx`：消息流与底部输入框/发送/停止。`+` 打开垂直下拉菜单（附件、搜索/学习/代码/购物/计划/目标模式、插件命令）；输入框下方是紧凑的模型与权限控制行，模型与思考强度在同一面板配置，权限保持独立选择器，智能体通过输入框内 `@智能体` 选择。活动目标在消息流上方显示进度条，连续思考/工具步骤按调用 ID 配对并聚合为默认折叠的执行区域，Shell 步骤展示 `Shell`、`$ command`、独立输出和成功/失败页脚，其余工具展示对应输入输出，MCP App、来源和审批继续保留。
- `src/components/PlanGoalPanel.tsx`：计划与目标工作台。计划草稿可编辑标题、目标、假设、步骤、完成标准和检查点，确认后保存为快照并创建目标；目标提案可直接启动，暂停或等待时可调整尚未完成的步骤，并支持继续、暂停、取消和完成确认。
- `src/components/ModelSelect.tsx`：统一的模型选择器，从 `GET /models` 读取内置、团队与个人模型列表，供定时任务、Agent、个人默认模型、空间默认模型等位置复用，不再人工输入模型名称。
- `src/components/ModelConfigPanel.tsx`：模型配置管理面板。支持团队/个人模型配置、Base URL + Token、下拉选择受支持的 Provider、一键拉取模型、编辑模型上下文窗口/最大输出/多模态/工具调用/思考能力，以及删除配置；保存后立即刷新模型选择器。
- `src/composer-context.ts`：Composer 上下文纯函数，按 NSH `Input` 光标位置识别 `@query`，排除邮箱，负责过滤/分组、精确移除 token 与 ID 去重。
- `src/components/ComposerContextPicker.tsx`：统一上下文菜单（Agent / 文件 / 知识库 / MCP）与芯片栏；支持加载/空结果/错误、上下键/Enter/Tab/Escape、长名称截断和窄屏换行；Agent 单选、文件库文件多选并复用附件上限、知识集合多选、MCP 每个 Server 单选，MCP 菜单内可打开现有账号管理面板。
- `src/components/McpAccountPanel.tsx`：OAuth MCP 账号管理面板，从 Composer 的 `@` 菜单「管理连接器」打开，也可在设置 → 工具中管理；列出当前用户已连接账号，可设置本次 run 的账号或恢复“跟随默认”，选择随 run/branch 的 `mcp_accounts` 发送。
- `src/components/SettingsPanel.tsx`：设置面板，分「个人」「模型配置」「导入」「团队」「服务端」「个人授权」「知识库」「媒体库」「文件库」「用量」「云电脑」「记忆」「Agents」「连接器」「MCP / Skill」「扩展配置」「插件市场」「策略」「审计」等页签；「团队」页合并原团队管理与团队配置；「模型配置」页包含团队/个人模型配置与平台模型服务凭据，Provider 从 `GET /providers` 读取下拉选项；「服务端」页包含服务端地址与登录方式。
- `src/components/ConnectorsPanel.tsx`：数据源连接器配置。列出当前空间的 Webhook 连接器，支持绑定 Agent、覆盖模型、编辑提示词与启停、创建/轮换一次性 Webhook URL、复制地址、立即触发和删除确认。
- `src/components/KnowledgePanel.tsx`：知识库面板。集合列表（新建、删除二次确认、选中即按 `collection_id` 过滤文档）；文档列表（名称、MIME、大小、`pending` / `indexing` / `ready` / `failed` 状态徽标、`failed` 显示 `error` 摘要、删除二次确认）；上传（多行文本 + 名称 + MIME 选择，默认 `text/markdown`）；检索（query + 可选集合 + `top_k` 默认 10，命中列表显示文档名、页码/偏移、片段与两位小数的 `score`）。
- `src/components/ComputerPanel.tsx`：云电脑面板。列出名称、状态、规格与到期时间；创建时可选填名称、镜像、vCPU 与内存，也可选择环境 profile；环境区支持创建/编辑/发布/删除镜像、资源、install/start script、每行 `KEY=VALUE` 的非敏感环境变量、必需密钥名、代理代换密钥、VPN WireGuard 密钥名、出站域名白名单与 private/space 可见范围；个人密钥库只显示密钥名并支持加密保存、覆盖和删除；删除前二次确认；终端使用 `Terminal` 组件挂载 PTY 字节流，断开后提供重连按钮；电脑控制区可浏览工作区目录、读写文件并运行命令；浏览器控制区可打开 URL、刷新可交互元素快照、点击/输入/按键/滚动/前进后退并查看整页截图。
- `src/components/MobileTabs.tsx`：窄屏「会话 / 对话 / 设置」三栏切换。iOS/Android 用 `nsh/mobile` 的 `TabBar`；其他窄屏（如手机浏览器或窄桌面窗口）没有系统 TabBar，用同布局按钮条兜底。
- `src/api.ts`：REST 与 WebSocket 封装。访问令牌经 `vault.ts` 读取，REST 请求带 `Authorization: Bearer <token>`；`ApiError` 保留 HTTP `status` 与网关 `code`。覆盖 M0–M7 的管理 API。
- `src/format.ts`：错误文案（400/401/403/404/409/429/503 分别提示，400 透出 `unsupported_mime` 等码，409 透出 `computer_quota_exceeded`，429 透出 `quota_exceeded`）、`sortSessions`（pinned 优先的稳定排序）、`modelKey`（优先使用模型配置 selector，否则 `provider:id`）、`formatBytes`、`formatScore`（两位小数）与 `truncateText` 等。
- `src/sse.ts`：SSE 客户端。`SseParser` 解析 `id:` / `event:` / `data:`；`subscribeRun` 负责 `from_seq` 续传、`AbortController` 取消、指数退避重连（上限 30 s）、`DeltaBuffer` 约 16 ms 合并一次 delta 再交给 UI。
- `src/config.ts`：运行时服务端配置。Web 端优先使用同源地址；桌面端把服务端地址、显示名与插件市场地址保存在自己的配置文件 `~/.config/lanting/client.json`（macOS 为 `~/Library/Application Support/lanting/client.json`，Windows 为 `%APPDATA%\lanting\client.json`），不再需要为切换服务端重新编译。`LANTING_API_BASE_URL` 仅作为未写入配置文件时的回退。默认占位地址仍为 `https://api.lanting.example`。
- `src/components/AccessGate.tsx`：未登录或服务端未配置时的访问入口。优化后的登录页同时支持平台账号密码登录与 OIDC/SAML/自定义 OAuth 登录，邮箱占位为 `name@example.com`；自部署管理员首次登录会依次进入修改初始密码与工作区初始化向导。
- `src/components/ServerPanel.tsx`：设置页的“服务端”页签，可随时修改并保存服务端地址，并管理 OIDC / SAML 登录方式，保存后重新登录生效。
- `src/components/TeamConfigPanel.tsx`：嵌入设置 → 团队页，展示服务端下发的有效模型、MCP、Skill、插件、默认模型、工作区指令与父空间继承关系。
- `src/auth.ts`：Authorization Code + PKCE（S256）、state/nonce 校验、桌面 RFC 8252 loopback、移动/Web app scheme 回调。
- `src/vault.ts` + `ext/client-native/`：macOS Keychain、Windows Credential Manager、Linux Secret Service 和 loopback listener 的薄 Rust nshm。
- `src/extensions.ts`：签名扩展的列表、激活与运行时 `.nshpkg` 安装/卸载；App 向扩展提供 `registerComposerCommand` API。
- `src/plugins.ts` / `src/components/PluginsPanel.tsx`：解析自定义插件清单中的 `commands`，把启用插件的命令集成到输入框 `+` 菜单；设置页支持自定义插件 CRUD、启停、清单编辑、市场地址保存和签名扩展管理。
- `src/components/IntegrationsPanel.tsx` / `PolicyPanel.tsx`：GitHub、Managed Hooks、MCP、Skill、扩展、工作区默认模型/统一指令、模型策略与数据保留策略管理面；GitHub 卡片可校验并加密保存 PAT、显示登录账号和断开连接；Agent Hooks 卡片可配置事件、matcher、`mcp_tool` / `command` handler、目标或命令、参数模板、超时、启停和删除；MCP OAuth 支持连接多个账号、设置默认账号、单独断开和刷新状态。
- `src/components/ServiceAccountsPanel.tsx`：API 密钥页内的 Service Accounts 管理面，可创建并分配角色、启停、删除账号，选择账号创建带 scopes/有效期的 access token，明文仅显示一次，并可逐令牌撤销。
- `src/components/ImportPanel.tsx`：设置 → 导入页，支持选择指定 Agent 来源后一键扫描本机会话，人工勾选后仅导入所选会话；同时保留 JSON bundle 编辑、预览与正式导入。
- `src/api-fixtures.ts`：M1 真实载荷夹具（`Session` / `Project` / `ModelInfo` / `UsageSummary`、`429 quota_exceeded` 与 `503 byok_disabled` 错误体），字段与 `crates/gateway/src/routes.rs`、`crates/types`、`crates/provider/src/capabilities.rs` 对齐。
- `src/knowledge-fixtures.ts`：M2 真实载荷夹具（`Collection` / `Document` / `SearchHit`、`400 unsupported_mime` 与 `empty_query` 错误体），字段与 `crates/gateway/src/state.rs`、`crates/gateway/src/tests.rs` 对齐。
- `src/computer-fixtures.ts`：M3 云电脑与终端帧夹具，使用零 UUID 与占位名称，不对应真实租户、设备或用户。
- `src/terminal-frames.ts`：`stdin` / `stdout` / `resize` / `exit` JSON 文本帧的编解码，字节字段使用 base64。
- `src/streaming.ts`：WebCodecs 能力探测、JPEG 回退选择与同源串流 WebSocket URL。
- `src/gateway-frames.ts`：网关真实下发的 SSE 帧（取自 `crates/gateway/src/tests.rs` 钉死的三帧，`run_id` / `seq` / `kind` / `created_at` 信封）。
- 测试：App、Computer、Connectors、Knowledge、Management、Mobile、Memory、Integrations、auth PKCE、SSE、streaming 与终端帧覆盖，`nsh test apps/client` 运行全部用例。

## capabilities 白名单

服务端地址由用户在客户端运行时配置，因此 `nsh.json` 的网络与 WebView 白名单使用通配主机：

```json
"capabilities": {
  "application": true,
  "network": { "hosts": ["*"] },
  "process": { "env": ["LANTING_API_BASE_URL"] }
}
```

声明 `capabilities` 后，NSH 在应用代码之外强制网络能力边界；客户端只把请求发往当前配置的服务端地址（`apiBaseUrl()`），重定向的每一跳仍会重新校验，跨源跳转会去掉 `Authorization` 等凭据头。M1 的会话管理、模型、模型配置、用量与模型服务密钥，M2 的集合、文档与知识库检索，以及 M3 的云电脑 REST/WebSocket，全部走同一个网关；`clipboard: true` 仅用于会话导出对话框的“复制”按钮。

## 团队配置与空间继承

- `GET /workspace/config` 返回当前空间的有效团队配置：`models`、`default_model`、`allowed_models`、`workspace_instructions`、`mcp_servers`、`skills`、`plugins`、`ancestors`、`parent_space_id` 与 `inherit_from_parent`。
- 子空间默认继承父空间的模型白名单/默认模型、工作区指令、MCP、Skill 与插件；同名 MCP/Skill 或同 `plugin_id` 的子空间条目覆盖父空间条目。关闭继承后，该空间从自身配置重新开始。
- `POST /spaces` / `PATCH /spaces/{id}` 支持 `description`、`parent_space_id`、`inherit_from_parent`、`default_model`、`allowed_models`、`workspace_instructions`，客户端“团队”页创建空间时可直接完成基础信息初始化。
- 设置 → 团队页在同一页签中同时提供团队/空间管理、邀请成员与只读团队配置展示；Worker 执行 run 时也使用同一套继承后的 MCP/Skill/模型设置。

## 插件与权限模式

- 自定义插件清单支持 `commands: [{name, title?, description?, prompt}]`；启用插件的命令出现在聊天输入框 `+` 下拉菜单，点击后填入提示词。插件通过 `/plugins` 管理，并进入有效团队配置。
- 插件市场页可保存客户端插件市场地址，检查更新并管理本机签名 `.nshpkg` 扩展；扩展可通过 `registerComposerCommand` 注册输入框命令。
- 每次 run 可选择 `请求批准`、`帮我批准` 或 `完全访问`。`帮我批准` 自动批准 `ask` 工具，`完全访问` 进一步放行策略性 `deny`，但 Agent 工具白名单与 Hook 强制阻断仍保持生效。`computer_exec` / `computer_fs` / `browser` 需要 Worker 挂载 computer：自托管时启用 `LANTING_LOCAL_COMPUTER_ENABLED=true` 并确保本机 `computerd` 可达，否则完全访问模式也不会获得本机操作能力。

## 认证与接口约定

- 登录：登录页可同时展示平台账号密码登录与 OIDC/SAML/自定义 OAuth 登录；桌面使用系统浏览器 + loopback + 系统凭据库，移动/Web 使用 `lanting://auth/callback`。旧 `Storage.auth.token` 仍兼容读取。
- SAML SSO：`GET /auth/config` 返回 `saml` 时设置页显示“使用 SAML SSO 登录”；桌面使用 loopback、Web 使用同源 `/auth/callback`、移动使用自定义 scheme，回调中的一次性 `saml_code` 经 `/auth/saml/exchange` 换成 Lanting 会话令牌。
- 接口（占位基址 `https://api.lanting.example`）：
  - `GET /sessions`（可选 `?project_id=&archived=`）→ `Session[]` = `{id,title,pinned,archived,project_id,created_at,updated_at}`；不带 query 时只返回未归档会话
  - `POST /sessions` `{title?, project_id?}` → 201 `Session`
  - `PATCH /sessions/{id}` `{title?, pinned?, archived?, project_id?}`（`project_id: null` 清空项目）→ 200 `Session`
  - `DELETE /sessions/{id}` → 204
  - `GET /sessions/search?q=&project_id=&archived=` → `Session[]`（与 `GET /sessions` 同语义：默认只搜未归档会话，`project_id` 限定当前项目，`archived=true` 只搜归档箱）
  - `GET /search?q=&limit=` → `{query, sessions, projects, artifacts, files, documents, knowledge}`（跨会话、项目、页面、文件与知识库）
  - `GET /sessions/{id}/messages?limit=&before=<message_id>` → 最近一页或更早一页 `Message[]`（时间正序）
  - `GET /artifacts?limit=` → 当前空间最近画布页面（默认 100，最大 200）
  - `POST /sessions/{id}/prediction` `{model?}` → `{suggestion, model}`；最新消息不是助手消息时 `suggestion` 为 `null`
  - `GET /projects` → `Project[]` = `{id,name,instructions,default_model,repository_url,visibility,created_by_user_id,role,created_at}`
  - `POST /projects` `{name, instructions?, default_model?, repository_url?, visibility?}` → 201 `Project`
  - `PATCH /projects/{id}`（任意子集）→ 200 `Project`
  - `DELETE /projects/{id}` → 204
  - `GET/POST /projects/{id}/shares` → 项目分享记录 / `{share, token, path}`
  - `GET /projects/{id}/members`、`PUT/DELETE /projects/{id}/members/{user_id}` → 私有项目协作者
  - `GET /project-shares/{token}`、`/json` → 公开项目快照
  - `POST /project-shares/{token}/import` → 201 导入后的 `Project`
  - `DELETE /project-shares/{id}` → 200 已撤销的分享记录
  - `GET /models` → `ModelInfo[]` = `{id,provider,display_name,capabilities}`，`capabilities` = `{tools,vision,reasoning,prompt_cache,max_context_tokens,max_output_tokens}`
  - `GET /providers` → `{id,name}[]`，列出平台模型服务凭据支持的 Provider
  - `GET /usage?from=&to=`（RFC3339）→ `{input_tokens, output_tokens, runs}`
  - `GET /usage/breakdown?from=&to=` → `{total, by_model, by_day, by_member}`，按模型/UTC 日期/成员拆分用量
  - `POST /credentials` `{provider,base_url,label,api_key}` → 201（未配置主密钥时返回 `503 {"code":"byok_disabled"}`）
  - `GET/POST /model-configs`、`PATCH/DELETE /model-configs/{id}` → 团队/个人模型配置 CRUD（Token 只写不读）
  - `POST /model-configs/fetch-models` `{base_url, token?, config_id?}` → 从 OpenAI 兼容接口拉取模型列表
  - `GET /credentials` → `Credential[]`（含 Base URL、无明文）
  - `PATCH /credentials/{id}` → 修改 Base URL/标签，可选轮换 Token
  - `DELETE /credentials/{id}` → 204
  - `POST /sessions/{sessionId}/runs` `{ input: { type: "text", text }, model?, attachments?, agent_id?, reasoning_effort?, permission_mode?, mode?, mcp_accounts?, knowledge_collection_ids? }` → 201 `Run`；`permission_mode` 为 `request` / `approve_for_me` / `full_access`，默认 `request` 不发送；`knowledge_collection_ids` 仅在非空时发送；超配额 `429 {"code":"quota_exceeded"}`
  - `GET/POST /plugins`、`PATCH/DELETE /plugins/{id}` → 当前空间自定义插件与清单（含 `commands`），启用后随 `GET /workspace/config` 下发并支持子空间继承
  - `POST /runs/{runId}/cancel` → `Run`
  - `GET /runs/{runId}/events?from_seq=<seq>` → `text/event-stream`
  - `GET /collections` → `Collection[]` = `{id,name,created_at}`
  - `POST /collections` `{name}` → 201 `Collection`（空名字 `400 empty_name`）
  - `DELETE /collections/{id}` → 204（集合内文档保留）
  - `GET /documents?collection_id=` → `Document[]` = `{id,collection_id,name,mime,byte_size,status,error,created_at}`，`status` ∈ `pending|indexing|ready|failed`
  - `POST /documents` `{collection_id?, name, mime, content}` → 201 `Document`；`mime` 只接受 `text/plain` / `text/markdown` / `text/html`（其他 `400 unsupported_mime`，空名字 `empty_name`，空内容 `empty_content`）
  - `POST /documents/uploads` `{name, mime, byte_size?}` → `{object_key, upload_url, expires_in}`，用于 S3 预签名直传
  - `DELETE /documents/{id}` → 204（连同分块删除）
  - `GET /knowledge/search?q=&collection_id=&top_k=` → `SearchHit[]` = `{chunk_id,document_id,document_name,content,page,char_offset,score}`；空 query `400 empty_query`
  - `GET /chunks/{id}` → `Citation` = `{chunk_id,document_id,document_name,content,page,char_offset}`
  - `GET /memories` → `Memory[]`
  - `POST /memories` `{scope, content, pinned?, project_id?}` → 201 `Memory`
  - `PATCH /memories/{id}` `{content?, pinned?}` → `Memory`
  - `DELETE /memories/{id}` → 204
  - `GET /agents` → 当前空间团队共享的 `Agent[]` 与调用者自己的私有 `Agent[]`
  - `POST /agents` `{name, role?, description?, system_prompt?, model, tools?, skills?, mcp_server_ids?, budget?, conversation_starters?, knowledge_collection_ids?, visibility?}` → 201 `Agent`；`visibility` 为 `private` 或 `team`
  - `GET /agents/{id}/versions`、`POST /agents/{id}/versions/{version}/restore` → Agent 不可变版本历史与恢复
  - `GET/POST /agents/{id}/shares`、`DELETE /agent-shares/{id}`、`GET /agent-shares/{token}`、`POST /agent-shares/{token}/install` → Agent 分享、公开资料与安装
  - `DELETE /agents/{id}` → 204
  - `GET/POST /mcp-servers`、`PATCH/DELETE /mcp-servers/{id}`
  - `POST /mcp-servers/{id}/oauth/start` `{label?, account_hint?}`、`GET /mcp-servers/oauth/callback`、`PUT /mcp-servers/{id}/oauth/{connection_id}/default`、`DELETE /mcp-servers/{id}/oauth/{connection_id}`、`DELETE /mcp-servers/{id}/oauth` → 多账号 OAuth 连接管理
  - `GET/PUT/DELETE /github/connection` → 查询、验证并加密保存或断开当前用户的 GitHub Token；`PUT` 可带 `base_url`
  - `GET/POST /hooks`、`PUT/DELETE /hooks/{id}` → 管理受信任的 MCP Tool / Command 生命周期 Hook
  - `GET /skills`、`POST /skills/import`、`DELETE /skills/{id}`
  - `GET/PATCH /space/settings` → 模型白名单、默认模型、工作区统一指令、工作区 IP CIDR 允许列表、run 配额、保留策略与 Legal Hold
  - `GET/POST /space/domains`、`POST /space/domains/{id}/verify`、`DELETE /space/domains/{id}` → 已验证工作区域名、DNS TXT 验证与 member/viewer 自动加入
  - `GET/PUT /space/audit-webhook`、`POST /space/audit-webhook/rotate-secret`、`POST /space/audit-webhook/test` → 审计日志 Webhook 配置、一次性 HMAC 密钥轮换与测试投递
  - `GET /agent-templates`、`POST /agent-templates/{id}/install`
  - `GET /agent-store/policy` → 工作区 Agent Store 浏览/发布控制；策略页可切换，Agents 页按策略隐藏目录或发布入口
  - `GET /computers` → `Computer[]` = `{id,name,state,image,cpu_limit,memory_mb,expires_at,created_at}`
  - `POST /computers` `{name?, image?, cpu_limit?, memory_mb?, environment_id?}` → 201 `Computer`；超配额 `409 {"code":"computer_quota_exceeded"}`；环境脚本失败 `502 {"code":"environment_setup_failed"}`
  - `GET/POST /environments`、`GET/PATCH/DELETE /environments/{id}` → 环境 profile CRUD、发布与可见范围
  - `GET /me/environment-secrets`、`PUT/DELETE /me/environment-secrets/{name}` → 个人环境密钥库，响应不回显密钥值
  - `GET /computers/{id}` → `Computer`
  - `DELETE /computers/{id}` → 204（幂等）
  - `GET /computers/{id}/terminal?token=<token>` → WebSocket，透传 `stdin` / `stdout` / `resize` / `exit` 文本帧
  - `GET /computers/{id}/desktop?token=<token>` → WebCodecs/JPEG 播放页（WebView 嵌入）
  - `GET /computers/{id}/stream?token=<token>` → 鉴权后的 Selkies WebSocket 代理
  - `GET /runs/{id}/tree` → 根 run 与全部子 run
  - `POST /computers/{id}/exec` `{command, cwd?, timeout_ms?}` → `{stdout, stderr, exit_code, stdout_truncated, stderr_truncated}`
  - `POST /computers/{id}/browser` `{action,url?,ref?,selector?,text?,key?,amount?,full_page?}` → 页面 URL、标题、正文、可交互元素 ref 与可选 PNG 截图
  - `GET /computers/{id}/fs?path=` → `{path, entries}`
  - `GET /computers/{id}/fs/read?path=` → `{path, content, size}`
  - `PUT /computers/{id}/fs/write` `{path, content}` → 204
  - `GET /runs/{id}/approvals` → `Approval[]`
  - `POST /approvals/{id}` `{decision: "approved"|"denied"}` → `Approval`
  - `GET /auth/config` → `{mode, password_login, oidc?, saml?, features}`（公开的客户端登录引导配置）
  - `GET /auth/saml/metadata`、`GET /auth/saml/login?redirect_uri=&state=`、`POST /auth/saml/acs`、`POST /auth/saml/exchange` → SAML 2.0 SP 登录与一次性 code 换票
  - `GET/PATCH /me` → `{user_id,email,display_name,tenant_id,memberships,preferences}`（显示名称与偏好）
  - `GET/PUT /me/public-profile`、`PUT/DELETE /me/public-profile/sites/{site_id}`、`GET /profiles/{slug}` → 公开资料、精选 Sites 与公开资料页
  - `GET/PUT/DELETE /me/locked-chat-pin`、`POST /me/locked-chat/unlock`、`GET /sessions/locked`、`POST /sessions/{id}/lock|unlock` → 锁定会话 PIN、15 分钟解锁令牌与锁定列表
  - `GET /sessions/{id}/messages?limit=` → 最近会话消息（`parts` 还原为气泡与工具卡片）
  - `POST /imports/scan`、`POST /imports/scan/import` → 扫描本机 Agent 会话并导入勾选会话
  - `GET /sessions?limit=&offset=`、`GET /sessions/search?...&limit=&offset=` → 分页
  - `POST /sessions/bulk` → 原子归档、取消归档、置顶、取消置顶、删除或移动（`action: "move"`，`target_project_id` 可为 `null`）选定会话；`all=true` 只覆盖当前用户普通根会话
  - `GET /sessions/{id}/export?format=markdown|json` → 导出会话文本
  - `POST /sessions/{id}/branches` → 在指定消息前 fork 并启动新 run；与 `/runs` 共用 `agent_id`、`attachments`、`reasoning_effort`、`mode`、`mcp_accounts` 与 `knowledge_collection_ids` 字段，空 `knowledge_collection_ids` 不发送
  - `GET /sessions/{id}/feedback`、`PUT /messages/{id}/feedback` → 消息赞踩
  - `GET/POST /sessions/{id}/shares`、`DELETE /shares/{id}`、`POST /shares/{token}/fork` → 只读分享链接管理与导入继续对话
  - `GET/POST /tasks`、`PATCH/DELETE /tasks/{id}`、`POST /tasks/{id}/run-now` → 支持一次性、间隔、每日、工作日、每周与每月 IANA 时区调度
  - `GET/POST /connectors`、`PATCH/DELETE /connectors/{id}`、`POST /connectors/{id}/rotate-token|trigger`、`POST /connector-webhooks/{token}` → 自定义数据源连接器、绑定 Agent、一次性 Webhook URL 与公开触发
  - `GET/POST /sessions/{id}/artifacts`、`GET/PATCH/DELETE /artifacts/{id}` → 持久化画布
  - 画布 `kind=presentation` → 结构化幻灯片 `{slides:[{title,body}]}`，支持幻灯片切换、添加、删除与标题/正文编辑
  - `GET/POST /artifacts/{id}/comments`、`PATCH/DELETE /artifacts/{id}/comments/{comment_id}` → 画布评论、解决/重开与 `@ChatGPT` 修改请求
  - `GET /artifacts/{id}/versions`、`POST /artifacts/{id}/versions/{version}/restore` → 版本历史与非破坏性恢复
  - `POST /artifacts/{id}/exports`、`GET /artifact-exports/{token}` → 画布短期下载票据与附件下载
  - `GET/POST /artifacts/{id}/shares`、`GET /artifact-shares/{token}`、`POST /artifact-shares/{token}/import`、`DELETE /artifact-shares/{id}` → 画布分享与导入
  - `GET/POST /spaces`、`PATCH/DELETE /spaces/{id}`
  - `GET /members`、`PATCH/DELETE /members/{user_id}`
  - `GET/POST /invitations`、`DELETE /invitations/{id}`、`POST /invitations/{token}/accept`
  - `GET/POST /api-keys`、`DELETE /api-keys/{id}` → space 级 PAT 管理（owner/admin）；外部 MCP/API 或 SCIM 2.0 目录同步令牌在此创建，SCIM 需填写 `scim` scope
  - `GET/POST /service-accounts`、`GET/PATCH/DELETE /service-accounts/{id}` → 非人类工作区身份与启停生命周期
  - `GET/POST /service-accounts/{id}/tokens`、`DELETE /service-accounts/{id}/tokens/{token_id}` → 1–365 天 access token（必须含 `codex` scope）、明文仅创建时返回、撤销与停用自动吊销
  - `POST /imports/preview`、`POST /imports` → 预览或导入其他 Agent 的指令、项目、最近会话、记忆、提示词、Skills、无密钥 MCP、Hooks 与 Agents
  - `PATCH /collections/{id}` → 重命名集合；`PATCH /agents/{id}` → 更新 Agent
  - `GET /audit-events?limit=` → 当前空间最近审计事件（owner/admin）
  - `GET /audit-events/export?format=json|csv&action=&limit=` → 导出审计事件附件（owner/admin）
  - `GET /compliance/conversations?q=&from=&to=&user_id=&session_id=&limit=` → 跨会话合规检索（owner/admin）
  - `GET /compliance/export?format=json|jsonl|csv&q=` → 合规会话证据导出并记录审计（owner/admin）
- 错误处理：网关错误体为 `{"code","message"}`；`ApiError` 解析并保留 HTTP `status` 与 `code`。`describeError` 对 400 显示 `请求无效（<code>）：...`，对 401/403/404 分别提示，对 409 显示冲突或 `computer_quota_exceeded` 配额提示，对 429 显示 `配额已用完（<code>）：...`，对 503 显示模型服务密钥未配置或运行时不可用。
- 事件映射：`message.delta` 追加到当前消息文本；`context.compacted` 显示省略消息数与估算 token；`run.completed` 关闭 streaming 并刷新用量；`run.error` 显示错误条；`tool.call` / `tool.result` 渲染成可折叠提示。`normalizeRunEvent` 同时兼容点号事件名与 Rust `RunEvent` 的 `kind.type`（snake_case）信封。
- 助手文件卡片：助手消息中的 `file` part 还原为附件卡片并解析 `/files/{id}`；点击“下载”先请求 `POST /files/{id}/exports`，再通过系统浏览器打开网关返回的短期 `path`，不把访问令牌拼进公开 URL。

## 会话管理、项目与模型选择

- 会话列表默认请求 `GET /sessions`（不带 query，服务端默认一页 50 条）；选择项目后带 `?project_id=`，切到归档箱带 `?archived=true`。列表满一页时底部显示“加载更多会话”，用 `limit=50&offset=` 追加下一页。
- 侧栏“全局”按钮打开统一搜索面板：输入关键词后按会话、项目、页面、文件与知识库分组展示结果，可一键打开会话/项目/Canvas，或跳到文件库与知识库。
- 重命名走 inline 输入（保存/取消）；置顶后列表按 `pinned` 优先做稳定排序；归档后会话从默认列表消失，可在归档箱里取消归档；删除前用 `AlertDialog` 二次确认。
- 普通会话行提供“项目”入口，可移入任一项目或移出到“无项目”；侧栏“批量”进入多选模式，选择多个会话后通过同一对话框移动。
- 刷新、切换会话或运行完成后通过 `GET /sessions/{id}/messages` 恢复服务端历史；文本、推理与工具调用/结果按 `parts` 顺序还原。
- 对话页标题栏“导出”打开导出对话框，可在 Markdown / JSON 间切换并复制当前文本（`Clipboard.writeText`）。
- 对话页“分享”生成只读公开链接，可复制并在分享面板中撤销；公开页面只包含用户/助手文本，不包含推理、工具调用或账号信息。侧栏“导入”可粘贴会话分享链接或 token，将公开文本复制到当前空间的新会话并继续对话；粘贴 `/project-shares/` 项目链接时则把项目指令与默认模型导入为当前空间的新项目。
- 消息操作支持复制、用户消息编辑后 fork 新分支、助手消息重新生成，以及赞/踩反馈；原会话历史保持不动。
- 输入框支持“文件”和“图片”：文本文件读取 UTF-8，PDF/DOCX/PPTX/XLSX（≤8 MB）以 base64 上传并由服务端同步提取，图片经系统选择器压缩后作为视觉输入；每个 run 最多 8 个附件。
- 设置 → 文件库与 Composer `@文件` 共享当前账号的个人文件：支持上传文本、图片、PDF/Office、音频和视频，删除后同步清理对象存储；从 `@` 菜单选择文件后加入 `pendingAttachments`，只发送 `attachments: [{ type: "file", file_id }]`，不发送文件字节；重复选择同一文件会去重，最多 8 个附件，可跨会话复用。
- Composer 的统一 `@` 上下文选择器按光标识别开头、空白、标点或中文后的 `@query`，不把邮箱识别为引用。菜单按 Agent / 文件 / 知识库 / MCP 分组，支持过滤、加载/空结果/错误状态与上下键、Enter、Tab、Escape；选择后移除精确 `@query` 并显示可移除芯片。请求映射保持现有协议：Agent → `agent_id`，文件 → `attachments[{ type: "file", file_id }]`，MCP → `mcp_accounts[{ server_id, connection_id }]`，知识集合 → `knowledge_collection_ids`（仅非空发送）。原对话页头部“连接器”、底部“知识库检索”和“文件库”按钮已移除，入口统一到 `@` 菜单；设置页的 KnowledgePanel、FileLibraryPanel 与 MCP 管理保留。
- 普通新会话在首轮回复完成后自动获得主题标题；已有标题不会被自动覆盖，run 完成时侧栏立即刷新。
- 设置 → 个人可编辑昵称、职业、更多关于你、回复指令与回复风格；这些资料会按长度校验并注入 system prompt，昵称为空时回退账号显示名称。页面也可分别切换“自动保存长期记忆”“引用已保存的记忆”和“引用历史对话”；自动记忆显示“来源会话”并可跳转原对话，来源删除后链接自动清空。个人记忆仅本人可见，关闭对应开关后不再自动保存或注入记忆/其他会话片段，未知偏好字段保持原样。
- 设置 → 个人“数据控制”支持导出并复制当前账号数据（不含凭据、PAT、MCP/OAuth 密钥），以及二次确认删除账号；删除成功后复用登出流程清理本地会话。
- 侧栏“定时任务”打开独立主视图，可选择一次性、固定间隔、每天、工作日、每周指定星期或每月指定日期，并配置 IANA 时区与本地执行时间；新建/编辑任务使用结构化弹窗，模型从模型配置列表中选择。
- 设置 → 策略可启用/关闭 Legal Hold 并填写原因；设置 → 审计可按关键词导出 JSONL/CSV 合规会话，保全期间删除入口返回 `409 legal_hold`。
- 设置 → 工具：HTTP MCP 注册时可勾选“使用 OAuth 授权”（可选填 Client ID，留空自动注册）；OAuth 令牌按用户与连接隔离，列表显示当前账号的全部连接，支持新增命名账号（可填写非敏感账号提示）、“刷新”、切换默认账号和单独断开；删除默认账号后自动提升剩余账号。Composer `@MCP` 可为每个 Server 单选连接账号或打开「管理连接器」，选择随 run/branch 的 `mcp_accounts` 发送。
- 设置 → 个人授权：统一代码仓库授权表单支持选择 GitHub/GitLab、填写服务 URL 与 Token，网关验证后加密保存并显示 `@login` 与服务地址，可随时更新或断开；GitHub 工具使用连接记录中的 API 地址，Coding Agent 可继续使用 `github_read` / `github_write`。
- 设置 → 工具：Agent Hooks 卡片支持选择 `SessionStart` / `UserPromptSubmit` / `PreToolUse` / `PostToolUse` / `Stop` 与 `mcp_tool` / `command` handler，填写正则 matcher、MCP Server/Tool 与 JSON 参数模板，或填写由已连接云电脑执行的 Shell 命令；支持 1–600 秒超时、启停和删除，Hook 由 worker 在对应生命周期并发执行。
- MCP 工具结果含 `structuredContent` 或资源链接时，工具卡片展开后显示结构化字段与可打开资源；图片块作为助手图片展示。
- TopBar “Pulse” 打开每日摘要面板：列出最近会话、长期记忆与待办任务卡片，支持“生成今日 Pulse”和“标记已读”。
- TopBar “通知”显示未读数量并打开通知面板：定时任务运行提醒等通知支持单条已读、全部已读和跳转对应会话。
- TopBar “活动”打开后台活动面板：分区展示正在执行/已完成的运行、持续关注的定时任务与最近提醒，支持刷新、空状态与打开关联会话。
- `nsh.json` 声明 `notifications` 能力：客户端每 20 秒轮询新通知，使用 NSH `Notifications.show` 显示系统通知、`setBadge` 更新角标，点击通知（`on("press")`）打开对应会话；通知面板显示系统权限状态并可请求授权，登出时关闭全部系统通知。
- 侧栏“定时任务”支持创建周期提示词、编辑、暂停/启用、立即运行和删除；worker 到期后自动创建普通 run。
- 定时任务可选择“Webhook 触发”创建无日程任务；保存或点击“生成 URL/轮换 URL”后仅展示一次 Webhook URL 并可复制，撤销后旧 URL 立即失效，外部服务可向该 URL POST JSON 触发任务。
- 定时任务支持“分享”生成可撤销的任务模板链接并复制/撤销；侧栏“导入”粘贴 `/task-shares/` 链接后会把任务克隆到当前空间并自动打开定时任务主视图。
- 长会话默认加载最近 200 条消息，顶部“加载更早消息”按最旧消息 id 继续翻页，并保留已经加载的历史页。
- 助手回复完成后异步请求 `POST /sessions/{id}/prediction`，在输入框为空时显示下一条用户消息预测；桌面/Web 按 `Tab` 或点击、手机按空格或点击填入输入框，继续编辑后发送；切换会话、发送消息或已有输入时自动隐藏。
- 助手消息可“画布”保存为持久化 Artifact；画布对话框支持切换、新建、编辑、保存版本、查看历史、恢复旧版本、复制、下载、分享、删除，Agent 可通过 `artifact` 工具直接创建或更新。恢复旧版本会生成新的递增版本；下载会为已保存画布申请短期票据并通过系统浏览器打开附件，文件名按语言推导扩展名；画布分享可生成、复制并撤销链接；侧栏“导入”粘贴 `/artifact-shares/` 链接后会创建新会话并打开可编辑副本。
- 画布“评论”按钮打开评论区：可添加、解决/重开与删除评论；评论包含 `@ChatGPT` 时网关创建 run，Agent 通过 `artifact` 工具 `get` 读取当前画布并用 `update` 应用修改。
- 画布新建时可选择“演示文稿”，通过幻灯片计数器、上一页/下一页、添加/删除与标题/正文输入编辑结构化幻灯片；保存后复用版本历史、协作、评论、分享与 `.json` 下载。
- 画布工具栏“网站”打开 Sites 面板：可将当前已保存画布发布为稳定公开网址、更新或下线，复制/打开链接；侧栏“导入”粘贴 `/sites/` 链接会把站点 Remix 为当前空间的新会话与可编辑画布。
- 设置 → 个人“公开资料”可保存唯一 slug、简介与公开开关，并勾选本人已发布的 Sites 展示到资料页；保存后显示 `/profiles/{slug}` 链接，支持复制或打开。资料页只展示显示名称、简介与 Site 摘要，不包含邮箱、用户 ID、会话或消息。
- 设置 → 个人“锁定会话 PIN”可设置、更换或关闭 4 位 PIN；会话行“锁定”把本人会话及分支从普通历史、置顶、搜索中隐藏并撤销相关公开链接。侧栏“锁定”入口输入 PIN 后显示锁定列表，可打开会话或解除锁定；解锁令牌仅保存在当前进程内存并通过 `X-Lanting-Locked-Chat` 随 REST/SSE 请求发送，15 分钟后自动失效。
- 输入框“生图”按钮会明确要求模型调用 `generate_image` 工具；生成的图片作为 assistant `Part::Image` 持久化并在消息气泡中展示。
- 输入框“视频”按钮会明确要求模型调用 `generate_video` 工具；生成的视频作为 assistant `Part::Video` 持久化，客户端把 `/media/{token}` 解析到网关地址并用 `Video` 播放器内联播放。
- 生成视频的上游任务标识会随媒体入库；在同一会话中可让模型调用 `remix_video` 重混最新视频（或指定 `video_id`），也可用 `video_storyboard` 按顺序生成 2–4 个分镜片段。
- 会话标题栏“语音”打开语音模式：通过 `nsh-extra` 的 `Speech` 模块实时识别说话内容（macOS/iOS/Android/Windows/Web），结束时自动发送；回复按句流式切分后由 `POST /audio/speech` 合成并交给 `AudioPlayer` 排队朗读。开启“连续对话”后朗读期间保持监听，用户开口立即打断播放并发送新语音；可关闭自动朗读或逐条点击“朗读”。
- 输入框“听写”使用 `Speech` 把增量结果直接写入当前草稿并保留已有文本：英文自动补空格、中文紧凑衔接；继续手动输入会结束识别并保留编辑，“停止”提交最终结果，“取消”恢复听写前文本，发送或切换会话时自动收尾。设置 → 个人可选择跟随系统或 12 种听写语言，语音模式与输入框听写共用该偏好。
- 画布打开时自动连接 `GET /artifacts/{id}/collab` WebSocket：显示在线成员与颜色标记，编辑 220ms 防抖后广播并在其他端实时应用；`Editor` 展示协作者光标标签，只读成员不可编辑，断线后仍可离线编辑并通过“保存”提交。
- 输入框内 `@智能体` 列出当前空间的 Agent（含 Deep Research、Writing Editor、Data Analyst、Browser Operator、Study Coach、Coding Agent、Shopping Researcher 模板），选择后写入 `ui.agent` 并把模型切到该 Agent 的模型；模型与思考强度在输入框右侧的同一个面板内配置（极低/低/中/高，持久化到 `ui.reasoning_effort`），创建 run/branch 时一并发送 `agent_id`、`model` 与 `reasoning_effort`。
- 顶部账号选择器与设置 → 团队“已保存账号”列表支持在多个账号间切换；账号令牌按用户隔离保存在 vault（桌面端使用 Keychain 分账号条目），切换后自动刷新工作区数据，登出只移除当前账号。
- 选择 Agent 后空会话显示其描述和对话开场白，点击开场白直接发送；Agent 绑定的知识集合会限制运行时 `search_knowledge` 的检索范围。
- Agents 页重组为「公共市场 / 团队 Agents / 我的 Agents」三类入口：公共市场支持跨空间搜索、收藏、复制公开页和安装；团队 Agents 展示当前空间可直接 `@` 使用的配置；我的 Agents 管理个人私有草稿并可一键共享到团队。
- 新增 Agent 使用独立配置页，依次配置角色、名称、简介、模型、可见范围、System Prompt、开场白、MCP、Skill、知识集合、工具白名单、预算与 HTTP Actions；MCP 留空时继承团队全部 MCP，选择后仅加载指定 Server。
- 团队 Agent 可发布到公共市场并配置分类、标签后更新发布或下架，发布面板展示最近 7 日安装/运行趋势；也可生成、复制、查看和撤销分享链接，或粘贴 token 将共享 Agent 安装到当前空间；重名会自动追加序号。
- Agents 构建器可粘贴 OpenAPI 3 JSON 或 YAML（支持本地 `$ref`）并指定 Base URL，解析为 Actions；支持 Bearer、API Key 与 OAuth 2.1（Authorization/Token URL、Client ID/Secret、Scopes、Default/Basic token exchange），密钥输入后仅显示“已保存”状态，编辑时可留空保留旧值。已保存的 OAuth Action 在 Agent 列表显示当前账号连接状态，可打开授权页或断开当前账号，不影响其他成员。
- Browser Operator 模板使用 `browser` 工具驱动云电脑中的无头 Chromium：`open` 打开页面，`snapshot` 返回可交互元素 `ref` 与正文，`click` / `type` / `key` / `scroll` 操作页面，`back` / `forward` 导航，`screenshot` 截图并作为助手图片展示；每次操作都需审批。
- 输入框“音频”按钮支持 mp3/wav/m4a/ogg/webm/flac/aac（单个 ≤25 MB），以 base64 随 run 发送，由网关转写为附件文本；`web_search`/`deep_research` 的工具结果在消息流中渲染为可点击来源卡片。
- 输入框“视频文件”按钮支持 mp4/mov/m4v/webm/mkv/avi/mpeg/ogv（单个 ≤25 MB），以 base64 随 run 发送；网关抽帧并转写音轨，文件库也支持上传并复用 `kind=video` 文件。
- 设置 → 工具页支持导入、编辑和删除 Skill：点击“编辑”可直接修改名称、描述、版本、指令正文与启用状态并保存，无需重新导入 `SKILL.md`。
- 输入框“搜索”按钮以 `mode: "search"` 创建 run，保留原始问题并让 Agent 先调用 `web_search`、必要时 `web_fetch`，再综合多个来源以 `[n]` 引用；来源以可点击卡片展示。
- 输入框“学习”按钮以 `mode: "study"` 创建 run，启用苏格拉底式辅导、分步提问、主动回忆与小测验；Study Coach 模板可保存学习计划或复习卡片画布。
- 输入框“代码”按钮以 `mode: "code"` 创建 run，启用工作区检查、最小修改、测试与验证提示；Coding Agent 模板配备云电脑、浏览器、画布、知识库与子 Agent 工具。
- 输入框“购物”按钮以 `mode: "shopping"` 创建 run，启用多来源商品比较、价格/规格/运费/退货与引用提示，并要求未经确认不得下单；Shopping Researcher 模板配备网页搜索、抓取、浏览器与画布工具。
- 输入框“改图”按钮要求模型调用 `edit_image` 编辑会话中的最新图片；设置 → 媒体库通过 `GET /media` 列出当前空间生成的图片/视频/音频，支持预览、播放、打开与复制链接。
- 设置 → 知识库顶部“项目范围”选择器可按项目过滤集合/文档并在该项目下新建集合；Composer `@知识` 可选择多个集合作为本次 run/branch 的检索范围，以 `knowledge_collection_ids` 发送（空值不发送），芯片可逐个移除。
- 编辑/重新生成后进入同一会话的隐藏分支；消息区上方显示 `分支 i/N` 切换器（`branch-prev` / `branch-next`），侧栏只显示根会话，`GET /sessions/{id}/family` 提供分支列表。
- 标题栏“提示词”打开提示词库对话框：列出当前空间已保存的提示词，支持“使用”填入输入框、删除，以及把当前输入保存为新提示词（`GET/POST /prompts`、`DELETE /prompts/{id}`）。
- 新建项目对话框提交 `POST /projects`，可填写 Git 仓库地址或在桌面端选择本机文件夹；成功后自动切到新项目并刷新会话列表。本机路径按服务端/用户/项目保存在客户端配置目录，交互式 run 以 `workspace_root` 发送；选中项目后可编辑名称/指令/来源（`PATCH /projects/{id}`）或二次确认删除（`DELETE /projects/{id}`，会话保留并转为无项目）。
- 编辑项目时可打开“分享”对话框，生成、复制并撤销可过期的项目模板链接；公开页只展示项目指令、默认模型、会话标题与文件名，不泄露消息正文和文件内容。
- 新建/编辑项目可选择“空间成员可见”或“仅协作者可见”；编辑私有项目时可管理协作者，设置“可编辑”或“只读”权限并移除成员。
- 模型与思考强度选择器渲染 `GET /models` 返回的内置、团队与个人模型列表，模型选择记在 `ui.model`，思考强度记在 `ui.reasoning_effort`；团队/个人模型通过配置 selector 发送，内置模型以 `provider:id` 发送，服务端按 space 白名单与配置可见性校验。

## 团队与空间

- 客户端从 `GET /auth/config` 自动发现 OIDC issuer/client id；Web 使用同源地址与 `/auth/callback`，桌面继续使用 RFC 8252 loopback。
- `GET /me` 返回成员可访问的 spaces；顶部空间选择器把当前 `space_id` 存入本地并通过 `X-Lanting-Space` 发送。SSE 和 WebSocket 也携带同一空间，服务端每次重新校验 membership。
- 设置 → 团队页签支持创建空间、查看成员、改角色、移除成员、创建/撤销邀请以及粘贴一次性 token 接受邀请。管理员不能授予或修改 owner，最后一个 owner 不能被移除或降级。
- 设置 → 策略页签可添加工作区域名并选择自动加入为 `member` 或 `viewer`，展示待验证 TXT 记录名/值、验证状态与移除确认；移除只停止后续自动加入，不删除现有成员。
- 设置 → 团队页签还支持重命名/删除当前空间；设置 → 审计页签向 owner/admin 展示最新审计事件，支持按 action 过滤、切换 JSON/CSV 并导出复制；member/viewer 不显示入口且 API 返回 403。
- 设置 → API 密钥页签向 owner/admin 展示 PAT 列表，支持创建（明文仅显示一次）与撤销；member/viewer 不显示入口。
- 设置 → API 密钥页签同时展示 Service Accounts：可创建 `owner` / `admin` / `member` / `viewer` 身份、启停或删除，并为选中账号创建带 scopes 和 1–365 天有效期的 `lanting_sa_...` token；停用账号前二次确认并撤销全部令牌。
- 设置 → 导入页对 member 及以上开放：选择 `claude-code` / `claude-cowork` / `cursor` / `lanting` / `generic`，粘贴 JSON bundle 后可先预览 counts、冲突、警告与 `needs_setup`，再执行不覆盖式导入；Skills/MCP/Hooks 在非管理员会话中自动跳过并提示。
- 设置 → 个人页签编辑显示名称、默认模型和“启动时默认打开归档箱”；保存后 `PATCH /me` 写回 `users.preferences`，客户端立即刷新工作区。
- OIDC token 只提供 `sub`、`email` 和可选 `tenant_id`；`space_id` / `role` 以数据库为准，避免切换空间依赖重新签发 JWT。

## 知识库面板（M2）

- 入口：桌面端左下角账号区的「设置」打开 Dialog，切到「知识库」页签；窄屏在会话侧栏底部进入设置后同样切到「知识库」页签（`SettingsPanel` 的两个实例在两种布局下共用）。
- 集合：输入名字新建（`POST /collections`，成功后重新 `GET /collections` 刷新列表）；行内“重命名”走 `PATCH /collections/{id}`；删除前用 `AlertDialog` 二次确认（`DELETE /collections/{id}`）；点集合（或「全部集合」）即按 `collection_id` 重新 `GET /documents` 过滤文档。
- 文档：显示名称、MIME、`formatBytes` 后的大小与状态徽标（`pending` / `indexing` / `ready` / `failed`）；`failed` 在行内显示 `error` 摘要（超过 80 字符截断）；删除前二次确认。上传是名称 + MIME 选择（默认 `text/markdown`）+ 多行文本内容，`POST /documents` 成功后刷新当前集合的文档列表（选中集合时新文档自动归入该集合）。
- 检索：输入 query、可选集合与 `top_k`（默认 10），调 `GET /knowledge/search`；命中列表显示 `document_name`、页码/偏移（`第 N 页 · 偏移 M` 或 `偏移 M`）、截断后的 `content` 片段与 `formatScore` 保留两位小数的 `score`。空结果展示「没有命中」，空 query 在本地拦下并提示。
- 对话页入口：Composer 输入 `@` 或 `@知识` 打开统一上下文菜单，选择集合后显示“知识库 · 集合名”芯片；选择结果通过 `knowledge_collection_ids` 随 run 与 branch 发送，切换空间/账号/清空工作区时清空选择。
- 服务端已注册 `search_knowledge` agent 工具，返回 `doc_id/chunk_id/page/offset` 引用；设置 → 知识库保留手动检索，用于管理页快速预览。

## 云电脑与终端（M3）

- 入口：设置面板切到「云电脑」页签。面板加载 `GET /computers`，展示名称、状态、CPU/内存/镜像与到期时间；创建成功后重新拉取列表，`409 computer_quota_exceeded` 在面板错误条中显示。
- 环境：面板加载 `GET /environments` 与 `GET /me/environment-secrets`，可创建/编辑环境名称、描述、镜像、CPU、内存、install/start script、非敏感 `KEY=VALUE` 环境变量、必需密钥名、代理代换密钥、VPN WireGuard 密钥名、出站域名白名单、private/space 可见性与发布状态；个人密钥库可保存/覆盖/删除密钥，值不会回显；创建云电脑时选择环境会发送 `environment_id`，缺少必需个人密钥时显示 `missing_environment_secrets`。
- 删除：先弹二次确认，再调用幂等的 `DELETE /computers/{id}`；若删除的是当前终端对应的电脑，会先关闭本地终端连接。
- 终端：连接 `GET /computers/{id}/terminal` WebSocket，用户输入编码为 `stdin`，PTY 输出以 base64 字节流解码为 `stdout`，尺寸变化发送 `resize`。`exit` 或连接关闭后显示状态与重连按钮。
- 文件与命令：文件区列出当前目录，点击目录继续进入、点击文件读取内容并可保存；命令框通过 `/exec` 在当前目录运行命令并显示退出码与输出。
- 审批：`tool.call` 到达后刷新 run 的审批列表；pending 调用在对话页显示批准/拒绝按钮，决策后刷新卡片状态。
- 安全：WebSocket URL 通过同源 API 基址派生，token 作为查询参数传给网关；网关先完成鉴权和租户校验，再连接内部 `computerd`。测试夹具只使用零 UUID 和占位名称。
- 桌面串流：`WebView` 嵌入 `/computers/{id}/desktop`，页面探测 `VideoDecoder` 并保留 JPEG 回退。

## 移动端适配

- 窄屏判定：`windowSize().width < 720`。窄屏把「会话 / 对话 / 设置」分成三栏，默认进入「对话」栏，顶部显示当前会话标题；桌面保持左会话栏 + 右对话栏，设置以 `Dialog` 打开。
- iOS / Android 使用 `nsh/mobile` 的 `TabBar`；其他窄屏用同布局按钮条兜底（`nsh/mobile` 在桌面/Web 没有系统 TabBar）。
- 键盘：`ChatPanel` 根视图用 `paddingBottom: "env(keyboard-inset-height)"`，输入框停在软键盘上方；`keyboardFrame().height > 0` 时隐藏 TabBar；消息列表使用 `keyboardDismissMode`（iOS `interactive`、Android `on-drag`，`platform.select` 选择）。
- 平台分支：`platform.os` 判断是否使用系统 TabBar，`platform.select` 选择 Tab 图标（iOS SF Symbol / Android SVG）、`keyboardDismissMode` 与 `returnKeyType`。

## 桌面端/手机端构建与发布

- 本地单目标打包：`scripts/build-client-release.sh linux web`、`macos ios`、`windows` 或 `android`；可设置 `LANTING_CLIENT_VERSION` / `LANTING_CLIENT_BUILD` 覆盖 `nsh.json` 的版本与 build。输出统一为 `lanting-<version>-<os>-<arch>.*`。
- Web 目标依赖 `nsh-extra` 的 `speech` 模块（wasm-bindgen 0.2.132），打包前需安装匹配版本的 `cargo install wasm-bindgen-cli --version 0.2.132 --locked`；Dockerfile 与 Release Client 的 web job 已内置该步骤。
- 无签名本地验证：设置 `LANTING_ALLOW_UNSIGNED=1`；macOS 使用 ad-hoc 签名，iOS 构建 simulator `.app`，Android 使用 debug key。正式 tag 发布默认要求签名。
- 本机自托管安装：`LANTING_API_BASE_URL=http://127.0.0.1:8080 scripts/install-client-linux.sh` 会安装桌面入口和命令行包装脚本，默认连接本机网关；不设置该变量时保留生产占位地址。
- 多平台发布：`.github/workflows/release-client.yml` 的 `prepare → web/desktop/apple/mobile → finalize` 任务链；macOS 与 iOS 共用串行 Apple runner，`finalize` 汇总跨平台 OTA `latest.json(.sig)`、应用 `.nshpkg`、`SHA256SUMS` 并发布 GitHub Release。
- 商店提交可在 GitHub Release 完成后用 `nsh publish ios|macos|android|windows` 对同一份签名包执行；商店凭据不进入仓库。

## SSE 设计要点

- **游标**：`SseParser` 把每个 `id:` 记为 `cursor`；重连时把游标作为 `?from_seq=` 发出，首个请求带初始 `fromSeq`。
- **重连**：流结束或网络错误后按 500 ms、1 s、2 s… 指数退避，单次上限 30 s；收到事件后重置退避；`run.completed` / `run.error` 为终止事件不再重连；HTTP 401/403/404/410 不重试。
- **节流**：`DeltaBuffer` 先累积 `message.delta` 文本，约 16 ms 合并一次再写入 UI 信号。
- **取消**：`subscribeRun` 返回 `{ done, close() }` 并接受 `AbortSignal`；停止按钮中止事件流并调用 `cancelRun`。

## 无敏感信息

代码与文档只使用占位主机 `api.lanting.example`、`.invalid` 占位邮箱、零 UUID 夹具和相对路径，不包含真实用户名、主机名、设备标识、绝对路径或邮箱。

## 客户端配置目录

桌面客户端使用独立的 Lanting 配置目录，不读取或复用其他客户端的配置：

- Linux：`${XDG_CONFIG_HOME:-~/.config}/lanting/client.json`
- macOS：`~/Library/Application Support/lanting/client.json`
- Windows：`%APPDATA%\lanting\client.json`

配置文件权限为 `0600`，目录权限为 `0700`；只保存服务端地址、服务端显示名等非敏感客户端配置。登录令牌继续由系统凭据库保存，Web 端使用同源 `localStorage`。

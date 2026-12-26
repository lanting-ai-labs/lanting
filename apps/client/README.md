# lanting NSH 客户端（M1）

`apps/client` 是 lanting 的 NSH 客户端。M0 实现最小会话页（左侧会话列表、右侧 Markdown 消息流、底部输入框与发送/停止按钮）；M1 补齐会话管理（重命名、置顶、归档、删除、搜索）、项目、模型选择、用量徽标、BYOK 设置与移动端三栏适配。

## 运行与检查

在仓库根目录执行（只使用相对路径）：

```sh
mise x nsh@0.10.0 -- nsh run apps/client --target macos
mise x nsh@0.10.0 -- nsh run apps/client --target web
mise x nsh@0.10.0 -- nsh check apps/client
mise x nsh@0.10.0 -- nsh test apps/client
mise x nsh@0.10.0 -- nsh build apps/client
```

`nsh` 需通过 `mise x nsh@0.10.0 --` 调用；直接运行 `nsh` 会报 shim 未设版本。

## 目录说明

- `nsh.json`：应用清单与 `capabilities` 白名单（M1 未新增 capability）。
- `App.tsx`：入口模块，只做 `mount(App)`。
- `src/App.tsx`：应用编排。启动时加载 `GET /sessions`、`GET /projects`、`GET /models`、`GET /usage` 与本地记住的模型；维护当前会话、项目过滤、归档视图、搜索、错误条/状态条、运行订阅与清理；按窗口宽度在桌面双栏与移动三栏之间切换。
- `src/components/SessionSidebar.tsx`：侧栏。顶部项目选择器（全部项目 / 某个项目）与新建项目对话框（名称 + 可选 instructions）；搜索框（输入即调 `/sessions/search?q=&project_id=`，清空恢复列表）；归档箱切换；会话 `List`（行内重命名、置顶/取消置顶、归档/取消归档、删除二次确认、新建会话）。
- `src/components/TopBar.tsx`：顶栏。模型选择器（数据来自 `GET /models`，按 provider 分组，选择记在 Storage 的 `ui.model`）；用量徽标（`GET /usage`，显示 input/output tokens 与 runs）；桌面设置入口。
- `src/components/ChatPanel.tsx`：消息流（`List` + `TextView` 流式 Markdown + 可折叠 `tool.call` / `tool.result`）与底部输入框/发送/停止；窄屏显示当前会话标题；底部用 `env(keyboard-inset-height)` 避开软键盘。
- `src/components/SettingsPanel.tsx`：BYOK 凭据列表、新增、删除（`POST/GET/DELETE /credentials`；`503 byok_disabled` 在面板内显示错误）。
- `src/components/MobileTabs.tsx`：窄屏「会话 / 对话 / 设置」三栏切换。iOS/Android 用 `nsh/mobile` 的 `TabBar`；其他窄屏（如手机浏览器或窄桌面窗口）没有系统 TabBar，用同布局按钮条兜底。
- `src/api.ts`：REST 封装。token 从 `Storage` 的 `auth.token` 读取，所有请求带 `Authorization: Bearer <token>`；`ApiError` 保留 HTTP `status` 与网关 `code`，并提供 `isUnauthorized` / `isForbidden` / `isNotFound` / `isQuotaExceeded`。
- `src/format.ts`：错误文案（401/403/404/429/503 分别提示，429 透出 `quota_exceeded`）、`sortSessions`（pinned 优先的稳定排序）、`modelKey`（`provider:id`）等。
- `src/sse.ts`：SSE 客户端。`SseParser` 解析 `id:` / `event:` / `data:`；`subscribeRun` 负责 `from_seq` 续传、`AbortController` 取消、指数退避重连（上限 30 s）、`DeltaBuffer` 约 16 ms 合并一次 delta 再交给 UI。
- `src/config.ts`：占位 API 地址 `https://api.lanting.example`、token 键 `auth.token`、模型键 `ui.model`。
- `src/api-fixtures.ts`：M1 真实载荷夹具（`Session` / `Project` / `ModelInfo` / `UsageSummary`、`429 quota_exceeded` 与 `503 byok_disabled` 错误体），字段与 `crates/gateway/src/routes.rs`、`crates/types`、`crates/provider/src/capabilities.rs` 对齐。
- `src/gateway-frames.ts`：网关真实下发的 SSE 帧（取自 `crates/gateway/src/tests.rs` 钉死的三帧，`run_id` / `seq` / `kind` / `created_at` 信封）。
- 测试：`App.test.tsx`（2）、`Management.test.tsx`（7）、`Mobile.test.tsx`（1）、`src/sse.test.ts`（6），共 16 个用例。

## capabilities 白名单

`nsh.json` 的 `capabilities.network.hosts` 只列了 `api.lanting.example`：

```json
"capabilities": { "network": { "hosts": ["api.lanting.example"] } }
```

声明 `capabilities` 后，NSH 在应用代码之外强制白名单：只有列出的主机可达，未列出的一律拒绝，`fetch` 抛出 `code === "ERR_ACCESS_DENIED"` 的 `TypeError`（错误消息会提示需要添加的主机名）；重定向的每一跳也会重新校验，跨源跳转会去掉 `Authorization` 等凭据头。这演示最小权限：客户端只能访问网关，不能被诱导访问任意主机。新增后端域名时必须显式加入列表，不要写 `"*"`。M1 的会话管理、模型、用量与 BYOK 全部走同一个网关，因此没有新增 capability（未申请 `clipboard` 等）。

## 认证与接口约定

- M1 仍没有登录页；token 存放在 `Storage` 的 `auth.token` 键，缺失时发送消息会在错误条提示。
- 接口（占位基址 `https://api.lanting.example`）：
  - `GET /sessions`（可选 `?project_id=&archived=`）→ `Session[]` = `{id,title,pinned,archived,project_id,created_at,updated_at}`；不带 query 时只返回未归档会话
  - `POST /sessions` `{title?, project_id?}` → 201 `Session`
  - `PATCH /sessions/{id}` `{title?, pinned?, archived?, project_id?}`（`project_id: null` 清空项目）→ 200 `Session`
  - `DELETE /sessions/{id}` → 204
  - `GET /sessions/search?q=&project_id=&archived=` → `Session[]`（与 `GET /sessions` 同语义：默认只搜未归档会话，`project_id` 限定当前项目，`archived=true` 只搜归档箱）
  - `GET /projects` → `Project[]` = `{id,name,instructions,default_model,created_at}`
  - `POST /projects` `{name, instructions?, default_model?}` → 201 `Project`
  - `PATCH /projects/{id}`（任意子集）→ 200 `Project`
  - `DELETE /projects/{id}` → 204
  - `GET /models` → `ModelInfo[]` = `{id,provider,display_name,capabilities}`，`capabilities` = `{tools,vision,reasoning,prompt_cache,max_context_tokens,max_output_tokens}`
  - `GET /usage?from=&to=`（RFC3339）→ `{input_tokens, output_tokens, runs}`
  - `POST /credentials` `{provider,label,api_key}` → 201（BYOK 关闭时 `503 {"code":"byok_disabled"}`）
  - `GET /credentials` → `Credential[]`（无明文）
  - `DELETE /credentials/{id}` → 204
  - `POST /sessions/{sessionId}/runs` `{ input: { type: "text", text } }` → 201 `Run`；超配额 `429 {"code":"quota_exceeded"}`
  - `POST /runs/{runId}/cancel` → `Run`
  - `GET /runs/{runId}/events?from_seq=<seq>` → `text/event-stream`
- 错误处理：网关错误体为 `{"code","message"}`；`ApiError` 解析并保留 HTTP `status` 与 `code`。`describeError` 对 401/403/404 分别提示，对 429 显示 `配额已用完（<code>）：...`（`quota_exceeded` 会出现在错误条文本里），对 503 显示 `byok_disabled`。
- 事件映射：`message.delta` 追加到当前消息文本；`run.completed` 关闭 streaming 并刷新用量；`run.error` 显示错误条；`tool.call` / `tool.result` 渲染成可折叠提示。`normalizeRunEvent` 同时兼容点号事件名与 Rust `RunEvent` 的 `kind.type`（snake_case）信封。

## 会话管理、项目与模型选择

- 会话列表默认请求 `GET /sessions`（不带 query）；选择项目后带 `?project_id=`，切到归档箱带 `?archived=true`。搜索框输入即调用 `GET /sessions/search?q=&project_id=`（带当前项目，未归档），结果替换列表，清空搜索恢复当前项目/归档视图的列表。
- 重命名走 inline 输入（保存/取消）；置顶后列表按 `pinned` 优先做稳定排序；归档后会话从默认列表消失，可在归档箱里取消归档；删除前用 `AlertDialog` 二次确认。
- 新建项目对话框提交 `POST /projects`，成功后自动切到新项目并刷新会话列表。
- 模型选择器按 `provider` 分组渲染 `GET /models` 的结果，选中的 `provider:id` 保存在本机 Storage 的 `ui.model`。
- **限制**：`POST /sessions/{id}/runs` 目前只接受 `{ input: { type: "text", text } }`，没有 `model` 字段，因此模型选择只做本地记住，创建 run 时暂不发送；待服务端支持后，在 `createRun` 的请求体里带上即可。

## 移动端适配

- 窄屏判定：`windowSize().width < 720`。窄屏把「会话 / 对话 / 设置」分成三栏，默认进入「对话」栏，顶部显示当前会话标题；桌面保持左会话栏 + 右对话栏，设置以 `Dialog` 打开。
- iOS / Android 使用 `nsh/mobile` 的 `TabBar`；其他窄屏用同布局按钮条兜底（`nsh/mobile` 在桌面/Web 没有系统 TabBar）。
- 键盘：`ChatPanel` 根视图用 `paddingBottom: "env(keyboard-inset-height)"`，输入框停在软键盘上方；`keyboardFrame().height > 0` 时隐藏 TabBar；消息列表使用 `keyboardDismissMode`（iOS `interactive`、Android `on-drag`，`platform.select` 选择）。
- 平台分支：`platform.os` 判断是否使用系统 TabBar，`platform.select` 选择 Tab 图标（iOS SF Symbol / Android SVG）、`keyboardDismissMode` 与 `returnKeyType`。

## SSE 设计要点

- **游标**：`SseParser` 把每个 `id:` 记为 `cursor`；重连时把游标作为 `?from_seq=` 发出，首个请求带初始 `fromSeq`。
- **重连**：流结束或网络错误后按 500 ms、1 s、2 s… 指数退避，单次上限 30 s；收到事件后重置退避；`run.completed` / `run.error` 为终止事件不再重连；HTTP 401/403/404/410 不重试。
- **节流**：`DeltaBuffer` 先累积 `message.delta` 文本，约 16 ms 合并一次再写入 UI 信号。
- **取消**：`subscribeRun` 返回 `{ done, close() }` 并接受 `AbortSignal`；停止按钮中止事件流并调用 `cancelRun`。

## 无敏感信息

代码与文档只使用占位主机 `api.lanting.example`、零 UUID 夹具和相对路径，不包含真实用户名、主机名、绝对路径或邮箱。

# lanting NSH 客户端（M0）

`apps/client` 是 lanting 的 NSH 客户端。M0 实现最小会话页：左侧会话列表、右侧 Markdown 消息流、底部输入框与发送/停止按钮。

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

- `nsh.json`：应用清单与 `capabilities` 白名单。
- `App.tsx`：入口模块，只做 `mount(App)`。
- `src/App.tsx`：会话页。左侧会话列表用 `List`；右侧消息区每条消息一个 `TextView`（`markdown` + `options={{ streaming: isStreaming }}`，只有正在流式的那条开 `streaming`）；底部 `Input` + 发送/停止 `Button`。`tool.call` / `tool.result` 渲染为一行可折叠提示（M0 不实现审批）。
- `src/api.ts`：REST 封装（`createSession`、`createRun`、`cancelRun`、`listSessions`）；token 从 `Storage` 的 `auth.token` 读取，所有请求带 `Authorization: Bearer <token>`。
- `src/sse.ts`：SSE 客户端。`SseParser` 解析 `id:` / `event:` / `data:`；`subscribeRun` 负责 `from_seq` 续传、`AbortController` 取消、指数退避重连（上限 30 s）、`DeltaBuffer` 约 16 ms 合并一次 delta 再交给 UI。
- `src/config.ts`：占位 API 地址 `https://api.lanting.example` 与 token 的 Storage 键名。
- `App.test.tsx`、`src/sse.test.ts`：`nsh test` 用例（SSE 解析与游标、节流合并、重连续传、退避上限、取消，以及会话页流式渲染）。
- `src/gateway-frames.ts`：网关真实下发的 SSE 帧（取自 `crates/gateway/src/tests.rs` 钉死的三帧，`run_id` / `seq` / `kind` / `created_at` 信封），客户端测试用它当输入，保证 `normalizeRunEvent` 与网关线格式不漂移。

## capabilities 白名单

`nsh.json` 的 `capabilities.network.hosts` 只列了 `api.lanting.example`：

```json
"capabilities": { "network": { "hosts": ["api.lanting.example"] } }
```

声明 `capabilities` 后，NSH 在应用代码之外强制白名单：只有列出的主机可达，未列出的一律拒绝，`fetch` 抛出 `code === "ERR_ACCESS_DENIED"` 的 `TypeError`（错误消息会提示需要添加的主机名）；重定向的每一跳也会重新校验，跨源跳转会去掉 `Authorization` 等凭据头。这演示最小权限：客户端只能访问网关，不能被诱导访问任意主机。新增后端域名时必须显式加入列表，不要写 `"*"`。

## 认证与接口约定

- M0 没有登录页；token 存放在 `Storage` 的 `auth.token` 键，缺失时发送消息会在错误条提示。
- 接口（占位基址 `https://api.lanting.example`）：
  - `GET /sessions` → `Session[]`
  - `POST /sessions` `{ title? }` → `Session`
  - `POST /sessions/{sessionId}/runs` `{ input: { type: "text", text } }` → `Run`
  - `POST /runs/{runId}/cancel` → `Run`
  - `GET /runs/{runId}/events?from_seq=<seq>` → `text/event-stream`
- 事件映射：`message.delta` 追加到当前消息文本；`run.completed` 关闭 streaming；`run.error` 显示错误条；`tool.call` / `tool.result` 渲染成可折叠提示。`normalizeRunEvent` 同时兼容点号事件名与 Rust `RunEvent` 的 `kind.type`（snake_case）信封。

## SSE 设计要点

- **游标**：`SseParser` 把每个 `id:` 记为 `cursor`；重连时把游标作为 `?from_seq=` 发出，首个请求带初始 `fromSeq`。
- **重连**：流结束或网络错误后按 500 ms、1 s、2 s… 指数退避，单次上限 30 s；收到事件后重置退避；`run.completed` / `run.error` 为终止事件不再重连；HTTP 401/403/404/410 不重试。
- **节流**：`DeltaBuffer` 先累积 `message.delta` 文本，约 16 ms 合并一次再写入 UI 信号。
- **取消**：`subscribeRun` 返回 `{ done, close() }` 并接受 `AbortSignal`；停止按钮中止事件流并调用 `cancelRun`。

## 无敏感信息

代码与文档只使用占位主机 `api.lanting.example` 和相对路径，不包含真实用户名、主机名、绝对路径或邮箱。

# ADR 0003：SSE + `run_events` 表作为唯一真相来源

- 状态：已采纳
- 日期：M0

## 背景

一次助手回复是流式的：文本增量、推理增量、工具调用与结果、子 run、用量统计。
客户端要边收边渲染，还要能在刷新、换端、断线重连后回到同一份内容。

常见做法是把流式状态放在网关进程内存里，或只在 Redis 里转发。问题是：网关
重启或换一个副本，客户端就丢消息；同一会话的两端也无法保证看到同样的序列；
移动端后台断连（WebKit 已知问题）更是常态而非异常。

## 决策

1. **`run_events` 表就是协议**。事件类型：`run.started`、`message.delta`、
   `reasoning.delta`、`tool.call`、`tool.result`、`computer.attached`、
   `agent.handoff`、`subrun.started`、`subrun.finished`、`usage`、
   `run.completed`、`run.error`（与 `crates/types` 的 `RunEventKind` 一致）。
2. **`seq` 是每个 run 内单调递增的游标**，也是 SSE 的 `id:`。事件先落库再发布。
3. **提交即落库**：worker 把 LLM 流按批（50–200ms 或 1KB）写入 `run_events`，
   然后推 Redis pub/sub；网关只订阅、不持有状态。网关重启不掉消息，多副本
   天然一致。
4. **`GET /runs/{id}/events?from_seq=N` 支持重放**：断线或换端时带上最后收到的
   `seq`，服务端先补历史再续流。这就是三端同步与断线恢复的全部机制。
5. **控制面走 REST**：建 run、取消、审批都是普通请求；`POST /runs/{id}/cancel`
   幂等。WebSocket 不用于事件流（NSH 无 `EventSource`，客户端自写 SSE 解析器）。
6. **终态与过程分离**：客户端以 `messages` 为终态、`run_events` 为过程；run 结束
   后把增量折叠成一条 message 的 `parts`。
7. 每个事件带 `created_at`，SSE 附心跳，避免中间代理按空闲超时断开。

## 后果

- 正面：服务端是唯一真相源。刷新页面、换设备、网关重启、网络抖动，结果都是
  同一份 `run_events` 序列，重连只补差额。
- 正面：网关无状态，可以随意水平扩展；客户端逻辑退化成「按 seq 排序并渲染」。
- 正面：审计与回放免费 —— 一次 run 的全过程本来就在表里。
- 负面：写放大。每个 delta 都要落库，需要按批提交来压低写入次数。
- 负面：`seq` 分配必须串行化（同一 run 内），并发写要靠事务或序列保证严格
  递增，不能靠客户端排序兜底。
- 负面：事件表增长快，需要保留期与归档策略（超出保留期的 run 只保留 `messages`）。
- 负面：客户端要维护「已收到 seq」的本地状态，`from_seq` 缺失时的语义要明确
  （从头重放或只给终态，由客户端决定）。

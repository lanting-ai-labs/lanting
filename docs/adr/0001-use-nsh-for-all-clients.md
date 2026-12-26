# ADR 0001：三端客户端统一用 NSH，一份 TSX 代码

- 状态：已采纳
- 日期：M0

## 背景

客户端要覆盖桌面（macOS / Windows / Linux）、Web、Mobile（iOS / Android）。
如果每个平台各写一套，协议解析、流式渲染、会话状态会出现三份实现，任何一次
服务端协议调整都要改三处，且三端行为很难保证一致 —— 而产品的核心承诺恰恰是
「三端看到同一份会话」。

另一个约束来自运行时的流式能力。NSH 的 Rust 侧（nshm）`fetch` **一次性返回
整个响应体**，无法边读边解析；TSX 侧 `fetch` 返回 `ReadableStream`，可以按块
读取并配合 `AbortController` 取消。

## 决策

1. 客户端只用 **NSH**，三端共用**同一份 TSX 代码库**：
   `nsh run --target macos|windows|linux|web|ios|android`，平台差异收在适配层
   （桌面用 `nsh/desktop`，移动端用 `nsh/mobile` 的 TabBar / Haptics /
   BackHandler）。
2. **流式逻辑写在 TSX 层，不写在 Rust nshm 里**：SSE 解析器、帧节流（16–30ms
   合并一次 `set`）、重连与 `from_seq` 补齐全部是 TSX 代码。
3. Rust nshm 保持极薄，只做 TSX 做不到的事：Keychain、本地缓存、系统文件桥接。
4. 事件通道用 **SSE over `fetch`**（NSH 无 `EventSource`，自写解析器）；
   控制面走 REST；WebSocket 只留给终端与云电脑通道。
5. 不引入 npm 生态：TSX 只能用 `nsh` / `nsh/*` 模块，组件从 `nsh/base` 自建。

## 后果

- 正面：一份代码三端一致；服务端是唯一真相源，客户端只做渲染与订阅，换端、
  重装、断线都不丢状态；只有 TSX 能走 `nsh publish` 的签名包 OTA，因此把业务
  逻辑留在 TSX 里也保住了热更新的路。
- 负面：NSH 快速演进会带来破坏性变更风险 —— 锁定 nsh 版本，升级走独立 PR，
  对外 nshm API 用 `nsh compat check` 守门。
- 负面：TSX 层要自己实现 SSE 解析与节流，必须配单测与录制回放 fixture。
- 负面：移动端长连接必须按「会断」设计（WebKit 有后台关闭 WebSocket 的长期
  问题）；run 在服务端继续跑，断线只影响画面，重连用 `from_seq` 补齐。
- 负面：Web 与 Mobile 不能起本地进程，所有工具能力都落到云电脑上执行。

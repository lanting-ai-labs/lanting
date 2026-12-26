# ADR 0004：自建 provider trait，不把领域模型绑到某个 LLM SDK

- 状态：已采纳
- 日期：M0

## 背景

需要接入多家模型厂商，而且是**原生**适配（不是只包一层 OpenAI 兼容接口）。
各家的差异集中在几处且仍在快速变化：thinking / reasoning 内容的表达、prompt
cache 的显式控制、tool schema 与 tool result 的回灌方式、结构化输出的 item
化、多模态输入的组织方式、错误码与限流语义。

如果直接用 `async-openai` 或 `rig` 的类型作为内部模型，这些差异会渗进
`agent`、`store`、`gateway`：换一家厂商就要改领域层，录制回放测试也会被上游
类型变更打碎。而且一旦领域模型依赖某个 SDK 的类型，就等于把「支持哪些能力」
的答案交给了别人的发布节奏。

## 决策

1. 在 `crates/provider` 里定义**自己的 trait**，只描述平台需要的能力：

   ```rust
   trait ModelProvider {
       fn capabilities(&self, model: &str) -> ModelCapabilities;
       async fn stream_chat(&self, req: ChatRequest) -> Result<EventStream>;
       async fn embed(&self, req: EmbedRequest) -> Result<Vec<Embedding>>;
   }
   ```

   `ModelCapabilities` 覆盖 tools / vision / reasoning / prompt_cache / max_ctx。
2. **内部规范消息用 `parts`**：`text | reasoning | tool_call | tool_result |
   image | file`（见 `crates/types::Part`）。厂商差异在适配器内部归一，**不外泄
   到领域层**。
3. 适配器按厂商分模块：`openai`（Responses + Chat 兼容）、`anthropic`
   （Messages）、`gemini`、`openai-compat`（vLLM / Ollama / OpenRouter 等共用）。
4. 每个适配器配**录制 / 回放契约测试**：把真实 SSE 抓包存成 fixture，协议漂移
   在 CI 就炸，而不是等线上发现。
5. 凭据不写进代码：加密存表，支持 space 级 BYOK 与部署级默认；`crates/config`
   只从环境变量读取，且不打印密钥。
6. 用量（token 计数）以规范事件 `usage` 上报，不依赖厂商的返回字段名。

## 后果

- 正面：领域模型稳定。新增厂商只是加一个适配器，`agent` / `gateway` / `store`
  不动；能力矩阵（`capabilities`）让上层能显式降级而不是静默失败。
- 正面：契约测试把「上游协议漂移」变成 CI 失败，而不是线上事故。
- 正面：流式统一成内部事件流，与 ADR 0003 的 `run_events` 直接对接。
- 负面：要自己维护归一化逻辑，工作量落在适配器而不是调用方。
- 负面：厂商的新能力（例如新的 cache 控制方式）需要先扩展 trait 与 `parts`，
  多一层改动；这类扩展要保守，避免把某家厂商的概念写进公共模型。
- 负面：trait 用 `async-trait` 装箱返回流，会有少量动态分发开销 —— 相对于
  模型调用的延迟可以忽略。

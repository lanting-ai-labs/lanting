# ADR 0006：四个 provider 适配器 + 规范 `StreamEvent`

- 状态：已采纳
- 日期：M1

## 背景

ADR 0004 定下了「自建 trait、不绑 SDK」的方向，但 M0 只落地了一个 OpenAI 兼容
适配器。M1 要真的接上多家厂商：`openai`、`anthropic`（Messages）、`gemini`
（`streamGenerateContent`），以及一批 OpenAI 兼容网关（vLLM / Ollama /
OpenRouter / DeepSeek）。它们的流式协议在四处差别最大，而且都还在变：

- **thinking / reasoning**：Anthropic 是 `content_block_delta` 里的
  `thinking_delta`（按 block `index` 分块，`signature_delta` 需忽略）；Gemini 把
  思考写在普通 part 上、靠 `thought: true` 标记；OpenAI 兼容网关各自为政，常见
  `delta.reasoning_content` / `delta.reasoning`。
- **tool_use**：Anthropic 先 `content_block_start(type=tool_use)` 给 id/name，再用
  `input_json_delta` 分片、`content_block_stop` 收口；Gemini 直接给完整的
  `functionCall{name,args}`；OpenAI 系用 `delta.tool_calls[].index` 累积分片。
- **usage**：Anthropic 在 `message_start` 与 `message_delta` 各报一次；Gemini 的
  `usageMetadata` 是**累计值且每个 chunk 都可能重复**；OpenAI 要显式带
  `stream_options.include_usage` 才会在最后一帧给出。
- **结束与拦截**：只有 OpenAI 系有 `[DONE]`；Gemini 靠响应体结束，还可能用
  `promptFeedback.blockReason` 表示被拦。

把这些差异留给 `agent` / `gateway` 处理，等于让每个调用方都写一遍四套分支。

## 决策

1. **四个适配器都放在 `crates/provider`**：`openai`、`anthropic`、`gemini`、
   `openai-compat`。`openai-compat` 复用 `OpenAiProvider` 的编解码，只把网关差异
   抽成 `CompatOptions`（是否发 `stream_options`、是否把 `reasoning_content` 当
   思考、是否发 `tool_choice`）与 `CapabilitiesProfile`（`Generic` / `Vllm` / …）。
2. **规范 `StreamEvent` 是唯一的对外词汇**：`Started` / `TextDelta` /
   `ReasoningDelta` / `ToolCallDelta` / `ToolCallComplete` / `Usage` / `Finished`。
   厂商差异全部在适配器内归一，`agent` 只做 `StreamEvent → RunEventKind` 的
   一一映射（`agent::map`），不知道上游是谁。
3. **解码与传输分离**：每个适配器把「一帧解成若干 `StreamEvent`」写成纯函数
   （`decode_*_chunk` + 有状态 decoder），`stream_chat` 只管 HTTP 与把 SSE 帧喂给
   decoder。协议差异因此能用 `tests/fixtures/*.sse` 离线回放测试，不需要真 key。
4. **能力矩阵保守取值**：`capabilities_for(provider, model)` 查不到就回
   `ModelCapabilities::conservative()`（纯文本、`tools`/`vision`/`reasoning` 全
   `false`、上下文 8192）。宁可少给一个特性让上层显式降级，也不发一个上游会 400
   的字段；标了「估算」的上下文数字必须按厂商文档复核后才能用于计费或预算。
5. **工厂只认白名单**：`build_provider` 按规范化名字（别名 `claude`→`anthropic`、
   `google`→`gemini`、`compat`→`openai-compat`）构造适配器，未知名字返回
   `ProviderError::Unsupported`；`openai-compat` 没有默认网关，缺 `base_url` 直接
   报错。`ProviderRegistry` 按规范名缓存实例，`GET /models` 返回 `known_models()`。

## 后果

- 正面：新增厂商只动 `crates/provider`，`agent` / `gateway` / `store` 不动；上层
  拿到同一套事件，SSE 与 `run_events` 不用为厂商分叉。
- 正面：协议漂移在 CI 就炸（fixture 回放），而不是等线上发现；保守的能力默认值
  让「不认识的模型」降级而不是失败。
- 负面：四个解码器要自己维护，厂商出新字段（新的思考格式、缓存控制）要先扩展
  `StreamEvent` 或 `CompatOptions`；能力矩阵是手写表、会过期，`known_models()`
  里标了估算的数字要定期按厂商文档复核。
- 负面：`StreamEvent` 一旦要表达厂商特有语义（例如回灌 Anthropic 的 thinking
  signature）就得在公共类型里开口子——这类扩展要克制。

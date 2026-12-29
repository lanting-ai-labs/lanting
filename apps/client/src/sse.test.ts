import { expect, test } from "nsh/test";

import {
  COMPLETED_RUN_FRAMES,
  FAILED_TOOL_RESULT_FRAME,
  MESSAGE_ID,
  RUN_ID,
} from "./gateway-frames";
import {
  DeltaBuffer,
  normalizeRunEvent,
  runEventsUrl,
  SseParser,
  subscribeRun,
} from "./sse";
import type { FetchLike, RunEvent } from "./sse";

function bytes(text: string): Uint8Array {
  return new TextEncoder().encode(text);
}

function streamOf(chunks: Uint8Array[]): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(chunk);
      controller.close();
    },
  });
}

function fakeResponse(stream: ReadableStream<Uint8Array>): Response {
  return {
    ok: true,
    status: 200,
    body: stream,
    json: async () => ({}),
    text: async () => "",
  } as unknown as Response;
}

test("SSE 解析器按行解析事件并记录 id 游标", () => {
  const parser = new SseParser();
  const first = parser.push(
    bytes(': keep-alive\r\nid: 41\r\nevent: message.delta\r\ndata: {"type":"message.delta","te'),
  );
  expect(first).toEqual([]);
  expect(parser.cursor).toBe("41");

  const second = parser.push(bytes('xt":"你"}\r\n\r\nid: 42\ndata: line1\ndata: line2\n\n'));
  expect(second).toEqual([
    { id: "41", event: "message.delta", data: '{"type":"message.delta","text":"你"}' },
    { id: "42", event: "message", data: "line1\nline2" },
  ]);
  expect(parser.cursor).toBe("42");

  const event = normalizeRunEvent(second[0]);
  expect(event.type).toBe("message.delta");
  expect(event.text).toBe("你");
  expect(event.seq).toBe(41);

  // The Rust RunEvent envelope (`kind.type` in snake_case) normalizes too.
  const legacy = normalizeRunEvent({
    event: "message",
    data: '{"run_id":"r-1","seq":5,"kind":{"type":"tool_call","id":"c1","name":"read","args":{"path":"a"}}}',
  });
  expect(legacy.type).toBe("tool.call");
  expect(legacy.runId).toBe("r-1");
  expect(legacy.seq).toBe(5);
  expect(legacy.id).toBe("c1");
  expect(legacy.name).toBe("read");
});

test("网关钉死的三帧信封解析成点号事件并映射 message_id", () => {
  const parser = new SseParser();
  const events = parser.push(bytes(COMPLETED_RUN_FRAMES));
  expect(events.length).toBe(3);
  expect(parser.cursor).toBe("3");

  const normalized = events.map((event) => normalizeRunEvent(event));
  expect(normalized.map((event) => event.type)).toEqual([
    "run.started",
    "message.delta",
    "run.completed",
  ]);
  expect(normalized.map((event) => event.seq)).toEqual([1, 2, 3]);
  expect(normalized.map((event) => event.runId)).toEqual([RUN_ID, RUN_ID, RUN_ID]);
  expect(normalized[0].model).toBe("mock-model");
  expect(normalized[1].text).toBe("hello");
  expect(normalized[2].messageId).toBe(MESSAGE_ID);

  // A `tool_result` envelope carries `is_error`, which normalizes to `isError`
  // for the tool row the UI renders.
  const toolResult = normalizeRunEvent(parser.push(bytes(FAILED_TOOL_RESULT_FRAME))[0]);
  expect(toolResult.type).toBe("tool.result");
  expect(toolResult.id).toBe("call_1");
  expect(toolResult.content).toBe("boom");
  expect(toolResult.isError).toBe(true);

  const compacted = normalizeRunEvent({
    id: "4",
    event: "context.compacted",
    data: JSON.stringify({
      run_id: RUN_ID,
      seq: 4,
      kind: {
        type: "context_compacted",
        dropped_messages: 6,
        estimated_input_tokens: 1200,
        available_input_tokens: 8192,
      },
    }),
  });
  expect(compacted.type).toBe("context.compacted");
  expect(compacted.droppedMessages).toBe(6);
  expect(compacted.estimatedInputTokens).toBe(1200);
  expect(compacted.availableInputTokens).toBe(8192);
});

test("DeltaBuffer 在一个节流窗口内合并 delta 并只 flush 一次", () => {
  const flushed: string[] = [];
  const timers: Array<{ id: number; fn: () => void; delay: number }> = [];
  let nextTimer = 1;
  const buffer = new DeltaBuffer((text) => flushed.push(text), {
    intervalMs: 16,
    schedule: (fn, delay) => {
      const id = nextTimer;
      nextTimer += 1;
      timers.push({ id, fn, delay });
      return id;
    },
    cancel: (handle) => {
      const index = timers.findIndex((timer) => timer.id === handle);
      if (index >= 0) timers.splice(index, 1);
    },
  });

  buffer.push("Hel");
  buffer.push("lo");
  buffer.push("!");
  expect(flushed).toEqual([]);
  expect(timers.length).toBe(1);
  expect(timers[0].delay).toBe(16);

  const firstTimer = timers.shift();
  expect(firstTimer).toBeDefined();
  firstTimer!.fn();
  expect(flushed).toEqual(["Hello!"]);

  buffer.push(" next");
  expect(flushed).toEqual(["Hello!"]);
  expect(timers.length).toBe(1);
  const secondTimer = timers.shift();
  expect(secondTimer).toBeDefined();
  secondTimer!.fn();
  expect(flushed).toEqual(["Hello!", " next"]);

  buffer.push("tail");
  buffer.flush();
  expect(flushed).toEqual(["Hello!", " next", "tail"]);
  expect(timers.length).toBe(0);
});

test("重连时把最后收到的 id 作为 from_seq", async () => {
  const urls: string[] = [];
  const events: RunEvent[] = [];
  const delays: number[] = [];
  let call = 0;
  const fetchImpl = (async (input: string) => {
    urls.push(input);
    call += 1;
    if (call === 1) {
      return fakeResponse(
        streamOf([bytes('id: 7\nevent: message.delta\ndata: {"type":"message.delta","text":"hi"}\n\n')]),
      );
    }
    return fakeResponse(
      streamOf([bytes('id: 8\nevent: run.completed\ndata: {"type":"run.completed","message_id":"m-1"}\n\n')]),
    );
  }) as unknown as FetchLike;

  const subscription = subscribeRun({
    runId: "run-1",
    fromSeq: 3,
    token: "t",
    fetchImpl,
    sleep: async (ms) => {
      delays.push(ms);
    },
    onEvent: (event) => events.push(event),
  });
  await subscription.done;

  expect(urls).toEqual([
    "https://api.lanting.example/runs/run-1/events?from_seq=3",
    "https://api.lanting.example/runs/run-1/events?from_seq=7",
  ]);
  expect(delays).toEqual([500]);
  expect(events.map((event) => event.type)).toEqual(["message.delta", "run.completed"]);
  expect(runEventsUrl("run-1", 7)).toBe("https://api.lanting.example/runs/run-1/events?from_seq=7");
});

test("重连按指数退避，最长 30 秒", async () => {
  const delays: number[] = [];
  let calls = 0;
  const fetchImpl = (async () => {
    calls += 1;
    return fakeResponse(streamOf([]));
  }) as unknown as FetchLike;

  const subscription = subscribeRun({
    runId: "run-2",
    fetchImpl,
    maxRetries: 7,
    sleep: async (ms) => {
      delays.push(ms);
    },
    onEvent: () => {},
  });
  await subscription.done;

  expect(delays).toEqual([500, 1000, 2000, 4000, 8000, 16000, 30000]);
  expect(calls).toBe(8);
});

test("AbortController 取消订阅后停止重连", async () => {
  const controller = new AbortController();
  let calls = 0;
  const fetchImpl = (async () => {
    calls += 1;
    return fakeResponse(streamOf([]));
  }) as unknown as FetchLike;

  const subscription = subscribeRun({
    runId: "run-3",
    signal: controller.signal,
    fetchImpl,
    sleep: async () => {
      controller.abort();
    },
    onEvent: () => {},
  });
  await subscription.done;

  expect(calls).toBe(1);
});

import { expect, test } from "nsh/test";

import type { ChatMessage } from "./format";
import {
  localConversationTurns,
  mergeConversationTurns,
  turnNumberForDisplayMessage,
  turnNumbersByMessage,
} from "./conversation-navigation";

function message(
  id: string,
  role: ChatMessage["role"],
  text = "",
  messageId?: string,
): ChatMessage {
  return {
    id,
    role,
    text,
    streaming: false,
    messageId,
  };
}

test("轮次只从用户消息开始，助手与工具消息归入当前轮", () => {
  const messages = [
    message("tool-0", "tool", "preamble"),
    message("u-1", "user", "第一问", "m-1"),
    message("a-1", "assistant", "回答", "m-2"),
    message("tool-1", "tool", "执行", "m-3"),
    message("u-2", "user", "第二问", "m-4"),
  ];
  const turns = mergeConversationTurns(
    [],
    localConversationTurns(messages),
    2,
  );
  expect(turns.map((turn) => [turn.number, turn.messageId])).toEqual([
    [1, "m-1"],
    [2, "m-4"],
  ]);
  const byMessage = turnNumbersByMessage(messages, turns);
  expect(byMessage.get("tool-0")).toBeUndefined();
  expect(byMessage.get("a-1")).toBe(1);
  expect(byMessage.get("tool-1")).toBe(1);
  expect(byMessage.get("u-2")).toBe(2);
});

test("服务端索引与本地新轮次合并后仍使用准确总数", () => {
  const indexed = [
    {
      number: 1,
      message_id: "m-1",
      preview: "第一问",
      created_at: "2026-01-01T00:00:00Z",
    },
    {
      number: 2,
      message_id: "m-2",
      preview: "第二问",
      created_at: "2026-01-01T00:01:00Z",
    },
  ];
  const local = [
    { messageId: "m-1", preview: "第一问" },
    { messageId: "m-2", preview: "第二问" },
    { messageId: "optimistic", preview: "正在发送" },
  ];
  const merged = mergeConversationTurns(indexed, local, 3);
  expect(merged.map((turn) => turn.number)).toEqual([1, 2, 3]);
  expect(merged[2].messageId).toBe("optimistic");
  expect(merged[2].local).toBe(true);
});

test("加载旧历史后，缺失摘要的轮次会排在服务端锚点之前", () => {
  const indexed = [
    {
      number: 3,
      message_id: "m-3",
      preview: "第三问",
      created_at: "2026-01-01T00:02:00Z",
    },
  ];
  const local = [
    { messageId: "m-1", preview: "第一问" },
    { messageId: "m-2", preview: "第二问" },
    { messageId: "m-3", preview: "第三问" },
  ];
  const merged = mergeConversationTurns(indexed, local, 3);
  expect(merged.map((turn) => [turn.number, turn.messageId])).toEqual([
    [1, "m-1"],
    [2, "m-2"],
    [3, "m-3"],
  ]);
});

test("分组工具行沿用它所属轮次的编号", () => {
  const messages = [
    message("u-1", "user", "问题", "m-1"),
    message("tool-1", "tool", "步骤", "m-2"),
  ];
  const turns = mergeConversationTurns(
    [],
    localConversationTurns(messages),
    1,
  );
  const byMessage = turnNumbersByMessage(messages, turns);
  expect(
    turnNumberForDisplayMessage(
      {
        ...message("tool-group:tool-1", "tool"),
        messageId: "m-2",
      },
      byMessage,
    ),
  ).toBe(1);
});

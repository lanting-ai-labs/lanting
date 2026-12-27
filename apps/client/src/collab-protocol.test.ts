import { expect, test } from "nsh/test";

import {
  applySplice,
  diffSplice,
  parseCollabMessage,
  presenceLabel,
  rebaseLocalEdit,
  withParticipantCursor,
} from "./collab-protocol";
import type { CollabParticipant } from "./collab-protocol";

test("协作帧解析忽略非法 JSON 与非对象", () => {
  expect(parseCollabMessage("not json")).toBeNull();
  expect(parseCollabMessage("[]")).toBeNull();
  expect(parseCollabMessage('{"type":1}')).toBeNull();
  const message = parseCollabMessage('{"type":"pong"}');
  expect(message?.type).toBe("pong");
});

test("单点 splice 计算与回放", () => {
  expect(diffSplice("hello", "hello")).toBeNull();
  const splice = diffSplice("hello world", "hello brave world");
  expect(splice).toEqual({ start: 6, deleteCount: 0, insert: "brave " });
  expect(applySplice("hello world", splice!)).toBe("hello brave world");

  const replace = diffSplice("abcdef", "abXYef");
  expect(replace).toEqual({ start: 2, deleteCount: 2, insert: "XY" });
  expect(applySplice("abcdef", replace!)).toBe("abXYef");
});

test("已发送编辑后的本地输入会重放到合并结果上", () => {
  expect(rebaseLocalEdit("hello", "hello world", "hello brave")).toBe(
    "hello world brave",
  );
  expect(rebaseLocalEdit("hello", "hello", "hello merged")).toBe("hello merged");
});

test("在线成员列表和光标更新", () => {
  const participants: CollabParticipant[] = [
    {
      client_id: "a",
      user_id: "u1",
      name: "Alice",
      color: "#2563eb",
      can_write: true,
    },
    {
      client_id: "b",
      user_id: "u2",
      name: "Bob",
      color: "#db2777",
      can_write: false,
    },
  ];
  const updated = withParticipantCursor(participants, "b", { line: 2, column: 4 });
  expect(updated[1].cursor).toEqual({ line: 2, column: 4 });
  expect(updated[0].cursor).toBeUndefined();
  expect(presenceLabel(participants)).toContain("在线 2 人");
  expect(presenceLabel([])).toBe("实时协作未连接");
});

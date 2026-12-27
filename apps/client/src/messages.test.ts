import { expect, test } from "nsh/test";

import type { Message } from "./api";
import { storedMessagesToChat } from "./messages";

test("持久化消息按 parts 还原为聊天气泡与工具卡片", () => {
  const messages: Message[] = [
    {
      id: "m1",
      session_id: "s1",
      role: "user",
      parts: [{ type: "text", text: "查一下状态" }],
    },
    {
      id: "m2",
      session_id: "s1",
      role: "assistant",
      parts: [
        { type: "reasoning", text: "先检查" },
        { type: "tool_call", id: "call-1", name: "computer_exec", args: { command: "pwd" } },
        { type: "tool_result", id: "call-1", content: "/workspace", is_error: false },
        { type: "text", text: "当前目录是 /workspace" },
      ],
    },
    {
      id: "m3",
      session_id: "s1",
      role: "system",
      parts: [{ type: "text", text: "hidden" }],
    },
  ];

  const rows = storedMessagesToChat(messages);
  expect(rows.map((row) => row.role)).toEqual(["user", "tool", "tool", "tool", "assistant"]);
  expect(rows[0].text).toBe("查一下状态");
  expect(rows[1].title).toBe("reasoning");
  expect(rows[1].detail).toBe("先检查");
  expect(rows[2].title).toContain("computer_exec");
  expect(rows[3].title).toContain("tool.result");
  expect(rows[3].detail).toBe("/workspace");
  expect(rows[4].text).toBe("当前目录是 /workspace");
});

test("assistant 图片 part 还原为带附件的气泡", () => {
  const rows = storedMessagesToChat([
    {
      id: "m-image",
      session_id: "s1",
      role: "assistant",
      parts: [
        { type: "tool_call", id: "call-image", name: "generate_image", args: { prompt: "fox" } },
        { type: "tool_result", id: "call-image", content: "generated", is_error: false },
        { type: "image", url: "data:image/png;base64,QUJD" },
      ],
    },
  ]);
  const image = rows.find((row) => row.attachments?.length);
  expect(image?.role).toBe("assistant");
  expect(image?.attachments?.[0]).toEqual({
    type: "image",
    name: "Generated image",
    mime: "image/png",
    url: "data:image/png;base64,QUJD",
  });
});

test("assistant 视频 part 解析为可播放的媒体地址", () => {
  const rows = storedMessagesToChat([
    {
      id: "m-video",
      session_id: "s1",
      role: "assistant",
      parts: [
        { type: "tool_call", id: "call-video", name: "generate_video", args: { prompt: "fox" } },
        { type: "tool_result", id: "call-video", content: "generated", is_error: false },
        { type: "video", url: "/media/abc123" },
      ],
    },
  ]);
  const video = rows.find((row) => row.attachments?.length);
  expect(video?.role).toBe("assistant");
  expect(video?.attachments?.[0].type).toBe("video");
  expect(video?.attachments?.[0].mime).toBe("video/mp4");
  expect(video?.attachments?.[0].url).toContain("/media/abc123");
});

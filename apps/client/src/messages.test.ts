import { expect, test } from "nsh/test";

import type { Message } from "./api";
import { extractSources, storedMessagesToChat } from "./messages";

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
  expect(rows[1].collapsed).toBe(true);
  expect(rows[2].title).toContain("computer_exec");
  expect(rows[2].collapsed).toBe(true);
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

test("assistant 文件 part 还原为附件卡片，tool 角色保持折叠行", () => {
  const fileId = "00000000-0000-0000-0000-000000000123";
  const rows = storedMessagesToChat([
    {
      id: "m-file-assistant",
      session_id: "s1",
      role: "assistant",
      parts: [
        {
          type: "file",
          name: "report.pdf",
          mime: "application/pdf",
          url: `/files/${fileId}`,
        },
      ],
    },
    {
      id: "m-file-tool",
      session_id: "s1",
      role: "tool",
      parts: [
        {
          type: "file",
          name: "tool-output.txt",
          mime: "text/plain",
          url: `/files/${fileId}`,
        },
      ],
    },
  ]);

  const card = rows.find((row) => row.id === "m-file-assistant:file:0");
  expect(card?.role).toBe("assistant");
  expect(card?.attachments).toEqual([
    {
      type: "file",
      name: "report.pdf",
      mime: "application/pdf",
      fileId,
    },
  ]);
  expect(card?.title).toBeUndefined();

  const tool = rows.find((row) => row.id === "m-file-tool:file:0");
  expect(tool?.role).toBe("tool");
  expect(tool?.title).toBe("file · tool-output.txt");
  expect(tool?.collapsed).toBe(true);
});

test("web_search 与 deep_research 工具结果提取来源并生成来源行", () => {
  const web = extractSources(
    "web_search",
    JSON.stringify([
      { title: "Rust", url: "https://www.rust-lang.org", snippet: "systems language" },
    ]),
  );
  expect(web[0].title).toBe("Rust");
  expect(web[0].url).toBe("https://www.rust-lang.org");

  const deep = extractSources(
    "deep_research",
    JSON.stringify({
      sources: [
        {
          id: 1,
          title: "Async guide",
          url: "https://example.invalid/async",
          excerpt: "evidence",
          fetched: true,
        },
      ],
    }),
  );
  expect(deep[0].id).toBe(1);
  expect(deep[0].snippet).toBe("evidence");
  expect(deep[0].fetched).toBe(true);
  expect(extractSources("web_search", "not json")).toEqual([]);
  expect(extractSources("other", "[]")).toEqual([]);

  const rows = storedMessagesToChat([
    {
      id: "m-search",
      session_id: "s1",
      role: "assistant",
      parts: [
        {
          type: "tool_call",
          id: "call-search",
          name: "deep_research",
          args: { query: "rust async" },
        },
        {
          type: "tool_result",
          id: "call-search",
          content: JSON.stringify({
            sources: [
              { id: 1, title: "Async guide", url: "https://example.invalid/async" },
            ],
          }),
          is_error: false,
        },
      ],
    },
  ]);
  const sourceRow = rows.find((row) => (row.sources?.length ?? 0) > 0);
  expect(sourceRow?.title).toContain("deep_research");
  expect(sourceRow?.sources?.[0].title).toBe("Async guide");
});

test("MCP 结构化结果解析为工具卡片数据与资源链接", () => {
  const rows = storedMessagesToChat([
    {
      id: "m-app",
      session_id: "s1",
      role: "assistant",
      parts: [
        { type: "tool_call", id: "call-app", name: "mcp:weather:forecast", args: {} },
        {
          type: "tool_result",
          id: "call-app",
          content: JSON.stringify({
            text: "Weather card",
            structuredContent: { temperature: 21, unit: "C" },
            resources: [
              {
                uri: "ui://weather/card",
                name: "Weather card",
                description: "Interactive forecast",
                mimeType: "text/html",
              },
            ],
            ui: {
              resourceUri: "ui://weather/app",
              mimeType: "text/html;profile=mcp-app",
              html: "<html><body>Interactive weather</body></html>",
              approvalPolicy: "ask",
              toolInput: { city: "Shanghai" },
              toolResult: { structuredContent: { temperature: 21 } },
            },
          }),
          is_error: false,
        },
      ],
    },
  ]);
  const result = rows.find((row) => row.title?.includes("tool.result"));
  expect(result?.detail).toBe("Weather card");
  expect(result?.app?.structured).toEqual({ temperature: 21, unit: "C" });
  expect(result?.app?.resources?.[0].uri).toBe("ui://weather/card");
  expect(result?.app?.resources?.[0].name).toBe("Weather card");
  expect(result?.app?.ui?.resourceUri).toBe("ui://weather/app");
  expect(result?.app?.ui?.html).toContain("Interactive weather");
  expect(result?.app?.ui?.approvalPolicy).toBe("ask");
  expect(result?.app?.ui?.toolInput).toEqual({ city: "Shanghai" });
});

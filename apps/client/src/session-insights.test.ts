import { expect, test } from "nsh/test";

import type { ChatMessage } from "./format";
import { changedFilesFromMessages } from "./session-insights";

function tool(overrides: Partial<ChatMessage>): ChatMessage {
  return {
    id: "tool",
    role: "tool",
    text: "",
    streaming: false,
    ...overrides,
  };
}

test("摘要文件列表提取文件写入、Skill 落盘并保留最新状态", () => {
  const messages: ChatMessage[] = [
    tool({
      id: "one",
      toolName: "computer_fs",
      toolInput: '{"action":"write","path":"src/app.ts","content":"a"}',
    }),
    tool({
      id: "two",
      toolName: "computer_fs",
      toolInput: '{"action":"write","path":"src/app.ts","content":"b"}',
      toolError: true,
    }),
    tool({
      id: "three",
      toolName: "skill_load",
      toolOutput: 'materialized=[".lanting/skills/demo/SKILL.md"]',
    }),
  ];
  expect(changedFilesFromMessages(messages)).toEqual([
    {
      path: "src/app.ts",
      action: "write",
      source: "文件工具",
      failed: true,
    },
    {
      path: ".lanting/skills/demo/SKILL.md",
      action: "create",
      source: "Skill",
      failed: false,
    },
  ]);
});

test("工具分组内的文件更改也会进入摘要", () => {
  const messages: ChatMessage[] = [
    tool({
      id: "group",
      toolGroup: [
        tool({
          id: "nested",
          toolName: "github_write",
          toolInput: '{"path":"README.md"}',
        }),
      ],
    }),
  ];
  expect(changedFilesFromMessages(messages)[0]?.path).toBe("README.md");
});


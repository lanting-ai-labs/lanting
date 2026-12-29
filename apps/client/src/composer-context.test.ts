import { expect, test } from "nsh/test";

import {
  dedupeComposerContextIds,
  detectComposerContextMention,
  filterComposerContextOptions,
  groupComposerContextOptions,
  replaceComposerContextMention,
  toggleComposerContextId,
} from "./composer-context";
import type { ComposerContextOption } from "./composer-context";

test("@ 在开头、空白、标点和中文后触发", () => {
  expect(detectComposerContextMention("@")).toEqual({
    start: 0,
    end: 1,
    query: "",
  });
  expect(detectComposerContextMention("请 @文件")).toEqual({
    start: 2,
    end: 5,
    query: "文件",
  });
  expect(detectComposerContextMention("hello,@agent")).toEqual({
    start: 6,
    end: 12,
    query: "agent",
  });
  expect(detectComposerContextMention("你好@知识")).toEqual({
    start: 2,
    end: 5,
    query: "知识",
  });
});

test("邮箱与群聊 @ChatGPT 不会被识别为上下文引用", () => {
  expect(
    detectComposerContextMention("mail user@example.invalid"),
  ).toBeNull();
  expect(
    detectComposerContextMention("user.name@example.invalid"),
  ).toBeNull();
  expect(
    detectComposerContextMention("@ChatGPT", undefined, {
      groupChat: true,
    }),
  ).toBeNull();
  expect(
    detectComposerContextMention("请 @ChatGPT 回答", 10, {
      groupChat: true,
    }),
  ).toBeNull();
  expect(detectComposerContextMention("@ChatGPT")).toEqual({
    start: 0,
    end: 8,
    query: "ChatGPT",
  });
});

test("按光标位置识别当前 token，替换时只移除精确范围", () => {
  const text = "前缀 @notes 后缀";
  const mention = detectComposerContextMention(text, 9);
  expect(mention).toEqual({ start: 3, end: 9, query: "notes" });
  expect(replaceComposerContextMention(text, mention!)).toEqual({
    text: "前缀  后缀",
    cursor: 3,
  });
});

test("按类型别名与名称过滤，并按固定顺序分组", () => {
  const options: ComposerContextOption[] = [
    {
      id: "mcp-1",
      kind: "mcp",
      name: "docs",
      subtitle: "工作账号",
      keywords: ["work"],
    },
    {
      id: "knowledge-1",
      kind: "knowledge",
      name: "Handbook",
      subtitle: "空间知识库",
    },
    {
      id: "file-1",
      kind: "file",
      name: "notes.txt",
      subtitle: "文本",
    },
    {
      id: "agent-1",
      kind: "agent",
      name: "Researcher",
      subtitle: "Research helper",
    },
  ];

  expect(filterComposerContextOptions(options, "知识").map((item) => item.id)).toEqual([
    "knowledge-1",
  ]);
  expect(
    filterComposerContextOptions(options, "文件notes").map((item) => item.id),
  ).toEqual(["file-1"]);
  expect(
    filterComposerContextOptions(options, "research").map((item) => item.id),
  ).toEqual(["agent-1"]);
  expect(filterComposerContextOptions(options, "work").map((item) => item.id)).toEqual([
    "mcp-1",
  ]);
  expect(groupComposerContextOptions(options).map((group) => group.kind)).toEqual([
    "agent",
    "file",
    "knowledge",
    "mcp",
  ]);
});

test("上下文 ID 去重并保持首次出现的顺序", () => {
  expect(
    dedupeComposerContextIds([
      "collection-a",
      " collection-b ",
      "collection-a",
      "",
      "collection-c",
      "collection-b",
    ]),
  ).toEqual(["collection-a", "collection-b", "collection-c"]);
  expect(toggleComposerContextId(["collection-a"], "collection-b")).toEqual([
    "collection-a",
    "collection-b",
  ]);
  expect(
    toggleComposerContextId(["collection-a", "collection-b"], "collection-a"),
  ).toEqual(["collection-b"]);
});

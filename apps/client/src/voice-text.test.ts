import { expect, test } from "nsh/test";

import {
  drainSpeechChunks,
  mergeDictation,
  speakableText,
  voiceErrorMessage,
} from "./voice-text";

test("语音错误码映射为可读提示", () => {
  expect(voiceErrorMessage("not-allowed")).toContain("权限");
  expect(voiceErrorMessage("no-speech")).toContain("没有听到");
  expect(voiceErrorMessage("unavailable")).toContain("不支持");
  expect(voiceErrorMessage("other")).toBe("语音识别失败");
});

test("朗读文本会去掉 Markdown 标记并截断", () => {
  const text = speakableText(
    "# 标题\n\n这是 **重点** 和 `code`。\n\n```rust\nfn main() {}\n```\n\n[链接](https://example.invalid)",
  );
  expect(text).toContain("标题");
  expect(text).toContain("重点");
  expect(text).not.toContain("```");
  expect(text).not.toContain("**");
  expect(text).not.toContain("https://example.invalid");
  expect(speakableText("a".repeat(50), 20).length).toBe(20);
});

test("流式朗读按句切分并保留未完成的尾句", () => {
  const first = drainSpeechChunks("第一句。第二句！还在说");
  expect(first.chunks).toEqual(["第一句。", "第二句！"]);
  expect(first.rest).toBe("还在说");

  const second = drainSpeechChunks(`${first.rest}完了。`);
  expect(second.chunks).toEqual(["还在说完了。"]);
  expect(second.rest).toBe("");
});

test("实时听写会保留已有草稿并按语言选择分隔方式", () => {
  expect(mergeDictation("", "hello")).toBe("hello");
  expect(mergeDictation("Draft:", "hello")).toBe("Draft: hello");
  expect(mergeDictation("你好", "世界")).toBe("你好世界");
  expect(mergeDictation("hello", "，world")).toBe("hello，world");
  expect(mergeDictation("keep  ", "next")).toBe("keep next");
  expect(mergeDictation("keep", "   ")).toBe("keep");
});

test("流式朗读会等待代码块闭合且收尾时清理未闭合代码块", () => {
  const opening = drainSpeechChunks("先看代码：\n```rust\nfn main() {}\n");
  expect(opening.chunks).toEqual(["先看代码："]);
  expect(opening.rest).toContain("```rust");

  const final = drainSpeechChunks(opening.rest, true);
  expect(final.chunks).toEqual(["代码块"]);
  expect(final.rest).toBe("");
});

test("英文句子在句号后切分且超长句会提前切断", () => {
  const english = drainSpeechChunks("Hello world. Next sentence");
  expect(english.chunks).toEqual(["Hello world."]);
  expect(english.rest).toBe("Next sentence");

  const long = drainSpeechChunks(`${"a".repeat(200)}`, false);
  expect(long.chunks.length).toBe(1);
  expect(long.chunks[0].length).toBe(180);
  expect(long.rest.length).toBe(20);
});

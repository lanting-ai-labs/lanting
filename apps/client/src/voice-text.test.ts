import { expect, test } from "nsh/test";

import { speakableText, voiceErrorMessage } from "./voice-text";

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

import { expect, test } from "nsh/test";

import { computerStreamUrl, selectStreamingMode, supportsWebCodecs } from "./streaming";

test("串流能力探测保留 JPEG 回退并生成同源 WebSocket 地址", () => {
  expect(typeof supportsWebCodecs()).toBe("boolean");
  expect(["webcodecs", "jpeg"]).toContain(selectStreamingMode());
  expect(computerStreamUrl("computer-1", "https://api.lanting.example")).toBe(
    "wss://api.lanting.example/computers/computer-1/stream",
  );
});

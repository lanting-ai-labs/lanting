import { expect, test } from "nsh/test";

import { mcpAppDocument } from "./mcp-app";

test("MCP App 文档在沙箱中注入工具输入和结果并转义脚本边界", () => {
  const document = mcpAppDocument({
    resourceUri: "ui://weather/app",
    mimeType: "text/html;profile=mcp-app",
    html: "</script><script>window.parent.postMessage('x','*')</script>",
    toolInput: { city: "Shanghai" },
    toolResult: { structuredContent: { temperature: 21 } },
  });
  expect(document).toContain('sandbox="allow-scripts allow-forms allow-modals"');
  expect(document).toContain("default-src");
  expect(document).toContain("ui/notifications/tool-input");
  expect(document).toContain("mcp-app/response");
  expect(document).toContain("pendingRequests");
  expect(document).toContain("Shanghai");
  expect(document).toContain("\\u003c/script\\u003e");
  expect(document).not.toContain("</script><script>window.parent");
});

import { expect, test } from "nsh/test";

import { workspacePluginCommands } from "./plugins";

test("自定义插件清单只暴露已启用插件的有效命令", () => {
  const commands = workspacePluginCommands([
    {
      id: "p1",
      plugin_id: "team.review",
      name: "代码评审",
      version: "1.0.0",
      description: "",
      enabled: true,
      manifest: {
        commands: [
          {
            name: "review",
            title: "评审当前内容",
            description: "检查风险与遗漏",
            prompt: "请评审以下内容并列出风险",
          },
          { name: "empty" },
        ],
      },
    },
    {
      id: "p2",
      plugin_id: "team.disabled",
      name: "已停用",
      version: "",
      description: "",
      enabled: false,
      manifest: {
        commands: [{ name: "run", prompt: "不应出现" }],
      },
    },
  ]);

  expect(commands).toEqual([
    {
      id: "team.review:review",
      pluginId: "team.review",
      pluginName: "代码评审",
      name: "review",
      title: "评审当前内容",
      description: "检查风险与遗漏",
      prompt: "请评审以下内容并列出风险",
    },
  ]);
});

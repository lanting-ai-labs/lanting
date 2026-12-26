# ADR 0011：MCP 与 Skill 的管理面

## 状态

已采纳并实现（2026-12）。

## 决策

- `mcp_servers`、`skills`、`space_settings` 和 `session_summaries` 都带
  `tenant_id`、`space_id` 和强制 RLS；仓库只通过 `Store::begin_tenant` 访问。
- MCP 支持 `http`（streamable HTTP）与 `stdio`。HTTP bearer token 使用
  `LANTING_MASTER_KEY` 做 ChaCha20-Poly1305 加密，API 只返回 `has_bearer`。
- 每个 MCP server 保存工具白名单与 `auto | ask | deny` 审批策略。worker 按每个
  run 自己的 `(tenant_id, space_id)` 加载已启用注册并做 30 秒工具缓存，
  `mcp:<server>:<tool>` 命名空间和 60 秒清单缓存沿用 `lanting-mcp`；
  `notifications/tools/list_changed` 触发缓存失效。
- Skill 导入支持 Git HTTPS 仓库（浅克隆后解析全部 `SKILL.md`）与单个
  `SKILL.md`。持久化正文、scripts/assets 清单、版本、来源和可选 `ui.nshpkg`。
- NSH 0.10 没有运行期 `Extensions.install()` API。签名扩展包由
  `nsh publish --extension` 生成，由 `checkForExtension` / `downloadExtension`
  下载和校验，launcher 在下次启动加载。客户端用 `Extensions.list/activate`
  管理已安装扩展，不伪造不存在的安装 API。

## 后果

- 管理面写入仅 owner/admin 可做；member/viewer 只能读。
- 注册变更在一个 30 秒缓存周期内生效，不需要重启 worker；不同 space 的工具清单
  不会共享同一个进程级快照。
- stdio MCP 当前由 worker 主机拉起；若需要严格放进云电脑，应由部署层把
  worker 或 MCP adapter 放到对应隔离环境。

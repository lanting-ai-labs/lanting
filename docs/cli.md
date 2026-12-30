# Lanting CLI

`lanting-cli` 是 Lanting 的命令行客户端。它通过同一套网关 REST/SSE API 覆盖桌面端功能，
并复用桌面端的 `client.json` 服务端配置与系统凭据库（Keychain / Credential Manager /
Secret Service）。无法使用系统凭据库时会回退到权限为 `0600` 的
`$LANTING_CONFIG_DIR/cli-token`。

## 安装

发布工作流会为 Linux、macOS 与 Windows 构建独立归档：

- `lanting-<version>-cli-linux-x86_64.tar.gz`
- `lanting-<version>-cli-macos-universal.tar.gz`
- `lanting-<version>-cli-windows-x86_64.zip`

服务端容器镜像同时包含 `/usr/local/bin/lanting-cli`。从源码运行：

```bash
cargo build --release -p lanting-cli
target/release/lanting-cli --help
```

## 配置与登录

```bash
# 查看当前服务端、空间与令牌状态
lanting-cli config show

# 写入与桌面端共享的 client.json
lanting-cli config set-server http://127.0.0.1:8080 --name "Lanting 本地"
lanting-cli config use-space <space-id>

# 平台账号登录，或直接保存令牌
lanting-cli auth login --email admin@example.com --password '***'
lanting-cli auth login --token <access-token>
lanting-cli auth status
lanting-cli auth logout
```

全局参数：

- `--server <URL>`：临时覆盖服务端地址，也读取 `LANTING_SERVER_URL`。
- `--token <TOKEN>`：临时覆盖令牌，也读取 `LANTING_TOKEN`。
- `--space <UUID>`：临时指定空间，也读取 `LANTING_SPACE`。
- `--compact`：输出单行 JSON，便于 `jq` 或脚本消费。

## 对话与运行

`chat` 会创建或复用会话、提交 run、订阅 SSE，并在终端显示折叠式进度提示（思考、工具调用、
子任务与完成状态），助手文本输出到 stdout，进度输出到 stderr：

```bash
lanting-cli chat "总结这个仓库的发布流程"
lanting-cli chat --session <session-id> --model openai:gpt-4o \
  --reasoning high --permission approve_for_me --max-steps 32 \
  --attach ./notes.md --knowledge <collection-id> "基于附件继续分析"
lanting-cli chat --session <session-id> --approve "运行测试并修复失败"
lanting-cli chat --session <session-id> --events "输出原始 run 事件"
```

运行控制：

```bash
lanting-cli runs events <run-id> --verbose
lanting-cli runs cancel <run-id>
lanting-cli runs approvals <run-id>
lanting-cli runs approve <approval-id>
lanting-cli runs deny <approval-id>
lanting-cli runs tree <run-id>
```

## 功能命令

每个命令都支持 `--help`。主要分组：

| 分组 | 示例 |
| --- | --- |
| 会话 | `sessions list/create/messages/rename/pin/archive/delete/bulk/export/share/draft-get/draft-set/lock/unlock/feedback` |
| 空间与团队 | `spaces`、`workspace config/members/invitations/domains/audit-webhook/policy-get/policy-update/audit/audit-export/compliance-export` |
| 模型 | `models list/providers`、`models configs/config-create/config-update/config-delete/fetch` |
| 项目与 Agent | `projects`、`agents list/create/update/delete/draft/versions/restore/store-*/share/import-share/templates/actions-import` |
| 知识与文件 | `knowledge collections/documents/document-add/search/chunk`、`files list/upload/download/export/delete`、`media list` |
| 记忆、任务与连接器 | `memories`、`tasks list/create/update/delete/run-now/webhook-*/share/import`、`connectors list/create/update/delete/rotate-token/trigger` |
| 画布与站点 | `artifacts list/create/get/update/delete/versions/restore/export/share/comments/site-*`、`sites list/remix` |
| 扩展 | `mcp`、`skills`、`plugins`、`hooks`、`integrations github/gitlab` |
| 凭据与治理 | `credentials`、`api-keys`、`service-accounts`、`me`、`usage`、`notifications`、`activity`、`pulse`、`search`、`prompts`、`imports` |
| 云电脑 | `computers list/create/exec/fs-list/fs-read/fs-write/browser/delete`、`environments`、`secrets` |

复杂字段使用 `--data '<JSON>'` 或 `--data @file.json` 传入，CLI 会与常用参数合并：

```bash
lanting-cli agents create --name reviewer --model openai:gpt-4o \
  --data '{"tools":["computer_exec"],"budget":{"max_steps":32}}'
lanting-cli tasks create --name daily --prompt "整理昨日变更" \
  --schedule-kind daily --run-time 09:00 --timezone Asia/Shanghai
lanting-cli connectors create --name "GitHub issue" \
  --agent-id <agent-id> --prompt "分诊 {{payload}}"
lanting-cli computers browser <computer-id> --action open \
  --url https://example.com
```

## 通用 API 通道

`api` 子命令可调用任意网关路由，适合新接口或自动化脚本：

```bash
lanting-cli api GET /me
lanting-cli api GET /sessions --query limit=20
lanting-cli api POST /sessions --data '{"title":"脚本创建"}'
lanting-cli api PATCH /space/settings --data '{"retention_days":90}'
lanting-cli api GET /sessions/<id>/export --query format=markdown --text --output chat.md
```

## 自动构建与发布

- `.github/workflows/ci.yml` 会运行 `cargo test --workspace`、Clippy，并在服务端冒烟测试中
  构建并调用 `lanting-cli`。
- `.github/workflows/container.yml` 会构建包含 `lanting-cli` 的镜像并验证可执行。
- `.github/workflows/release.yml` 在 `vMAJOR.MINOR.PATCH[-prerelease]` tag 或手动指定
  已有 tag 时，构建 Linux/macOS/Windows CLI 归档、服务端包与 GHCR 镜像，生成
  `SHA256SUMS` 后创建或更新 GitHub Release。修复后可直接重跑同一 tag 的发布流程。

# ChatGPT 功能对比与补齐状态

本文按 ChatGPT 的核心产品面逐项对照 Lanting。状态以当前仓库代码为准，
“本轮补齐”表示已有数据库迁移、Rust 网关/Agent 支持和 NSH 三端 UI。

| 能力 | ChatGPT | Lanting | 状态 |
|---|---|---|---|
| 流式对话、停止生成、多模型选择 | 支持 | SSE 断线续传、停止 run、多 provider 与模型能力矩阵 | 已有 |
| 会话历史、自动标题、置顶、归档、项目、分页 | 支持 | 新会话首轮由模型调用 `set_chat_title` 生成简洁主题标题，未调用时自动截取规范化用户输入兜底；已有标题永不覆盖，run 完成后侧栏自动刷新；`sessions` 全量字段、项目、归档箱、游标分页；侧栏会话行可将已有会话移入项目或移出到“无项目”，批量模式支持多选移动，单会话与批量操作都会同步迁移隐藏分支家族 | 本轮补齐 |
| 长会话消息分页 | 向上加载更早消息 | `GET /sessions/{id}/messages?limit=&before=<message_id>` 使用 `(created_at, id)` 稳定排序只返回锚点之前的消息页，越权、跨会话或不存在锚点返回 404；客户端首次加载最近 200 条，列表满页时显示“加载更早消息”，按最旧已加载消息 id 继续向前翻页并保留群聊轮询/run 完成刷新前的历史页，滚动位置由列表维持 | 本轮补齐 |
| 模型感知的上下文压缩 | 长对话自动压缩并保留关键上下文 | `session_summaries.covered_messages` 记录已摘要消息数，执行器只加载该计数之后的消息，避免摘要与旧历史重复送入模型；worker 每次只摘要下一批最多 24 条消息并按实际摘要数量推进覆盖游标。每次 provider 调用前按模型 `max_context_tokens`、预留 `max_output_tokens`、system、tools 与消息内容做保守估算，从最新消息向前保留可容纳的完整后缀，工具调用与连续工具结果不可拆分；发生省略时写入 `context.compacted` 运行事件并显示省略数与估算 token，客户端展示压缩提示。最新消息组本身超过窗口时以 `context_length_exceeded` 明确失败，不发起无效上游请求 | 本轮补齐 |
| 批量会话管理 | Archive all chats / delete all chats / Move chats | `POST /sessions/bulk` 支持 `archive` / `unarchive` / `pin` / `unpin` / `delete` / `move`；显式 `session_ids` 最多 200 个并去重，必须全部可见且可写，否则整笔事务回滚。`move` 必须提供 `target_project_id`（UUID 移入项目，`null` 移出项目），目标项目须在当前空间且对调用者可写，根会话移动会原子同步全部分支。`all=true` 只作用于当前空间内调用者创建的普通根会话，排除临时会话、群聊、分支与锁定会话，可附 `project_id` 过滤来源；全量删除必须提交 `confirm:"DELETE_ALL"` 并继续受 Legal Hold 与项目 ACL 约束。设置 → 个人的数据控制提供归档全部、取消归档全部和二次确认永久删除全部；侧栏提供单会话与多选批量移动，并刷新会话列表与当前会话 | 本轮补齐 |
| 草稿持久化与生成中队列 | 输入草稿自动保存；生成中可继续排队消息 | `session_drafts` 按会话与用户隔离并受项目 ACL 约束，输入后 650ms 防抖保存、切换会话立即落盘，重新打开自动恢复；生成中可按普通、搜索、学习、代码、购物、生图、改图或视频模式排队最多 20 条消息，队列可逐条移除，当前回复自然完成后自动发送下一条，手动停止后保留队列并可“继续发送”；草稿不包含附件二进制，会随个人数据导出和会话/账号删除清理 | 本轮补齐 |
| 群聊 / 共享会话 | Group chats | `sessions.group_chat` 标记群聊；`session_participants` 保存空间成员参与者与 owner/member 角色；`messages.created_by_user_id` 记录用户消息作者；`POST /sessions/{id}/messages` 只持久化普通人类讨论，仅正文显式包含 `@ChatGPT`（大小写不敏感且按词边界匹配）时才创建 run；`session_read_cursors` 与 `GET/POST /sessions/{id}/reads` 保存单调已读游标。侧栏“群聊”对话框选择成员创建，会话头部显示人数与最近消息已读人数，用户消息显示作者名，普通消息不进入运行态，群聊每 4 秒刷新消息、作者与已读状态；支持参与者查询、添加与移除 | 本轮补齐 |
| 会话搜索 | 搜索标题与消息内容 | 标题 + `messages.parts` 全文 `ILIKE` 搜索，排除临时会话 | 本轮补齐 |
| 全局搜索 | Search across chats, projects, and files | `GET /search?q=&limit=` 聚合当前空间可见的非临时会话（含归档，匹配标题与消息）、项目（名称/指令）、Canvas 页面（标题/正文/语言）、个人文件库、知识库文件与知识库片段；查询限制 200 字符，每区最多 20 条；侧栏“全局”入口打开搜索面板，按分组展示并可跳转到会话、项目、Canvas、文件库或知识库 | 本轮补齐 |
| 编辑用户消息、重新生成 | 在原会话中切换分支 | 分支会话以 `parent_session_id` 挂在根会话下且不出现在侧栏/搜索中；客户端在同一会话内通过 `‹ 分支 1/N ›` 切换器切换根与各分支，编辑/重新生成后自动进入新分支并立即启动 run；`GET /sessions/{id}/family` 返回根与全部隐藏分支 | 本轮补齐 |
| 复制消息 | 支持 | 每条用户/助手消息可复制到系统剪贴板 | 本轮补齐 |
| 回答反馈 | 赞/踩与原因 | `message_feedback` 按用户持久化，支持赞、踩、取消 | 本轮补齐 |
| Composer 预测 | 回复后预测下一条消息，Tab/点击填入 | `POST /sessions/{id}/prediction` 只从最近 12 条可见消息生成一条自然的下一条用户消息，过滤推理与工具内容并限制输入/输出长度；优先使用当前选择模型，遵守空间模型白名单与 BYOK/部署凭据，`mock-model` 提供离线确定性建议；客户端在助手回复完成后异步加载建议，输入框为空时显示预测条，桌面/Web 按 `Tab` 或点击、手机按空格或点击即可填入并继续编辑，发送、切换会话或已有输入时自动隐藏 | 本轮补齐 |
| Composer `@` 上下文选择器 | Chat composer `@` mentions for tools, files, projects | 输入框按光标识别 `@query`，支持 Agent / 文件库文件 / 知识库集合 / MCP 账号四类上下文，排除邮箱与群聊 `@ChatGPT`；菜单支持过滤、分组、键盘上下/Enter/Tab/Escape、加载/空结果/错误和窄屏换行。选择后移除精确 token 并显示可移除芯片；Agent 单选并复用全局选择，文件只发送 `file_id` 且受 8 附件上限，知识集合多选并随 run/branch/群聊 `@ChatGPT` 发送 `knowledge_collection_ids`，MCP 每 Server 单选并复用 `mcp_accounts`。生成中队列会快照 Agent/MCP/知识选择；服务端按空间、项目 RLS 与 Agent 绑定集合校验知识范围，worker 的 `search_knowledge` 仅检索本次有效集合 | 本轮补齐 |
| 临时会话 | 不进历史、不用长期记忆 | `sessions.temporary`，隐藏于列表/搜索，跳过记忆与摘要，24 小时后清理 | 本轮补齐 |
| 锁定会话 | Locked chats / PIN | 用户先在设置 → 个人配置 4 位 PIN（Argon2id 哈希，连续 5 次失败后锁定 5 分钟）；会话列表“锁定”可隐藏本人创建的普通会话及其分支，普通历史、置顶、归档、会话/全局搜索、项目分享和 Space 内容中心始终排除锁定项；`POST /me/locked-chat/unlock` 验证 PIN 后签发 15 分钟随机令牌，客户端仅在内存保存并通过 `X-Lanting-Locked-Chat` 发送；PostgreSQL 限制性 RLS 将令牌有效性传播到会话、消息、运行、事件、用量、画布、评论、草稿与运行中读写，未知 session id 也返回 404；锁定动作撤销会话/画布公开分享与下载票据、清理媒体库令牌和关联通知；`GET /sessions/locked` 列出锁定会话，`POST /sessions/{id}/unlock` 解除锁定；关闭 PIN 会在验证当前 PIN 后解锁全部本人会话 | 本轮补齐 |
| 分享会话 | 只读公开链接、可撤销、继续对话 | 256-bit 随机 token，仅存 SHA-256；公开 HTML/JSON 排除推理、工具与账号信息；登录用户可粘贴链接或 token 导入当前空间，只复制公开可见的用户/助手文本并生成可继续发送消息的新会话；撤销后公开访问与导入均立即失效 | 本轮补齐 |
| 文本/代码附件 | 支持 | NSH 系统文件选择器，最多 8 个、单文件 256 KB；文本作为 `Part::Attachment` 注入模型上下文 | 本轮补齐 |
| 图片输入 | 支持视觉模型 | 图片选择器压缩到 2048px，支持 data URL 与视觉模型 `Part::Image` | 本轮补齐 |
| PDF/Office 附件 | 原生解析 | 输入框直接选择 PDF/DOCX/PPTX/XLSX（≤8 MB），服务端用 `lanting-knowledge::extract_text` 同步提取并作为附件上下文；知识库仍提供持久化索引与引用 | 本轮补齐 |
| 视频理解 | 分析上传视频的画面与声音 | 输入框“视频文件”选择 mp4/mov/m4v/webm/mkv/avi/mpeg/ogv（单个 ≤25 MB、≤10 分钟）→ base64 → 网关用 `ffprobe` 读取时长/分辨率并用 `ffmpeg` 均匀抽取最多 4 帧 JPEG 与单声道 MP3 音轨；帧作为 `Part::Image` 进入视觉上下文，音轨复用现有转写链路生成 `Part::Attachment`，无转写密钥时仍保留帧与元数据；个人文件库支持 `kind=video` 跨会话复用；Docker 运行镜像内置 ffmpeg，`LANTING_FFMPEG_BIN`/`LANTING_FFPROBE_BIN` 可覆盖路径 | 本轮补齐 |
| Web 搜索与网页阅读 | 内置联网搜索 | `web_search` 接 SearXNG JSON；`web_fetch` 仅访问 `LANTING_WEB_FETCH_HOSTS` 白名单，限制 512 KB/20k 字符；`web_search`/`deep_research` 工具结果解析为可点击来源卡片（标题 + 摘要，点击用系统浏览器打开） | 本轮补齐 |
| 搜索模式 | ChatGPT Search | 输入框“搜索”按钮以 `mode: "search"` 创建 run；网关写入 `runs.budget.mode`，Agent 注入搜索模式系统提示，要求先调用 `web_search`、必要时用 `web_fetch` 深读、综合多来源并以 `[n]` 引用结果顺序；工具结果在消息中渲染为可点击来源卡片 | 本轮补齐 |
| 学习模式 | Study mode | 输入框“学习”按钮以 `mode: "study"` 创建 run；Agent 注入苏格拉底式辅导提示，先诊断理解、分步讲解、一次只问一个聚焦问题、使用主动回忆与间隔练习，不提前给出最终答案，并可生成小测验/闪卡与保存学习计划画布；内置 Study Coach 模板 | 本轮补齐 |
| 编码 Agent | Codex / Coding agent | 输入框“代码”按钮以 `mode: "code"` 创建 run；Agent 注入编码模式提示，要求先检查工作区、GitHub 仓库与既有约定、做最小完整修改、运行聚焦测试并禁止编造命令输出，最后汇总变更文件、分支/PR 与验证结果；内置 Coding Agent 模板，配备云电脑、浏览器、GitHub 读写、画布、知识库与子 Agent 工具 | 本轮补齐 |
| 仓库指令 / AGENTS.md | Project guidance | 每次 run 启动前，worker 从已连接云电脑工作区根目录依次检查 `AGENTS.override.md`、`AGENTS.md` 与 `LANTING_PROJECT_DOC_FALLBACK_FILENAMES` 配置的备用文件名；读取首个非空文件，并把来源路径和内容注入 system prompt。内容按 UTF-8 边界安全截断到 `LANTING_PROJECT_DOC_MAX_BYTES`（默认 32 KiB、最大 256 KiB）；没有云电脑、文件不存在或读取失败时跳过，不影响 run，用户 custom instructions 与项目 instructions 继续独立生效 | 本轮补齐 |
| 命令规则 / Rules | Local command execution policy | 云电脑工作区 `.codex/rules/*.rules` 支持 `prefix_rule(pattern, decision?, justification?, match?, not_match?)` 的 Starlark 安全子集；pattern 元素可为字符串或候选列表，decision 支持 `allow` / `prompt` / `forbidden`，加载时执行 `match` / `not_match` 自检。worker 在 `computer_exec` 调用前读取并缓存规则（最多 64 个文件，单文件 128 KiB、总计 512 KiB），多个匹配取最严格结果；安全线性的 `&&` / `||` / `;` / `|` 命令链逐段匹配，含变量展开、重定向、通配符、子 shell、控制流或环境赋值的脚本按 `bash -lc <script>` 整体保守匹配。`forbidden` 的 justification 作为工具拒绝原因返回；无规则时保持原有审批策略 | 本轮补齐 |
| GitHub 仓库与 PR 工作流 | Codex cloud tasks / GitHub integration | 设置 → 工具可连接 GitHub Personal Access Token；网关通过 `GET /user` 验证账号，使用主密钥加密后按 tenant/space/user 存入 `github_connections` 并强制 RLS，API 只返回登录名、显示名、头像与时间，不返回令牌；worker 仅按 run 发起者解密连接并注册 `github_read` / `github_write`。`github_read` 可搜索/分页列出仓库、分支、Issue、PR，读取 Issue/PR 详情、评论、变更文件与仓库文件；`github_write` 经人工审批后创建分支、通过 Git Data API 原子提交最多 50 个文件、创建或更新单文件（自动解析已有 SHA）、非强制更新分支、创建 PR、评论 Issue/PR。`LANTING_GITHUB_API_URL` 可切换 GitHub Enterprise 或测试端点 | 本轮补齐 |
| Managed Hooks | Hooks / lifecycle extensibility | 设置 → 工具的 Agent Hooks 由 owner/admin 管理并视为受信任策略；`agent_hooks` 支持 `SessionStart`、`UserPromptSubmit`、`PreToolUse`、`PostToolUse`、`Stop` 事件、正则 matcher、`mcp_tool` / `command` handler、1–600 秒超时和启停。MCP handler 配置 server/tool 与 JSON 参数模板（支持 `${field.nested}` 保留 JSON 类型）；Command handler 在已连接云电脑中通过 `computerd /exec` 执行，stdin 接收事件 JSON，exit `0` 解析 stdout JSON 或按事件规则处理纯文本，exit `2` 用 stderr 阻断，其他退出码记录失败但不阻断。worker 按事件并发执行匹配 Hook；`PreToolUse` 支持拒绝、`updatedInput` 改写和附加模型上下文，`PostToolUse` 可替换工具结果，`Stop` 的 block 会触发一次继续执行；CRUD 写入审计 | 本轮补齐 |
| 购物研究 | Shopping research | 输入框“购物”按钮以 `mode: "shopping"` 创建 run；Agent 注入购物研究提示，要求先明确需求/预算/地区，使用 `web_search`、`web_fetch` 与浏览器比较价格、规格、运费、退货与卖家可信度，标注币种/抓取时间与不确定价格，引用来源，未经确认不得下单或填写支付信息；内置 Shopping Researcher 模板 | 本轮补齐 |
| 音频附件转写 | 语音笔记 / 音频文件 | 输入框“音频”按钮（≤25 MB，mp3/wav/m4a/ogg/webm/flac/aac）→ base64 → 网关调用 OpenAI `/audio/transcriptions`（默认 `gpt-4o-mini-transcribe`，BYOK/部署密钥）→ 转写文本作为 `Part::Attachment` 注入上下文 | 本轮补齐 |
| 文件库 / Library | 跨会话复用上传文件 | 个人文件库按 tenant/space/user 隔离并强制 RLS，支持文本、图片、PDF/Office、音频和视频；文件经网关上传到 S3，列表/详情只返回元数据，内容通过鉴权网关代理读取；会话附件可发送 `{type:"file", file_id}`，服务端按类型提取文本、转写音频、抽帧理解视频或转成图片输入；设置 → 文件库与输入框“文件库”支持上传、查看、复用和删除 | 本轮补齐 |
| 助手文件产物 | 生成 CSV / 表格 / 文档 / 图片并可下载复用 | 云电脑工具 `publish_file` 通过 `computerd /fs/read-bytes` 无损读取工作区文件并发布到当前用户个人文件库，支持 CSV/TSV/JSON/MD/TXT、XLSX/PPTX/DOCX/PDF/ZIP 与 PNG/JPEG/WebP/GIF；按 text 2 MiB、image/document 8 MiB 限制并校验文件名、MIME 与类型。对象写入 S3 后在同一租户事务登记 `user_files`，失败时清理对象；助手消息持久化 `Part::File`，客户端渲染为可下载文件卡片。`POST /files/{id}/exports` 仅文件所有者可签发 30–600 秒短期令牌，数据库只存 SHA-256；`GET /file-exports/{token}` 无 Authorization 头下载并强制 `Content-Disposition: attachment`、`Cache-Control: private, no-store`，删除文件会级联撤销全部票据；生成文件可在后续 run 中按 `file_id` 重新引用，ZIP 以文件引用形式传递 | 本轮补齐 |
| 知识库与引用 | 文件搜索/项目文件 | S3 上传、PDF/Office/HTML 解析、HNSW + 全文 RRF、引用回链 | 已有 |
| 项目文件 / 项目知识库 | Projects files | `collections.project_id` 绑定项目；`GET /collections?project_id=`、`POST /collections {project_id}`、`GET /documents?project_id=`、`GET /knowledge/search?project_id=`；`search_knowledge` 工具在项目会话中自动限定项目文件（传空字符串可搜全空间）；设置 → 知识库可按项目过滤并创建项目集合，对话页知识库检索随当前项目过滤；删除项目会清理其文件 | 本轮补齐 |
| 项目模板分享 | Projects sharing / templates | 项目可生成带可选过期时间的可撤销公开链接；公开 HTML/JSON 仅展示项目名称、指令、默认模型、非临时根会话标题与项目文件名，不包含消息正文、文件内容、成员或账号信息；登录用户可在侧栏“导入”粘贴 `/project-shares/` 链接，将项目指令与默认模型复制到当前空间，重名自动追加序号；撤销后公开访问与导入立即失效 | 本轮补齐 |
| 私有项目与协作者 | Projects collaboration | 项目支持 `space` / `private` 可见范围；私有项目仅创建者、空间管理员和显式协作者可见，协作者可设为 `editor` 或 `viewer`。PostgreSQL 限制性 RLS 把项目权限传播到会话、消息、运行、事件、用量、项目集合/文档/分块、项目记忆、画布和定时任务，viewer 不能写入或创建分享链接；设置项目时可添加、改权、移除协作者，创建者可管理可见范围 | 本轮补齐 |
| 长期记忆 | 自动记忆、来源追溯、可见管理与引用开关 | 用户/空间/项目记忆、pgvector 召回、增删改置顶；`save_memory` 工具让模型在用户透露稳定偏好或可复用事实时主动保存，显式“记住”请求作为兜底；自动记忆记录 `source_session_id` / `source_message_id`，来源删除后自动清空链接，设置 → 记忆可一键打开来源会话；用户级记忆仅本人可列出、召回、修改和导出，空间/项目记忆按空间共享；`save_memories` 控制自动保存，`reference_saved_memories` 控制召回，`reference_chat_history` 控制跨会话历史引用 | 本轮补齐 |
| 数据控制 | Settings → Data controls | `GET /me/export` 导出账号资料、成员关系、当前空间非临时会话与消息、私有草稿、记忆、提示词、用户定时任务、画布、Pulse、通知、文件库元数据及 GitHub 登录名/显示名/连接时间，不包含凭据、PAT、GitHub Token、MCP 密钥、OAuth 令牌或文件二进制；`DELETE /me` 删除账号并级联个人数据，若用户是任一空间唯一 owner 则返回冲突要求先转移所有权；设置 → 个人支持导出预览、复制与二次确认删除账号 | 本轮补齐 |
| Import from another agent | Claude Code / Claude Cowork / Cursor setup import | 设置 → 导入支持 `claude-code` / `claude-cowork` / `cursor` / `lanting` / `generic` 的标准化 JSON bundle；`POST /imports/preview` 返回 counts、冲突、警告与 `needs_setup`，`POST /imports` 原子导入 custom instructions、项目、最多 50 个会话/5000 条消息、用户记忆、提示词/slash commands、Skills、无密钥 MCP、Hooks 与 Agents/subagents。已有同名项目/会话/记忆/提示词/Skill/MCP/Hook/Agent 不覆盖并计入 skipped；member 及以上可导入个人与项目内容，Skills/MCP/Hooks 仅 owner/admin 可写；MCP bundle 拒绝 bearer/token/header 等未知密钥字段，连接导入后提示单独授权；所有导入写入 `workspace.import` 审计 | 本轮补齐 |
| 数据保留策略 | Workspace retention | `space_settings.retention_days` 按空间配置非临时会话保留天数（1–3650，留空永久保留）；`PATCH /space/settings` 设置/清空，worker 定期删除超过保留期的会话；设置 → 策略页可编辑并校验 |
| 用量分析 | Workspace analytics | `GET /usage/breakdown?from=&to=` 在现有 `usage_records` 上按 provider/model、UTC 日期与会话创建者聚合 token 与 run 数，同时返回总量；设置 → 用量支持近 7/30 天切换、刷新与模型/成员/日期明细 | 本轮补齐 |
| 空间运行配额 | Workspace usage controls | `space_settings.run_quota_per_day` 支持 1–1,000,000 的每日 run 上限或 `null` 继承部署默认；网关在创建 run 前返回 `429 quota_exceeded`，worker 在原子领取队列时使用同一空间配额，策略页可设置/清空 | 本轮补齐 |
| 成员运行配额 | Member usage controls | `space_settings.member_run_quota_per_day` 支持 1–1,000,000 的成员每日 run 上限或 `null` 不限制；网关在创建 run 前返回 `429 member_quota_exceeded`，worker 原子领取 SQL 跳过配额耗尽的成员并继续处理其他成员的 queued run；策略页可单独设置、修改和清空 | 本轮补齐 |
| 审计日志与导出 | Compliance audit log | `audit_events` 记录管理操作；`GET /audit-events` 返回最近事件；`GET /audit-events/export?format=json\|csv&from=&to=&action=&limit=` 支持时间/动作过滤并导出 JSON 或 CSV（正确转义 metadata），设置 → 审计可切换格式、按 action 过滤并导出复制 | 本轮补齐 |
| 审计日志实时外送 | Audit log streaming / SIEM webhook | owner/admin 可配置 `audit_webhooks` 目标 URL 与启用状态，创建或轮换时一次性返回 `lanting_whsec_...` 签名密钥，数据库仅保存 `LANTING_MASTER_KEY` AEAD 密文。每个审计事件在同一事务内写入 `audit_webhook_deliveries` outbox；worker 独立循环领取，向目标 POST `audit.event` JSON，并携带 `X-Lanting-Delivery`、时间戳和 `X-Lanting-Signature: sha256=<HMAC(timestamp.body)>`。失败按 5 秒起指数退避、最多 8 次，成功后重置连续失败计数，终态与历史投递 30 天后清理；非回环地址必须使用 HTTPS 且不跟随重定向。设置 → 策略支持配置、一次性密钥复制、轮换与发送测试事件，所有配置变更写入审计 | 本轮补齐 |
| 项目与全局指令 | Projects / Custom Instructions | 项目 `instructions` 与用户 `preferences.custom_instructions` 均按轮注入 system prompt | 本轮补齐 |
| 工作区默认模型与统一指令 | Workspace defaults and instructions | `space_settings.default_model` 与 `workspace_instructions` 支持管理员设置空间默认模型和最多 8,000 字符的统一指令。普通 run 与分支按“单次请求 > Agent > 项目 > 工作区 > 部署默认”解析；定时任务当前无 Agent 字段，按“任务覆盖 > 绑定会话/任务项目 > 工作区 > 部署默认”解析，且绑定已有会话时优先继承该会话所属项目。工作区指令按轮注入 system prompt。默认模型必须存在于模型目录且位于空间白名单内，白名单与默认值在同一事务写入，不能留下失效默认值；`PATCH /space/settings` 可设置或清空，变更写入 `space.defaults.update` 审计。客户端只展示工作区回退值，不会把它当作显式请求模型覆盖 Agent/项目，策略页可编辑 | 本轮补齐 |
| 个人资料、回复风格与朗读声音 | Personalization | 用户偏好支持 `nickname`（希望如何称呼）、`occupation`、`about_user` 与 `custom_instructions`，按长度校验后注入 system prompt；未设置昵称时回退账号显示名称；`response_style` 支持默认/友好/直接/高效/犀利；`tts_voice` 支持 11 种 OpenAI 声音，同时作用于流式连续对话和逐条消息朗读；`speech_language` 支持跟随系统或 12 种 BCP 47 听写语言；设置 → 个人可持久化编辑 | 本轮补齐 |
| 多账号切换 | Account switching | 客户端 vault 保存多个账号的元数据与独立访问/刷新令牌（桌面端仍使用系统 Keychain 分账号保存）；TopBar 账号选择器与设置 → 团队账号列表可在已保存账号间切换，切换后自动刷新工作区数据并恢复该账号的空间选择；登出仅移除当前账号并保留其他账号；OIDC 刷新后同步对应账号令牌 | 本轮补齐 |
| GPTs / Agents | 自定义 Agent | 对话顶部可直接选择自定义 Agent（`agent_id`）作为当前助手；Agent Builder 支持输入自然语言用途，调用所选模型生成名称、描述、系统提示与最多 6 条开场白草稿并回填表单继续编辑，`mock-model` 提供离线确定性草稿；支持专属知识集合、工具/Skill/模型/预算配置；开场白显示在空会话中并可一键发送；`agent_versions` 保存每次不可变修订并支持恢复旧版本；绑定知识集合的 Agent 运行时只检索这些集合，显式请求未绑定集合会被拒绝；可生成带可选过期时间的只读分享链接，公开资料隐藏系统提示和知识集合，登录用户可一键安装为当前空间副本；内置 Deep Research、Writing Editor、Data Analyst、Research team 等模板 | 本轮补齐 |
| GPT Store / Agent Store | GPT Store 发现、收藏与创建者分析 | Agent 可发布到跨空间目录并随时下架，支持 9 个分类、最多 8 个标签、名称/描述/作者/标签搜索、热门/最新排序和详情；安装按当前空间幂等，自动处理重名、剥离 Action 密钥与 OAuth 连接并忽略源知识集合；公开表只保存元数据，完整 Agent 在源租户 RLS 内读取；记录安装量与已安装副本运行量，并按 UTC 日累计 7–90 天创建者趋势；用户可收藏/取消收藏并只看收藏目录；创建者可维护公开名称、网站与 DNS TXT 验证域名，Store 列表显示已验证发布者；每个上架 Agent 拥有免登录 HTML/JSON 公开页、SEO/Open Graph 元数据和客户端复制/打开入口；Agents 页支持发布管理、分析面板、目录搜索筛选、收藏与安装 | 本轮补齐 |
| Agent Store 管理策略 | Workspace GPT Store controls | `space_settings.agent_store_browsing_enabled` 与 `agent_store_publishing_enabled` 默认开启，owner/admin 可在策略页独立关闭。关闭浏览后，成员的目录查询、详情、安装与收藏接口返回 `403 agent_store_disabled`，客户端隐藏商店区域但保留已安装 Agent 的使用；关闭发布后，发布/更新接口返回 `403 agent_store_publishing_disabled`，并自动下架当前空间全部公开列表、清除源 Agent 的目录关联。管理视图、分析数据与主动下架仍可用，公开匿名页面不被工作区内部策略影响；策略变更写入 `agent_store.policy.update` 审计 | 本轮补齐 |
| GPT Actions | Custom GPT Actions / OpenAPI | Agent Builder 可粘贴 OpenAPI 3 JSON 或 YAML 并覆盖 Base URL，展开 `components.parameters` / `requestBodies` / `schemas` 等本地 `$ref`，解析最多 20 个 operation 为 `action:<operationId>` 工具；支持 path/query/header 参数、JSON request body、Bearer、Header/Query API Key 与 OAuth 2.1（PKCE S256、Default/Basic token exchange）；静态密钥与 OAuth client secret 加密存储，access/refresh token 按用户隔离并自动刷新，API 只暴露 `has_*secret` 与 `oauth_connected`；GET/HEAD 自动执行，写操作走审批；Actions 随不可变版本保存/恢复，分享安装时剥离密钥 | 本轮补齐 |
| Deep Research | 多轮规划搜索并输出带引用报告 | `deep_research` 工具按 `depth` 扇出 1/2/4 个 SearXNG 查询、按 URL 去重、并发抓取白名单页面并截取证据摘要；Deep Research 助手模板默认 24 步/40 次工具调用预算，系统提示要求以 `[id]` 引用来源 | 本轮补齐 |
| 推理强度控制 | low / medium / high 等思考档位 | `POST /sessions/{id}/runs` 与 `/branches` 接受 `reasoning_effort`（`minimal`/`low`/`medium`/`high`），写入 `runs.budget`；OpenAI 发送 `reasoning_effort`，Anthropic 启用 extended thinking 预算，Gemini 设置 `thinkingConfig`；客户端按模型 `capabilities.reasoning` 显示推理选择器并持久化 | 本轮补齐 |
| 模型目录 | GPT-5 系列 / o 系列 / Claude / Gemini | 目录新增 `gpt-5`、`gpt-5-mini`、`gpt-5.1`、`o3-pro`，能力矩阵自动识别为 reasoning/vision/tools | 本轮补齐 |
| MCP / 工具 / 技能 | Connectors / Apps / Skills | space 级 MCP（HTTP/stdio）、工具白名单与审批策略、内置工具、SKILL.md 渐进披露、签名扩展包；MCP OAuth 2.1 自动发现、动态客户端注册、PKCE S256，access/refresh token 按用户加密隔离并绑定 run 发起者，到期前自动刷新；同一用户可为同一 Server 连接多个命名账号、设置默认账号并单独断开，每次 run/branch 可通过 `mcp_accounts` 选择账号；对话页“连接器”面板可切换本次会话选择，worker 按 run 隔离工具缓存并加载对应令牌 | 本轮补齐 |
| Plugins / Skills 可视化编辑 | 直接编辑插件/技能 | `PATCH /skills/{id}` 支持更新 Skill 名称、描述、版本、指令正文与启用状态，校验名称 1–120、描述 2,000、版本 100、正文 100,000 字符并拒绝重名冲突；设置 → 工具页提供可视化编辑器，无需重新导入 SKILL.md 即可修改并停用 Skill，同时保留导入、删除与 `skill_load` 渐进披露 | 本轮补齐 |
| MCP Resources / Prompts | Connector resources / prompt templates | MCP 客户端在工具之外自动发现 `resources/list`、`resources/templates/list` 与 `prompts/list`，支持游标分页、`resources/read` 与 `prompts/get`；通过 `mcp:<server>:resources` 和 `mcp:<server>:prompts` 暴露给 Agent，支持 allowlist/审批策略；不支持可选能力或返回 `-32601` 的服务器仍可正常使用工具，三类 `list_changed` 通知分别失效对应缓存 | 本轮补齐 |
| MCP Apps / 结构化工具结果 | Apps SDK widgets / structured output | MCP 工具结果解析 `structuredContent`、`resource_link`、`resource` 与 `image` 内容块；工具 `_meta.ui.resourceUri` 指向的 `text/html;profile=mcp-app` 资源会在执行后读取并连同工具输入/结果写入 `ui` 信封（HTML ≤256 KB）；客户端在无同源、无网络导航、CSP 禁止外部资源的沙箱 WebView 中完成 `ui/initialize` 握手并渲染 Widget，支持 `ui/open-link`、宿主消息转发和 Widget `tools/call`：`auto` 直接经 `POST /mcp-apps/call` 执行，`ask` 先在宿主弹出确认对话框并在同意后显式传 `approved:true`，`deny` 始终拒绝；网关校验角色、Server allowlist、审批策略及当前用户 OAuth/静态 Bearer 后执行并回传结果；同时保留结构化字段与资源链接卡片 | 本轮补齐 |
| 浏览器操作（Agent mode） | Agent mode / Operator | 云电脑镜像内置 Chromium；`computerd` 的 `POST /browser` 通过 CDP 提供 `open` / `snapshot` / `click` / `type` / `key` / `scroll` / `back` / `forward` / `screenshot`，快照返回可交互元素 `ref` 与文本；worker 注册 `browser` 工具并回传 PNG 截图，内置 Browser Operator Agent 模板 | 本轮补齐 |
| 代码解释器 / 数据分析 | 托管沙箱 | 云电脑容器或 Firecracker、PTY/fs/exec、审批、出口代理 | 已有 |
| Cloud Environments | 可复用云环境、安装/启动脚本、发布与共享 | `/environments` 保存名称、描述、镜像、vCPU、内存、install script、start script、最多 64 项非敏感环境变量、最多 32 个必需密钥名、`network_secrets` 子集、可选 `vpn_secret`、最多 64 个 `allowed_hosts` 出站域名模式、`published` 与 `private`/`space` 可见范围，受 RLS 保护并在查询层强制 `space_id` 隔离；owner/admin 可管理全部，成员可管理自己的草稿并使用空间已发布环境。密钥/凭据类普通变量名、`LANTING_*`、代理和动态加载器变量会被拒绝，`private` 草稿不能发布。`/me/environment-secrets` 提供按用户隔离的个人密钥库，使用 `LANTING_MASTER_KEY` 加密保存且 API 永不回显值；共享环境只声明 `required_secrets`，创建云电脑时仅解析调用者自己的密钥，缺失返回 `409 missing_environment_secrets`。传入 `environment_id` 时继承镜像/资源/环境变量/出站白名单并自动执行 install/start 脚本；Docker runtime 将普通个人密钥注入容器、把 `network_secrets` 仅暴露为 `placeholder:NAME`，并用 `LANTING_EGRESS_POLICY_SECRET` 签发绑定 tenant/computer ID 的代理令牌。egress proxy 验签后按环境白名单放行并默认拒绝私网/回环/链路本地地址；明文 HTTP 遇到网络密钥占位符时，携带签名令牌和 proxy-only Bearer 密钥向 `POST /internal/egress/credentials` 换取当前 computer 所有者的密钥值并仅替换请求头，响应使用 `Cache-Control: no-store`，容器本身拿不到 broker 结果。`vpn_secret` 由 runtime 启动独立 WireGuard egress sidecar（需要 `LANTING_COMPUTER_VPN_IMAGE`、`/dev/net/tun` 与 `NET_ADMIN`），工作负载只连接 sidecar 的签名策略代理，拿不到 WireGuard 配置；脚本失败返回 `502 environment_setup_failed` 并清理电脑和 sidecar。云电脑面板提供环境创建、编辑、发布、选择、VPN 配置和密钥库管理 | 本轮补齐 |
| 会话导出 | 复制/导出 | Markdown 与 JSON 导出，可预览和复制 | 已有 |
| 三端同步与发布 | Web / Desktop / Mobile | 同一份 NSH TSX，SSE 重放，桌面/Web/iOS/Android 构建发布 | 已有 |
| 实时语音模式 | 语音输入/输出、连续对话、可打断 | NSH `nsh-extra` 语音识别（macOS/iOS/Android/Windows/Web，边说边出字幕）+ 网关 `POST /audio/speech`（OpenAI TTS，BYOK/部署密钥，音频存入 `generated_media`）+ `AudioPlayer` 排队朗读；回复按句流式切分，边生成边合成播放；连续对话模式在朗读期间保持监听，用户开口立即停止播放、取消当前 run 并发送新语音，支持自动朗读开关与逐条消息“朗读” | 本轮补齐 |
| 输入框实时听写 | Live Dictation | Composer 提供“听写”按钮，使用 NSH `Speech` 在输入框内边说边写；保留已有草稿并按中英文自动处理分隔，继续手动输入会结束识别并保留编辑结果，“停止”提交最终结果、“取消”恢复听写前文本，发送时自动收尾且不会误触发消息；账号偏好 `speech_language` 由网关校验并持久化，实时语音与输入框听写共用 | 本轮补齐 |
| 图像生成 | DALL·E / GPT Image | OpenAI Images 适配器、BYOK 解析、`generate_image` 工具、客户端“生图”入口；结果以助手图片气泡持久化 | 本轮补齐 |
| 图片编辑与变体 | 改图 / 局部编辑 / 遮罩 | Agent 工具 `edit_image`：默认编辑会话中最新图片（或传入 data URL），支持 `mask`、`size`、`quality`、`count`；OpenAI `/images/edits` multipart 适配；客户端“改图”入口 | 本轮补齐 |
| 视频生成 | Sora / 视频模型 | OpenAI Videos 适配器（创建任务、轮询状态、下载 MP4）、`generate_video` 工具、客户端“视频”入口与 `Video` 播放器；字节存入 `generated_media` 并记录 provider/provider_id/model，消息只保存 `/media/{token}` 引用；`remix_video` 可基于会话内最新视频（或指定 video_id）重混，`video_storyboard` 按顺序生成 2–4 个分镜片段 | 本轮补齐 |
| 媒体库 | Library | `GET /media?session_id=&limit=` 列出空间生成的图片/视频/音频并为每项签发新令牌 URL；设置 → 媒体库网格展示，支持图片/视频预览、音频播放、打开与复制链接；`generated_media_tokens` 让原消息 URL 继续有效 | 本轮补齐 |
| Space 统一内容中心 | Space / Library | 侧栏新增 Space 入口，聚合当前空间的页面、媒体与文件：页面页签通过 `GET /artifacts?limit=` 跨会话列出最近画布页面（含文档、代码与演示文稿），可直接在 Canvas 打开或基于当前会话新建页面；媒体页签复用媒体库，文件页签复用个人文件库；对话框支持页面/媒体/文件三页签切换 | 本轮补齐 |
| 演示文稿 / Slides | Space pages & slides | 画布新增 `presentation` 类型，幻灯片以结构化 JSON `{slides:[{title,body}]}` 保存，复用版本历史、协作、评论、分享、下载与 Space 列表；Canvas 新建时可选择“演示文稿”，提供幻灯片计数器、上一页/下一页、添加/删除幻灯片与标题/正文编辑；演示文稿默认 `language=slides`，原始导出为 `.json` | 本轮补齐 |
| 画布评论与 AI 修改 | Space comments / @ChatGPT | `artifact_comments` 按租户/空间/画布隔离并继承私有项目 ACL；`GET/POST /artifacts/{id}/comments` 与 `PATCH/DELETE /artifacts/{id}/comments/{comment_id}` 支持评论、解决/重开与删除；评论包含 `@ChatGPT` 时自动在该画布所属会话创建 run，提示 Agent 先调用 `artifact` 工具的 `get` 动作读取当前内容，再用 `update` 写入完整修订；Canvas 对话框提供评论面板、评论输入与 `@ChatGPT 可请求修改` 提示 | 本轮补齐 |
| Canvas / Artifacts | 独立可编辑文档/代码画布、版本历史、下载与分享 | `artifacts` 持久化、版本递增、从助手消息保存、编辑/复制/下载/删除，Agent 可通过 `artifact` 工具创建或更新；客户端可查看全部历史版本并恢复旧内容为新版本，不覆盖已有历史；画布可生成带可选过期时间的可撤销公开链接，公开 HTML 会转义内容，JSON 返回标题/类型/语言/版本/内容；下载使用 30–600 秒有效、仅存 SHA-256 摘要的随机票据，按语言推导 `.md`/`.rs`/`.tsx`/`.py` 等文件名并支持 JSON 备份，客户端通过系统浏览器/下载能力打开附件链接；登录用户粘贴 `/artifact-shares/` 链接后，在当前空间创建新会话和可继续编辑的画布副本，不复制原会话、协作者或账号信息 | 本轮补齐 |
| 实时多人协作 | 多人同时编辑同一画布 | `GET /artifacts/{id}/collab` WebSocket 房间：在线成员/只读标记/实时光标、220ms 防抖编辑广播、基于 `artifact_versions` 的字符级三方合并（不重叠编辑都保留，重叠以新编辑为准）、断线可继续离线保存；`GET /artifacts/{id}/versions` 查看版本历史 | 本轮补齐 |
| Sites / 发布网站 | Create, edit, share, and remix Sites | Canvas 可发布为稳定公开站点：`POST /artifacts/{id}/site` 创建或原地更新，`GET /artifacts/{id}/site` 查询、`DELETE /artifacts/{id}/site` 下线；`sites` 保存 slug、标题/描述、类型/语言、发布时画布版本与内容快照，`GET /sites/{slug}` 与 `/json` 免登录访问，`GET /sites` 列出当前空间网站；`POST /sites/{slug}/remix` 或侧栏粘贴 `/sites/` 链接将站点克隆为新会话与可编辑 Canvas；Space 内容中心新增“网站”页签；`html` 语言按原网页渲染，其他类型包装为安全文本页面 | 本轮补齐 |
| 公开资料与 Sites 展示 | Shared profile / Sites showcase | 用户可设置全局唯一 slug、公开简介和公开开关，并从自己已发布的 Sites 中挑选展示项；`GET/PUT /me/public-profile` 管理资料，`PUT/DELETE /me/public-profile/sites/{site_id}` 添加或移除展示；`GET /profiles/{slug}` 与 `/json` 提供带 SEO/Open Graph 的公开 HTML/JSON，只返回显示名称、简介与 Site 摘要，不包含邮箱、用户 ID、会话、消息或知识库；关闭公开开关立即 404，Site 下线会级联移除展示，设置 → 个人可复制或打开资料链接 | 本轮补齐 |
| 定时任务 | Tasks | `scheduled_tasks` 支持一次性、固定间隔、每天、工作日、每周指定星期与每月指定日期；使用 IANA 时区与 DST 感知的下次运行计算，月末日期自动钳制到最后一天；worker 原子领取到期任务，一次性任务执行后自动停用；设置页可创建/编辑/暂停/删除；用户明确要求时，模型可通过 `schedule_task` 创建、`list_tasks` 查询、`manage_task` 修改/暂停/恢复/立即运行/删除本人任务（写操作经审批、创建继承当前项目、触发时新建会话） | 本轮补齐 |
| Webhook 触发任务 | Webhook-triggered tasks | `scheduled_tasks.schedule_kind` 新增 `webhook`（无日程、`next_run_at=NULL`）；`POST /tasks/{id}/webhook` 生成或轮换 256-bit Webhook URL（仅存 SHA-256、明文仅返回一次），`DELETE /tasks/{id}/webhook` 撤销；`POST /task-webhooks/{token}` 免登录接收可选 JSON payload（≤16 KiB）并注入任务提示词，创建 run、会话、用户消息、通知与 `task.webhook.trigger` 审计；暂停任务不可触发，Webhook 任务支持“立即运行”且不会被 worker 停用；设置 → 定时任务提供 Webhook 触发类型、一次性 URL 展示/复制、轮换与撤销 | 本轮补齐 |
| 分享定时任务 | Share scheduled tasks | `task_shares` 保存可撤销/可过期的任务模板分享链接（仅存 SHA-256 token）；`POST/GET /tasks/{id}/shares` 创建/列出分享，`DELETE /task-shares/{id}` 撤销；`GET /task-shares/{token}` 与 `/json` 提供只含名称、提示词、调度配置与模型的公开页面，不含账号、运行历史或 Webhook 密钥；`POST /task-shares/{token}/import` 在当前空间克隆任务（重新计算下次运行、过滤不允许的模型、Webhook 模板不复制密钥）；设置 → 定时任务提供分享面板，侧栏导入支持 `/task-shares/` 链接 | 本轮补齐 |
| Pulse 每日摘要 | Pulse | `pulse_digests` 按用户/空间保存摘要与已读时间；`POST /pulse/generate` 聚合最近 5 个会话、长期记忆与即将运行的定时任务生成结构化卡片；`GET /pulse` 列出历史摘要，`POST /pulse/{id}/read` 标记已读；TopBar “Pulse” 面板可生成、查看与标记已读 | 本轮补齐 |
| 通知中心 | Notifications | `notifications` 按用户/空间保存群聊消息与定时任务通知；群聊新消息通知其他参与者，worker 触发定时任务时通知任务所有者；`GET /notifications` 列出通知，`POST /notifications/{id}/read` 单条已读，`POST /notifications/read-all` 全部已读；TopBar 铃铛显示未读数并可打开会话；客户端每 20 秒轮询新通知，通过 NSH `Notifications` 显示系统通知与图标角标，支持权限请求、点击通知跳转会话、登出清理 | 本轮补齐 |
| 后台活动 | Activity / Dots | `GET /activity?limit=` 聚合当前用户在当前空间的最近运行、已启用定时任务与最近通知；`queued`/`streaming`/`tool_call`/`waiting_approval` 归入“正在执行”，其余运行归入“已完成”，定时任务归入“持续关注”，通知归入“最近提醒”；TopBar “活动”面板分四区展示状态、模型、详情与时间，支持刷新、空状态和打开关联会话 | 本轮补齐 |
| 提示词库 | Saved prompts | `prompt_templates` 按用户/空间保存提示词（带 RLS）；`GET/POST /prompts`、`PATCH/DELETE /prompts/{id}`；对话标题栏“提示词”打开提示词库，可把当前输入保存为提示词、一键填入输入框复用、删除 | 本轮补齐 |
| SAML 2.0 SSO | Enterprise SSO | 部署可通过环境变量接入 SAML IdP；`samael` 校验响应/断言签名、条件、受众、Recipient、Destination 与 `InResponseTo`，要求断言签名并校验证书有效期；一次性 RelayState 请求与断言 ID 重放缓存落库，ACS 成功后创建或复用邮箱用户并绑定 `saml:<IdP entityID>` 身份，再签发 60 秒一次性授权码换取 8 小时 Lanting 会话令牌；客户端设置页自动显示企业 SSO 登录入口，Web/桌面 loopback/移动自定义 scheme 均复用 `/auth/callback` 完成换票 | 本轮补齐 |
| 已验证工作区域名与自动加入 | Verified domains / domain capture | 空间管理员通过 `GET/POST /space/domains` 配置域名与自动加入角色，`POST /space/domains/{id}/verify` 使用现有 DNS-over-HTTPS 验证器检查 `_lanting.<domain>` TXT 记录，`DELETE /space/domains/{id}` 撤销策略；域名在租户内唯一，未验证域名不生效。OIDC 仅在 `email_verified=true` 且邮箱域名匹配时自动加入，SAML 签名断言中的邮箱在后续认证请求触发加入；只允许 `member` / `viewer`，已有 membership 永不降级或覆盖，显式 `X-Lanting-Space` 只考虑目标空间的已验证域名。设置 → 策略展示 TXT 记录、验证状态、角色与移除确认，创建/验证/删除及 `membership.auto_join` 均写入审计 | 本轮补齐 |
| 工作区 IP 允许列表 | Trusted networks / IP allowlist | `space_settings.allowed_ip_cidrs` 保存最多 64 个规范化 IPv4/IPv6 CIDR；空列表不限制，非空时认证中间件在 REST、SSE 与 WebSocket 路由进入处理器前统一校验来源 IP，拒绝返回 `403 ip_not_allowed` 并记录 `network.ip_blocked` 审计。直连对端来自服务器 `ConnectInfo`，只有 `LANTING_TRUSTED_PROXY_CIDRS` 中的代理才能提供 `X-Forwarded-For`，并按从右到左剥离可信跳点，防止客户端伪造；代理链缺失或格式错误时 fail closed。设置 → 策略可编辑逗号分隔 CIDR，保存写入 `space.ip_allowlist.update` 审计 | 本轮补齐 |
| SCIM 目录同步 | Enterprise SCIM provisioning | 空间管理员可创建带 `scim` scope 的 PAT；`/scim/v2` 提供 ServiceProviderConfig、ResourceTypes、Schemas、Users CRUD/PUT/PATCH、常见 `eq` 筛选与分页，以及映射为 Owner/Admin/Member/Viewer 的 Groups 管理；停用用户会立即移除空间成员关系并使 PAT 失效，保留 inactive 资源供目录对账；保护最后一个 owner，管理员不能修改或停用其他 owner；所有写入记入审计 | 本轮补齐 |
| Service Accounts | 非人类工作区身份与 headless access token | owner/admin 可创建带 `owner` / `admin` / `member` / `viewer` 角色的独立服务账号，并创建 1–365 天有效、最多 16 个 scopes 且必须包含 `codex` 的 `lanting_sa_...` access token；明文只在创建时返回，数据库仅存 SHA-256。token 通过 opaque resolver 认证普通 REST、SSE 与 `/mcp`，run、usage、audit 归属于服务账号的 shadow user；成员列表和最后 owner 保护排除服务账号。支持单 token 撤销、启停和删除：停用立即撤销全部 live token，重新启用必须创建新 token；删除级联清理 shadow user、membership 与 token。完整生命周期与跨租户 RLS 均有真实 PostgreSQL 测试 | 本轮补齐 |
| 合规保全与 eDiscovery | Legal hold / Compliance API | `space_settings.legal_hold_enabled` 支持带原因的保全开关；保全期间禁止删除会话、项目、知识文档、画布、记忆、提示词、Agent、定时任务、空间或账号，并暂停临时会话与保留期清理；`GET /compliance/conversations` 支持关键词、时间、成员、会话过滤，`GET /compliance/export` 导出完整会话为 JSON、JSONL 或防止公式注入的 CSV；仅 owner/admin 可访问并记录 `compliance.export` 审计 | 本轮补齐 |

当前矩阵没有“未实现”项；Web/Desktop/Mobile 共用同一套网关与 NSH 客户端能力。

## 深度对齐状态

2026-12 的并行产品/代码审计列出的端到端差异已全部完成，并通过 Rust workspace、真实
PostgreSQL/RLS、Gateway 与 NSH 客户端回归。当前矩阵没有已知待补齐项；后续继续跟踪
ChatGPT 新发布能力并补充到矩阵。

## 本轮新增接口

- `POST /sessions/{id}/branches`：在指定消息前 fork 会话并创建 run。
- `GET /sessions/{id}/family`：返回根会话与全部隐藏分支（根在前，分支按创建时间排序）。
- `GET /sessions/{id}/feedback`、`PUT /messages/{id}/feedback`：读取、提交、清除赞踩。
- `POST /sessions/{id}/shares`、`GET /sessions/{id}/shares`、`DELETE /shares/{id}`：
  创建、列出和撤销只读分享。
- `GET /shares/{token}`、`GET /shares/{token}/json`：公开只读 HTML / JSON。
- `POST /shares/{token}/fork`：把仍有效的公开分享复制到调用者当前空间的新会话；只复制公开
  用户/助手文本，排除推理、工具、附件二进制与账号信息，并写入 `session.share.fork` 审计。
- `POST /sessions` 新增 `temporary`；`POST /sessions/{id}/runs` 新增 `attachments`。
- `GET /sessions/{id}/messages` 新增可选 `before=<message_id>`：按 `(created_at, id)` 倒序取锚点前
  的 `limit` 条并在响应中恢复时间正序，供客户端“加载更早消息”；锚点必须属于当前会话。
- `RunEventKind::ContextCompacted` / `context.compacted`：携带 `dropped_messages`、
  `estimated_input_tokens` 与 `available_input_tokens`，在摘要覆盖或预算裁剪省略旧消息时发送；
  客户端显示“上下文已压缩”提示。当前消息组本身无法容纳时返回 `context_length_exceeded`。
- `publish_file` 工具与 `GET /fs/read-bytes`：从已连接云电脑读取无损二进制并发布到个人文件库；
  返回 `/files/{id}` 引用并写入助手消息 `Part::File`。
- `POST /files/{id}/exports`：仅文件所有者可签发 30–600 秒短期下载票据，返回
  `{file_id, filename, mime, path, expires_at}`；`GET /file-exports/{token}` 以附件形式下载，
  不缓存且无需 Authorization 头，文件删除时票据级联失效。
- `POST /sessions/{id}/prediction`：根据会话最近 12 条可见消息预测下一条用户消息，返回
  `{suggestion, model}`；最新消息不是助手消息或没有可见文本时 `suggestion` 为 `null`。
  预测不写入用量记录，过滤推理/工具/系统消息，限制单条消息 1,500 字符、上下文 12,000 字符与
  建议 300 字符；支持空间模型白名单、BYOK/部署凭据及 `mock-model` 离线模式。
- `GET/PUT /sessions/{id}/draft`：读取、保存或清空当前用户在该会话的私有草稿；空字符串删除草稿行，
  最大 65,536 字符并拒绝 NUL；响应为 `{session_id, text, updated_at}`。草稿按
  `(session_id, user_id)` 隔离，`session_drafts` 同时受租户 RLS 与会话所属项目的限制性 ACL 约束；
  `GET /me/export` 会导出当前用户的草稿文本与更新时间。
- `POST /sessions/bulk` 新增 `action:"move"` 与 `target_project_id`：UUID 将所选会话移入项目，
  `null` 移出项目；非 move 动作携带目标或 move 缺少目标返回 400。显式选择最多 200 个且必须全部
  可见可写，`all=true` 只移动调用者拥有的普通根会话并可按 `project_id` 过滤来源；根会话移动时
  隐藏分支同步迁移，`affected` 按选择或匹配的根会话计数。`PATCH /sessions/{id}` 的项目变更同样
  保持分支家族一致。
- `POST /sessions/{id}/runs`、`POST /sessions/{id}/branches` 与群聊 mention 请求新增可选
  `knowledge_collection_ids`：去重保序、最多 20 个，空数组不写入 budget；集合必须属于当前空间
  且对调用者可见，选择 Agent 时还必须在其绑定集合内。worker 的 `search_knowledge` 优先使用本次
  run 集合，越界 `collection_id` 被拒绝，有限定范围时不能被 `project_id` 绕过。
- `POST /sessions` 新增 `group_chat` 与 `participant_user_ids`；`GET/POST /sessions/{id}/participants`、
  `DELETE /sessions/{id}/participants/{user_id}` 管理群聊参与者；
  `GET /sessions/{id}/message-authors` 返回消息作者映射。
- `POST /sessions/{id}/messages`：群聊纯人类消息接口，返回 `{message, run}`；普通消息只保存并通知
  其他参与者，不创建 run，只有显式 `@ChatGPT` 才进入运行链路。
- `GET/POST /sessions/{id}/reads`：读取群聊参与者的最新已读游标，或为当前用户推进已读位置；
  `session_read_cursors` 受租户 RLS 与会话所属项目的限制性 ACL 约束，游标只允许单调前进。
- `GET/POST /tasks`、`PATCH/DELETE /tasks/{id}`、`POST /tasks/{id}/run-now`：
  定时提示词管理与立即执行。创建/更新支持 `schedule_kind`（`once` / `interval` / `daily` /
  `weekdays` / `weekly` / `monthly`）、`timezone`、`run_time`、`weekdays`、`day_of_month`
  与 `run_at`；`interval_minutes` 仅用于间隔任务。月度任务在短月自动使用最后一天，
  DST 歧义时间取较早实例，不存在的本地时间顺延到下一有效日期。
- `POST /tasks/{id}/webhook`、`DELETE /tasks/{id}/webhook`：创建/轮换或撤销任务 Webhook；
  返回 `{webhook, token, path}`，token 仅显示一次且数据库只保存 SHA-256 摘要。
- `POST /task-webhooks/{token}`：公开 Webhook 触发入口，接受空 body 或 ≤16 KiB JSON payload；
  校验任务启用状态后创建 queued run、会话、带 payload 的用户消息、通知与审计，返回
  `202 {"accepted": true}`；未知、已撤销或已暂停任务返回 404。
- `POST /tasks/{id}/shares`、`GET /tasks/{id}/shares`、`DELETE /task-shares/{id}`：
  创建、列出与撤销任务模板分享；`GET /task-shares/{token}` 与 `/json` 返回公开只读快照，
  `POST /task-shares/{token}/import` 将模板克隆到当前空间并重新计算调度。
- `GET/POST/DELETE /artifacts/{id}/site`：查询、发布/更新或下线画布对应的 Site；
  `GET /sites` 列出当前空间已发布站点；`GET /sites/{slug}` 与 `/json` 提供公开页面/快照，
  `POST /sites/{slug}/remix` 将站点克隆为新会话与可编辑画布。
- `GET/PUT /me/public-profile`、`PUT/DELETE /me/public-profile/sites/{site_id}`：读取或保存
  账号公开资料、可见性和 Sites 展示；slug 规范化为 3–32 位小写字母、数字与单连字符，保留字
  被拒绝，简介上限 1,000 字符，只能展示当前用户自己已发布的 Sites。
  `GET /profiles/{slug}` 与 `/json` 仅在公开开关开启时返回显示名称、简介和 Site 摘要，关闭或
  未知 slug 返回 404；账号导出同时包含公开资料配置，但公开响应绝不包含邮箱、用户 ID 或会话数据。
- `GET/PUT/DELETE /me/locked-chat-pin`：读取、设置/更换或关闭 4 位锁定会话 PIN；PIN 使用随机盐
  Argon2id 哈希，连续 5 次失败后临时锁定 5 分钟，更换或关闭 PIN 会撤销全部已有解锁令牌。
  `POST /me/locked-chat/unlock` 验证成功后返回 15 分钟有效的 256-bit 随机令牌，数据库只保存
  SHA-256 摘要。`GET /sessions/locked` 仅在请求头 `X-Lanting-Locked-Chat` 有效时返回锁定会话。
- `POST /sessions/{id}/lock` 只允许创建者锁定非临时、非群聊会话，并同步锁定其全部分支；
  `POST /sessions/{id}/unlock` 需要有效解锁令牌。锁定后会话与关联消息、运行、用量、画布、评论、
  草稿通过限制性 RLS 对普通用户事务隐藏，worker 与公开解析事务仍可继续运行；锁定动作会立即撤销
  会话与画布公开链接、下载票据和关联通知，普通列表/搜索仍显式排除锁定会话，即使当前持有解锁令牌。
- `GET /pulse?limit=`、`POST /pulse/generate`、`POST /pulse/{id}/read`：Pulse 每日摘要列表、
  生成与已读状态；摘要项聚合最近会话、长期记忆和待办任务。
- `GET /notifications?limit=`、`POST /notifications/{id}/read`、`POST /notifications/read-all`：
  应用内通知列表、单条已读与全部已读；群聊新消息与定时任务触发会产生通知。
- `GET /search?q=&limit=`：统一工作区搜索，返回 `{query, sessions, projects, artifacts, files,
  documents, knowledge}`；`limit` 为每区上限（1–20，默认 8），`q` 最长 200 字符。
- `GET /activity?limit=`：聚合当前用户在当前空间的最近运行、已启用定时任务与最近通知，
  按 `working`、`done`、`watching`、`reminders` 四区返回；`limit` 限制每区条数（1–50）。
- `GET /scim/v2/ServiceProviderConfig`、`GET /scim/v2/ResourceTypes`、`GET /scim/v2/Schemas`：
  SCIM 2.0 能力发现；`GET/POST /scim/v2/Users` 与
  `GET/PUT/PATCH/DELETE /scim/v2/Users/{id}` 支持 `userName`、`externalId`、`displayName`、
  `active`、分页和 `eq` 筛选；`GET /scim/v2/Groups` 与
  `GET/PUT/PATCH /scim/v2/Groups/{id}` 将 Owner、Admin、Member、Viewer 固定角色组同步为
  空间成员角色。SCIM 只接受带 `scim` scope 的 owner/admin PAT，响应类型为
  `application/scim+json`。
- `GET /compliance/conversations?q=&from=&to=&user_id=&session_id=&limit=`：跨会话合规检索，
  包含临时会话、隐藏分支、完整消息 parts、作者身份与当前 Legal Hold 状态；仅 owner/admin 可读。
- `GET /compliance/export?format=json|jsonl|csv&q=&from=&to=&user_id=&session_id=&limit=`：
  导出匹配会话。JSONL 每行一个会话，CSV 每个消息一行并包含完整 parts JSON；对以 `= + - @`
  开头的单元格加前缀防止电子表格公式注入，导出动作写入审计日志。
- Service Accounts：`GET/POST /service-accounts` 创建和列出非人类身份，
  `GET/PATCH/DELETE /service-accounts/{id}` 查询、启停或删除；角色为
  `owner` / `admin` / `member` / `viewer`，仅 owner/admin 可管理。
  `GET/POST /service-accounts/{id}/tokens` 列出或创建 token，`DELETE
  /service-accounts/{id}/tokens/{token_id}` 永久撤销。token 使用 `lanting_sa_` 前缀，
  默认 30 天、允许 1–365 天，必须包含 `codex` scope，明文只在创建响应出现；`service_accounts` 受 RLS 保护，
  `service_account_tokens` 按 hash 全局查找后回到租户事务验证账号启用状态与 membership。
  停用或删除账号会立即撤销全部 token；账号以 shadow user 参与 run、usage 与审计，但不进入
  人类成员列表，也不计入最后 owner 保护。
- `PATCH /space/settings` 新增 `legal_hold` 与 `legal_hold_reason`：保全状态变化记录
  `compliance.legal_hold.enable|disable|update` 审计；Legal Hold 会覆盖保留策略并阻止所有内容删除入口。
- `GET /auth/saml/metadata`：公开 SP metadata；`GET /auth/saml/login?redirect_uri=&state=`
  生成 SP 发起登录请求并持久化一次性 RelayState；`POST /auth/saml/acs` 校验 SAMLResponse 后创建
  60 秒一次性授权码并回调客户端；`POST /auth/saml/exchange` 原子消费授权码并返回 8 小时
  `Bearer` 会话令牌。`GET /auth/config` 返回 `saml` 端点配置，设置页据此显示“使用 SAML SSO 登录”。
- 客户端系统通知：请求 `notifications` 能力后使用 NSH `Notifications.show`/`setBadge`/`on("press")`，
  新通知到达时弹出系统通知并更新角标，点击通知打开对应会话，登出时 `closeAll`。
- `GET/POST /sessions/{id}/artifacts`、`GET/PATCH/DELETE /artifacts/{id}`：
  持久化画布与版本递增。
- `GET /collections?project_id=`、`POST /collections {name, project_id?}`、
  `GET /documents?project_id=`、`GET /knowledge/search?project_id=`：项目级文件与检索过滤。
- `POST /projects/{id}/shares`、`GET /projects/{id}/shares`、`DELETE /project-shares/{id}`：
  创建、列出与撤销项目模板分享链接；token 只保存 SHA-256 摘要。
- `GET /project-shares/{token}` 与 `/json`：免登录项目快照页，仅含名称、指令、默认模型、
  非临时根会话标题与项目文件名；`POST /project-shares/{token}/import` 将项目模板复制到
  调用者当前空间并写入 `project.share.import` 审计。
- `GET /projects/{id}/members`、`PUT/DELETE /projects/{id}/members/{user_id}`：列出项目所有者与
  协作者，添加/改权/移除 `editor` 或 `viewer`；仅项目所有者或空间管理员可管理。项目访问范围由
  限制性 RLS 策略统一执行，公开分享解析与 worker 使用显式系统绕过。
- `GET/POST /prompts`、`PATCH/DELETE /prompts/{id}`：当前用户在当前空间的提示词库 CRUD。
- `PATCH /me` 的 `preferences` 支持 `save_memories`、`reference_saved_memories` 与
  `reference_chat_history`（默认均为 `true`），以及 `response_style`、`tts_voice` 与
  `speech_language`：
  `response_style` 可设为 `friendly` / `candid` / `efficient` / `cynical`，注入对应回复风格；
  `tts_voice` 选择 `POST /audio/speech` 的声音；`speech_language` 选择系统听写语言并用于实时语音
  与输入框听写；关闭自动保存后模型不再获得 `save_memory`；
  关闭记忆引用后 run 不再召回记忆；关闭历史引用后不再注入其他会话片段；历史检索只查同空间其他
  非临时会话，按关键词匹配最近 5 条文本消息。
- `PATCH /me` 的 `preferences` 支持结构化个性化字段 `nickname`（≤80）、`occupation`（≤120）、
  `about_user`（≤2000）与 `custom_instructions`（≤4000）；Agent 将其作为背景资料注入
  system prompt，昵称为空时回退用户显示名称。
- `memories.source_session_id` / `source_message_id` 记录自动记忆来源；`GET /memories` 返回来源字段，
  设置 → 记忆显示“来源会话”并跳转到原对话；手动记忆保持来源为空。
- `GET /me/export`：导出当前用户的资料与当前空间数据（不含密钥/令牌）；
  `DELETE /me`：删除账号，唯一 owner 场景返回 `409` 要求先转移空间所有权。
- Import from another agent：`POST /imports/preview` 只读取当前空间已有项目、会话、记忆、
  提示词、Skills、MCP、Hooks 与 Agents，返回 `{counts, conflicts, warnings, needs_setup}`；
  `POST /imports` 在单个 PostgreSQL 事务中创建支持项，返回 imported/skipped counts 与新 ID。
  项目、会话标题、用户记忆文本、提示词标题、Skill/MCP/Hook/Agent 名称重复时跳过且不覆盖；
  chat 按项目名关联已有或新项目，未知项目会给出 warning 并以无项目会话导入。bundle 使用
  `deny_unknown_fields`，MCP 只接受 transport/endpoint/command/args/allowlist/approval policy，
  不保存任何 bearer、token 或 headers；Skill/MCP/Hook 需要 owner/admin，其他项 member 可导入。
- `GET /usage/breakdown?from=&to=`：按模型、UTC 日期与成员拆分 token 用量和运行次数；
  默认窗口为最近 30 天，非法时间或倒置窗口返回 400。
- `GET /audit-events/export?format=json|csv&from=&to=&action=&limit=`：导出过滤后的审计事件，
  返回附件下载响应；CSV 对逗号、引号与换行做 RFC 4180 转义。
- `PATCH /space/settings` 新增 `retention_days`（1–3650 或 `null`）：设置/清空空间会话保留策略，
  worker 每 10 分钟清理一次过期非临时会话。
- `PATCH /space/settings` 新增 `default_model`（模型 ID 或 `provider:model`，`null` 清空）与
  `workspace_instructions`（≤8,000 字符，空字符串清空）。默认模型必须是模型目录中的已知模型且
  位于当前/同时提交的 `allowed_models` 内，否则返回 `400 default_model_not_allowed`；配置变更
  写入 `space.defaults.update` 审计。网关创建 run、worker 创建定时任务 run 与 Agent 系统提示均
  读取同一空间设置。
- `PATCH /space/settings` 新增 `run_quota_per_day`（1–1,000,000 或 `null`）：覆盖部署级
  `LANTING_QUOTA_MAX_RUNS_PER_DAY`，`null` 恢复继承；网关创建 run 与 worker 领取队列均按
  当前空间配额校验，超限返回 `429 quota_exceeded`。
- `POST /sessions/{id}/runs`、`POST /sessions/{id}/branches` 新增 `agent_id` 与
  `reasoning_effort`；`POST /sessions/{id}/runs` 与 `/branches` 还接受
  `mode: "chat" | "search" | "study" | "code" | "shopping"`，非 `chat` 模式写入 run 预算并启用对应系统提示；
  `GET /agent-templates` 新增 `deep-research`、`writing-editor`、`data-analyst`、
  `browser-agent`、`study-coach`、`coding-agent`、`shopping-researcher` 模板，模板可自带 Agent 预算。
- Agent 创建/更新新增 `description`、`conversation_starters` 与
  `knowledge_collection_ids`；`GET /agents/{id}/versions` 返回不可变修订，
  `POST /agents/{id}/versions/{version}/restore` 将旧修订恢复为新版本。集合删除时会自动从
  Agent 配置中解绑；运行时 `search_knowledge` 对多集合逐个召回并按 RRF 分数合并。
- `POST /agent-actions/openapi` 将 OpenAPI 3.x JSON 对象或 JSON/YAML 字符串转为 Agent
  Action 预览，并展开 `components.parameters`、`requestBodies`、`schemas` 等本地 `$ref`；
  循环 schema 引用以无约束子 schema 安全截断，外部文件/URL 引用明确拒绝。Agent
  创建/更新新增 `actions`，支持 path/query/header 参数、JSON body、Bearer 与 API Key
  （header/query）及 OAuth 2.1 鉴权。静态密钥与 OAuth client secret 使用
  `LANTING_MASTER_KEY` 加密，响应仅暴露 `has_auth_secret` / `has_oauth_client_secret`；
  更新时省略密钥会保留同名 Action 的旧值，`clear_auth_secret` / `clear_oauth_client_secret`
  可显式清除。OAuth Action 支持配置 Authorization URL、Token URL、Client ID、可选 Client
  Secret、Scopes 以及 Default/Basic token exchange method。
- `POST /agent-builder/draft`：接收 `{description, model?}`，通过当前空间允许的模型和 BYOK/
  部署凭据生成可编辑 Agent 草稿 `{name, description, system_prompt, conversation_starters, model}`；
  校验字段长度与开场白数量，支持 OpenAI、Anthropic、Gemini 与 OpenAI-compatible 提供方；
  `mock-model` 返回离线确定性草稿；仅 `member` 及以上角色可调用。
- `GET /agent-store/{id}/public` 与 `/public.json`：免登录公开 Agent Store 详情页和元数据，
  展示名称、描述、发布者/已验证域名、分类、标签、安装/运行量、开场白与能力列表；不包含系统
  提示、知识集合或 Action 密钥；下架后立即返回 404，并带 Open Graph/SEO 元数据。
- `GET/PUT /me/builder-profile` 与 `POST /me/builder-profile/verify`：维护公开发布者名称与网站，
  通过 DNS TXT（默认 Cloudflare DoH，可用 `LANTING_DOH_URL` 覆盖）验证域名；验证结果与网站
  快照同步到创建者的 Agent Store 条目，公开目录显示域名和已验证标识。
- `POST /agents/{id}/shares` 创建可撤销 Agent 分享链接，`GET /agents/{id}/shares` 查看记录，
  `DELETE /agent-shares/{id}` 撤销；公开 `GET /agent-shares/{token}` 提供可分享 HTML 资料页，
  `/json` 返回名称、描述、开场白、模型与能力列表，不暴露系统提示或知识集合。`POST /agent-shares/{token}/install`
  将 Agent 复制到调用者当前空间，自动处理重名并将安装写入审计。
- `GET /artifacts/{id}/versions`：按版本号倒序列出 `artifact_versions` 中的历史修订。
- `GET /artifacts?limit=`：跨当前空间可访问会话列出最近画布页面（默认 100，最大 200），供客户端
  Space 页面页签展示并直接打开；仍受租户 RLS 与私有项目协作者 ACL 约束。
- `GET/POST /artifacts/{id}/comments`：列出/创建画布评论；`PATCH/DELETE /artifacts/{id}/comments/{comment_id}`
  解决、重开或删除评论。评论正文 1–4,000 字符；包含 `@ChatGPT` 时创建 run，返回
  `triggered_run_id`，Agent 通过 `artifact` 工具的 `get` / `update` 动作应用修改。
- `POST /sessions/{id}/artifacts` 的 `kind` 新增 `presentation`；幻灯片内容使用
  `{slides:[{title,body}]}` JSON，原始下载按 `.json` 输出，复用现有版本、分享、评论与协作能力。
- `POST /artifacts/{id}/versions/{version}/restore`：锁定画布并将旧修订恢复为新版本，
  返回新 `Artifact` 并写入 `artifact.version.restore` 审计。
- `GET/POST /artifacts/{id}/shares`、`DELETE /artifact-shares/{id}`：创建、列出与撤销画布分享；
  token 只保存 SHA-256 摘要。`GET /artifact-shares/{token}` 与 `/json` 返回公开画布；
  `POST /artifact-shares/{token}/import` 在当前空间创建新会话与版本 1 的可编辑副本。
- `POST /artifacts/{id}/exports`：为当前用户可读的画布签发短期下载票据，支持
  `format: "original" | "json"` 与 `expires_in_seconds`（30–600，默认 300）；响应包含
  `filename`、`mime`、`path` 与 `expires_at`，票据仅保存 SHA-256 摘要并记录
  `artifact.export.create` 审计。`GET /artifact-exports/{token}` 无需登录即可在到期前下载
  `Content-Disposition: attachment` 文件；原始格式按 kind/language 推导扩展名，JSON 返回完整
  画布元数据与内容。worker 定期清理过期票据，画布删除时票据随外键级联删除。
- `GET /artifacts/{id}/collab`（WebSocket，`?token=` 或 Bearer）：协作房间，支持
  `hello` / `presence` / `edit` / `ping` 帧，服务端广播 `sync` / `participants` / `presence` /
  `update` / `error`；`ReadSession` 可旁观，`WriteSession` 才能编辑。
- Agent 工具 `generate_image`：通过 OpenAI Images 或兼容 BYOK 生成图片，客户端“生图”按钮会明确指示模型调用该工具。
- Agent 工具 `save_memory`：将用户明确透露的稳定偏好、个人资料或可复用事实保存为仅本人可见的
  长期记忆；重复内容自动去重，临时会话、关闭自动保存或无用户上下文的 run 不暴露该工具。
- Agent 工具 `schedule_task`：仅当用户明确要求安排一次性或重复任务时可用；支持与设置页相同的
  六种调度类型、IANA 时区、每周星期、月日期和 RFC3339 一次时间。调用走人工审批，创建的任务
  继承当前项目并在每次触发时新建会话；临时会话与匿名上下文不暴露该工具。
- Agent 工具 `list_tasks` / `manage_task`：前者无需审批地列出当前用户在当前空间的任务；后者在
  审批后更新、暂停、恢复、立即运行或删除任务。所有操作都校验 task 的 space 与 owner，临时会话
  与匿名上下文不暴露这些工具。
- Agent 工具 `set_chat_title`：仅在新会话标题为空时暴露；模型用用户语言生成 3–6 个词的
  主题标题，工具使用条件更新避免覆盖用户或前序 run 已设置的标题；模型未调用时由首轮输入
  生成去空白、最多 48 字符的兜底标题。
- `GET /media/{token}`：免登录按 256-bit 随机令牌读取生成的视频/音频字节；仅存 SHA-256 摘要，
  `Content-Type` 来自入库 MIME，响应带 `nosniff` 与私有缓存头。
- `GET /media?session_id=&limit=`：列出当前空间生成的媒体，逐项签发新的 `/media/{token}` URL。
- Agent 工具 `edit_image`：编辑会话中最新图片或传入的 data URL 图片，支持遮罩与批量变体；
  客户端“改图”按钮会明确指示模型调用该工具。
- Agent 工具 `generate_video`：通过 OpenAI Videos（默认 `sora-2`）或兼容 BYOK 生成 4–12 秒视频，
  客户端“视频”按钮会明确指示模型调用；结果作为 assistant `Part::Video` 持久化并在消息中播放。
- Agent 工具 `remix_video`：`{prompt, video_id?, model?}`，未传 `video_id` 时从
  `generated_media` 读取当前会话最新视频的上游 job id，调用 OpenAI `/videos/{id}/remix`
  生成重混片段；新片段同样持久化 provider/provider_id/model 供后续继续 remix。
- Agent 工具 `video_storyboard`：`{scenes: [{prompt, seconds?}], model?, size?}`，
  要求 2–4 个场景，按顺序逐个生成并发布片段，返回多条 `video_urls` 与逐场景元数据；
  任一场景失败会标明场景序号。
- 视频理解：`POST /sessions/{id}/runs` 与 `/branches` 新增 `{type:"video", name, mime,
  data_base64}` 附件，限制 25 MB、10 分钟与 mp4/mov/m4v/webm/mkv/avi/mpeg/ogv；网关通过
  `ffprobe` 读取时长/分辨率，`ffmpeg` 抽取最多 4 帧 JPEG 与 16 kHz 单声道 MP3，帧以
  `Part::Image` 注入视觉上下文，音轨复用 `POST /audio/transcriptions` 转写为附件文本；
  每个媒体命令有 30 秒超时，缺少 ffmpeg 时返回 `503 video_processor_unavailable`。
- 个人文件库新增 `kind=video`（迁移 `0052_user_file_video.sql`），支持上传视频并通过
  `{type:"file", file_id}` 跨会话复用同一视频理解链路。
- `POST /audio/speech`：`{input, voice?, model?, format?, session_id?}`，调用 OpenAI
  `/audio/speech`（默认 `gpt-4o-mini-tts` / `alloy`），音频字节写入 `generated_media` 并返回
  `/media/{token}`，客户端用 NSH `AudioPlayer` 播放。
- `PATCH /skills/{id}`：更新已导入 Skill 的 `name`、`description`、`version`、`body` 与
  `enabled`，支持部分字段；名称冲突返回 `409`，空名称/空正文与超长字段返回 `400`，
  设置 → 工具页可直接打开编辑器保存。
- 客户端连续语音模式：`SpeechStream` 将流式回复按句切分并交给 `SpeechPlayer` 排队合成，
  朗读期间识别器持续监听；检测到用户开口时立即清空播放队列、打断当前 run 并发送新一轮语音。
- 客户端输入框实时听写：`mergeDictation` 将增量识别结果追加到已有草稿并处理中英文分隔；
  听写期间继续手动编辑会立即收尾，停止会保留最终文本，取消会恢复听写前草稿；切换会话、
  打开语音模式或发送消息时自动结束当前听写。`preferences.speech_language` 只接受
  `zh-CN` / `zh-TW` / `en-US` / `ja-JP` / `ko-KR` / `es-ES` / `fr-FR` / `de-DE` /
  `pt-BR` / `it-IT` / `hi-IN` / `ar-SA` 或空值（跟随系统）。
- MCP OAuth：`POST /mcp-servers/{id}/oauth/start` 接受可选
  `{label, account_hint}` 并返回授权地址（自动发现 protected-resource 与
  authorization-server 元数据，必要时动态注册客户端）；`GET /mcp-servers/oauth/callback`
  为公开回调，按一次性 state hash、PKCE verifier、发起用户与连接 ID 换票并加密保存到
  `mcp_user_oauth_accounts`，迁移时把旧 `mcp_user_oauth` 默认账号复制过来。
  `PUT /mcp-servers/{id}/oauth/{connection_id}/default` 切换默认账号，
  `DELETE /mcp-servers/{id}/oauth/{connection_id}` 单独断开账号并自动提升剩余最早账号，
  `DELETE /mcp-servers/{id}/oauth` 保留为断开当前用户全部账号。`POST /sessions/{id}/runs`
  与 `/branches` 可传 `mcp_accounts: [{server_id, connection_id}]` 覆盖默认选择；worker
  按 run 的显式选择或用户默认账号加载 access token，到期前用该账号的 refresh token 自动续期
  并写回，且工具执行器缓存按 run 隔离。未授权用户不会获得该 MCP 工具，也不会回退到其他成员
  或其他账号的令牌与静态 bearer。
- Agent Action OAuth：`POST /agents/{id}/actions/{name}/oauth/start` 构造带一次性 state 与
  PKCE S256 的授权地址；公开 `GET /agent-actions/oauth/callback` 换票并写入
  `agent_action_oauth_tokens`；`DELETE /agents/{id}/actions/{name}/oauth` 只断开当前用户。
  Worker 仅按 run 发起者加载对应令牌并在到期前刷新，未连接用户不会获得该 Action；OAuth
  配置或绑定变化、Action 删除或版本恢复时会自动撤销旧授权，不跨用户回退。
- MCP 工具结果：`McpToolset` 保留 `structuredContent`、资源链接、图片块与
  `_meta.ui.resourceUri` 对应的 MCP App HTML；结果以
  `{text, structuredContent, resources, ui}` JSON 返回，客户端在沙箱 WebView 中渲染 Widget
  并保留结构化字段与资源按钮。
- `POST /mcp-apps/call`：MCP App Widget 的 `tools/call` 宿主代理，接收
  `{name:"mcp:<server>:<tool>", arguments:{}, approved?:bool}`；`auto` 直接执行，`ask` 需要
  用户确认后传 `approved:true`，`deny` 始终拒绝；同时校验 Server 工具白名单，
  使用当前用户的 OAuth access token（到期自动 refresh 并持久化）或加密静态 Bearer，返回原始
  MCP `CallToolResult`；未确认 `ask`、`deny`、未连接 OAuth、非白名单和跨空间 Server 返回明确错误。
- MCP 资源与提示词：worker 连接服务器时同时预热 tools、resources/templates 与 prompts 清单；
  Agent 可用 `mcp:<server>:resources` 执行 `list` / `read`，用 `mcp:<server>:prompts` 执行
  `list` / `get`。分页游标最多跟随 20 页，`-32601` 视为服务器未实现该可选能力，不阻断工具发现。
- GitHub 连接与编码工作流：`GET /github/connection` 返回当前用户的脱敏连接状态，
  `PUT /github/connection` 接收 `{token}`，网关调用 GitHub `/user` 验证后使用
  `LANTING_MASTER_KEY` 密封令牌并写入 `github_connections`，`DELETE /github/connection`
  立即移除。worker 按 run 发起者和当前 space 加载令牌，注册 `github_read`（自动执行）与
  `github_write`（审批后执行）。读取工具覆盖仓库搜索、Issue、PR、分支与文件；写入工具覆盖
  创建分支、原子多文件提交（Git Data API blob/tree/commit 后非强制更新 ref）、单文件创建/
  更新、创建 PR 与评论，所有仓库标识、路径和分支名均做边界校验，
  不把令牌写入工具结果或日志。Coding Agent 模板默认启用这两个工具，并明确禁止未经确认的
  force-push、merge 或历史重写。
- 仓库指令：run 执行器在首个模型请求前调用 `ProjectDocProvider`；worker 选择当前空间的
  ready 云电脑，通过 `computerd GET /fs/read` 在根目录依次尝试 `AGENTS.override.md`、
  `AGENTS.md` 与安全校验后的备用文件名（最多 16 个），跳过空文件，将首个非空来源按 UTF-8
  字符边界截断到默认 32 KiB 后注入 system prompt。`LANTING_PROJECT_DOC_MAX_BYTES` 可设为
  1–262,144；未连接云电脑或读取失败时静默跳过，不阻断 run。
- 命令规则：`lanting-tools::command_rules::CommandRuleSet` 解析受信任的 `prefix_rule(...)`
  Starlark 子集，验证必填 pattern、decision、justification 与内联 match/not_match；
  `lanting-worker` 通过 `computerd /fs` 与 `/fs/read` 读取工作区 `.codex/rules/*.rules` 并缓存
  30 秒。`ToolExecutor::approval_for_call` 根据具体 `computer_exec` 参数合并规则与基础审批策略，
  `forbidden` 可携带 justification，由 Agent 执行器写回 tool result 而不执行命令。
- Managed Hooks：`GET /hooks` 列出当前空间的受信任 Hook，`POST /hooks` 创建，
  `PUT /hooks/{id}` 替换，`DELETE /hooks/{id}` 删除；仅 owner/admin 可写并记入审计。
  Hook 定义保存 event、matcher、`handler_type`、MCP server/tool 或 command、输入模板、
  timeout 与 enabled，不含密钥。worker 在每个生命周期点读取启用的 Hook，并发调用当前用户
  可用的 MCP 工具，或通过已连接云电脑的 `computerd /exec` 执行命令；Command handler 的
  stdin 是完整事件 JSON，stdout 支持官方 JSON 输出与事件对应的纯文本规则，exit `2` 的
  stderr 作为阻断/继续原因。Command handler 当前要求 run 已附加云电脑；
  matcher 同时兼容 `computer_exec` → `Bash`、`computer_fs` → `apply_patch`/`Edit`/`Write`
  等别名。支持 `hookSpecificOutput.permissionDecision`、`updatedInput`、
  `additionalContext`、`decision: "block"` 与 `continue: false`，错误和超时默认放行。
- 浏览器操作：云电脑 `POST /browser` 接受 `{action, url?, ref?, selector?, text?, key?, amount?, full_page?}`，
  懒启动无头 Chromium 并通过 CDP 执行动作；Agent 工具 `browser` 返回当前 URL、标题、正文、
  带 `ref` 的可交互元素列表，截图作为 assistant 图片持久化；内置 `browser-agent`
  “Browser Operator”模板。

## 配置

- `LANTING_SEARXNG_URL`：启用 `web_search` 的 SearXNG 实例地址。
- `LANTING_GITHUB_API_URL`：GitHub REST API 基址，缺省 `https://api.github.com`；可指向
  GitHub Enterprise 或测试服务。
- `LANTING_WEB_FETCH_HOSTS`：逗号分隔的 `web_fetch` 主机白名单，支持子域。
- 配置 SearXNG 后同时注册 `deep_research`；抓取页面沿用 `LANTING_WEB_FETCH_HOSTS` 白名单。
- `LANTING_OPENAI_API_KEY` / `LANTING_OPENAI_BASE_URL`：TTS 与音频转写的部署级回退凭据；
  优先使用 space 的 OpenAI BYOK 凭据。
- Agent Builder 草稿优先使用当前空间的提供方 BYOK 凭据，否则回退到
  `LANTING_OPENAI_API_KEY` / `LANTING_ANTHROPIC_API_KEY` / `LANTING_GEMINI_API_KEY` /
  `LANTING_OPENAI_COMPAT_API_KEY` 及对应的 `*_BASE_URL`；未知模型名需要
  `LANTING_DEFAULT_PROVIDER`。
- `LANTING_PUBLIC_URL`：MCP 与 Agent Action OAuth 回调的公开基址（如
  `https://app.example.com`）；未设置时使用请求的 `Host` / `X-Forwarded-Proto` 推导
  `.../mcp-servers/oauth/callback` 或 `.../agent-actions/oauth/callback`。
- `LANTING_DOH_URL`：发布者域名验证使用的 DNS-over-HTTPS JSON 端点，默认
  `https://cloudflare-dns.com/dns-query`。

以上 Web 工具默认关闭；未配置时不会向模型暴露对应工具。

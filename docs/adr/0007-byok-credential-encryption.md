# ADR 0007：BYOK 凭据只存密文（ChaCha20-Poly1305 + 独立主密钥）

- 状态：已采纳
- 日期：M1

## 背景

M1 允许用户在 space 级自带模型厂商的 API key（BYOK），落在 `provider_credentials`
表。这把「用户的长期凭据」放进了我们的数据库：一次 `pg_dump` 外泄、一次误加的
调试日志、一次把行对象直接序列化进 HTTP 响应，都会变成用户真实账单上的损失。
因此默认假设必须是「数据库备份会被看到」，而不是「数据库很安全」。

可选项有三类：(a) 明文存表；(b) 用部署级密钥做 AEAD、密文存表；(c) 引入
KMS / Vault 做信封加密。M1 没有外部 KMS 依赖，也还没到做密钥轮换服务的阶段。

## 决策

1. **表里只有密文**：`provider_credentials` 存 `ciphertext bytea` + `nonce bytea`
   两列，明文 API key 不进数据库、不进日志、不进任何 HTTP 响应
   （`POST /credentials` 只回 `{id, provider, label, created_at}`；列表接口用的
   `CredentialRow` 里根本没有密文字段）。
2. **算法是 ChaCha20-Poly1305**：AEAD 一次覆盖机密性与完整性；不依赖 AES-NI 之类
   的平台特性，纯 Rust 实现（`chacha20poly1305`）在任意目标上行为一致，也不给
   许可证清单增加复杂依赖。
3. **每次加密都用新的随机 12 字节 nonce**，与密文一起存。同一个 key 加密两次得到
   不同密文；nonce 不复用是 AEAD 的硬前提。
4. **AAD 绑定用途**：每个密文都以常量 `lanting:provider_credentials:v1` 作为关联
   数据。把一行密文搬到别的表、别的格式版本下会解密失败，而不是解出别的东西；
   改这个常量等价于一次格式版本升级（会让已存凭据全部失效，这正是它该有的效果）。
5. **主密钥只来自环境变量 `LANTING_MASTER_KEY`**：32 字节，接受 64 位 hex 或
   base64（标准 / URL-safe，padding 可选）。密钥与密文分开存放（进程环境 vs
   数据库），所以单独一份数据库备份没有价值。`Cipher` 的 `Debug` 打码，`Drop`
   时把密钥字节清零。
6. **缺失或非法就禁用 BYOK，不降级存明文**：`Cipher::from_env()` 返回
   `MissingKey` / `InvalidKey` 时进程照常启动（本地开发不该被卡住），但
   `byok_enabled()` 变 `false`，`POST /credentials` 返回 `503 byok_disabled`，
   仓储层还有一道防御性报错。「存不了密文」绝不退化成「那就存明文」。
7. **不新建独立 crypto crate**：加密只有 `store::crypto` 一个调用方（写
   `provider_credentials` 的那条路径），`agent` / `gateway` 只认「密文 + nonce」
   这对字节。单独开 crate 会多一层版本与依赖边界却换不来复用；等真的出现第二个
   消费者（例如 S3 凭据、webhook secret）再拆。

## 后果

- 正面：数据库泄露 ≠ 用户 key 泄露；日志与 HTTP 响应路径上根本拿不到明文。
- 正面：没有主密钥时是明确的 503，运维一眼能看出「BYOK 没开」，而不是默默存了
  明文还以为开着。
- 正面：换算法或换格式只改 `crypto.rs`（与 AAD），`credentials` 仓储只认字节。
- 负面：主密钥是**单密钥**，M1 没有 KMS 集成也没有自动轮换；轮换要逐行解密再用
  新密钥重加密（`nonce` 按行存，所以能逐行做），目前是手工运维动作。
- 负面：主密钥丢了等于所有已存凭据作废（只能让用户重新填）。这是 AEAD 的必然
  代价，必须在部署文档里写清。
- 负面：`store::crypto` 与 `provider_credentials` 的语义耦合在 store 内部；将来
  拆 crate 时要连同 `credentials` 仓储一起评估。

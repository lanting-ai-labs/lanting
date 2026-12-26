# ADR 0012：客户端 OIDC、PKCE 与系统凭据库

## 状态

已采纳并实现（2026-12）。

## 决策

- 桌面端使用 Authorization Code + PKCE（S256），系统浏览器授权，loopback
  `http://127.0.0.1:<随机端口>/callback` 接收回调，符合 RFC 8252 §7.3。
- Web 由网关托管，使用同源 `/auth/callback`；iOS/Android 使用 app scheme
  `lanting://auth/callback`。回调校验 `state`、PKCE verifier 与 ID token `nonce`。
- `apps/client/ext/client-native` 是薄 nshm：
  - macOS 使用 Keychain Services；
  - Windows 使用 Credential Manager；
  - Linux 使用 Secret Service；
  - 提供一次性 loopback TCP listener。
- Web 不持久化 refresh token，只保留短期 access token；iOS/Android 当前退回
  NSH `Storage`，桌面 refresh token 进入系统凭据库。访问令牌的过期时间单独存于
  Storage，过期后用 refresh token 续期或在 Web 重新登录。
- 客户端从公开的 `GET /auth/config` 自动发现 issuer/client_id/scopes；设置面板
  只保留本机重定向地址等非密钥覆盖项。

## 后果

- 桌面 token 不再写入普通应用 Storage（仅兼容读取旧的 `auth.token`）。
- 修改原生 nshm 需要重新打包桌面 shell；纯 TSX 更新仍可走签名包 OTA。

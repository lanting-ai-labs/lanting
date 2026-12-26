# ADR 0012：客户端 OIDC、PKCE 与系统凭据库

## 状态

已采纳并实现（2026-12）。

## 决策

- 桌面端使用 Authorization Code + PKCE（S256），系统浏览器授权，loopback
  `http://127.0.0.1:<随机端口>/callback` 接收回调，符合 RFC 8252 §7.3。
- iOS/Android/Web 使用 app scheme `lanting://auth/callback`。回调校验 `state`、
  PKCE verifier 与 ID token `nonce`。
- `apps/client/ext/client-native` 是薄 nshm：
  - macOS 使用 Keychain Services；
  - Windows 使用 Credential Manager；
  - Linux 使用 Secret Service；
  - 提供一次性 loopback TCP listener。
- Web/iOS/Android 没有桌面系统凭据库时退回 NSH `Storage`；访问令牌的过期时间
  单独存于 Storage，过期后自动删除。
- OIDC issuer、client_id、redirect_uri 可在设置面板修改，默认 issuer 与 API
  同域，避免扩大 `capabilities.network.hosts`。

## 后果

- 桌面 token 不再写入普通应用 Storage（仅兼容读取旧的 `auth.token`）。
- 修改原生 nshm 需要重新打包桌面 shell；纯 TSX 更新仍可走签名包 OTA。

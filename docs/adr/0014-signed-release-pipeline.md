# ADR 0014：NSH 签名包与 OTA 发布

## 状态

已采纳并实现（2026-12）。

## 决策

- `scripts/bootstrap-release-keys.sh` 在仓库外生成 root/release 密钥并用
  `nsh certify` 签发 release certificate；证书覆盖主机 app id 与 skill UI
  extension id。私钥永不进入仓库。
- `scripts/build-client-release.sh` 使用 `nsh package` 生成各平台安装包：
  macOS `.app`/archive、Windows zip/MSIX、Linux `.deb`、Web 静态站点、iOS
  `.ipa`、Android `.apk`。
- 配置了 release key 时，脚本用 `nsh publish --extension` 生成
  `ai.lanting.skill-ui.nshpkg`，再用 `nsh update-manifest` 生成签名的
  `latest.json` 与 `.sig`。
- `.github/workflows/release-client.yml` 按 OS 拆分矩阵，签名材料由 GitHub
  Secrets 注入 `$RUNNER_TEMP`，构建后只上传 artifacts。
- `SHA256SUMS` 始终生成；可选 detached OpenSSL 签名用于不经过 NSH updater 的
  分发渠道。

## 后果

- 未配置密钥时只构建 unsigned artifacts，并在 stderr 明确告警。
- Store 上传（App Store / Play / Microsoft Store）仍由各商店凭据单独触发，
  不把商店账号塞进仓库。

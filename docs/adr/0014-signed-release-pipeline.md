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
- `.github/workflows/release-client.yml` 并行构建 Web、Linux、Windows、
  Android，并在单个 `macos-15-intel` job 中顺序构建 macOS universal 与 iOS；
  签名材料由 GitHub Secrets 注入 `$RUNNER_TEMP`，每个目标上传规范化命名的
  artifact，随后由 `finalize` job 生成一份跨平台 `latest.json`、应用
  `.nshpkg`、扩展 feed zip 和 `SHA256SUMS`，并创建/更新 GitHub Release。
  手动触发的 unsigned/ad-hoc 构建会作为 prerelease 发布。
- `scripts/finalize-client-release.sh` 负责汇总所有平台的安装包、桌面 OTA
  archive、iOS/Android 下载链接和应用代码包；`scripts/build-client-release.sh`
  支持 `LANTING_CLIENT_VERSION` / `LANTING_CLIENT_BUILD` 覆盖版本与 build，
  并使用统一的 `lanting-<version>-<os>-<arch>.*` 资产命名。CI 的 unsigned
  矩阵任务仍会注入 root/release 公钥，使安装包携带 updater 信任根。
- `SHA256SUMS` 始终生成；可选 detached OpenSSL 签名用于不经过 NSH updater 的
  分发渠道。

## 后果

- 未配置密钥且 `allow_unsigned=true` 时只构建 unsigned/ad-hoc artifacts，并在
  stderr 明确告警；缺少 NSH release key、iOS 签名或 Android AAB 时 GitHub
  Release 自动标记为 prerelease，配置齐全时发布正式版。
- 商店上传（App Store / Play / Microsoft Store）仍由各商店凭据单独触发，
  不把商店账号塞进仓库；`nsh publish ios|macos|android|windows` 可在发布后使用
  同一份安装包提交。

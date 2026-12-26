# ADR 0013：桌面串流与 WebCodecs/JPEG 回退

## 状态

已采纳并实现（2026-12）。

## 决策

- `images/computer-selkies` 固定 Selkies `2.3.1`（MPL-2.0），作为独立进程运行；
  镜像包含 Xvfb、GTK4 demo 和 `GSK_RENDERER=cairo`。
- 网关保留两个入口：
  - `/computers/{id}/stream`：鉴权后的 WebSocket 代理；
  - `/computers/{id}/desktop`：同一份播放页，Web 直接使用，桌面与移动端用 NSH
    `WebView` 嵌入。
- 播放页先探测 `VideoDecoder`：存在则选择 WebCodecs；不存在（包括 iOS < 16.4）
  则保留 JPEG 帧渲染。播放页支持 H.264 config/frame 二进制帧与 JPEG 文本/二进制
  帧，并通过首条控制消息告知 sidecar 所选模式。
- 浏览器能力白名单只允许 `api.lanting.example` 的 `network`、`openUrl` 和
  `webview`；Selkies 端口保持私网。

## 后果

- 真机验证仍需要实际 iOS/Android 设备或模拟器与 Selkies sidecar；代码与自动化
  回退测试不依赖这些硬件。

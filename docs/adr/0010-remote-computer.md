# ADR 0010：远程电脑建模成一等对象，容器运行时用 trait 隔离

- 状态：已采纳
- 日期：M3

## 背景

M3 引入云电脑：模型生成的代码与工具调用不能跑在服务端进程里，必须落到一台
远程电脑容器里执行，用户还要能通过终端连上去。围绕它要回答四个问题：

1. 云电脑在数据模型里是什么——某次 run 的临时附件，还是独立对象？
2. 容器怎么起、怎么停、怎么查状态——直接调 Docker API 还是隔一层？
3. 容器能不能当安全边界？
4. 终端怎么做——引入 xterm.js 之类的终端模拟器，还是自己传字节流？

## 决策

1. **远程电脑是一等对象**：`computers` 表（迁移 `0004_computers.sql`）一行
   一台，带 `tenant_id` / `space_id` / `owner_user_id`、生命周期状态
   `state ∈ {provisioning, ready, idle, suspended, destroyed}`、资源限额
   `cpu_limit` / `memory_mb`、持久卷 `volume_key` 与租约 `expires_at`。理由：
   - 电脑的生命周期比一次 run 长：用户先创建、连终端、断开、过一会儿再连；
     把状态挂在 run 上会让「run 结束了电脑还在不在」变得无法表达；
   - 配额按 space 计（`LANTING_MAX_COMPUTERS_PER_SPACE`，默认 2），只有独立
     对象才能直接 `COUNT(*)` 地计数；
   - 删除要**保留卷**并保持幂等：`DELETE /computers/{id}` 把行置为
     `destroyed` 而不是物理删除，重复删除是 no-op，卷键 `volume_key` 留在
     行上可审计；
   - 租户隔离沿用 0001/0002/0003 的同一套 RLS：`ENABLE` + `FORCE ROW LEVEL
     SECURITY` + `tenant_id = current_setting('app.tenant_id')::uuid` 策略，
     索引一律 `tenant_id` 前导。

2. **容器运行时藏在 `ComputerRuntime` trait 后面**：
   `start(spec) / stop(handle, keep_volume) / status(handle)` 三个方法。
   - 生产实现 `DockerRuntime` 用 `bollard`：非 root（`user = 1000:1000`）、
     只读 rootfs（`readonly_rootfs = true`）、`--network none`（出口由编排层
     注入白名单代理，容器本身没有网络接口）、cgroup 限额来自 `Spec`
     （`nano_cpus` / `memory` / `pids_limit`）、`cap_drop ALL` +
     `no-new-privileges`；
   - 测试实现 `MemoryRuntime` 只记录调用（start / stop / status），所以
     「创建→就绪、超配额、删除保留卷、空闲挂起、过期回收、重复 delete 幂等、
     非法迁移被拒」这些生命周期测试不需要 Docker daemon，在 CI 与开发机上
     都跑得动；
   - 持久化同样隔一层 `ComputerStore`：`PgComputerStore` 每次调用走
     `Store::begin_tenant`，单元测试用内存实现。将来换 Podman / Kubernetes
     只改 `ComputerRuntime` 的实现，状态机与配额不动。

3. **状态机集中在一处**：`provisioning → ready → idle → suspended →
   destroyed`，合法边只有
   `provisioning→{ready,destroyed}`、`ready→{idle,suspended,destroyed}`、
   `idle→{ready,suspended,destroyed}`、`suspended→{ready,destroyed}`；
   `destroyed` 是终态，不允许复活。非法迁移统一返回
   `ComputerError::IllegalTransition`，由网关映射成 409。`reap_expired(now)`
   负责租约回收：`expires_at <= now` 的置 `destroyed`（仍在运行则停容器、保留卷），
   `idle` 超过空闲阈值的置 `suspended`。

4. **容器不是安全边界**：`runc` 与宿主机共享内核，容器逃逸、侧信道与
   cgroup 配置失误都不是「非 root + 只读 rootfs」能兜住的。M3 的容器只是
   **抬高门槛**（非 root、只读 rootfs、无网络、限额、降权），真正把模型
   生成代码与宿主隔离开是 M7 的 microVM（每个电脑一个轻量虚拟机，独立
   内核）。在那之前，远程电脑只应部署在可信的编排环境里，不承诺对抗恶意
   代码的强隔离。

5. **终端走 PTY + WebSocket，不引入 xterm.js**：
   - `computerd`（跑在电脑容器里）用 `portable-pty` 起一个 PTY 会话，暴露
     `spawn(shell, cols, rows)` / `write(bytes)` / `resize(cols, rows)` /
     `kill()`，输出以**字节流**返回（不当作字符串，避免控制序列与跨读
     UTF-8 被截断）；shell 取 `$SHELL`，缺失或为空时回退 `/bin/sh`；
   - 网关 `GET /computers/{id}/terminal` 升级为 WebSocket 后**透传**帧，
     不做终端渲染：帧是极简 JSON 文本
     `{"type":"stdin"|"stdout"|"resize"|"exit", ...}`，`stdin` / `stdout`
     的字节用 base64 放进 `data`，`resize` 带 `cols` / `rows`（1..=1000
     校验），`exit` 带退出码；
   - 不在服务端或客户端塞一个终端模拟器：服务端只需字节流与尺寸，渲染
     （光标、颜色、回滚）是客户端的事，协议保持可跨 WebSocket 透传、可
     录制回放，也避免把 xterm.js 绑进三端同一份 TSX 的依赖面。
   - 鉴权用 `Authorization: Bearer` 或 `?token=`（浏览器 WebSocket 不能设
     请求头）；连接时先校验该 computer 属于当前租户（RLS 下查不到即 404），
     再校验 `WriteComputer` 权限，最后才升级。

## 后果

- 正面：电脑是独立对象，配额、回收、审计、幂等删除都有地方落；与其它表
  共享同一层 RLS 隔离。
- 正面：生命周期逻辑全部可在无 Docker 的机器上单测；Docker 细节收敛在
  `DockerRuntime` 一个文件里。
- 正面：终端协议小且自描述，网关只是转发，后续换传输（如内网隧道）不用
  改客户端语义。
- 负面：`computerd` 需要打进镜像（构建前先 `cargo build -p lanting-computerd
  --release` 并把 `computerd` 拷到 `images/computer/`），镜像构建多一步。
- 负面：`--network none` 意味着电脑默认完全离线，出口白名单代理必须由编排
  层提供，否则依赖网络的工具调用会失败。
- 负面：容器隔离强度有限（见决策 4），M7 换 microVM 前不能把不可信代码
  当作已被安全隔离。
- 负面：帧协议是 JSON + base64，比二进制帧多约 33% 的带宽；终端交互量下
  可以接受，后续如有需要可在同一 `type` 语义上换成二进制帧。

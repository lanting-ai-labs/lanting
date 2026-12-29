# ADR 0008：每日 run 配额（`LANTING_QUOTA_MAX_RUNS_PER_DAY`）

- 状态：已采纳
- 日期：M1

## 背景

M1 开始把模型调用记进 `usage_records`，下一步自然是「一个 space 一天能跑多少个
run」。没有上限时，一个泄漏的 dev token 或一个写错的客户端循环就能把部署级的
上游额度打光，而且只能事后从账单上发现。

配额口径常见三种做法：(a) 进程内计数器；(b) 独立的 Redis 计数；(c) 直接数
`usage_records`。前两种都要额外回答「今天从哪算起」「重启后计数怎么办」，而且
与真实的用量账本可能对不上。

## 决策

1. **口径就是账本本身**：今日已用 = `SELECT COUNT(DISTINCT run_id) FROM
   usage_records WHERE tenant_id = ? AND space_id = ? AND created_at >= ? AND
   created_at < ?`（`store::usage::count_runs`）。配额读的就是 `/usage` 求和读的
   同一张表，没有第二份计数，也就不存在「计数与账本不一致」。
2. **时间窗口是 UTC 日**：`Quota::day_window(now)` 给出 `[当日 00:00, 次日
   00:00)`，网关与 worker 共用这一个函数，两边对「今天」的理解永远一致。
3. **两道检查**：网关在 `POST /sessions/{id}/runs` 里、建 run 之前查，超限直接回
   `429 quota_exceeded`（客户端立刻知道原因，不用等 SSE）；worker 在 claim SQL
   内按候选 run 自己的 `space_id` 统计并过滤，超限 space 的 queued run 不会被领，
   也不会阻塞同租户其他 space 的队列。
4. **默认不限**：未设置或 `0` 表示不限，行为与 M0 完全一致；解析不了的字符串打
   一条 warning 后按不限处理，**不**让进程起不来。
5. **超限时拒绝新建，不打断在跑的**：已经在 streaming 的 run 跑完，只拦新的。
6. **接受短时间超出**：计数只统计**已落库**的 run —— `usage_records` 在 run 收尾
   时才写一行，正在 streaming 的 run 还不计入；再加上网关的 `COUNT` 与
   `INSERT runs` 不在同一把锁下，并发请求可能同时读到 `limit - 1`。于是高峰期
   当天的 run 数可以短暂超出上限，超出量约为并发在飞的 run 数。要做到严格不超，
   得在 `usage_records` 上做行锁或另加一张配额表，代价是每个 run 一次串行化写；
   对「防误用 / 防泄漏」这个目标并不划算。
7. **可选成员级配额**：`space_settings.member_run_quota_per_day` 使用同一账本按
   `runs.created_by_user_id` 过滤后计数；NULL 表示成员不限额。网关返回
   `429 member_quota_exceeded`，worker claim SQL 在空间配额之外再过滤单个成员，
   因此某个成员耗尽额度不会阻塞其他成员或空间中的 queued run。

## 后果

- 正面：口径单一，`/usage` 与配额永远对得上；运维可以直接用 SQL 复核。
- 正面：默认不限，老部署升级不需要改任何配置；网关的 429 带明确错误码
  `quota_exceeded`，客户端能给出可读提示。
- 正面：管理员可在空间总配额之外单独限制成员；两个维度同时生效，互不覆盖。
- 负面：`COUNT(DISTINCT run_id)` 走 `usage_records` 的
  `(tenant_id, space_id, created_at)` 索引，run 多的空间每天一次范围扫描；量级
  上来后需要预聚合或缓存。
- 负面：并发下允许短时间超出（见决策 6），所以它不是计费级硬上限；真正的账单
  护栏仍然要靠上游额度与告警。
- 负面：配额按 UTC 日切，不跟随用户本地时区；跨时区的用户会看到配额在「非本地
  午夜」重置。

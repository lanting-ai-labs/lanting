# ADR 0009：知识库混合检索（pgvector + Postgres 全文 + RRF）

- 状态：已采纳
- 日期：M2

## 背景

M2 要让 `GET /knowledge/search` 回答「哪几段文档和这个问题最相关」。可选的做法
有三类：

1. **只做向量检索**（pgvector 的 `<=>`）：语义召回好，但专有名词、错误码、函数
   名、条款编号这类**字面匹配**经常被稀释，而知识库里这类查询恰恰最多。
2. **只做全文检索**（Postgres `tsvector` / `tsquery`）：字面命中准，但同义改写
   （「怎么重置密码」对「修改登录口令」）就完全搜不到。
3. **两路都做，再把结果融合**：召回率最高，代价是要决定「怎么融合」以及
   「另一路挂了怎么办」。

另外要决定**检索放在哪**：独立的向量库（Qdrant / Milvus）或独立的全文引擎
（tantivy / Elasticsearch），还是继续用已经在跑的 Postgres。

## 决策

1. **两路都做**：`chunks.embedding`（`vector(1536)`，HNSW + `vector_cosine_ops`）
   负责语义路，`chunks.tsv`（生成列 `to_tsvector('english', content)`，GIN）负责
   字面路。两路各自取排名，不取原始分数。
2. **融合用 RRF（Reciprocal Rank Fusion），`k = 60`**：对两路候选按
   `SUM(1.0 / (60 + rank))` 求和，`rank` 是各路的 `ROW_NUMBER()`。选它而不是
   「分数加权求和」的原因是：余弦相似度与 `ts_rank_cd` 的分数**不在一个量纲
   上**，而且随语料漂移，任何固定权重都要靠调参；RRF 只用排名，天然对两路的
   分数分布免疫，`k = 60` 是论文里的经验值，也避免了「第一名独占」。
3. **融合在一条 SQL 里做**：两个 CTE（`semantic` / `fulltext`）各自 `ROW_NUMBER()`
   排名，外层 `GROUP BY chunk_id` 求和并按 `score` 倒序取 `top_k`。这样
   `tenant_id` / `space_id` / `collection_id` 过滤、`top_k` 截断、RLS 都只有一处
   （`lanting_knowledge::HYBRID_SEARCH_SQL`，静态断言测试守着关键片段）。
4. **继续用 Postgres，先不引入 Qdrant / tantivy**：pgvector 的向量与业务数据同
   库同事务，直接继承 M0 的 RLS 租户隔离（ADR 0002）——换独立向量库就要重做
   一遍「租户过滤不能漏」的证明，还要多一套备份、监控、连接池与一致性方案。
   在 M2 的数据量（单 space 几万段文本）下，HNSW + GIN 的延迟完全够用。
5. **嵌入不可用时降级而不是失败**：`chunks.embedding` 允许 NULL；`$3::vector IS
   NOT NULL` 时才把 `semantic` CTE 并进 RRF。网关没有 `LANTING_OPENAI_API_KEY`
   或查询嵌入失败时只跑全文路，接口照常 200。
6. **摄取失败要留痕**：嵌入服务不可用时文档仍入库，只是停在 `failed` 并把原因
   写进 `documents.error`（截断到 500 字），而不是让 `POST /documents` 直接失败
   ——上传是用户动作，摄取是后台动作，两者的失败要分开表达。
7. **维度写死在迁移里**：`vector(1536)` 是列类型的一部分，`LANTING_EMBEDDING_DIM`
   （缺省 1536）与 `LANTING_EMBEDDING_MODEL`（缺省 `text-embedding-3-small`）在
   worker 与网关启动时都会与它比对，不一致打 `warn` 日志。

## 后果

- 正面：语义改写与字面精确命中都能召回，且融合不需要任何分数标定。
- 正面：一套数据库、一套 RLS、一套备份；`chunks` 的租户隔离与业务表完全一致。
- 正面：嵌入服务挂掉时系统降级为全文检索，接口不 500；文档状态里能看出失败原因。
- 负面：**`vector(1536)` 是写死在迁移里的维度耦合**。换模型（比如 3072 维的
  `text-embedding-3-large` 或 768 维的本地模型）必须新增一次迁移去改列类型、
  重建 HNSW 索引，并重算全部历史 `chunks.embedding`；维度不一致的行既写不进
  也搜不到。这是「同库同事务」换来的代价，等真正需要多模型共存时，正确的做法
  是再加一列 `embedding_<dim>`（或一张 `chunk_embeddings` 子表），而不是继续加宽
  这一列。
- 负面：HNSW 与 GIN 都是**单列索引**，`tenant_id` / `space_id` 的过滤发生在索引
  之后（Postgres 的「过滤后置」），租户数据量悬殊时 HNSW 的 `ef_search` 可能被
  别的租户的行挤占。当前靠 `chunks_tenant_document_chunk_key` 与
  `tenant_id` 前导列的部分索引缓解；量级上来后需要分区或按租户分索引。
- 负面：`to_tsvector('english', …)` 是英文词干，中文文档的全文路命中率有限
  （中文按整段成词，`websearch_to_tsquery` 分词也按空格）。M2 先接受这一点：
  中文内容靠语义路召回；要真正解决得引入中文分词（`zhparser` / `pg_bigm`）或
  独立全文引擎。
- 负面：`tsv` 是生成列，正文一旦写入就不能只更新 `content` 而不重算索引；
  这正好符合「chunk 是不可变单元」的假设，但改文档只能删了重来（`DELETE
  /documents/{id}` + 重新上传）。
- 负面：RRF 只输出排名分（`score` 上限约 2/61），不能当「置信度」解释；客户端
  不应把它当百分比展示。

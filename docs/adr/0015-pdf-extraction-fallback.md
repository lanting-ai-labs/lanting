# ADR 0015：PDF 提取采用 Poppler 优先、启发式回退

## 状态

已采纳并实现（2026-12）。

## 决策

- 生产 worker 镜像优先调用 `pdftotext -layout - -`，输入通过 stdin 传递，
  不落临时文件、不经过 shell，输出上限为 64 MiB。
- 如果 worker 环境没有 Poppler，或提取失败，则回退到仓库内的有界 PDF
  string/FlateDecode 解析器，保证最小开发环境仍可工作。
- DOCX/PPTX/XLSX 继续使用 ZIP + XML 结构提取；所有入口受 32 MiB 原始文件上限
  约束。

## 后果

- 当前没有引入 `kreuzberg`/`pdfium-render` 依赖，避免离线构建和 native 库
  版本风险；Poppler 提供高保真文本与版式顺序。需要精确坐标或渲染时，可在
  ingest 层增加 pdfium adapter，而不改变 `extract_text` 接口。

# 变更记录

## 0.1.0 — Phase 1

### 新增

- 建立 Cargo workspace、固定 GNU 工具链、构建目录与测试别名。
- `vhe-text`：5x7 位图字体、`FontMetrics`、固定字宽度量。
- `vhe-html`：HTML Tokenizer、基础 Tree Builder、arena DOM。
- `vhe-css`：CSS Tokenizer、样式表/声明解析、选择器模型、at-rule 跳过计数。
- `vhe-style`：UA 样式表、层叠排序、计算样式、颜色/长度解析、presentational
  hints。
- `vhe-layout`：盒模型、基础块布局、基础行内行框、装饰矩形、`img` 原子盒。
- `vhe-paint`：显示列表（FillRect/FillText/ImagePlaceholder）、RGB CPU 光栅、
  alpha 混合、FNV-1a 校验和、PPM 输出。
- 主包 `vantheor-browser`：`render_source` 管线与 CLI（参数、统计、dump、PPM）。
- `fixtures/minimal.html`：覆盖文本、标题、段落、行内、链接、图片占位、块几何。
- 集成测试：渲染端到端、确定性校验、PPM 头、扩展 fixture 加载。
- `vhe-ext`：Manifest V3 模型、扩展 ID（自研 SHA-256）、权限与 host 匹配、
  `chrome.*` 分发（仅 `storage.local` 实现）、JSON IPC、扩展宿主与执行上下文
  隔离模型、content script 注入门控。
- `extensions/hello-vantheor`：最小扩展 fixture。
- 文档：README、ARCHITECTURE、ROADMAP、DEPENDENCIES、THIRD_PARTY_AUDIT、
  COMPATIBILITY、CONTRIBUTING、ADR 机制。

### 已知限制

见 `COMPATIBILITY.md`。核心未完成：JavaScript 引擎、真实 OS 桌面集成、
网络、持久化存储、浏览器 UI、扩展脚本执行。

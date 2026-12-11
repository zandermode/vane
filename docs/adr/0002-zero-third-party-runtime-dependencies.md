# 0002. 零第三方运行时依赖

- 状态：已接受
- 日期：2026-12-07
- 相关：DEPENDENCIES.md、THIRD_PARTY_AUDIT.md、CONTRIBUTING.md

## 背景

任务书要求从零自研，禁止 Chromium/Blink/WebKit/Gecko/Servo、V8/SpiderMonkey/
JSCore/QuickJS/Boa、CEF/Electron/WebView/QtWebEngine，并强调不得伪装。

## 决策

Phase 1 采用 **零第三方运行时 crate**：

- JSON 解析、SHA-256、位图字体、栅格化全部自研；
- crate 之间仅用内部路径依赖；
- 不引入 serde 等通用库以降低审计面与供应链风险；
- 通用基础设施若确需引入，必须先 ADR 并登记 `THIRD_PARTY_AUDIT.md`。

## 后果

- 正面：依赖图最小、可审计、无禁止引擎风险、构建确定。
- 负面：需自行维护 JSON/SHA-256 等实现；性能与覆盖面有限。
- 后续：Phase 2 若引入字体轮廓解析，Phase 5 若引入 TLS，需新增 ADR 与审计。

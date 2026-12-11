# 第三方与复用代码审计

## 结论

截至 Phase 1：**无第三方运行时依赖**，未复制任何被禁止引擎（Chromium/Blink、
WebKit、Gecko、Servo、V8、SpiderMonkey、JSCore、QuickJS、Boa、CEF、Electron、
WebView、QtWebEngine）的源码或二进制。

## 逐项审计

| 组件 | 来源 | 说明 | 状态 |
| --- | --- | --- | --- |
| 5x7 位图字体 `vhe-text` | 自研，字形表参考 Vantheor OS 内核 `gfx/font.rs` | 同一项目内的复用，不涉及外部许可证；仅覆盖 ASCII 32–95，小写折叠为大写 | 已审计 |
| SHA-256 `vhe-ext/src/id.rs` | 自研 | 按 FIPS 180-4 标准实现，仅用于派生扩展 ID；单测覆盖已知向量 | 已审计 |
| JSON 解析 `vhe-ext/src/json.rs` | 自研 | 仅覆盖清单与 IPC 所需子集，非通用库 | 已审计 |
| 位图栅格化 `vhe-paint` | 自研 | RGB888、alpha 混合、裁剪、PPM 输出 | 已审计 |
| CSS/HTML 解析 | 自研 | 子集实现，未参考被禁止引擎源码 | 已审计 |

## 复用 OS 代码

- 字体字形表与 Vantheor OS 内核共享同一套 5x7 点阵，以保证主机测试渲染与 OS
  桌面文本一致。该表已在 `vhe-text` 中重新实现为公有 API，未直接依赖内核 crate。

## 引入新基础设施的流程

若未来需要引入压缩（如 zlib/Brotli）、完整字体整形（如 HarfBuzz 替代）或
TLS 库，必须：

1. 先提交 ADR，说明许可证与安全影响；
2. 在本文件登记来源、版本、许可证、审计结论；
3. 确认未触碰禁止引擎清单。

## 待办

- Phase 2 若引入 TrueType/OpenType 轮廓解析，需新增审计条目。
- Phase 5 若引入 TLS，需单独安全审计。

# 依赖清单

## 运行时依赖

Vantheor Browser 当前 **没有任何第三方运行时 crate**。全部代码为自研，crate
之间仅通过内部路径依赖连接。

| crate | 依赖 |
| --- | --- |
| `vantheor-browser`（主包） | vhe-text, vhe-html, vhe-css, vhe-style, vhe-layout, vhe-paint |
| `vhe-text` | 无 |
| `vhe-html` | 无 |
| `vhe-css` | 无 |
| `vhe-style` | vhe-css, vhe-html |
| `vhe-layout` | vhe-html, vhe-style, vhe-text |
| `vhe-paint` | vhe-layout, vhe-style, vhe-text |
| `vhe-ext` | 无 |

Vane 使用的 Vantheor OS 共享组件随仓库提供，见 [shared/](shared/)。

开发依赖（dev-dependencies）同样只引用内部 crate：

- `vantheor-browser` 的集成测试使用 `vhe-ext`、`vhe-text`。
- `vhe-paint` 的测试使用 `vhe-css`、`vhe-html`。

## 工具链

- 项目默认使用 Rust stable。Windows 发布版使用 `stable-x86_64-pc-windows-gnu` 工具链。
- 构建产物默认存入 `target/`。如果 MinGW 无法链接含非 ASCII 字符的路径，可把 `CARGO_TARGET_DIR` 设为纯 ASCII 路径。

## 依赖变更规则

1. 新增任何第三方依赖必须先写 ADR，说明用途、许可证、维护状态与替代方案。
2. 禁止引入下列实现或其中代码：Chromium/Blink、WebKit、Gecko、Servo、V8、
   SpiderMonkey、JSCore、QuickJS、Boa、CEF、Electron、WebView、QtWebEngine。
3. 允许通用密码学/压缩/字体/Unicode 基础设施，但必须审计并登记到
   `THIRD_PARTY_AUDIT.md`。当前这些能力（SHA-256、位图字体）均为自研，未引入
   外部实现。

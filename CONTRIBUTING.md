# 贡献约定

## 硬性禁止

不得引入或复制以下实现（源码或二进制）：

- 浏览器内核：Chromium、Blink、WebKit、Gecko、Servo
- JavaScript 引擎：V8、SpiderMonkey、JSCore、QuickJS、Boa
- 应用框架：CEF、Electron、WebView、QtWebEngine

不得：
- 用空函数或映射伪装已实现功能；
- 把 Mock 或 Host 测试后端描述为真实 OS 集成；
- 在任何新文件、界面、日志、文档、包名、标识中使用 `NOVA` 命名，统一使用
  `Vantheor`。

允许：通用密码学/压缩/字体/Unicode 基础设施，但必须审计并登记到
`THIRD_PARTY_AUDIT.md`；允许把 WPT、Test262 作为测试目标（不作为实现来源）。

## 语言

- 代码与代码注释：英文。
- 提交说明和开发文档可使用中英文。面向用户的 README 同步维护中英文。

## 变更流程

1. 结构性或依赖相关变更先写 ADR（见 `docs/adr/`）。
2. 每个 crate 的改动必须保持 `cargo test --workspace` 全绿。
3. 状态标注必须真实：新增能力同步更新 `COMPATIBILITY.md` 与 `CHANGELOG.md`。
4. 提交前运行：

```powershell
cargo +stable-x86_64-pc-windows-gnu test --workspace --locked
cargo +stable-x86_64-pc-windows-gnu clippy --workspace --all-targets --locked
```

## 目录约定

- 渲染管线 crate 以 `vhe-` 前缀命名（Vantheor Web Engine）。
- 扩展平台独立为 `vhe-ext`。
- 主包 CLI 与管线在 `src/`，集成测试在 `tests/`，页面 fixture 在
  `fixtures/`，扩展示例在 `extensions/`。

## 提交信息

使用简短祈使句说明改动与影响面，例如：

```
vhe-layout: add percentage height approximation
vhe-ext: implement storage.local.clear
docs: record Phase 1 limitations
```

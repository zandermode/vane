# Vane 浏览器

[English](README.md) · [项目官网](https://vane.tianchengchuangxing.com/zh/) · [GitHub 发布页](https://github.com/2237915709ztq-cmyk/vane/releases) · [微信交流群](#加入交流群)

Vane 是 Vantheor OS 项目用 Rust 编写的实验性浏览器与网页引擎。它把网页绘制的中间过程呈现出来。同一份本地 HTML 可以在 Windows 原生窗口里显示，也可以通过命令行查看文档树、绘制指令，或把最终像素导出为一张图。

你可以先改一下随附页面的高亮颜色，再渲染一次。终端会列出元素数、CSS 规则数、行框数、绘制指令数和画面校验值，便于比较修改前后的结果。

![Vane 渲染随发布包附带的本地 HTML 示例](docs/rendering-preview.png)

## 在 Windows 上试用

1. 下载并解压 [Vane 0.1.0 Windows x86-64 版](https://github.com/2237915709ztq-cmyk/vane/releases/download/v0.1.0/vane-windows-x86_64.zip)。
2. 在包含 `vantheor-browser.exe` 的目录打开 PowerShell，运行随附的 HTML 示例。

```powershell
.\vantheor-browser.exe --page fixtures/minimal.html --out vane-preview.ppm --viewport 800x600 --dump-dom --dump-commands
```

Vane 会在解压目录生成 `vane-preview.ppm`，并在终端打印 DOM 树和绘制指令。如需在 Win32 窗口里查看页面，运行下面的命令。

```powershell
.\vantheor-browser.exe --page fixtures/minimal.html --window
```

按 F5 重新渲染，按 Esc 关闭窗口。添加 `--gpu` 可请求 Direct3D 11 呈现。

## 引擎怎样把源码变成画面

1. **解析网页。** `vhe-html` 将源码转换为 DOM 树。计算样式之前，`vhe-js` 的树遍历解释器可以在这棵树上执行受支持的内联 JavaScript。
2. **计算样式和布局。** `vhe-css` 解析 CSS 规则，`vhe-style` 按层叠规则确定样式，`vhe-layout` 计算块盒尺寸与位置，并给行内内容换行。
3. **绘制画面。** `vhe-paint` 按顺序列出填充矩形、绘制文字等操作，再用 CPU 光栅化。命令行可以将像素保存为 PPM 图片，`vhe-shell` 可以在 Win32 窗口呈现这张画面。
4. **运行扩展。** `vhe-ext` 读取 Manifest V3 清单、检查扩展权限，并在独立的解释器上下文中执行受支持的内容脚本。当前实现了扩展本地存储和运行时消息等部分接口。

数据如何在模块之间流转，见[架构说明](ARCHITECTURE.md)。已覆盖的语法及接口见[兼容性矩阵](COMPATIBILITY.md)。

## 预览版状态

| 领域 | 当前范围 |
| --- | --- |
| 网页加载 | 支持本地 HTML 和明文 HTTP/1.1 网页，HTTPS 和 HTTP/2 尚未支持。 |
| 标准覆盖 | HTML、CSS、JavaScript、DOM 事件和 Manifest V3 扩展目前均为子集实现。 |
| Windows 外壳 | Win32 窗口可以显示页面，原生界面中的地址栏和标签点击交互仍待接入。 |
| Vantheor OS | 帧格式已通过合成器集成测试。浏览器作为 Vantheor OS 用户态进程运行仍在计划中。 |

## 从源码构建

先通过 rustup 安装 Rust。Windows 版已通过 x86-64 GNU 工具链构建和测试。

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu build --release --locked
cargo +stable-x86_64-pc-windows-gnu test --workspace --locked
```

如果 MinGW 无法链接含非 ASCII 字符的路径，请使用纯 ASCII 路径检出仓库，或将 `CARGO_TARGET_DIR` 设为纯 ASCII 路径。仓库的 [shared/](shared/) 目录包含构建所需的 Vantheor OS 共享组件。

- [依赖清单](DEPENDENCIES.md)

## 反馈与贡献

通过 [GitHub Issues](https://github.com/2237915709ztq-cmyk/vane/issues/new/choose) 报告问题或提出功能建议。修改代码或文档前，可查看[贡献约定](CONTRIBUTING.md)。计划中的工作见[路线图](ROADMAP.md)。

## 加入交流群

用微信扫描二维码，即可加入 Vantheor OS 交流群，讨论 Vantheor OS、Vane 和爻言。

![Vantheor OS 微信交流群二维码](docs/community-wechat.png)

本期二维码在 2026 年 12 月 18 日前有效。

## 许可证

[Apache License 2.0](LICENSE)。

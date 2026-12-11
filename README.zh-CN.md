# Vane 浏览器

[English](README.md) · [项目官网](https://vane.tianchengchuangxing.com/zh/) · [GitHub 发布页](https://github.com/2237915709ztq-cmyk/vane/releases) · [微信交流群](#加入交流群)

Vane 是 Vantheor OS 项目的实验性浏览器，开发时名为 Vantheor Browser，浏览器和渲染引擎均使用 Rust 编写。Windows 预览版可以打开本地 HTML 和普通 HTTP 页面，在 Win32 窗口中呈现，或将软件渲染的结果导出为 PPM 图片。

## 下载与运行

1. 下载 [Vane 0.1.0 Windows x86-64 版](https://github.com/2237915709ztq-cmyk/vane/releases/download/v0.1.0/vane-windows-x86_64.zip)，然后解压。
2. 在解压后的目录打开 PowerShell，运行随附示例。

```powershell
.\vantheor-browser.exe --page fixtures/minimal.html --window
```

按 F5 重新渲染，按 Esc 关闭窗口。添加 `--gpu` 可启用 Direct3D 11 呈现。

如需直接导出示例页面的 PPM 图像，可以运行：

```powershell
.\vantheor-browser.exe --page fixtures/minimal.html --out render.ppm --viewport 800x600
```

## 当前能力

- 实现了 HTML、CSS、JavaScript、DOM 事件和 Manifest V3 扩展的部分功能。
- 渲染引擎包括保留式渲染、增量布局与绘制、软件光栅化，以及 Windows 下可选的 Direct3D 11 呈现。
- HTTP/1.1 客户端可用于基础浏览实验，目前尚未支持 HTTPS 和 HTTP/2。
- 已通过与 Vantheor OS 合成器的帧协议集成测试。完整浏览器引擎目前仍运行在宿主系统，尚未作为 Vantheor OS 用户态进程运行。

具体的 API 和渲染范围见 [兼容性矩阵](COMPATIBILITY.md)。

## 从源码构建

先通过 rustup 安装 Rust。Windows 版已通过 x86-64 GNU 工具链构建和测试。

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu build --release --locked
cargo +stable-x86_64-pc-windows-gnu test --workspace --locked
```

如果 MinGW 无法链接含非 ASCII 字符的路径，请使用纯 ASCII 路径检出仓库，或将 `CARGO_TARGET_DIR` 设为纯 ASCII 路径。仓库的 [shared/](shared/) 目录包含构建所需的 Vantheor OS 共享组件。

- [架构说明](ARCHITECTURE.md)
- [依赖清单](DEPENDENCIES.md)

## 反馈与贡献

通过 [GitHub Issues](https://github.com/2237915709ztq-cmyk/vane/issues/new/choose) 报告问题或提出功能建议。修改代码或文档前，可查看[贡献约定](CONTRIBUTING.md)。计划中的工作见[路线图](ROADMAP.md)。

## 加入交流群

用微信扫描二维码，即可加入 Vantheor OS 交流群，讨论 Vantheor OS、Vane 和爻言。

![Vantheor OS 微信交流群二维码](docs/community-wechat.png)

本期二维码在 2026 年 12 月 18 日前有效。

## 许可证

[Apache License 2.0](LICENSE)。

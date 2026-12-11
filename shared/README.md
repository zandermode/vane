# Shared Vantheor OS components

[简体中文](#vantheor-os-共享组件)

This directory contains the Vantheor OS components used by Vane. The initial copies come from the corresponding source directories in the Vantheor OS project.

| Directory | Role in Vane |
| --- | --- |
| `ed25519` | Extension signature verification |
| `ipc` | Operating system IPC frame transport |
| `vantheorfs` | Reading and writing Vantheor FS volumes |
| `compositor` | Verifying the compositor frame protocol in integration tests |

When the shared protocol or filesystem changes, update the relevant copies from Vantheor OS and run `cargo test --workspace --locked`.

## Vantheor OS 共享组件

这里保存 Vane 所用的 Vantheor OS 组件。初始副本取自 Vantheor OS 项目中对应的源码目录。

| 目录 | Vane 中的用途 |
| --- | --- |
| `ed25519` | 扩展签名验证 |
| `ipc` | 操作系统的 IPC 帧传输 |
| `vantheorfs` | 读取和写入 Vantheor FS 卷 |
| `compositor` | 在集成测试中验证合成器帧协议 |

共享协议或文件系统发生变化时，从 Vantheor OS 同步相关副本并运行 `cargo test --workspace --locked`。

# 0001. Phase 1 范围与 Host CPU 测试后端边界

- 状态：已接受
- 日期：2026-12-07
- 相关：ARCHITECTURE.md、COMPATIBILITY.md

## 背景

Vantheor OS 现有能力尚不足以承载浏览器帧输出：

- IPC 为固定队列，单消息上限 64 字节；
- VFS 为内存文件系统，单文件上限 4096 字节，不持久；
- Graphics 为单帧软件合成器，仅支持增量重绘；
- Network 仅有 PCI 设备计数，无协议栈。

任务书同时要求 Phase 1 先落地最小渲染管线并编译、测试、运行。

## 决策

Phase 1 只在 **Host（开发机）CPU 测试后端**上实现并验证渲染管线：

- HTML/CSS/DOM/布局/绘制/PPM 全链路在 Host 上运行与测试；
- 不声称浏览器已原生运行于 Vantheor OS 桌面；
- 不以 Mock 冒充 OS 集成；
- 扩展平台只交付模型层（Manifest V3、权限、IPC、storage.local），不执行脚本。

## 后果

- 正面：可在真实 OS 能力就绪前，稳定迭代引擎核心并用确定性测试守护。
- 负面：桌面集成、网络、持久化、脚本执行均未实现，需后续 Phase 补齐。
- 后续：Phase 9 负责真实窗口表面/输入/合成对接；Phase 5/6 负责网络与存储；
  Phase 3/8 负责 JS 引擎与扩展运行时。

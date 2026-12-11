# 路线图

以 txt 任务书中的 Phase 0–10 为骨架。每一阶段都必须有可编译、可测试的真实
产物；未完成的能力必须如实标注。

## Phase 0 — 仓库与约束（已完成）

- 建立 Cargo workspace、工具链固定、禁止依赖扫描规则。
- 文档与 ADR 机制。

## Phase 1 — 最小渲染管线（已完成，Host CPU 测试后端）

- HTML Tokenizer / Tree Builder / DOM。
- CSS Tokenizer / Parser / 选择器 / 层叠。
- 盒模型、基础块布局、基础行内布局。
- 绘制指令、CPU 光栅（PPM + 校验和）。
- 单元测试 + 端到端集成测试 + 最小测试页面。
- 扩展平台的模型层（Manifest V3、权限、IPC、storage.local、fixture）。

**Phase 1 结束时未完成**（后续阶段已逐步补齐）：JavaScript 引擎、真实 OS 桌面
集成、网络、持久化存储、浏览器 UI、扩展脚本执行。

## Phase 2 — 样式与布局扩展（已完成）

- 完成：垂直 margin 折叠、float、`inline-block` 完整支持、定位（relative/absolute）。
- 完成：Flexbox 子集（单行 row/column、justify-content、align-items、
  flex-grow/shrink/basis 与 `flex` 简写）。
- 完成：`opacity` 与 `transform` 的 translate/scale 基础形态（绘制阶段应用）。
- 完成：表格布局子集（`display: table/table-row/table-cell`，auto 列宽简单情形）。
- 完成：TrueType/OpenType 轮廓加载与栅格化（`glyf` 轮廓、cmap format 4/12），
  作为绘制主路径，无可用字体时回退 5x7 位图。

## Phase 3 — 自研 JavaScript 引擎（最小闭环已完成，持续扩展）

- 完成：词法分析、递归下降语法分析、AST、树遍历解释器。
- 完成：变量、运算符与优先级、条件/循环、函数与闭包/递归、异常
  （`throw`/`try`/`catch`/`finally`）、数组与对象字面量、成员/调用表达式。
- 完成：最小内建（`console.log`、`Math`、`String`/`Number`/`Boolean`、
  `parseInt`/`isNaN`/`Object.keys`、数组与字符串常用方法）。
- 完成：`vhe-js` crate 单元测试（词法/语法/值模型/解释器/Engine 门面）。
- 未完成：原型链、`class`、箭头函数、模板字面量、解构、展开、getter/setter、
  正则、`new`、生成器/`async`、严格模式。
- 未完成：`Promise` 与事件循环、模块系统、BOM 绑定（`window.location`、
  `history`、定时器语义等）。
- 未完成：字节码与 JIT 评估；Test262 尚未运行，未作为当前验收门槛。
- 完成：页面脚本执行已通过 Phase 4 的 `render_source_with_scripts` 接入。

## Phase 4 — DOM/JS 绑定与事件（最小闭环已完成，持续扩展）

- 完成：`document`（`getElementById`、`createElement`、`createTextNode`、
  `querySelector`/`querySelectorAll`，支持标签、`#id`、`.class`、`*`、
  后代组合符与逗号分组）。
- 完成：节点操作（`appendChild`/`removeChild`/`remove`）、`textContent`、
  `setAttribute`/`getAttribute`/`removeAttribute`/`hasAttribute`、
  `id`/`className`/`value`、`children`/`childNodes`/`firstChild`/`parentNode`。
- 完成：事件模型（`addEventListener`/`removeEventListener`/`dispatchEvent`/
  `click`），支持冒泡、`preventDefault`、`stopPropagation`。
- 完成：`requestAnimationFrame`/`cancelAnimationFrame` 队列（宿主调用
  `Engine::run_animation_frames` 刷新）；DOM 变更设置 dirty 标记
  （`Engine::take_dirty`）。
- 完成：渲染管线接入：`render_source_with_scripts` 在样式级联前按文档顺序执行
  内联 `<script>`，变更后的 DOM 参与样式/布局/绘制；脚本错误记录而不中断渲染。
- 未完成：`innerHTML`、`classList`、`style`、`insertBefore`/`replaceChild`、
  `DocumentFragment`、Shadow DOM、`MutationObserver`。
- 完成：增量样式/布局：DOM 变更标记脏节点，`restyle_roots` 只重算脏子树，
  `relayout_dirty` 把脏节点上升到最近 in-flow 块重排并逐级更新外高；
  `RenderSession` 保留 DOM/样式/布局，`refresh()` 走增量路径并返回统计。
- 未完成：真正的逐帧调度与光栅增量；`refresh()` 后仍重建整帧绘制指令并全量
  光栅。

## Phase 5 — 网络（HTTP/1.1 已完成，TLS/HTTP/2 未实现）

- 完成：`vhe-net` 零依赖 URL 解析（绝对/相对解析、点段归一化、IPv6 字面量、
  默认端口、Host 头与请求目标）。
- 完成：HTTP/1.1 请求序列化；响应状态行/头部解析、1xx 跳过、
  `Content-Length` / `chunked`（含 trailer）/ 读到关闭、`HEAD`/204/304 无正文。
- 完成：真实 `TcpStream` 客户端、超时、301/302/303/307/308 重定向与
  `max_redirects`、头部/正文大小上限；CLI `--page http://...` 抓取后渲染。
- 未完成：TLS/HTTPS（`https://` 返回 `TlsUnsupported`）、HTTP/2、连接复用与
  异步连接池、Cookie/缓存/代理/压缩；页面脚本尚无 `fetch`/XHR。
- 未完成：与 OS 网络子系统的真实协议栈对齐（OS 侧当前仍只有「仅 PCI 计数」的
  网络状态模型）。

## Phase 6 — 存储与缓存（已完成子集）

- 完成：`vhe-store` 的 RFC 6265 子集 CookieJar（Domain/Path/Secure/HttpOnly/
  Max-Age/Expires 解析，域匹配拒绝外域 Cookie），tab 分隔文件持久化。
- 完成：HTTP 缓存（`Cache-Control: max-age/no-cache/no-store`、ETag 与
  Last-Modified 校验、304 复用并合并头部），`<fnv64>.meta/.body` 文件持久化。
- 完成：按 origin 的持久化 key-value（`storage.tsv`）与 `Session`
  （Client + CookieJar + HttpCache 组合，自动附加 Cookie/校验头并应用
  `Set-Cookie`）；CLI 新增 `--profile <dir>` 读写 Cookie 与缓存。
- 完成：扩展 `storage.local` 的 JSON 序列化与文件持久化
  （`to_json`/`from_json`/`save`/`load`）。
- 未完成：完整 IndexedDB API（当前仅有 KV 基座）、`storage.local` 由
  `ExtensionHost` 自动落盘、Cookie 的 `SameSite` 语义、磁盘配额与淘汰策略。
- 完成：与 OS VFS 对接：`vhe-store::VfsVolume` 以宿主文件为 `BlockDevice`，
  挂载 `vantheor-fs` 的真实 VANTHEOR FS 镜像（512 B 扇区、32 字符名、4 KiB
  文件），CLI `--vfs <image>` 将 Cookie 读写落入该卷。

## Phase 7 — 浏览器 UI（模型与外壳渲染已完成，原生窗口未接入）

- 完成：`vhe-ui` 标签模型（新开/关闭/激活/循环切换，关闭活动标签后选择邻接标签）。
- 完成：每标签独立导航历史（前进/后退、回到后退再导航截断前进项、重复导航
  去重）。
- 完成：地址栏编辑（光标插入/删除/左右移动）与输入解析（绝对 URL、主机名补
  `http://`、其余按搜索模板百分号编码）。
- 完成：书签（按 URL 去重、文件持久化）、下载管理模型（进度/完成/失败/
  清理）、设置项（主页/搜索模板/下载目录/JS/图片开关，文件持久化）。
- 完成：`shell::render` 生成可由自研渲染器绘制的浏览器外壳 HTML（标签栏、
  Back/Forward/Reload、地址栏、书签栏、下载状态、页面标题区）；CLI `--dump-ui`
  输出该 HTML。
- 未完成：原生窗口与系统标题栏、真实鼠标/键盘事件接线、拖拽标签、右键菜单、
  下载的真实文件传输（当前只有状态模型）、设置面板的交互渲染。

## Phase 8 — 扩展运行时（已完成子集）

- 完成：Service Worker 与 Content Script 在自研 `vhe-js` 引擎上真实执行；
  每个扩展 + 每种上下文各自独立 `Engine`，全局环境不共享。
- 完成：注入 `chrome` shim，通过 `__vheHost` 原生桥接到真实 `dispatch`；
  `storage.local.get/set/remove/clear` 走权限校验与扩展自身存储。
- 完成：Content Script 可绑定页面 DOM（`run_script_with_document`），直接
  读写真实 `vhe-html` arena。
- 完成：`ExtensionHost::with_profile` 在加载时读取、API 调用成功后立即落盘
  扩展存储（`<profile>/extensions/<id>/storage.json`）。
- 完成：扩展包安装/卸载/列表：安装先落到临时目录再原子改名为
  `<root>/<id>/<version>/`，`installed.tsv` 记录台账；包摘要为按路径排序的
  `"{path}\t{sha256}"` 表的 SHA-256，`META-INF/signature` 携带 Ed25519 公钥与
  签名，经 `--trusted-key` 传入的信任列表校验；未签名包仅在 `--allow-unpacked`
  下安装。CLI 提供 `--install-extension`、`--uninstall-extension`、
  `--list-extensions`。
- 完成：`chrome.runtime.id/getManifest/getURL`、`chrome.tabs.query/create/
  update/remove`（宿主注入的标签表）、`chrome.alarms.create/clear/getAll/
  clearAll`（宿主时钟驱动 `tick_alarms` 派发 `__vheAlarm`）。
- 完成：回调式 API：shim 的 `storage`/`tabs`/`alarms`/`runtime`/`scripting`
  方法接受尾随 callback 并同步回填结果。
- 完成：消息总线：`runtime.sendMessage` 入队，宿主 `pump_messages` 以
  `__vheDispatchMessage` 投递到 `runtime.onMessage` 监听器；无事件循环，需宿主
  显式泵送；广播包含发送方，定向消息只投递给目标扩展。
- 完成：`chrome.scripting.executeScript` 宿主分发：按 tabId 找到真实页面
  `Document`，在共享扩展 storage/权限的隔离 `Engine` 中执行包内 `files`
  （拒绝绝对路径与 `..`，单文件上限 4 MiB）；`func`/`world` 等未实现。
- 完成：更新检测：`compare_versions` / `latest_installed` / `available_update`
  比较点分数字版本并报告可升级的新版本；自动下载/安装未实现。
- 完成：promise 化 API（无 callback 时返回 `Promise`，微任务结算；有 callback
  时同步回填）；`runtime.connect` 消息端口（`vhe-port-N`/`vhe-peer-N` 配对）；
  service worker 生命周期（`onInstalled`/`onStartup`/`onSuspend`，挂起丢弃
  engine、唤醒重跑）；内容脚本 `run_at` 时序（`DocumentStart`/`DocumentEnd`/
  `DocumentIdle`）；内容脚本按 manifest `js` 列表自动读取注入（路径与 4 MiB
  上限校验）。
- 完成：service worker 模块脚本（`background.type: "module"`）——ESM 打包：
  相对导入、`node_modules` 裸模块（`package.json` 的 `module`/`main`、
  `index.js`）、命名/默认/命名空间导入、`export` 声明与本地导出列表、
  `export {..} from`、`export * from`、字面量动态 `import()`（Promise 包装）、
  循环导入（延迟环边）；命名/默认导入改写为导出符号（活绑定），深度 16、
  模块数 256、总源 4 MiB。
- 剩余差异（未做）：命名空间对象为快照（非活视图）、无词法作用域分析
  （导入名不可遮蔽、顶层声明共享扁平作用域）、正则字面量内标识符不改写。
  已支持解构导出、跨行 `import`/`export` 列表、跨行 `export default` 表达式与
  模板 `${...}` 表达式内的标识符改写。

## Phase 9 — 真实 OS 集成（已完成子集）

- 完成：`vhe-shell` 软件帧表面（RGB888 + 变更区域 damage 追踪、BGRA 转换），
  供原生后端按脏矩形重绘。
- 完成：输入事件模型（鼠标/滚轮/键盘/尺寸/焦点/关闭）与 Win32 窗口消息到
  事件的纯函数翻译（可跨平台单测）。
- 完成：Windows 原生窗口后端（`--window`）：真实顶级窗口、`StretchDIBits`
  软件呈现、消息泵轮询；`Esc` 退出、`F5` 重渲染、`WM_SIZE` 触发按新尺寸重绘。
- 完成：Direct3D 11 呈现（`--gpu`）：运行时加载 `d3d11.dll`、手写 COM vtable，
  硬件设备失败回退 WARP、再失败回退软件 `StretchDIBits`；`--probe-gpu` 打印
  可用后端。软件路径按 damage 只重绘脏区，GPU 路径把脏矩形作为 `D3D11_BOX`
  子区域 `UpdateSubresource`（纹理尺寸变化时回退一次全量上传）。
- 完成：在 Vantheor OS 真实 IPC 队列（`vantheor-os/crates/ipc`，固定 64 字节）
  之上实现分片/重组层，可承载超过 64 字节的 DOM/脚本消息，并保留 FIFO 语义。
- 完成（OS 侧 crate）：`vantheor-os/crates/compositor` 在真实 IPC 通道上重组
  VHR1/VHC1/VHE1 分片帧并合成到 BGRA 扫描表面（`#![no_std]` 无分配，11 项宿主
  测试通过）。
- 完成（OS 内核接入）：`kernel/src/compose.rs` 在内核启动路径上创建真实 IPC
  通道、用 `send_frame` 发送 8×8 浏览器窗口分片帧、以 `Compositor` 合成并回读
  逐像素校验、写屏后再恢复桌面；QEMU 日志输出 `VANTHEOR compose:`。
- 完成（ring 3 帧生产者）：`kernel/src/user.rs` 新增 `SYS_PRESENT_FRAME`，
  第二段用户态演示程序在用户栈上绘制 8×8 BGRA 瓦片并经系统调用交给内核；
  合成器使用该用户态帧（与 `tile_pixel` 模型逐字节比对），日志输出
  `VANTHEOR user: browser frame produced bytes=256 ring3`。
  边界：这只是 ring 3 演示帧生产者，完整浏览器引擎仍未作为 OS 用户态进程运行。
- 完成（浏览器内核）：浏览器侧新增 `vhe-kernel` crate（多标签页、导航历史、
  保留式会话、BGRA 帧 + OS 合成器协议编码），其帧编码与 OS 侧逐字节一致并
  通过跨仓库测试。
- 未完成：浏览器尚未作为 OS 用户态进程运行（启动自检的帧由内核构造）；高 DPI
  缩放与光标主题；真实键盘布局与 IME；把地址栏/标签点击等 UI 命中测试接入
  原生输入。

## Phase 10 — 安全与性能（已完成子集）

- 完成：JavaScript 每次求值的语句预算（默认 500 万条，`set_max_steps` 可调，
  `0` 关闭），超预算抛出可捕获错误，阻止死循环拖垮进程；预算按求值重置。
- 完成：页面/样式表源大小预算（8 MiB），文件与 HTTP 响应统一检查，超限报错。
- 完成：视口边长上限（16,384）与单帧画布像素上限（32 Mi 像素），越界裁剪以
  限定栅格内存；帧表面按变更区域报告 damage（Phase 9），无变化时跳过呈现。
- 完成：多进程渲染与站点隔离（Windows）：`--multi-process` 为每个 origin 启动
  独立 `--render-child` 子进程；子进程以 `CREATE_SUSPENDED` 创建、仅继承两条
  IPC 管道、加入 Job 对象（512 MiB 进程内存、单活动进程、UI 限制、
  `KILL_ON_JOB_CLOSE`）并启用 DEP/SEHOP/强制重定位/ASLR/严格句柄检查。
- 完成：崩溃恢复：`RendererPool` 在子进程崩溃、超时或协议错误时自动重启
  （有上限），超限返回 `RestartLimit` 并显示崩溃页，`F5` 重新拉起。
- 完成：增量绘制：帧表面报告 damage 包围盒，软件后端只转换并 `StretchDIBits`
  脏区，无变化时跳过呈现；GPU 后端按 `D3D11_BOX` 局部上传脏矩形。
- 完成：GPU 呈现（D3D11，见 Phase 9）；渲染子进程的 Job 同时充当操作系统级
  内存配额。
- 完成：增量样式/布局（脏子树重排，见 Phase 4）与增量光栅（`repaint_damage`
  按 damage 脏矩形重绘，高度变化回退全量）。
- 未完成：多进程共享内存/脏矩形传输优化。

## 当前进度

Phase 0、Phase 1、Phase 2 已完成（Phase 2 含 margin 折叠、float、inline-block、
定位、Flexbox 子集、opacity/transform、表格布局、TrueType/OpenType 字体栅格化）。
Phase 3 最小闭环已完成（`vhe-js`：词法/语法/解释器/最小内建 + 测试），原型链、
`class`、正则、`Promise`、字节码/JIT 与 Test262 仍待后续阶段。
Phase 4 最小闭环已完成（DOM 查询/变更、事件与冒泡、动画帧队列、dirty 标记，
内联脚本在级联前执行），并已实现增量样式/布局（`RenderSession` + 脏子树重排）
与增量光栅；`innerHTML`、MutationObserver、逐帧调度仍待扩展。
Phase 5 的 HTTP/1.1 子集已完成（`vhe-net`：URL、请求/响应、真实 TCP、重定向、
CLI 抓取）；TLS/HTTPS、HTTP/2、连接复用仍待实现。
Phase 6 已完成 Cookie、HTTP 缓存、按 origin 的 KV 与 `Session` 组合，并接入
CLI `--profile` 持久化；完整 IndexedDB、自动落盘与 SameSite 仍待实现；OS VFS
已通过 `vantheor-fs` 真实镜像卷对接（CLI `--vfs`）。
Phase 7 已完成标签/历史/地址栏/书签/下载/设置的模型与外壳 HTML 渲染
（`vhe-ui`、CLI `--dump-ui`）；原生窗口与输入接线已由 Phase 9 的 `vhe-shell` 接入。
Phase 8 已完成扩展脚本在自研 JS 上的隔离执行与 `chrome.storage` 桥接、
内容脚本 DOM 注入、按 profile 的扩展存储落盘，以及安装/卸载/列表、Ed25519
验签与 `runtime`/`tabs`/`alarms` API，以及回调式/Promise 双形态调用、消息总线、
`scripting.executeScript` 宿主分发、`runtime.connect` 端口、service worker
生命周期与 `run_at` 时序、按 manifest 自动加载内容脚本、模块 service worker
（ESM 打包：命名空间导入、动态 `import()`、裸模块、re-export、循环导入）、
更新检测。
Phase 9 已完成 `vhe-shell` 帧表面/输入事件/Win32 原生窗口（`--window`）、
D3D11 GPU 呈现（WARP/软件回退）与 damage 局部软件重绘及 GPU 脏矩形纹理更新，
并在 OS 真实 IPC 队列上实现分片层；OS 侧 `vantheor-compositor` crate 消费分片帧
并合成 BGRA 扫描表面，且已接入内核启动路径（`kernel/src/compose.rs` 启动自检，
QEMU 验证）；浏览器侧 `vhe-kernel` crate 与 OS 协议逐字节对齐；浏览器帧现由
ring 3 演示程序经 `SYS_PRESENT_FRAME` 产出，但完整浏览器引擎仍未作为 OS 用户态
进程运行。
Phase 10 已完成脚本语句预算、源大小预算、视口/画布像素预算、damage 局部绘制、
多进程沙箱/站点隔离、崩溃恢复与 Job 内存配额；增量样式/布局与增量光栅均已
实现。

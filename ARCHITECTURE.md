# 架构说明

Vantheor Browser 由一组职责单一的自研 crate 组成，主包把它们串成确定的渲染
管线。所有层都是纯 Rust、零第三方运行时依赖。

## 分层

```
┌───────────────────────────────────────────────┐
│ 主包 vantheor-browser (src/lib.rs, src/main.rs)│
│  - render_source 管线编排                       │
│  - CLI：参数解析、统计、PPM 输出                │
└───────────────┬───────────────────────────────┘
                │
   ┌────────────┼───────────────┬───────────────┐
   ▼            ▼               ▼               ▼
vhe-html     vhe-css         vhe-style       vhe-ext
(DOM)        (规则/选择器)   (计算样式)      (扩展宿主)
   │            │               │
   └────────────┴───────┬───────┘
                        ▼
                    vhe-layout  (Box/行框)
                        │
                        ▼
                    vhe-paint   (显示列表 + CPU 光栅)
                        │
                        ▼
                    vhe-text    (字体度量，被 layout/paint 共用)

vhe-net (URL + HTTP/1.1) 不参与渲染，仅为主包 CLI 提供远程页面抓取。
vhe-store (Cookie/缓存/KV/VFS) 服务于网络会话；vhe-ui 建模浏览器外壳；
vhe-shell 把 vhe-paint 的画布呈现到原生窗口（D3D11 或软件）并翻译输入，
另含沙箱/多进程渲染与 OS IPC 分片层。
```

## 渲染数据流

1. **HTML 解析**（`vhe-html`）：Tokenizer → Tree Builder → `Document`（arena
   存储，`NodeId = usize`）。支持常见标签、void 元素、隐式关闭、文本合并。
2. **样式表构建**（`vhe-css`）：`parse_stylesheet` 产出 `Rule`/`Declaration`；
   `@` 规则整块跳过并计入 `skipped_at_rules`；`!important` 被记录。
3. **样式计算**（`vhe-style`）：UA 样式表 + 作者样式表 + 内联样式按
   `CascadeKey(important → origin → specificity → order)` 排序后应用；文本和
   注释节点继承父级可视属性，便于布局按 `NodeId` 直接索引。
4. **布局**（`vhe-layout`）：块级流 + 行内行框。块按文档顺序生成
   `Flow::Block` / `Flow::Lines`，保留绘制顺序。百分比宽度相对包含块宽度，`em`
   相对元素字号。
5. **绘制**（`vhe-paint`）：把布局树转成有序 `PaintCommand`（FillRect /
   FillText / ImagePlaceholder），再交由 CPU 光栅后端 `Canvas` 执行。
6. **输出**：`Canvas` 为 RGB888 缓冲，支持 alpha 混合与裁剪，输出 FNV-1a
   校验和与 PPM（P6）。

## 主包管线

`render_source(source, extra_css, width, height) -> RenderResult`：

- 解析 HTML；
- 收集页面内 `<style>` 文本并拼接外部 CSS；
- 解析作者样式表并计算样式；
- 以 `width` 布局；
- 生成绘制指令；
- 画布高度取 `max(height, 内容底部)`；
- 光栅化并返回文档、统计、命令与画布。

保留式渲染：`RenderSession` 持有 `Document`、作者样式表、计算样式、布局与
画布；`document_mut()` 供脚本修改 DOM，`refresh()` 只重算脏子树
（`restyle_roots` + `relayout_dirty`），返回 `RefreshStats`（脏节点数、重样式
节点数、重排统计与 damage 矩形）；绘制指令与光栅仍整帧重建。

## 网络栈

`vhe-net` 独立于渲染管线，提供最小 HTTP/1.1 客户端：

- `url`：零依赖 URL 解析、相对引用解析、点段归一化、IPv6 字面量、默认端口、
  `Host` 头与 origin-form 请求目标。
- `http`：大小写不敏感的 `Headers`、请求序列化（自动补 `Host`/`Content-Length`、
  拒绝换行注入）、响应状态行/头部解析、1xx 跳过、`Content-Length`/chunked/
  读到关闭三种正文分帧，以及头部/正文大小上限。
- `client`：阻塞式 `TcpStream`、连接与读写超时、301/302/303/307/308 重定向
  （POST→GET 语义、307/308 保留正文）、`max_redirects`。

TLS/HTTPS、HTTP/2 与连接复用尚未实现；`https://` 会返回 `TlsUnsupported`，
不静默降级。CLI 的 `--page http://...` 先用 `vhe-net` 抓取 HTML，再进入与本地
文件完全相同的渲染管线。

## 存储层

`vhe-store` 建立在 `vhe-net` 之上，由三块独立存储与一个组合门面构成：

- `cookie`：RFC 6265 子集 `CookieJar`（Domain/Path/Secure/HttpOnly/Max-Age/
  Expires），域不匹配的 `Domain` 属性整条拒绝；tab 分隔文件持久化。
- `cache`：`HttpCache` 按 URL 保存可缓存响应（`max-age`/ETag/Last-Modified），
  304 时合并头部并刷新时间戳；`<fnv64>.meta` + `.body` 文件持久化。
- `storage`：按 origin 目录的 `PersistentStorage`（`BTreeMap` + `storage.tsv`），
  写入即落盘。
- `session`：`Session` 组合 Client/CookieJar/HttpCache；`fetch` 依次做
  fresh 缓存直出、附加 Cookie 与校验头、304 复用、应用 `Set-Cookie` 并缓存。

CLI 的 `--profile <dir>` 显式加载/保存 Cookie 与缓存文件；不做隐式全局状态。
扩展 `storage.local` 由 `ExtensionHost::with_profile` 绑定到
`<profile>/extensions/<id>/storage.json`，脚本经 `chrome.storage.local` 写入后
立即落盘（详见「扩展平台」）。`vfs` 模块以宿主文件实现 `BlockDevice`，挂载
`vantheor-fs` 的真实 VANTHEOR FS 镜像（CLI `--vfs`）。完整 IndexedDB 未实现。

## 浏览器 UI 层

`vhe-ui` 不依赖任何 GUI 工具包，只提供可测试的状态模型与 HTML 外壳生成：

- `tab`：标签集合与活动标签；关闭活动标签时选择邻接标签。
- `history`：每标签独立的前进/后退栈，后退后再导航会截断前进项。
- `address`：地址栏光标编辑与输入解析（绝对 URL / 主机名补全 / 搜索模板）。
- `bookmark`、`download`、`settings`：书签与设置的 TSV 文件持久化；下载为
  进度/状态模型，真实传输由宿主负责。
- `shell`：把当前状态渲染为自包含 HTML（含内联样式），复用渲染管线绘制；
  CLI `--dump-ui` 直接输出该 HTML。

原生窗口与输入接线由 `vhe-shell` 负责（见下节），`vhe-ui` 本身仍是可测试的
状态模型与可绘制外壳。

## 原生外壳层

`vhe-shell` 连接渲染结果与操作系统表面：

- `surface`：RGB888 软件帧表面，`present` 与上一帧逐像素比较，返回变更区域的
  包围盒（damage），原生后端可据此只重绘脏区；`to_bgra` 供 Win32 DIB 使用。
- `input`：`InputEvent`（鼠标/滚轮/键盘/尺寸/焦点/关闭）与 Win32 `WM_*` 消息、
  虚拟键码到事件模型的纯函数翻译，跨平台可单测。
- `window`（仅 Windows）：真实顶级窗口；消息泵由调用方轮询，`StretchDIBits`
  把表面拉伸呈现到客户区；软件路径按 damage 只重绘脏区，无变化时跳过。CLI
  `--window` 在 `F5` 时重渲染、`WM_SIZE` 时按新尺寸重绘、`Esc`/关闭退出。
- `gpu`（仅 Windows）：运行时加载 `d3d11.dll`、手写 COM vtable 的 Direct3D 11
  呈现器，硬件设备失败回退 WARP；窗口 `--gpu` 启用，GPU 失败自动回退软件呈现，
  `--probe-gpu` 仅探测后端。
- `sandbox` / `process`（仅 Windows）：`--render-child` 子进程以
  `CREATE_SUSPENDED` 创建、仅继承两条 IPC 管道、加入 Job（内存/进程数/UI 限制、
  `KILL_ON_JOB_CLOSE`）并启用 DEP/SEHOP/ASLR/严格句柄缓解策略；`RendererPool`
  按 origin 管理渲染进程，崩溃/超时/协议错误时重启，是站点隔离与崩溃恢复的
  边界。
- `render_protocol`：`VHQ1`/`VHR1` 管道帧协议（渲染请求/关闭指令、帧或错误
  响应），限制 HTML/CSS 与帧大小。
- `ipc_bridge`：直接依赖 Vantheor OS 的真实 `vantheor_ipc`（`#![no_std]`，每条
  消息 64 字节、8 槽 FIFO）。在其上实现 `kind/index/count/len` 头部与分片重组，
  使 DOM/脚本消息可跨多条固定长度消息传输；超过 255 片时显式报错。

未完成：把浏览器作为 Vantheor OS 用户态应用运行、高 DPI 与 IME、把地址栏/
标签点击等 UI 命中测试接入原生输入。（GPU 脏矩形纹理更新已实现；OS 侧
`vantheor-compositor` 已接入内核启动路径，见下文「边界与不做的事」。）

## 资源预算

显式上限避免恶意/异常输入耗尽内存或卡死进程：`vhe-js` 每次求值有语句预算
（默认 500 万，可在 `Engine`/`Interpreter` 上调整），超限抛出可捕获错误并在
下一次求值重置；CLI 对页面与样式表源设 8 MiB 上限；`src/lib.rs` 将视口边长
限制在 16,384、单帧画布限制在 32 Mi 像素。`--multi-process` 下每个渲染子进程
受 Job 内存上限（512 MiB）与单进程限制约束，崩溃/超时由 `RendererPool` 重启；
软件呈现按 damage 局部重绘，GPU 呈现把脏矩形作为 `D3D11_BOX` 子区域上传
（纹理尺寸变化时回退一次全量上传）。`RenderSession` 保留 DOM/样式/
布局，DOM 变更时只重算脏子树并把脏节点上升到最近 in-flow 块重排；`refresh()`
仍重建整帧绘制指令，但光栅按 damage 增量执行（`repaint_damage`），高度变化或
无有效 damage 时回退全量。

## 扩展平台

`vhe-ext` 既提供模型层，也在自研 `vhe-js` 引擎上真实执行扩展脚本：

- `json`：零依赖 JSON 解析/序列化（仅覆盖清单与 IPC 所需子集）。
- `id`：自研 SHA-256；扩展 ID 取摘要前 16 字节、每半字节映射 `a..=p`，共 32
  字符。
- `manifest`：Manifest V3 数据模型与校验（强制 `manifest_version == 3`）。
- `permissions`：API 权限与 host 匹配模式（`*`、`*.domain`、路径前缀通配）。
- `api`：`chrome.*` 分发；`storage.local`、`runtime.id/getManifest/getURL/
  sendMessage`、`tabs.query/create/update/remove`、`alarms.create/clear/getAll/
  clearAll` 与 `scripting.executeScript` 真实实现，其余返回 `NotSupported`，
  先做权限检查。标签表与时钟由宿主注入（`set_tabs`/`set_now_ms`），
  `tick_alarms` 派发 `__vheAlarm`。`sendMessage` 只把消息追加到
  `ApiContext::messages`，由宿主排空。
- `messaging`：`MessageBus` 保存 `{sender_id, target, message}` 队列；宿主
  `pump_messages` 广播（含发送方）或按 `extensionId` 定向投递，接收端经全局
  `__vheDispatchMessage` 触发 `runtime.onMessage` 监听器。
- `ipc`：浏览器 ↔ 扩展宿主的 JSON 请求/响应协议。
- `script`：为扩展上下文装配独立 `Engine`。注入 `CHROME_SHIM`（`storage`/
  `tabs`/`alarms`/`runtime`/`scripting`），全部经全局原生函数 `__vheHost`
  桥接到 `dispatch`；shim 接受尾随 callback 并在同步返回后立即回调，无 callback
  时返回 `Promise`（由 `vhe-js` 微任务队列结算）；
  `json_to_js` / `js_to_json` 做深度受限的双向值转换（函数值拒绝）。
- `scripting`：`DomScriptingHost` 实现 `ScriptingExecutor`，按 tabId 找到真实
  `vhe_html::Document`，用共享扩展 storage/权限的隔离 `Engine` 执行
  `executeScript` 的 `files`（拒绝绝对路径与 `..`，单文件上限 4 MiB）；
  无宿主注册时返回 `NotSupported`。
- `runtime`：`ExtensionHost` 持有每扩展独立 `Rc<RefCell<ExtensionStorage>>`，
  并按 `ExecutionContext`（Service Worker / Content Script）惰性创建互不共享
  全局的 `Engine`；`run_script` / `run_script_with_document` 在隔离环境中求值，
  Content Script 可绑定真实页面 `Document` 修改 DOM；`with_profile` 让脚本写入
  经 `storage.json` 跨宿主持久化；`handle_request` 成功 dispatch 后即落盘；
  `matching_content_scripts` 同时校验 host 权限与匹配模式；`load_from_dir`
  记录包目录，`set_scripting_documents` 为每个扩展装配 `DomScriptingHost`，
  `pump_messages` 排空消息总线并投递给目标扩展。`inject_content_scripts`
  按 manifest `js` 逐个读取（拒绝绝对路径与 `..`，bundle 上限 4 MiB）后注入。
  `background.type: "module"` 的 worker 先经 `vhe-ext::module` 打包：解析相对
  导入与 `node_modules` 裸模块（`package.json` 的 `module`/`main`、`index.js`），
  收集命名/默认/命名空间导入、`export` 声明与导出列表、`export {..} from`、
  `export * from`、字面量动态 `import()` 与循环导入；按依赖后序改写为共享全局
  的经典脚本语句（命名/默认导入改写为导出符号以近似活绑定；深度 16、模块数
  256、总源 4 MiB）。支持解构导出、跨行 `import`/`export` 列表、跨行
  `export default` 表达式与模板 `${...}` 表达式内的标识符改写。仍非完整模块
  语义：命名空间为快照、无作用域分析、正则内标识符不改写、顶层声明共享扁平
  作用域。
- `install`：扩展包读取/安装/卸载/列表。摘要为按路径排序的
  `"{path}\t{sha256}"` 表的 SHA-256，`META-INF/signature`（hex 公钥 + 64 字节
  Ed25519 签名）经信任公钥列表校验；未签名包仅在 `--allow-unpacked` 下安装。
  安装先写临时目录再原子改名为 `<root>/<id>/<version>/`，`installed.tsv` 记录
  台账，并限制文件数/总大小与拒绝路径穿越。`compare_versions`/`latest_installed`/
  `available_update` 提供点分数字版本的更新检测（不自动下载安装）。

`runtime.connect` 通过本地/宿主端口对（`vhe-port-N`/`vhe-peer-N` + `PortLink`）
实现双向消息；service worker 采用持久 engine 槽，`onInstalled`/`onStartup`
在启动时派发，`onSuspend` 后丢弃 engine 并在下次唤醒时重跑。`run_at` 支持
`DocumentStart`/`DocumentEnd`/`DocumentIdle`，由 `inject_content_scripts` 在对应
时机注入。

尚未实现：自动下载/安装更新、manifest 中 `js` 列表的全自动加载（当前由宿主
调用注入）。

## 边界与不做的事

- 不使用任何被禁止的内核/引擎/框架（见 `CONTRIBUTING.md`）。
- 不把 Host CPU 光栅冒充为 OS 桌面合成。Vantheor OS 的 IPC 已通过 `vhe-shell`
  的分片层承载大消息，VFS 也已通过 `vantheor-fs` 真实镜像卷对接（浏览器侧以
  宿主文件作 `BlockDevice`）；OS 侧 `vantheor-compositor` crate 已能消费分片帧
  并合成 BGRA 扫描表面，且已接入内核启动路径（`kernel/src/compose.rs` 在启动
  时经真实 IPC 通道发送 8×8 帧、用 `Compositor` 合成并回读校验，QEMU 启动日志
  输出 `VANTHEOR compose:`），但该帧由内核构造而非真实浏览器进程；`--window`
  与 D3D11 呈现仍是 Host 上的真实窗口，不是 OS 内核合成器。
- 浏览器内核 `vhe-kernel` 的帧编码与 OS 侧协议逐字节一致（`tests/os_protocol.rs`
  跨仓库验证），但浏览器本身尚未作为 OS 用户态进程运行。
- 扩展脚本在自研 `vhe-js` 子集上运行，仅支持已实现的语法与内建；不具备完整
  浏览器/ECMAScript 语义，未实现的能力如实返回错误而非 Mock。

## 关键决策

见 `docs/adr/`。当前记录：自研引擎、零第三方运行时依赖、Phase 1 Host 测试后端
边界。

# 兼容性矩阵

Phase 1/2 覆盖常见文档子集。以下矩阵描述**真实**支持情况，未列出的能力视为
未实现。不做伪装：不支持的选择器/属性会被忽略或按最接近的简单语义处理，并在
不适用处计数（如被跳过的 at-rule）。

## HTML

| 能力 | 状态 | 说明 |
| --- | --- | --- |
| 常见标签 tokenizer | 支持 | 属性引号/布尔属性、注释、doctype |
| `html` / `head` / `body` 路由 | 支持 | 缺失时自动补全结构 |
| void 元素 | 支持 | `img`、`br`、`meta`、`link`、`input` 等 |
| 隐式关闭 | 部分 | `p`、`li`、`dt`、`dd` |
| 文本节点合并 | 支持 | |
| 实体解码 | 支持 | 常见命名实体与数字实体 |
| `Raw`/`Rcdata` | 支持 | `script`、`style`、`textarea`、`title` |
| 完整 HTML5 tree construction 算法 | 未实现 | 不复刻浏览器容错状态机 |
| 表格/表单复杂解析、模板内容 | 未实现 | |

## CSS

| 能力 | 状态 | 说明 |
| --- | --- | --- |
| Tokenizer | 支持 | 注释、转义、`url()`、数字/维度/百分比、`<!--`/`-->` |
| 选择器 | 部分 | 类型、`*`、`#id`、`.class`（可多个）、属性 `=`/`~=`；后代与子代组合符 |
| 伪类/伪元素 | 未实现 | |
| `@media` / `@supports` / `@import` | 跳过 | 整块跳过并计入 `skipped_at_rules` |
| `!important` | 支持 | 参与层叠排序 |
| 层叠顺序 | 支持 | important → origin（UA/Author/Inline）→ specificity → order |
| `em` / `rem` / `%` / `pt` / `px` | 支持 | `rem` 以默认 16px 为基准 |
| 颜色 | 支持 | `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa`、具名色、`rgb()`/`rgba()`（通道可百分比） |

### 已实现属性

`display`（inline/block/inline-block/flex/table/table-row/table-cell/none）、
`color`、`background`/`background-color`、`font-size`、`font-weight`（bold 或
≥600）、`text-decoration`/`text-decoration-line`（underline）、`white-space`
（normal/pre/nowrap）、`text-align`（left/center/right）、`margin` 及四边、
`padding` 及四边、`border` 简写/`border-width`/`border-color`/
`border-style` 及四边 style、`width`、`height`、`position`
（static/relative/absolute）、`top`/`right`/`bottom`/`left`/`inset`、`float`
（left/right/none）、`flex-direction`、`justify-content`、`align-items`、
`flex-grow`/`flex-shrink`/`flex-basis`/`flex` 简写、`opacity`、`transform`
（translate/translateX/translateY/scale/scaleX/scaleY）。

### 未实现属性

`z-index`、`overflow`、`box-shadow`、`border-radius`、`grid*`、
`background-image`、`font-family`（当前仅位图字体）、`line-height`（使用字体
度量）、`transform-origin`、`rotate`/`skew`/`matrix` 等其余 transform 函数、
`flex-wrap`、`flex-flow`、`align-self`、`align-content`、`order`、
`column-gap`/`row-gap`、表格 `border-collapse`/`border-spacing` 等。
`position: fixed` 解析为 `absolute`，因为当前没有视口滚动模型。

## 布局限制（重要）

1. **垂直 margin 折叠**：支持相邻兄弟、父子首/末块之间的折叠（取较大正值并叠加
   负值）。折叠计算只看样式，百分比 margin 在此处按 0 近似，因此布局结果可能与
   浏览器存在像素差异。行盒、边框/内边距会阻断折叠。
2. **float**：仅支持块级元素的 `float: left/right`；宽度为显式值或
   shrink-to-fit。浮动会缩短同一块及其后代的行盒，但**不会**让后续块盒变窄或
   右移；每个块建立独立 float 上下文，浮动不会逃逸到父级的后续兄弟。行内元素上
   的 `float` 被忽略。浮动不参与父元素高度计算。
3. **定位**：支持 `relative`（占位后平移整棵子树）与 `absolute`（脱离常规流，
   包含块为最近 positioned 祖先的 padding box，否则为初始包含块）。支持
   `left/right/top/bottom`、auto 宽度（双边定位填充或 shrink-to-fit）、auto
   高度（按内容高度，不做上下拉伸）。`z-index` 与层叠上下文未实现：所有绝对
   定位元素统一在其包含块内的常规流之后绘制。`fixed` 按 `absolute` 处理。
4. `inline-block`：作为原子行内盒参与行布局。显式宽度直接使用；`auto` 宽度按
   shrink-to-fit 近似（`min(内容固有宽度, 可用宽度)`）。它在独立块格式化上下文中
   布局内部内容，支持内外边距与边框，基线取自最后一个行盒（无行盒时取底边距边）。
   限制：其中的绝对定位后代在没有 `positioned` 祖先时以该 inline-block 的内容盒
   作为包含块（CSS 实为初始包含块）；写在 inline-block 自身的 `float` 被忽略。
5. 行内元素的背景/边框按「每行内同一元素片段的 union 矩形」绘制；元素跨行时会
   连成一整块，而非逐行框独立绘制。
6. `pre` 保留空白但不强制换行（可能溢出）。
7. `border-style` 支持 `none`/`hidden`/`solid`/`dashed`/`dotted`/`double`；
   `none`/`hidden` 的 used 宽度为 0。斜接、圆角、颜色渐变未实现。
8. `border` 简写缺省宽度按 `3px` 处理（与 CSS `medium` 近似）；缺省 style 按
   `none` 处理（符合 CSS）。
9. 高度百分比以包含块宽度近似解析（非标准），避免循环依赖。
10. 行高固定为字体度量的 `(7+1)*scale`，不读取 `line-height`。
11. **Flexbox**：仅单行 `row`/`column`。`*-reverse` 按正序处理；`flex-wrap`、
    `order`、`align-self`、`align-content` 未实现。`flex-grow`/`flex-shrink`
    按主轴自由空间比例分配；`flex-basis:auto` 使用 `width`/`height` 或内容固有
    尺寸。`justify-content` 支持 flex-start/center/flex-end/space-between/
    space-around。`align-items` 支持 flex-start/center/flex-end/stretch；
    stretch 仅在容器有确定高度时生效，且只拉伸子盒的边框盒高度，不重排子盒内部
    内容（可能造成文字未垂直居中）。Flex 容器的直接文本子节点（匿名 flex 项）被
    忽略。嵌套百分比 margin 以容器内容宽度为基准近似。
12. **表格**：支持 `display:table/table-row/table-cell`。单层行/单元格，无
    `thead`/`tbody`/`tfoot` 分组、无 `colspan`/`rowspan`、无 `border-collapse`
    （边框始终分离），无 `table-layout:fixed`。`auto` 列宽按各列单元格内容固有
    宽度成比例缩放到容器宽度；单元格会被拉伸到行高（只扩展边框盒高度，内部内容
    不重排）。表格容器的非行子节点被忽略。
13. **opacity / transform**：`opacity` 在绘制阶段按乘积作用于颜色 alpha，不做
    离屏分组混合（与 CSS 的分组语义在重叠内容上可能有差异）。`transform` 支持
    translate/scale，且在绘制阶段应用，不影响布局；变换原点固定为被变换盒的
    左上角（CSS 默认为 50% 50%），百分比平移按 0 处理。嵌套变换的平移会随父级
    缩放一起放大。
14. `float`、`position:absolute` 与 flex/table 混用时，浮动被忽略；绝对定位
    子项仍从包含块取出。

## 字体与文本

- **绘制主路径**：加载真实 TrueType/OpenType（`glyf` 轮廓）字体并按 4x4 超采样
  的 nonzero winding 规则栅格化为 coverage 位图。默认从 `VANTHEOR_FONT` 环境变量
  或系统常见路径（Windows `segoeui.ttf`/`arial.ttf`/`tahoma.ttf`、Linux
  DejaVu/Liberation、macOS `Helvetica.ttc`）发现首个可解析字体；失败时回退 5x7
  位图字体（ASCII 32–95、小写折叠大写、其余渲染为 `?`）。
- **布局度量仍为 5x7**：行高、advance、基线均取自 `FontMetrics`，尚未接入
  TrueType 的 `hhea`/`hmtx` 度量，因此字形外观与盒模型宽度可能不一致。
- **不支持**：CFF（`OTTO`）轮廓、复合字形、hinting、字重/字形选择
  （`font-family` 忽略）、字形整形、双向文本与复杂脚本。
- 字号按 `div_ceil(8)` 放大（仅 5x7 回退路径）：8–15px→1x，16–23px→2x，
  24–31px→3x，32–39px→4x。

## JavaScript 引擎（Phase 3）

自研 `vhe-js` crate：手写词法分析、递归下降语法分析、树遍历解释器，无任何第三方
JS 引擎依赖。最小闭环已接入页面（内联 `<script>` 在样式级联前执行）。

**已实现**

- 词法：十进制/十六进制/指数数字、单双引号字符串（`\n` `\t` `\xHH` `\uXXXX` 等
  转义与续行）、标识符、`//` 与 `/* */` 注释、行列跟踪。
- 语法：`var`/`let`/`const`、表达式语句、函数声明与函数表达式、`if`/`else`、
  `while`、`for`、`return`、`break`、`continue`、`throw`、`try`/`catch`/`finally`、
  块、数组与对象字面量、成员/调用/下标、条件与完整运算符优先级、复合赋值与
  `++`/`--`、可省略分号（`}` 与输入末尾前的简化 ASI）。
- 语义：闭包与递归、块级作用域、`this` 绑定、严格相等/宽松相等、类型转换、
  异常传播与 `finally` 覆盖、`console.log` 输出捕获。
- 内建：`console.log`，`Math`（`PI` `abs` `floor` `ceil` `round` `max` `min`
  `sqrt`），`String`/`Number`/`Boolean`/`parseInt`/`isNaN`/`Object.keys`，
  数组 `push`/`pop`/`join`/`indexOf`/`length`，字符串
  `charAt`/`toUpperCase`/`toLowerCase`/`includes`/`trim`。

**未实现（如实标注）**

- 原型链、`class`、箭头函数、模板字面量、解构、展开、getter/setter、正则、
  `new`、生成器/`async`、严格模式、`instanceof`（恒为 `false`）。
- `Promise`/事件循环、模块（`import`/`export`）、`eval`。
- Test262 全量一致性：未运行、未达标。
- 解释器为树遍历实现，无字节码/JIT；函数调用深度上限为 64 层（超出报
  `Maximum call stack size exceeded`）。

## DOM 与事件（Phase 4）

自研 DOM 绑定：脚本中的节点是携带 arena id 的宿主对象，成员访问由解释器拦截并
转发到 `vhe-html` 的真实节点树，不使用 Mock。

**已实现**

- `document`：`getElementById`、`createElement`、`createTextNode`、
  `querySelector`、`querySelectorAll`、`body`/`head`/`documentElement`/`title`。
- 选择器：标签、`#id`、`.class`、`*`、后代组合符（空格）与逗号分组；仅匹配
  从文档根可达的节点（已摘除节点不会被查询到）。
- 节点属性：`tagName`/`nodeName`/`localName`、`id`、`className`、`textContent`、
  `value`、`nodeType`、`parentNode`/`parentElement`、`children`/`childNodes`、
  `firstChild`/`lastChild`；文本与注释节点支持 `data`/`nodeValue`/`textContent`。
- 节点方法：`appendChild`、`removeChild`、`remove`、`setAttribute`、
  `getAttribute`、`hasAttribute`、`removeAttribute`。
- 事件：`addEventListener`/`removeEventListener`/`dispatchEvent`/`click`；
  事件对象支持 `type`、`target`、`currentTarget`、`bubbles`、
  `defaultPrevented`、`preventDefault()`、`stopPropagation()`；沿祖先冒泡。
- 调度：`requestAnimationFrame`/`cancelAnimationFrame` 入队，宿主调用
  `Engine::run_animation_frames` 单次刷新。
- 失效：DOM 变更设置 dirty 标记，`Engine::take_dirty` 读取；渲染管线
  `render_source_with_scripts` 在样式计算前执行脚本，变更后的 DOM 参与布局与绘制；
  脚本异常记录到 `RenderResult::js_error`，不中断渲染。
- 增量样式/布局：`restyle_roots` 只重算脏子树；`relayout_dirty` 把脏节点上升到
  最近 in-flow 块重排并逐级更新外高；`RenderSession` 保留 DOM/样式/布局，
  `refresh()` 返回脏节点与重排统计。绘制指令重建后，光栅按 damage 增量执行
  （`repaint_damage`），仅重绘脏矩形并外扩 1px。

**未实现（如实标注）**

- `innerHTML`/`outerHTML`、`classList`、`style`、`insertBefore`/`replaceChild`、
  `cloneNode`、`DocumentFragment`、Shadow DOM、`MutationObserver`、自定义事件类。
- 属性名大小写折叠、命名空间、`data-*` 的 `dataset` 视图。
- 真正的逐帧动画循环：样式/布局已按脏子树增量重算，光栅已按 damage 增量
  重绘；尚无持续 vsync 驱动的动画循环。

## 网络（Phase 5，HTTP/1.1 子集）

自研 `vhe-net` crate：零依赖 URL 解析、HTTP/1.1 请求序列化与响应分帧，数据经
真实 `std::net::TcpStream` 传输（`vhe-net` 单元测试会启动本地 `TcpListener`）。

**已实现**

- URL：scheme/相对解析、userinfo、主机与端口（含 `[IPv6]` 字面量）、路径点段
  归一化、query/fragment、默认端口、`Host` 头与请求目标（origin-form）。
- 请求：请求行与头部序列化；自动补 `Host`、`Content-Length`；拒绝头部换行注入。
- 响应分帧：状态行与头部解析；跳过 1xx；`Content-Length`、`Transfer-Encoding:
  chunked`（含 trailer）、读到连接关闭；`HEAD`/204/304 无正文。
- 客户端：阻塞式 `TcpStream`、连接/读写超时、`Host`/`User-Agent`/`Accept`/
  `Connection: close` 默认头；301/302/303/307/308 重定向（含 POST→GET 语义、
  307/308 保留正文）、`max_redirects` 与头部/正文大小上限。
- CLI：`--page http://...` 抓取后再进入渲染管线（地址栏式入口的雏形）。

**未实现（如实标注）**

- TLS/HTTPS：`https://` 直接返回 `TlsUnsupported`，不做静默降级。
- HTTP/2、HTTP/3、异步连接池、连接复用（当前每请求一连接并 `Connection: close`）。
- 代理、认证、压缩（`Content-Encoding`）、重定向之外的浏览器网络语义；
  `fetch`/XHR 尚未暴露给页面脚本。

## 存储与缓存（Phase 6）

自研 `vhe-store` crate：Cookie、HTTP 缓存、按 origin 的持久化 KV 与
`Session` 组合，文件持久化使用真实文件系统（单元测试写入临时目录）。

**已实现**

- Cookie：RFC 6265 子集；`Domain`（不匹配或非法时整条拒绝，不降级为 host-only）、
  `Path`、`Secure`、`HttpOnly`、`Max-Age`、`Expires`（RFC 1123/1036 混合格式）；
  请求头按路径长度降序拼接；tab 分隔 8 字段文件持久化（`\\ \t \n \r` 转义）。
- HTTP 缓存：仅缓存 200/203/204/301/308；`no-store` 拒绝、`no-cache` 视为
  `max-age=0`；`max-age` 新鲜度判定；`If-None-Match`/`If-Modified-Since`
  校验；304 刷新存储时间并合并头部；`<fnv64>.meta` + `<fnv64>.body` 持久化。
- 持久化 KV：`<root>/<origin>/storage.tsv`，键值转义、自动落盘。
- `Session`：fresh 缓存直出；否则附加 `Cookie` 与校验头；304 复用；
  正常响应应用 `Set-Cookie` 并尝试缓存。
- CLI：`--profile <dir>` 在抓取前后读写 `cookies.tsv` 与 `cache/` 目录。
- 扩展 `chrome.storage.local`：JSON 序列化/反序列化与文件保存/加载。
- OS VFS：`VfsVolume` 以宿主文件为 `BlockDevice` 挂载 `vantheor-fs` 的真实
  VANTHEOR FS 镜像（512 B 扇区、32 字符名、4 KiB 文件）；CLI `--vfs <image>`
  将 Cookie 读写落入该卷。

**未实现（如实标注）**

- 完整 IndexedDB API（当前仅按 origin 的 KV 基座，无索引/事务/游标）。
- `ExtensionHost` 自动调用 storage 落盘（需宿主显式调用 `save`/`load`）。
- Cookie `SameSite`、分区 Cookie、磁盘配额与 LRU 淘汰。

## 浏览器 UI（Phase 7）

自研 `vhe-ui` crate：无 GUI 工具包依赖，UI 为纯状态模型 + 生成 HTML 外壳，交给
自研渲染器绘制。原生窗口与输入事件由 `vhe-shell` 提供（`--window`），本文只
描述 UI 模型本身。

**已实现**

- 标签：打开/关闭/激活/按偏移切换；关闭活动标签后优先选择右侧、否则左侧。
- 历史：每标签独立栈；前进/后退；后退后再导航截断前进项；连续导航到同一 URL
  只更新当前项；标题随加载完成更新。
- 地址栏：文本光标编辑（插入/退格/删除/左右移动）；绝对 `http(s)://` 原样使用，
  主机名（含点或 `localhost`）补 `http://`，其余按搜索模板做百分号编码。
- 书签：按 URL 去重、移除、tab 分隔文件持久化。
- 下载：进度/总量/完成/失败/清理状态模型（文件传输由宿主执行，尚未接线）。
- 设置：主页、搜索模板、下载目录、JS/图片开关；tab 分隔文件持久化。
- 外壳：`shell::render` 输出标签栏、Back/Forward/Reload、地址栏、书签栏、
  下载状态与页面标题区的 HTML（所有文本做 HTML 转义）；CLI `--dump-ui` 输出。

**未实现（如实标注）**

- 系统标题栏/窗口控制按钮、多窗口、拖拽标签、标签溢出滚动、右键菜单、键盘
  快捷键绑定。
- 真实鼠标/键盘事件已由 `vhe-shell` 建模并翻译，但尚未接入 UI 命中测试
  （当前窗口只响应 `Esc`、`F5` 与尺寸变化）。
- 下载的真实网络抓取与磁盘写入（仅状态模型）。
- 设置面板/书签管理器的可交互页面（当前只有数据模型与只读外壳）。
- 视觉风格尚未与 Vantheor OS 桌面（苹果式视觉语言）做像素级对齐。

## 扩展平台

| 能力 | 状态 | 说明 |
| --- | --- | --- |
| Manifest V3 解析与校验 | 支持 | 强制 `manifest_version == 3` |
| 扩展 ID（SHA-256 → a–p） | 支持 | 取摘要前 16 字节 |
| API 权限 | 支持 | `permissions` 列表大小写不敏感匹配 |
| host 匹配模式 | 支持 | `*`、`*.domain`、scheme、路径前缀通配、`<all_urls>` |
| `chrome.storage.local` | 支持 | 内存实现 + JSON/文件持久化；JS 经 `__vheHost` 桥接 |
| `chrome.runtime` | 支持（子集） | `id`、`getManifest`、`getURL` |
| `chrome.tabs` | 支持（子集） | `query`/`create`/`update`/`remove`，标签表由宿主注入 |
| `chrome.alarms` | 支持（子集） | `create`/`clear`/`getAll`/`clearAll`；宿主 `tick_alarms` 派发 |
| `chrome.runtime` 消息 | 支持（子集） | `sendMessage` 入队 + `onMessage`；宿主 `pump_messages` 投递，无事件循环 |
| `chrome.scripting` | 支持（子集） | `executeScript` 仅支持 `files`，在目标 tab 的真实 DOM 上执行 |
| 回调式 / Promise 调用 | 支持 | 尾随 callback 同步回填；无 callback 时返回 Promise（微任务驱动） |
| 其他 `chrome.*` | 未实现 | 返回 `NotSupported`（先做权限检查） |
| 请求路由隔离 | 支持 | 请求只能到达其命名扩展 |
| Service Worker / Content Script 隔离 | 支持 | 每扩展 + 每上下文独立 `Engine`，全局不共享 |
| Content Script 注入门控 | 支持 | 同时校验 host 权限与匹配模式 |
| 扩展脚本执行 | 支持（宿主传入源码） | 自研解释器；可绑定页面 DOM；外部文件未自动加载；`scripting.executeScript` 可按包内文件注入 |
| 扩展存储落盘 | 支持 | `ExtensionHost::with_profile`，加载时读取、调用后立即写入 |
| 扩展安装/卸载/列表 | 支持 | 临时目录原子落位、`installed.tsv` 台账、路径/大小预算 |
| 扩展签名 | 支持 | 包摘要 SHA-256 + `META-INF/signature` 的 Ed25519 验签；未签名仅开发模式 |

### chrome.* 兼容性矩阵模板

| API | 权限 | 状态 | 备注 |
| --- | --- | --- | --- |
| `storage.local.get` | `storage` | 已实现 | 支持 null/string/array keys；JS 同步返回 |
| `storage.local.set` | `storage` | 已实现 | 覆盖写入 |
| `storage.local.remove` | `storage` | 已实现 | |
| `storage.local.clear` | `storage` | 已实现 | |
| `tabs.query` / `create` / `update` / `remove` | `tabs` | 已实现（子集） | 宿主注入的标签表；同步返回 |
| `runtime.id` / `getManifest` / `getURL` | 无 | 已实现 | 返回扩展 ID、清单 JSON、内部 URL |
| `alarms.create` / `clear` / `getAll` / `clearAll` | `alarms` | 已实现（子集） | 宿主时钟驱动；`when`/`delayInMinutes` |
| `scripting.executeScript` | `scripting` | 已实现（子集） | 仅 `files`；`func`/`world` 等返回 NotSupported |
| `runtime.sendMessage` | 无 | 已实现（子集） | 入队，宿主泵送后投递 `onMessage`；`runtime.connect` 端口已实现 |
| `i18n.*` | 无 | 未实现 | NotSupported |

**扩展运行时未实现（如实标注）**

- 自动下载/安装更新（`available_update` 只做版本比较与报告）。
- 完整的事件唤醒循环（当前为显式 `start_service_worker`/`suspend`/唤醒重跑）。
- 主世界/隔离世界区分（当前内容脚本运行在隔离 `Engine`）。
- 事件订阅与跨扩展源身份区分（广播包含发送方）。

**扩展运行时已实现（补齐项）**

- `chrome.*` 的 Promise 形态：无尾随 callback 时返回 `Promise`，由 `vhe-js`
  微任务队列结算；有 callback 时保持同步回填。
- 消息端口 `runtime.connect`：本地端口 `vhe-port-N` 与宿主 `vhe-peer-N` 配对，
  经 `PortLink` 双向投递 `postMessage`/`onMessage`/`disconnect`。
- service worker 生命周期：持久 engine 槽，启动派发 `onInstalled`/`onStartup`，
  挂起派发 `onSuspend` 并丢弃 engine，下次唤醒重跑。
- service worker 模块脚本：`background.type: "module"` 时先打包依赖，再以经典
  脚本求值。支持相对导入与 `node_modules` 裸模块（`package.json` 的
  `module`/`main`、`index.js`）、命名/默认/命名空间导入、`export` 声明与本地
  导出列表、`export {..} from`、`export * from`、字面量动态 `import()`
  （`Promise` 包装命名空间对象）、循环导入；命名/默认导入改写为导出符号以
  近似活绑定；深度 16、模块数 256、总源 4 MiB。支持解构导出、跨行
  `import`/`export` 列表、跨行 `export default` 表达式与模板 `${...}` 表达式
  内的标识符改写。**仍非完整模块语义**：命名空间对象为快照、无词法作用域分析
  （导入名不可遮蔽）、正则字面量内标识符不改写、顶层声明共享扁平作用域。
- 内容脚本自动加载：`inject_content_scripts` 按 manifest `js` 列表逐个读取
  注入，拒绝绝对路径与 `..` 段，bundle 上限 4 MiB；`run_at`
  （`DocumentStart`/`DocumentEnd`/`DocumentIdle`）决定注入时机。

## 安全与性能预算（Phase 10）

| 能力 | 状态 |
| --- | --- |
| JavaScript 语句预算（默认 500 万/次，可配置） | 已实现 |
| 页面/样式表源大小预算（8 MiB） | 已实现 |
| 视口边长上限（16,384）/ 画布像素上限（32 Mi） | 已实现 |
| 帧变更区域 damage（无变化跳过呈现） | 已实现 |
| 站点隔离 / 沙箱 / 进程边界 | 已实现（Windows；Job + 缓解策略，非 Windows 不可用） |
| 崩溃恢复 / 渲染进程重启 | 已实现（`RendererPool` 崩溃/超时/协议错误重启，超限显示崩溃页） |
| 增量绘制 | 已实现（软件按 damage 局部 blit；GPU 按 `D3D11_BOX` 局部纹理上传，尺寸变化回退一次全量） |
| GPU 呈现 | 已实现（D3D11；WARP/软件回退，Windows） |
| 增量样式/布局/光栅 | 已实现（脏子树重排；绘制指令重建，光栅按 damage 增量） |
| 操作系统级内存配额 | 已实现（渲染子进程 Job 内存上限 512 MiB；默认单进程模式无独立配额） |

## 原生外壳与 OS 集成（Phase 9）

| 能力 | 状态 |
| --- | --- |
| 软件帧表面 + damage 变更区域 | 已实现 |
| RGB888 → BGRA（Win32 DIB） | 已实现 |
| 输入事件模型与 Win32 消息翻译 | 已实现 |
| Windows 原生窗口后端（`--window`） | 已实现（软件呈现 + 可选 D3D11） |
| 窗口尺寸变化重绘 / F5 重渲染 / Esc 退出 | 已实现 |
| Direct3D 11 GPU 呈现（`--gpu` / `--probe-gpu`） | 已实现（Windows；WARP/软件回退） |
| 多进程渲染与沙箱（`--multi-process`） | 已实现（Windows Job + 缓解策略 + 管道协议） |
| Vantheor OS IPC 分片/重组（基于真实 64 字节队列） | 已实现 |
| Vantheor OS VFS（`vantheor-fs` 真实镜像卷） | 已实现（宿主文件作 `BlockDevice`） |
| OS 侧帧合成器（`crates/compositor`） | 已实现（`#![no_std]`，消费 IPC 分片帧并输出 BGRA 扫描表面；11 项测试） |
| 合成器接入内核启动路径 | 已实现（`kernel/src/compose.rs` 启动时经真实 IPC 发 8×8 帧、合成并回读校验；QEMU 日志 `VANTHEOR compose:`） |
| 浏览器作为 OS 用户态应用 | 未实现（启动路径中的帧由内核构造，非真实浏览器进程；`vhe-kernel` 已与其协议逐字节对齐） |
| OS 内核合成器路径 | 部分（帧消费者 crate 已接入内核启动自检；Host 仍用 Win32 呈现真实窗口） |
| 高 DPI 缩放、光标主题、键盘布局、IME | 未实现 |
| 地址栏/标签点击等 UI 命中测试接入原生输入 | 未实现 |

## 渲染后端

| 能力 | 状态 |
| --- | --- |
| RGB888 CPU 帧缓冲 | 已实现 |
| alpha 混合 + 裁剪 | 已实现 |
| 文本/图片占位绘制 | 已实现 |
| FNV-1a 校验和 | 已实现 |
| PPM(P6) 输出 | 已实现 |
| 窗口表面（Win32，软件呈现 + damage 局部重绘） | 已实现 |
| GPU 呈现（Direct3D 11，Windows） | 已实现（硬件 → WARP → 软件回退） |
| OS 侧帧合成器 | 已实现（`vantheor-compositor` crate；已接入内核启动路径自检） |
| Vantheor OS 原生窗口集成 | 部分（IPC 分片、VFS 卷、合成器 crate 与内核启动自检已实现；浏览器用户态运行未接） |

# OxyViewer 架构

OxyViewer 按一个应用核心和少数独立技术库组织。当前 Rust workspace 有五个 package；
应用功能在 `oxy-core` 内按状态、规则和用例归属划分模块。媒体和解析器保留独立构建边界。
最后核对：2026-10-14。重构实现与验收见[完成报告](research/2026-10-14-core-layout-refactor-validation.md)。

## 依赖和运行边界

```mermaid
flowchart LR
    UI[React WebView] --> Desktop[Tauri 适配]
    Desktop --> Core[oxy-core 应用核心]
    Desktop --> Media[oxy-media 二进制协议与媒体类型]
    GPUI[GPUI 实验性工作区] --> Core
    GPUI --> Media
    Core --> Media
    Media --> Parser[oxy-metadata-parser]
```

桌面适配 commands、类型化事件、二进制协议和窗口能力；应用规则、事务、排队、缓存
协调及后台任务归 core。Core 不依赖 Tauri。Media 不依赖 SQLite、人物或桌面，parser
不依赖其他 workspace package。没有旧包名的 forwarding 层。

前端通过 command 交换小型结构化数据，通过 event 镜像已提交状态，通过自定义协议
读取媒体内容。图片字节不经 JSON IPC。资源状态继续遵循
[ADR 0008](adr/0008-rust-owned-resource-projections.md)：Rust 是带版本投影的权威拥有方。

[文件快捷键](INPUT.md)由 `oxy_core::input` 从当前 Core 数据目录的 `input.toml` 读取。
两个宿主的编辑按钮都从当前配置目录取路径，Tauri 的 `edit_input_config` 无路径参数。
Core 仅在文件缺失时以无覆盖方式创建模板，再在后台请求系统编辑器打开文件。
Core 在启动时读取文件，随后在受运行时管理的后台线程中每 500 ms 比较有界文件内容。
变化稳定 180 ms 后，展开命名动作并校验整个文件。校验失败时快照保留当前命令映射并更新错误位置。
`CoreEvent::InputConfigChanged` 通知 GPUI 和 Tauri 刷新。WebView 先订阅 `input-config-changed`，
再通过 `get_input_config` 拉取最新快照，丢弃过期响应。WebView 与 GPUI 分别在当前窗口派发 `ViewerCommand`，
复用现有界面动作和编辑流程。不会向外部进程开放控制端口。

实验性宿主 `apps/desktop-gpui` 每个进程创建一个 `OxyApp`。默认与 Tauri 共用
系统数据和缓存目录下的 `app.oxyviewer.desktop/core-v2`，共享资料库、标签、
Core 配置和预览缓存（含自定义位置）。GPUI 的布局、快捷键和浏览历史仍保存在
本地数据目录的 `oxyviewer-gpui/core-v2/workspace-v1.json`，旧 GPUI 资料库和缓存
不自动合并。`OXY_GPUI_HOME` 可指定独立配置，`--temporary`、冒烟测试和网格性能
测试始终使用独立临时目录。
CoreRuntime 管理阻塞工作，ResourceService 为
JPEG、PNG、WebP 提供 Full 原图资源，其余格式请求 Preview。临时结果通过
CoreEvent 等待同路径、同级别、同源版本和 validAt 的后续正式投影。取得读取租约后释放
UI 租约，复制编码数据后释放读取租约。Media 负责方向、内容裁剪、RGB ICC 到 sRGB
转换、尺寸限制、分块行复制及上传前的 BGRA 转换。宿主包装 GPUI 图像，替换时释放旧纹理。
宿主的 `services` 通过一个 CoreEvent 接收器分发预览升级与元数据投影。
Core 的 `LoupePreviews` 在提交时确定预览级别和 Full 选择代次，再交给两个
CoreRuntime 工作线程。预览与详情各自最多执行两个请求，只保留一个最新待处理请求。
切图取消前一预览并断开旧的升级等待，Media 在像素处理阶段之间检查取消状态。
回调按选择序号过滤，元数据投影另按路径和 stateRevision 校验。检查器从 MetadataService
读取详情，和画布共用同一张预览纹理。正常关窗时立即移除窗口，保留事件循环和工作区状态。
后台任务调用 OxyApp 停止并等待工作线程，限时 3 秒，取得结果后再请求 GPUI 退出。
直接进入系统退出回调时仅有 GPUI 的短时预算。超时保留临时配置，不报告已完成退出。

LibraryService 持久化用户添加的根目录并调度索引。BrowseService 提供目录树、
首批 128 项和后续每页最多 512 项的非递归快照。分页沿用游标和快照版本，
每页之间让出渲染机会。普通网格和胶片栏优先获取方向键目标与视口对应的页，再补齐连续前缀。
缺页时保留已选照片，只有最新导航目标就绪后才更改选择。虚拟网格只构建可见行。
网格和胶片栏向 Core 的 `ThumbnailSchedule`
提供显示顺序、可见范围和已保留状态，共用四个缩略图请求位。GPUI 通过 CoreRuntime
复用四个工作线程，等待预览和转换像素的线程与 Core 解码队列独立。Core 优先加载当前选中的
图片，再加载当前视口。选图时用独立的调度作用域提升缩略图优先级，
切换选择或请求完成后释放该优先级。
筛选保留同目录的缩略图。切目录时清空尚未派发的请求，取消在途任务、释放旧图并按目录代次拒绝迟到结果。
会话列表、选择和筛选不跨进程恢复。正常退出时原子替换
`workspace-v1.json` 中的栏宽、显示与预取选项、语言、快捷键和更新偏好，不写入拖动状态。

GPUI 的 `LoupePreviews` 和 Tauri 的 `start_heif_full` 共用 Core 的 macOS 底图调度。
Core 在提交原图时并行请求 Sony HIF 内嵌中图，根据已有缩略图和首次解码状态决定是否
补小图。GPUI 直接接收像素，WebView 通过通道接收资源描述并按协议读取像素。详见 [HEIF 交付与回退](architecture/04-heif-tile-session.md)。
单张完整图的 RGBA 上限为 256 MiB，上传前拆成小块。仅绘制与视口相交的块。
原生 HEIF 消费者可以一次性取走已发布的分块。WebView 保持原有读取语义。
GPUI 按设备像素定位视口原点，完整块覆盖预览时单独处理透明度。前台完整图完成后，
单个后台消费者按浏览方向预取，HEIF 邻图只读取匹配的现有缓存。切换选择时取消旧请求并拒绝迟到的结果。
GPUI 只在相邻像素表中保留最多 256 MiB 的 RGBA，前台从 Core 重新取得当前产物后，
按路径、几何及编码内容 SHA-256 校验并取走对应像素，不保留后台媒体租约。
GPUI 源码按桌面功能划分。普通窗口与离屏工作区均初始化 GPUI Kit，并通过同一
Root 挂载 Viewer。窗口内共享一份选片状态，子模块通过 `impl Viewer` 组织行为。

| `apps/desktop-gpui/src` | 职责 |
| --- | --- |
| `main.rs`、`app.rs`、`app/` | Viewer 状态、窗口生命周期、隔离配置、服务事件与预览交付 |
| `workspace.rs` | 当前会话、筛选匹配、面板布局和持久偏好 |
| `shell/` | 三栏布局的工具栏、侧栏、状态栏、对话框、引导和命令入口 |
| `browsing/` | 图库分页、目录树、标签浏览、搜索、虚拟网格和选片汇总 |
| `loupe.rs`、`loupe/` | 单图视口、完整图和预取、对焦区域、缩放控件和胶片栏 |
| `inspector.rs`、`inspector/` | 拍摄信息、标记与标签编辑、筛选栏共用的标记控件 |
| `settings/`、`operations/` | 设置页与文件操作面板，命令处理分别位于同名父模块 |
| `ui/`、`diagnostics/` | 前者负责主题、通用控件和文案，后者负责窗口探针与离屏验证 |

GPUI 页面用原生 `Styled` 链式方法组合布局。`ui/theme.rs` 管理 Kit 配色、圆角和
照片专用颜色，`ui/tokens.rs` 管理字号、间距和固定尺寸。文字使用 `Rems`，
跟随用户的字体比例。固定间距取自 Kit 的 `SpacingTokens`，例如 `space().sm`
为 8 个逻辑像素。`.gap_2()` 等跟随字号的简写用于需要随文本缩放的布局。
搜索框内边距、树缩进等精确值按用途命名，图片视口和网格几何由各自模块计算。
重复使用的按钮、输入框、菜单、导航、面板和文字样式放在 `ui/components/`，
页面保留命令、状态和内容。Base 单选项和标签页共用焦点、按下和选中样式。

工作区的 `density` 偏好只调整侧栏行高、面板留白和设置行高。旧配置默认使用
`standard`。工具栏、缩略图单元格、胶片栏和照片缩放不随密度改变。
修改公共样式时，按 [GPUI 验证说明](../CONTRIBUTING.md#experimental-gpui-viewer)
在同一台机器上对照改动前后的离屏截图，并检查真实窗口。

Kit 处理文本选区、撤销、组合输入、焦点和通用控件。Viewer 持有当前编辑器并校验
事件来源。标签搜索只将最后一个词首的 `#` 解释为标签前缀，文件名匹配与标签层级分别计算。
网格通过按路径合并的元数据投影更新筛选。提交时冻结筛选后可见的选中项，单图模式只取当前项。
右栏调用 MetadataService 和 Tags，标签提交后唤醒 XMP 同步。标签索引查询沿用
BrowseService 的版本和分页。文件夹写回扫描只选本层带侧车的 JPEG 和 HEIF。
临时状态也不隔离用户主动编辑的同名 XMP 文件或原图。
文件操作和恢复交给 FileService，恢复只重试已确认落盘的目录记录。目录重关联与迁移
分别使用 LibraryService 和 FolderMigrationService。发起迁移的窗口在后台轮询迁移日志，
切换成功后按新根重开仍在源树内的当前子目录。通过 Core 映射的资产 ID 逐页恢复焦点与
选片，手动改选会停止恢复。两个桌面宿主复用
`oxy_core::app::updates` 的版本比较和固定链接校验，各自控制提示与打开链接。
[画质与交互验证](research/2026-12-14-gpui-quality.md)记录了当前验证范围。
[实测报告](research/2026-12-14-gpui-p3-p6.md)记录两种 HIF 交付方式和剩余验证范围。
运行和验证见 [CONTRIBUTING](../CONTRIBUTING.md#experimental-gpui-viewer)。

跨应用文件拖拽使用桌面 `start_asset_drag(paths, previewPath)`：core::files 在 blocking 线程校验并
去重原文件路径，桌面在主线程启动系统拖拽，只提供 Copy。macOS/GTK 使用固定版本
`drag`（固定到兼容 Tauri 2.13 和 GTK 0.19 的上游提交 `27a96eb`）。Windows 使用 Shell 数据对象中的 Unicode `CF_HDROP` 原文件列表和
`SHDoDragDrop`，避免依赖库 canonicalize 后的 `\\?\UNC\` 路径无法转换成 Shell PIDL。
core 在 blocking 线程复用外部应用打开的路径证明，只在常规路径与 verbatim 路径
解析到同一原文件时转换写法；特殊文件名与无法证明等价的路径保持原样。不把映射盘
重新解析为 Shell PIDL，不复制到临时文件。OLE 初始化、数据内存和拖拽位图由桌面
适配层配对释放。
拖出入口仅限 Grid 和 Loupe 底部胶片栏，无需 Alt/Option。Grid 从已选图片开始拖动时
携带当前选择，从未选图片开始则只携带该图；Loupe 胶片栏只携带被拖动的原图。
Loupe 大图区域不启动文件拖出，放大后拖动继续平移。移动达到 6 个 CSS 像素才启动。IPC 只传原文件路径；ResourceService 复用被抓取照片的缩略图队列、
缓存、几何和 resource lease，Media 在 blocking 线程生成长边 128 像素的照片卡片，
多选显示最多三层堆叠。预览不可用时使用照片占位卡片，不附带 XMP、不修改原文件或用户资料。
Command 等待系统的 drop/cancel 完成（Windows 为同步返回，macOS/GTK 为回调）；
前端在整个拖出期间屏蔽窗口自己的导入提示
与导入动作，并丢弃同次手势迟到的 drop，新的外部 enter 恢复正常导入。
取消或放回时跳过系统回弹动画，避免松手后的原生拖拽动画继续占用后续点击。
浏览器演示不启动系统文件拖拽；原生失败可在图片区域关闭提示并重新尝试。

## 应用模块

| 归属 | 职责和入口 |
| --- | --- |
| core::app | OxyApp 装配、路径、命名跨功能 workflows |
| core::runtime / jobs | worker 准入、停止、事件、优先级与 foreground gate |
| core::browse | BrowseService、分页、条件组合、目录快照与排序索引、目录树调度、跨根标签查询 |
| core::playback | VideoSession、播放控制、定位代次、[LUT 导入与逐视频偏好](tasks/video-lut-design.md)。oxy-media 解析数值表并在 libmpv 渲染线程应用 |
| core::files | 路径/会话安全、文件发现、FileService 与操作恢复 |
| core::library | LibraryService、用户根目录、索引政策和调度 |
| core::tags | 词汇、层级、独立赋值来源、内嵌关键词观察、后台扫描、持久 XMP 镜像 |
| core::people | PersonService、全局身份/tuple/审阅/参考、派生分析与模型环境 |
| core::metadata | MetadataService、应用元数据解释、sidecar 编辑、提供者任务 |
| core::resources | ResourceService、预览/metadata 队列、投影、缓存协调与诊断 |
| core::storage | 私有 SQLite/WAL、表声明机制、schema 注册与版本检查 |
| media | 源事实、原生标签、表示选择、解码、像素、产物、资源 registry/lease |
| parser | 独立 EXIF/XMP/IPTC/ICC/MakerNote 和容器解析 |

简单功能不需要机械地创建 types/service/repo/schema 四个文件。用例入口必须能完整阅读；
避免巨型 App、通用 cross repository 或为了一个函数再加转发层。

## 装配与退出

`OxyApp::open(AppPaths)` 打开一个 Store，装配共享功能服务与资源状态。Tauri setup
只取得平台路径、接入事件和注册窗口。Headless 宿主使用相同 core 服务。

CoreRuntime 登记分析、文件、编辑、提供者和队列 worker，也跟踪两个宿主的播放控制线程
和原生解码回调的生命周期。停止拒绝新工作/事件、取消
协作任务、释放等待者、唤醒 gates，并等待退出；目录快照另有明确排空/join 机制。
已经进入不可中断 native 调用的工作自行展开，截止时间到达返回超时，不假称退出。
详见[核心归属与生命周期](architecture/11-core-ownership.md)。

## 持久化与事务

单个 SQLite 文件便于跨功能动作共同提交。每个功能拥有自己的 repo 和 schema；storage
只管理共享机制。Repo 不开启事务、不决定规则。人物审阅/标框/标签、文件动作和根恢复
由具名 workflow 确定跨功能事务范围，再调用拥有方的操作。

每张表声明 `user/cache/marker` 分类。姓名、人工框、决定、参考、历史、标签、根目录和
恢复记录属于用户事实；检测、向量、建议、索引、快照和投影可重建。清缓存与重新分析
不能删除用户事实。产品预览清理仍只处理当前预览文件。

数据与缓存隔离在 `core-v2`，当前 SQLite schema 为 2。旧/未知/未来的非空库在 writer
打开前只读拒绝，不升级、不删库、不 checkpoint。当前格式的未来升级必须明确保护用户
声明。[schema 切换记录](archive/plans/core-schema-retirement.md)说明这次不兼容边界。

文件系统和 SQLite 无法共同原子提交。FileService 先检查路径/sidecar，再逐文件记录
prepared/filesApplied 与版本证明；资料提交失败保留恢复记录，证明不匹配要求检查，
不会自动重复文件动作。根恢复重绑经过来源证明的事实，未匹配事实保留并标记需核对。

## 主要用户路径

打开目录返回廉价、非递归、分页的摘要，索引/元数据/预览延后执行。BrowseService
组合标签、metadata 和当前人物 tuple 条件后分页；多个人物实例不会重复一张照片。
Tauri 的名称和标签搜索可显式扩展至子树或当前会话根，续页固定在同一筛选视图。
多根索引在图片扫描中优先让出目录发现，图片阶段按写入批次轮转，最多保留两份待续写的目录列表。
普通浏览不加载模型、不等待递归索引或解码。

标签浏览从独立 WAL reader 读取已注册根的缓存成员，并按修订投影标签树、文件夹与照片。
标签扫描、目录首屏后的预热和详情读取汇入同一版本化观察。相邻 XMP 通过现有的来源
与待写回保护协调，原生关键词保持只读。细节见[跨根标签浏览](architecture/02-folder-browsing.md#13-跨根标签浏览)。

PersonService 使用全局身份；文件夹人物组是 tuple 的投影。机器建议不自动建立人工
归属。审阅、排除、参考和 revision 独立；几何修改撤回失效参考与人物贡献，保留手工
来源。跨功能事务包含幂等 payload/result 和持久镜像任务，提交后才唤醒 TagXmpSync。

ResourceService 在 blocking 派发前捕获 full selection，拥有预览范围、缓存/产物/
原生会话选择、事件和失效。Media 执行受控解码，维护 native gates、产物 generation、
registry 与 lease。取消、同源合并、提级保留等待者和迟到结果拒绝继续有效。

元数据原生读取和归一化归 media；应用解释、同名 XMP 优先级和编辑归 core。部分批量
写入成功后仍刷新已写文件。ExifTool 配置/安装/观察和人物模型任务有 core worker 归属。

## 契约和扩展

对外 serde 类型定义在真实拥有方，应用类型由 contracts 显式导出。固定版本 ts-rs
生成 `contracts.ts`。桌面端从 Tauri 注册表和 Rust 签名生成 `commands.ts`。
`pnpm contracts:check` 检查两份文件是否过期，`pnpm check` 校验调用端。
Frontend API 和 browser demo 维护同一命令语义，界面派生模型继续在前端定义。

新增标签规则通常修改 tags 和其测试；人物算法修改 people；格式/解码修改 media/parser。
新增契约才扩展 exporter 和桌面适配。模块可见性、命名工作流、行为测试与源码审计替代
旧应用 crate 之间的包依赖限制。[扩展指南](architecture/06-extension-guide.md)列出步骤。

## 专题与验收

- [浏览与分页](architecture/02-folder-browsing.md)
- [预览管线](architecture/03-preview-pipeline.md)、[HEIF 会话](architecture/04-heif-tile-session.md)
- [数据与安全](architecture/05-data-and-state.md)、[人物工作流](PERSON_WORKFLOW.md)
- [性能不变量](PERFORMANCE_INVARIANTS.md)、[预算](PERFORMANCE.md)、[正式 E2E](PERF_E2E.md)
- [专题索引](architecture/README.md)、[构建与检查](../CONTRIBUTING.md)

行为测试、正式 WebView/真实媒体比较和增量构建测量分别提供不同证据；本地 Windows
通过不能代表其他平台已验证。当前具体结果与剩余门槛以实施清单和 dated research 为准。

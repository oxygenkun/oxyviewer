# GPUI Kit 桌面迁移记录

2026-12-15 完成。范围为 `apps/desktop-gpui/src`，使用仓库锁定的 GPUI Kit 1.0.0 和 GPUI 0.3.0。界面状态由 Viewer 和 Kit 组件共享，文件操作、目录快照、媒体解码和持久化继续由原有服务负责。当前样式约定见 [UI_STYLE](../../UI_STYLE.md)。

## 直接迁移

| 区域 | Kit 组件 | 实现位置 |
| --- | --- | --- |
| 照片标记与标签筛选 | Checkbox 的选中、未选和混合态。批量编辑仍区分部分分配和全部分配 | `inspector/controls.rs` |
| 视图、缩略图方向、标签排序与组合筛选 | ButtonGroup 保留原命令、选中状态和工具提示 | `shell/toolbar.rs`、`browsing/grid.rs`、`inspector/controls.rs`、`browsing/search.rs` |
| EXIF 与文件属性 | DescriptionList 与 Separator，保留相机参数、文件路径和空值处理 | `inspector.rs` |
| 状态栏 | StatusBar 承载长路径、计数、进度、取消与导入重试 | `shell/status.rs` |
| 设置和快捷键 | GroupBox、Separator、Switch、Alert、加载按钮、链接按钮及 Kbd。外链仍通过 Core 已知目标打开 | `settings/panel.rs`、`shell/bindings.rs`、`ui/components.rs` |
| 空状态与任务诊断 | Empty、Spinner、Table。队列标记过期样本，每队列最多显示 30 个任务。仅调试和质量检查构建包含诊断面板 | `shell.rs`、`browsing/grid.rs`、`diagnostics/dashboard.rs` |

## 主题控制

`ui/theme.rs` 用 `Theme::update` 配置窗口、侧栏、按钮、列表、表格、状态栏、选中、焦点、浮层、圆角和字号。组件从当前主题读取颜色，照片上方的浮层由 `PhotoTheme` 派生。沿用深色主题和黄绿色强调色。评级、文件色标、相机对焦框和照片底色独立，显示器 DPI 与界面字号分别处理。

## 适配迁移

| 区域 | 适配方案和保留行为 | 实现位置 |
| --- | --- | --- |
| 侧栏 | SidebarMenu 保留数量和重复激活行为。再次选择浏览返回网格，再次选择标签刷新索引 | `shell/sidebar.rs` |
| 文件夹树 | Base Tree 和 Kit 滚动条共用一个滚动句柄。按根路径和当前路径标识行，按会话和快照版本更新。保留多根、懒展开、拖放、目录定位和菜单 | `browsing/outline.rs`、`browsing/folders.rs` |
| 标签树 | 通过 parent_key 将字典序结果转为先序遍历，保留原节点索引。搜索显示命中项的祖先，折叠状态单独保存 | `browsing/catalog.rs` |
| 路径导航 | Breadcrumb 和祖先菜单调用原路径命令，保留键盘访问 | `browsing/catalog.rs` |
| 搜索 | 在 Base Popup 内使用 List 和 ListDelegate。查询焦点留在 Input，支持输入法、方向键、回车、鼠标选择和两次退格删标签 | `browsing/search.rs`、`shell/input.rs` |
| 父标签 | RadioGroup 保留顶级选项，避开自身及后代 | `inspector/controls.rs` |
| 字号 | NumberInput 接受 80–175 的整数百分比，按钮和方向键经过 80、100、125、150、175 五个档位。无效输入在失焦或提交时恢复 | `settings.rs`、`settings/general.rs` |
| 设置导航 | 宽窗使用 Settings，窗口宽度不超过 700 逻辑像素时使用 Base Tabs。共享页码，保留滚动、快捷键捕获和焦点约束 | `settings/navigation.rs`、`shell/dialog.rs` |
| 文件操作 | Base Sheet 管理遮罩、焦点和关闭。继续使用原命令处理确认、取消、重命名和写入 | `shell/dialog.rs`、`operations/panel.rs` |
| 任务反馈 | 文件操作完成后显示单条应用内 Notification。每个待撤销项有独立 StatusBar 和三秒期限，Kit 通知的关闭与超时不会提交文件操作 | `shell/status.rs`、`operations/deferred.rs` |
| 复制 | Clipboard 处理检查器、文件面板的绝对和相对路径及诊断内容。文件面板复制后关闭，右键菜单保留点击时绑定的路径 | `inspector.rs`、`operations/panel.rs`、`settings/panel.rs`、`operations/menus.rs` |

照片画布、缩略图网格、胶片条、导航缩略图和拖放仍使用现有 GPUI 渲染及手势逻辑。它们依赖像素比例、解码结果、可见区域和选择顺序。Kit 负责外围控件与滚动条。

## 回归检查

[测试命令与性能数据](../../research/2026-12-15-gpui-kit.md)

- `pnpm gpui:quality` 使用隔离配置、测试剪贴板和同一个 Kit Root。在 macOS Metal 上覆盖 30 个场景和紧凑菜单，检查标签折叠与筛选、鼠标和键盘选词、相对路径复制、侧栏滚动、字号步进、模态焦点、快捷键、通知生命周期及撤销。40 组像素和瓦片比较均无差异。
- 已运行格式检查、严格 Clippy 及工作区测试。因磁盘空间有限，工作区测试对三个包关闭调试信息并限制两个构建任务，未修改版本库构建配置。
- 本轮硬件为 Apple Silicon Mac。Windows、Linux、跨物理显示器拖动和系统剪贴板仍需实机复核。

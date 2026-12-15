# Tauri → GPUI 功能核对表

2026-12-14 第一轮逐模块核对。按用户指定范围跳过人物模块，包括人物设置、识别、审阅和标记。对照对象为桌面应用，浏览器演示的伪数据、WebView 通信与打包方式不属于原生端的产品行为。调试工具单列。

以 [App.tsx](../../apps/desktop/src/App.tsx)、[store.ts](../../apps/desktop/src/store.ts)、[React 组件](../../apps/desktop/src/components)、[前端逻辑](../../apps/desktop/src/lib) 和相邻测试为依据。GPUI 路径相对于 [desktop-gpui/src](../../apps/desktop-gpui/src)。下表固定第一次核对结果，后续变更和证据写在末尾，避免把未验证的代码记成通过。

- **已有** 主要逻辑在两端可查，仍需行为验收。
- **已改待验** 本轮调整工作顺序前已开始实现，需回归。
- **差异** 两端都有对应功能，至少一项操作或结果不同。
- **缺失** 缺少入口或关键行为。

## 工作区、目录和导入

| 编号 | Tauri 依据 | 结果与 GPUI 位置 | 验收动作与预期 |
| --- | --- | --- | --- |
| W1 | App.folderGuide、FolderGuide | 差异 · shell/guidance | 新配置、关闭侧栏、取消选择、首次导入、已有目录重置各跑一遍。取消不推进，导入后依次进入网格、单图、检查器，可跳过并记住进度。GPUI 需校对下一步实际切换视图和隐藏面板的锚点。 |
| W2 | store、Toolbar、layoutSizing、ResizeHandle | 差异 · workspace、shell | 左右面板默认 240/266，范围 168–420/220–480，中心至少 360。已有拖动和窄窗让位，补双击复位、方向键 8、Home/End 与可访问名称。 |
| W3 | folderRestoration、workspacePersistence、UnavailableFolder | 已改待验 · app/profile、browsing/history、library | 无命令行参数恢复活动根、子目录及根级缩略图方向，移除后忘记该根。显式路径优先，未知根不可自动打开。 |
| W4 | UnavailableFolder、App.handleRefresh | 差异 · browsing/library、settings | 多根独立检查，某根离线时其他根可用。保留失败位置，重试失败再提供重新关联，未验证注释必须明确确认。刷新重查各根和当前目录。GPUI 只恢复一个根，重关联走设置。 |
| W5 | useFolderDrop、ImportOverlay、folderImport、folderImportNotice | 缺失 · shell/drag | 拖入预览至多四个目录名和剩余数，离开隐藏。逐个注册，激活首个成功项，索引反馈独立，失败可重试，成功自动收起。当前只临时打开单目录，混合拖入可能忽略目录。 |
| W6 | FolderSettingsMenu、folderOrdering | 已改待验 · browsing/folders、directory | 导入顺序、名称自然升降序，拖动默认关。开启回到导入顺序，名称排序关闭拖动。补按落点前后插入、不可见根保序和本地化排序。 |
| W7 | Sidebar、directorySearchTree、FolderNameButton | 差异 · browsing/directory、folders | 搜索、展开祖先、定位、收起、清空、超长路径提示。新接入按索引搜索和定位，仍需核对搜索祖先、保留多根展开、索引完成重查以及仅截断时显示路径。 |
| W8 | Sidebar 目录菜单、folderPaths | 缺失 · browsing/folders | 对右击目录复制相对或绝对路径、在文件管理器显示、同步、迁移和确认删除。根相对路径为点号。移除登记保留原件，删除子目录后退至父目录。 |
| W9 | App.folderMigration、FolderMigrationStatus | 差异 · settings、browsing/library | 确认来源、目的和备份，切换后跨页找回焦点和选片。显示暂存、恢复、失败和重启后的状态，恢复前确认。GPUI 已接 Core 和 ID 映射，入口、重启跟踪需补。 |

## 浏览、选择和搜索

| 编号 | Tauri 依据 | 结果与 GPUI 位置 | 验收动作与预期 |
| --- | --- | --- | --- |
| B1 | AssetBrowser、browsePagination、App.browsingFormats | 差异 · browsing/library、grid | 首屏非递归分页，后台逐页加载，滚动时保持焦点。空目录、无匹配、读失败可区分，失败停止并从失败页重试。当前错误仅侧栏提示，缺少原页重试。 |
| B2 | store.select、selectRange、AssetBrowser | 差异 · browsing/grid、selection | 打开目录未选时显示目录路径。Cmd/Ctrl 切换，取消后焦点落到最近余项，最后一项取消清空。Shift 以当前焦点为锚，组合键追加。现自动选第一项、取消选最小索引，可能遗留详情。 |
| B3 | burstGroups、AssetBrowser | 已改待验 · browsing/bursts | 状态栏开关，首批 24、后续 64，跨页识别，封面展开、收起回到代表帧。首次双击仅展开，已展开才开单图。网格按折叠顺序导航，胶片栏保留全部帧。筛选、关开和换目录拒绝旧结果。 |
| B4 | MetadataFilterBar、Toolbar、App.browsingFormats | 差异 · inspector/management、shell/toolbar | 最低星级重复清除，五色、三旗同组并集，组间交集，按名称、修改时间、大小双向排序。筛选异步填充和清除后恢复焦点，重试元数据失败批次，混合格式无隐式限制。 |
| B5 | SearchField、WorkspaceSearch、App.tagLocate | 差异 · shell/input、browsing/search | Cmd/Ctrl+K 聚焦，保留文件名中的 #，空白后 # 选层级标签，最近六条、全部或任一。组合输入不提交，首次方向键选首或尾，Enter 仅接收高亮项，空输入两次退格，Esc 撤销待删，清空保持焦点，错误可重试。当前一次退格即删且默认高亮首项。 |
| B6 | useAssetDrag、AssetBrowser、Filmstrip | 差异 · shell/drag、loupe/controls | 网格按显示顺序拖选片，未选中则仅一张。胶片栏仅拖该原件，主图只平移，失败要提示且可再拖。GPUI 缺胶片栏拖出与失败反馈。 |
| B7 | App 页脚、Thumbnail、AssetMetadataBadges | 差异 · shell/status、browsing/grid | 目录或活动照片路径、序号、总数、选片数、RAW 预览和完整图状态及尺寸。网格不显示 RAW 进度，切图清旧状态，空选片无残留。当前通用 Preview/Full 文案不足。 |

## 单图、胶片栏和媒体

| 编号 | Tauri 依据 | 结果与 GPUI 位置 | 验收动作与预期 |
| --- | --- | --- | --- |
| L1 | Loupe、preview/loupe、focusArea | 已改待验 · loupe、operations | 适配、20%、100% 循环跳过不可达档位，优先对准首个有效对焦区域。缩放上限 400%，不小于适配，精确值预填，Enter 提交、Esc 取消。F 切换，Alt 暂时反转。 |
| L2 | loupeInput、Loupe | 差异 · loupe/scroll | 像素滚轮随敏感度、按指针缩放，关闭时平移，修饰键覆盖，触控板捏合遵循敏感度。Tauri 纯横向滚动平移，GPUI 横滑换图，需区分原生导航事件与滚动。 |
| L3 | Loupe 导航小窗与工具栏 | 已改待验 · loupe/controls | 默认右下、四角切换、显示开关、倍率、工具栏自动隐藏、键盘可达。用户已同意复用主图平移实现小窗拖动，验证比例、方向、越界及换图。 |
| L4 | Filmstrip、ResizeHandle、filmstripWheel | 已改待验 · loupe/controls | 默认 116，高度 84–300，按横竖比例和高度更新虚拟宽度。滚动不改图，切图或变方向保持选中项可见。补标签、键盘调整和双击复位。 |
| L5 | Thumbnail、HeifTileCanvas、BackgroundPreviewPreloader、FilmstripPreviewPreloader、LoupePredecoder | 已有 · app/services、preview、loupe/full、warm、browsing/grid | 缩略图先显示，预览与详情独立，完整图分块接管，取消旧选择，预取 0–20。验证快速切换、退回预览、更新时无空帧、缓存清除、租约释放；WebView 的 Blob 和 IPC 不直接移植。 |
| L6 | RawDecoderPanel、SettingsPanel | 差异 · settings、loupe | 区分系统缺扩展和当前文件不支持，复制诊断、手动重查、Windows 商店或官方页、明确重试当前图。已有状态与重试，提示、安装入口、诊断不足。Sony HIF 锐化默认值两端不同。 |

## 检查器、标签和同步

| 编号 | Tauri 依据 | 结果与 GPUI 位置 | 验收动作与预期 |
| --- | --- | --- | --- |
| I1 | Inspector、AssetMetadataBadges | 差异 · inspector | 校对曝光、镜头、像素、色度、温度、色调、动态范围、拍摄及修改时间、大小、侧车和元数据来源。已有多数拍摄字段，缺修改时间、侧车和来源，校对文件大小单位。 |
| I2 | Inspector、assetMarking、useMarkingShortcuts | 差异 · inspector/controls、shell/bindings | 点击相同星、色、旗取消；快捷键数字直接设星，颜色按活动图切换。混合值、过滤后批量目标、切图后提交对象固定。GPUI 快捷键以整批同色为依据。 |
| I3 | TagEditor、tagTree、tagActions | 差异 · inspector/controls、management | 层级创建、移动、重命名、三态已有。补候选搜索、最近/常用/树排序、只读内嵌词、创建失败保留输入、阻止移入后代。Ctrl+T 只重复最近成功赋值。 |
| I4 | TagDeletionToasts、tagDeletion、undoWindow | 缺失 · inspector/management | 删除词及子树、移除单张上的标签保留 3 秒撤销，原 ID 和来源不变，互斥冲突，退出取消。当前确认后立即写入。 |
| I5 | TagSyncIndicator | 缺失 · app/services、inspector | 无选片仍监听 XMP 队列，空队列不占焦点，待写、失败和重试在同一位置。现只有设置快照。 |
| I6 | Inspector、FolderMetadataSyncDialog、useFolderMetadataSync | 差异 · operations、settings | 单张及目录非递归同步，阶段、取消、成功、跳过、失败、结果不确定分开。ExifTool 缺失时保留请求，选择、安装或重查成功再继续，不能盲目重做不确定动作。 |
| T1 | useTagBrowse、TagBrowseControls、store.setSidebarMode | 差异 · browsing/catalog、shell | 浏览与标签独立保留视图、选择、排序、查询。标签树搜索保留祖先，逐级展开，全部标签与侧栏单选，顶部组合查询独立。GPUI 平铺且查询与浏览共用。 |
| T2 | TagBrowseBreadcrumbs、App.tagLocate | 差异 · browsing/catalog、library | 平铺/树布局记忆，文件夹与照片、面包屑逐级跳转，分页与条件变化，单图退出筛选时暂留，定位回最深祖先及后续页。已改定位和布局记忆，需补导航和异步恢复。 |
| T3 | TagScanControls、useTagBrowse、useSidecarMetadata | 差异 · settings、app/services | 全部根或指定根扫描、暂停、继续、取消、进度与错误。当前仅设置内的当前目录；目录预热、扫描后更新树和显示目录需核对。 |

## 文件操作、设置和支持工具

| 编号 | Tauri 依据 | 结果与 GPUI 位置 | 验收动作与预期 |
| --- | --- | --- | --- |
| F1 | AssetContextMenu、ExternalAppsSettings | 差异 · operations/panel、settings | 照片右键按点中项打开原件，默认程序、按配置顺序的子菜单、更多、进入应用设置、复制路径、定位。GPUI 当前用操作对话框，应用缺编辑与重排。 |
| F2 | ConfirmTrashDialog、useDeferredDeletion、App.handleTrashAssets | 缺失 · operations | 确认范围和根的删除方式，照片延迟 3 秒，立即从结果隐藏，撤销不触盘，重复请求去重，关窗取消，失败恢复并报告。当前为全局删除偏好且立即提交。 |
| F3 | App、api 的文件恢复 | 已有 · operations、settings | 按文件列出未完成记录，重试仅数据库部分，部分成功不重放。验证隔离副本和侧车，源文件保持不变。 |
| S1 | SettingsPanel、workspacePersistence | 差异 · settings/general、panel、navigation | 中英文、常规/显示/媒体/快捷键/应用/关于、Tab 圈定、Escape 关闭。字号 80/100/125/150/175%，缩放 50–400% 步长 25 默认 200，已改范围，仍需滑块、大字体窄窗和双语动态提示。 |
| S2 | cacheSettings、SettingsPanel | 差异 · settings | 1–500 GiB 输入，非法/不变禁用，应用才保存。自选、恢复、二次确认清除，用户事实保留。GPUI 步进立即写入。 |
| S3 | ShortcutSettings、shortcuts、shortcutInput | 差异 · shell/bindings | 二十动作、双槽、作用域冲突、单项及全部恢复、清空、Esc 取消、鼠标与滚轮。焦点在编辑/菜单/设置时不修改照片，长按不重复切换，避免一次绑定和默认动作同时发生。 |
| S4 | AboutSettings、useReleaseUpdates、App.releaseUpdates | 差异 · settings、app | 版本和固定链接，启动一分钟查一次，可关闭，失败静默、手动可重试。核对两处更新提示、最新版反馈自动消失。 |
| D1 | main、debug/DebugQueueDashboard | 缺失 · diagnostics | 仅调试构建 Ctrl+Shift+D，按需采集、暂停、手动刷新、关闭，繁忙显示上次样本及过期标识。GPUI 目前只有性能探针。 |
| D2 | common/PerfHarness、lib/diagnostics、components/ui | 已有 · diagnostics、ui | 使用原生等效回读、首屏、滚动和相机探针。通用输入、弹层、菜单、滚动、分隔条优先 Kit 和 Base，组件行为由相应业务场景验收。 |

## 第一轮验证记录

- 初步 GPUI 单测 40 项通过，3 项相机测试默认忽略。覆盖连拍投影、目录恢复策略、数字名称排序、缩放循环、胶片尺寸。
- macOS Metal 离屏检查完成，含 27 个界面状态和 HIF 双路径像素检查。新的导航小窗拖动、目录菜单及系统拖放尚无专项证据。单次回读不能证明跨屏、系统弹窗或真实手势。

## 2026-12-15 统一修改与回归

本轮覆盖上表 40 项，保留首次核对时的状态以便追溯。下表列出实际改动和能复现的验证范围。单测覆盖规则，离屏检查覆盖指定操作，系统对话框、实机拖放和跨卷恢复仍需单独验收。命令和数据见[验证记录](../research/2026-12-15-gpui-parity.md)。

| 编号 | GPUI 处理结果 | 证据与边界 |
| --- | --- | --- |
| W1–W2 | 导入打开成功后推进引导，下一步切换视图并显示检查器。Base 分隔条支持键盘、双击复位和可访问名称。 | 离屏引导、左右拖动和窄窗，单测覆盖方向、边界和复位。系统选取器取消需实机复核。 |
| W3–W4 | 按已登记根恢复路径、方向。限制并行检查数并独立回报离线根，重试后允许重新关联。 | 历史与移除单测，Core 重新关联回归。断网、重连的完整 UI 流程待验。 |
| W5–W6 | 目录选择与拖放共用登记流程，优先首个成功目录。状态栏展开查看每根索引结果，失败可重试，完成 6 秒后收起。手动顺序与 ICU 中英文自然排序互斥。 | 单测覆盖预览上限、提前到达的索引事件、重名顺序和拼音数字排序。多卷混合拖放待验。 |
| W7–W8 | 保留多根展开状态，搜索带祖先且回车定位首个命中，索引更新后重查。Kit 目录菜单按点击路径操作，区分移除登记与删除原件。 | 目录行映射、相对路径和移除保留原件有单测，离屏覆盖虚拟滚动。完整路径提示仅在实际文本宽度超出可用列宽时启用，离屏图包含长短两类名称。 |
| W9 | 目录菜单可发起迁移，跟踪当前任务。设置读取 Core 日志呈现中断或保留来源状态，确认后再恢复。 | 隔离目录验证迁移后的跨页 ID 映射和保留原件。真实跨卷中断与重启待验。 |
| B1–B3 | 保留失败页游标，打开目录不预选，按选中顺序回退。连拍仅折叠网格，切目录或筛选使旧结果失效。 | 分页、范围与取消选片、连拍和迟到结果单测。另测 10 万项首屏。 |
| B4–B5 | 补齐即时元数据结果、失败重试、组合筛选、标签搜索焦点、首次高亮和两次退格。无照片也可按需加载并重试词表。 | 单测覆盖组合查询和 Unicode，离屏覆盖输入法、筛选不改照片、方向键、回车、退格、清空及空目录。 |
| B6–B7 | 网格拖可见选片，胶片栏只拖当前项。显示文件路径、总数、选片及单图 RAW 和完整图状态。 | 目标顺序单测、相机加载与切换离屏检查。操作系统接收端仍需实测。 |
| L1–L2 | 适配、20%、100% 循环，精确倍率、对焦框定位、缩放灵敏度、横向平移和独立导航事件。 | 缩放、裁切、滚轮单测，离屏覆盖缩略图到预览的切换。 |
| L3–L4 | 导航小窗四角和显示选项，按用户同意的交互将小窗位移换算为主图平移。胶片栏使用 Kit 横向虚拟列表和 Base 分隔条。 | 离屏拖动与滚动、胶片尺寸和边界单测。实体多屏切换待验。 |
| L5–L6 | 保留 Core 预览、预取与完整图交接。新配置默认开启 Sony HIF 锐化。区分 RAW 扩展缺失和文件不支持，增加诊断与重查入口。 | ARW/HIF 真样片、像素回读、快速切换与资源释放。Windows 安装和重查待验。 |
| I1–I3 | 补充本地时间、十进制大小、侧车及来源，按活动图切颜色。增加候选标签、层级检查、最近和常用排序及内嵌词。 | 标记、批量编辑、层级写入、移动与混合选片回归。 |
| I4–I6 | 照片标签和词表删除按原对象延迟提交。检查器无选片仍呈现 XMP 队列。缺少 ExifTool 时暂存同步请求，提供配置与重新检测。 | 标签冲突与嵌套删除单测，单张撤销离屏验证。未执行真实安装或不确定写入后的重试。 |
| T1–T3 | 分离目录与标签视图、焦点、排序及查询。树搜索保留祖先，支持面包屑、分页定位和按根扫描。 | 树搜索、父子过滤、分页与 Core 扫描回归。长时间扫描中切换视图需实测。 |
| F1–F3 | 网格、主图和胶片栏复用 Kit 菜单。应用可编辑和重排。照片删除按目录策略确认，隐藏 3 秒且可撤销，保留逐文件恢复入口。 | 临时副本验证复制、移动、重命名和侧车，离屏撤销只用临时路径。未对用户原件执行删除。 |
| S1–S4 | Kit 滑块、字体档位、缓存输入校验、快捷键焦点保护、应用设置与更新状态。 | 单测覆盖范围和快捷键冲突，离屏检查设置焦点、语言、窄窗和滚动。在线更新与系统安装入口未实测。 |
| D1–D2 | 调试构建按需显示队列与过期状态。保留原生首屏、滚动、相机和离屏探针。 | Debug 构建和 Release 探针通过，物理显示延迟和跨平台性能另计。 |

人物模块及手动画框按用户要求排除。核对过程中未改动 Tauri 命令、共享数据契约或照片存储格式。

## 2026-12-15 第二轮逐项复核

第二轮状态以[逐项实测表](../research/2026-12-15-gpui-ui-audit.md)为准。保留上面的初查和分组记录供追溯。初查把标签树、过滤和分页放在一起，遗漏了切换前后浏览计数、文件夹卡片所在区域、跨目录预览和选片返回。引导步骤也曾误写为强制切换视图。现在按每个编号分别记录布局、输入、结果和未覆盖条件。

回归时先从有照片的目录切到标签，核对浏览数不变。点击树节点后只显示命中文件夹，单击聚焦，打开后检查直属命中照片、子目录、预览和检查器，再定位回原目录。按钮和卡片分别看悬停、按下、松开与移开四个时刻。只有数据规则测试的条目保留界面待验状态。

## 2026-12-15 用户流程与隐藏入口复核

见[流程对照、版本范围、实测记录和 Windows 步骤](../research/2026-12-15-gpui-workflow-audit.md)。本轮重点是空结果和标签目录中的打开目标、批量色标、标签选择器内的滚轮输入、快捷键冲突及持久化。原生双端实测、GPUI 离屏交互和源码推断分开记录。Windows、真实触控板、异常退出和完整人物审阅仍需单独验收。

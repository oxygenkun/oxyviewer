# 前端基础控件与样式

OxyViewer 保留原生 CSS，通过 `styles/foundation.css` 统一语义颜色、字号、控件尺寸、
间距、圆角和顶层浮层层级。`styles/controls.css` 提供低优先级的公共外观和交互状态。
普通控件采用紧凑规范；缩略图、画布与拖动区域的几何仍由业务组件管理。
不要把不同用途的颜色或局部 stacking context 强行合并。

## 样式继承与扩展

- 颜色、字号、圆角使用 foundation 中的语义变量。常规文字使用
  `--font-size-body` / `--font-size-small`，选中态使用 `--surface-selected` /
  `--line-selected`，不要在业务组件复制一套近似色值。
- `Button` 自动带上公共 `ui-button` 样式；没有 class 的普通按钮也有相同默认外观。
  input、textarea、原生 select 自动获得公共外观、焦点、错误和禁用状态。
  有业务 class 的照片卡片、树行、画布按钮只共享字体、颜色继承、焦点与禁用规则，
  不强制变成横向按钮布局。新增常规操作应使用 `Button` / `IconButton`。
- `role="menu"` 和 menuitem / menuitemradio / menuitemcheckbox 自动获得同一套
  菜单外观、悬停、键盘高亮、选中和禁用状态。分隔线使用 `role="separator"`，
  危险操作使用 `data-variant="danger"`，普通浮层使用 `ui-popover`。
  Portal 挂到 body 也能从根节点继承语义变量；菜单层位于对话框上方。
- 默认外观与状态放在 `:where(...)` 中，避免选择器优先级压过组件变体。
  功能 CSS 只定义布局和确有用途的差异，例如标签层级缩进、胶囊标签、快捷键键帽、
  人物框和照片标记色；不要通过后代 button/input 选择器重定义整个控件主题。
- 先扩展公共组件的语义变体，再考虑局部样式。新增控件应自动沿用现有外观和状态，
  无需复制颜色、边框、字号、焦点或 disabled 规则。

## 公共组件

`apps/desktop/src/components/ui` 提供：

- `Button`：secondary、primary、danger、ghost，small/regular 尺寸；默认
  `type="button"`。loading 保留文字、显示图标、标记 aria-busy 并禁止重复操作。
- `IconButton`：要求 label，为纯图标操作提供可访问名称。
- `Field`：单个 input 的 label、hint、error、suffix，自动关联 id 与描述。
  多个选项仍应使用 fieldset；不要用它包装复合选择器。
- `DropdownMenu`：复用 Radix 菜单原语，Content/SubContent 统一 Portal、边缘避让、
  方向键循环和快捷键隔离；默认外观由语义 role 自动应用。
- `Select`：单选设置菜单，支持文字或具名图标入口、当前选项标识、禁用选项、
  键盘导航和关闭后焦点返回。options 与 value 保持类型一致，允许空字符串作为根级选项。
  可提供 container，把嵌套菜单挂在所属浮层中，避免外层的点击外部处理误关闭。
- `Dialog`：基于 `@radix-ui/react-dialog` 的受控模态窗口，提供标题、描述、
  焦点限制、初始焦点和关闭后焦点恢复。调用方必须明确是否允许点击背景关闭。
  键盘事件在弹窗内停止冒泡，避免触发背景快捷键；Escape 由 Radix 处理。
  没有持久 Trigger 时会记录打开前焦点，也可显式提供 returnFocusRef。
  返回目标已被移除时不会聚焦失效 DOM。

## 渐进迁移

基础组件及删除确认使用同目录 `*.module.css`，由 Vite 处理。
全局 CSS 只保留基础规则、现有区域布局和共享变量；新增组件优先使用 CSS Modules。
公共组件拥有自己的状态样式，不在业务 CSS 中通过后代 button/input 选择器覆盖。

第一批接入：删除确认、设置关闭按钮、缓存操作与容量字段、外部应用操作与编辑字段、
RAW 操作按钮。删除确认默认聚焦取消；点击背景、Escape、取消按钮均可关闭；
仅确认按钮触发文件操作。其专属旧全局样式已移除。

文件夹标题栏的更多操作使用 Radix Dropdown Menu，包含排序 RadioGroup 子菜单和
拖动开关 CheckboxItem。定位、边缘避让、方向键导航和关闭后的焦点返回由 Radix 管理；
菜单继承公共 role 样式，局部 CSS Module 只定义图标栏布局，键盘事件不冒泡到照片快捷键。

标签编辑的排序、改名/移动/删除菜单、工具栏排序和人物面板选择器使用公共菜单组件。
标签、文件夹和照片右键菜单共享同一套外观；设置选项、人物操作使用公共 Button。
设置窗口与人物管理的容器尚未整体迁移到 Radix；后续按组件逐步接入，
不同时引入 Tailwind 或另一套成套视觉系统。

## 键盘与鼠标快捷键

[input.toml](../INPUT.md) 为双槽设置增加一层按视图匹配的覆盖。Core 在启动和文件保存后解析整份配置，
两个宿主共用命令类型。WebView 的 `resolveFileBinding` 在捕获阶段处理覆盖，`resolveSlots`
在冒泡阶段处理原键位，两者共用 `dispatchViewerCommands`。GPUI 在对应的 Viewer 上下文中
用 NoAction 屏蔽被覆盖的内置动作，再用原键鼠事件区分长按和录入。热加载时只替换被标记的文件覆盖，保留 Kit 和内置按键。
校验失败时保留当前映射，在工作区和快捷键设置中显示错误位置。文件映射不写回双槽。

设置中每个操作保留两个独立键位，支持键盘、中键、前进／后退侧键、四向滚轮及
Ctrl/Alt/Shift/Meta 组合。鼠标使用与 [mpv](https://github.com/mpv-player/mpv/blob/master/input/keycodes.c)
一致的 `MBTN_MID`、`MBTN_BACK`、`MBTN_FORWARD`、`WHEEL_UP/DOWN/LEFT/RIGHT` 名称；
WebView 若报告额外鼠标按钮，也按 `MBTN9` 起的编号处理。左／右键保留给选择、拖动和菜单。
罗技手势键等被驱动接管的专用键需要先在鼠标软件中映射成键盘组合。

录入时单独按修饰键继续等待；Backspace/Delete 清空，Esc 取消。沿用原有本地存储和
按视图检查冲突的规则，已有键位与默认键位保持不变。网格、Loupe 及标记操作共用
输入分发器；只消费实际匹配的鼠标输入及其释放事件，避免侧键触发 WebView 历史导航、
中键默认动作或已绑定滚轮同时缩放／滚动。未绑定滚轮沿用原行为；输入框、弹窗、菜单、
设置与受抑制视图不触发照片操作。

「设置 → 显示」中的「直接滚轮缩放」默认开启，选择保存在本地。启用后，单图查看中的垂直滚动
以光标位置为锚点缩放，包括触摸板双指上下滑动，纯水平像素滚动仍可平移。关闭时，无修饰键的像素滚动
按两轴平移，按住 Ctrl 滚动可缩放。按行或按页报告位移的滚轮直接缩放。捏合与像素滚轮的缩放灵敏度
可在同一设置中调节，默认 200%，范围 50%–400%。
macOS 用户可在辅助功能的触控板选项中启用三指拖移，放大照片后无需按压即可平移。
Loupe 通过同一指针捕获会话处理平移，在结束、取消或失去捕获时清理状态。

## 重复上次标签

网格与 Loupe 共用“重复上次标签（添加 / 取消）”操作，默认 `Ctrl+T`，可在设置的
标记快捷键中修改。会话内记住最近一次成功添加、移除或创建并分配的自定义标签 ID；
改名或移动后仍指向同一标签，删除它或其祖先时清除记录，重启后需先操作一次标签。
没有记录时不修改照片。多选时逐张切换：已有该标签就移除，否则添加。

重复操作读取当前数据库分配，经现有标签 IPC 修改，并刷新标签、详情及筛选结果查询。
标签编辑与重复操作共用串行 mutation scope，避免快速连按或切换视图后使用旧状态。
输入框、弹窗、菜单、设置及长按重复事件不触发照片标记。

## 验证

运行 CONTRIBUTING.md 中的 `pnpm check`、`pnpm test`、`pnpm build`。
基础测试覆盖 loading 防重入、字段关联、Tab 循环、快捷键隔离及 Escape 焦点恢复；
单选菜单覆盖空值、禁用选项、键盘选择、Portal、Escape 和焦点返回；
AssetBrowser 测试覆盖确认删除的原有选择范围。
UI 变更还应在浏览器检查背景关闭、Shift+Tab、长文件名和设置页的真实布局。

## 图片标签移除

图片标签的 × 经确认后移除当前图片该标签的手工和 Sidecar 来源；数据库变更与
持久 XMP 同步请求在同一事务提交，再由后台更新 Sidecar 关键词。同步失败保留请求供重试。
这不删除全局标签定义，也不影响其他图片；人物来源仍由人物管理中的停止同步操作控制。

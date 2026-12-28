# 用 input.toml 自定义快捷键

在桌面版「设置 → 快捷键」点击「编辑 input.toml」，应用会用系统编辑器打开当前配置。
文件不存在时会自动创建[起始模板](../crates/oxy-core/src/input/default.toml)，包含默认键位和使用说明。
已有文件会原样打开，即使为空或存在语法错误也不会被覆盖。

模板中的默认键位已用 `#` 注释，首次打开不会改变界面中保存的设置。
去掉目标键位前的 `#` 并修改，或在已有分区内新增键位。保存为 UTF-8 后自动生效，通常不到一秒。
也可以参考[完整示例](examples/input.toml)。

想在单图中按 V 给当前选片打五星并切到下一张，可以在模板已有的 `[loupe]` 下添加 `v` 这一行。

```toml
[loupe]
v = ["marking.rating5", "loupe.nextAsset"]
```

## 复用同一组动作

在 `[actions]` 给常用操作取名。下面的配置中，网格里按 V 会把选中的照片评为五星并标记为接受。
在单图里按 V 还会前进一张。鼠标前进侧键可以单独执行标记，停在当前照片上。

```toml
[actions]
pick = [
  "marking.rating5",
  "marking.accept",
]
panels = ["ui.toggleSidebar", "ui.toggleInspector"]

[global]
"Ctrl+Shift+i" = "actions.panels"

[grid]
v = "actions.pick"

[loupe]
v = ["actions.pick", "loupe.nextAsset"]
MBTN_FORWARD = "actions.pick"
"Ctrl+WHEEL_UP" = "loupe.zoomIn"
"Ctrl+WHEEL_DOWN" = "loupe.zoomOut"
Space = false  # 仅在单图中禁用空格
```

- 字符串表示一条命令，数组按顺序执行，`false` 拦截该键并禁用原动作。更换键位时，若想同时停用旧键，可给旧键赋值 `false`。
- 键名中含有 `+`、标点等字符时加引号，例如 `"Ctrl+,"`。字符串外的 `#` 开始一行注释。
- 用 `actions.名称` 引用命名动作。定义可放在引用之后，值为内置命令或内置命令数组。名称区分大小写，不能包含句点或首尾空白。中文名用引号括起来，如 `"精选" = "marking.accept"`。
- 命名动作不能嵌套引用。每个键位展开后最多执行 32 条命令。Tauri 设置页的映射清单显示展开后的顺序。

## 作用域和优先级

1. `[grid]` 只在网格生效，`[loupe]` 只在照片单图生效。视图专属映射优先于 `[global]`，与表的书写顺序无关。
2. `[global]` 用于两个视图。如果命令只适用于一个视图，映射会自动限定到该视图。
3. 没有匹配的文件映射时使用界面中保存的快捷键。界面里的清空和重置只修改这两组键位。移走文件或清空其内容即可撤销文件映射。

同一表内的键名经大小写和别名转换后若指向同一按键，最后一个有效映射生效。

## 保存和错误提示

应用会等文件内容稳定后再校验整份配置。TOML 语法、键名、动作引用、命令或执行顺序有任何错误时，
本次修改都不会生效，本次运行中上一次有效的映射仍可使用。若启动时文件已经有错，使用界面保存的快捷键。
修正并保存后，应用会自动更新映射并清除错误提示。

工作区提示第一处错误，「设置 → 快捷键」列出本次校验发现的错误。例如 `input.toml:7:9: v: unknown command 'loupe.nex'`
表示第 7 行第 9 列开始的命令有误。行列从 1 起算，中文按字符计数。多行数组会定位到出错的命令。
文件读取失败或超过大小限制时，提示相应原因。

编辑器、输入法、菜单、弹窗、快捷键录入和视频播放器保留各自的输入处理。系统或窗口截获的键可能无法传到应用。

## 文件位置

Tauri 与 GPUI 默认从同一数据目录读取文件，上限 256 KiB。仅点击编辑且文件不存在时创建模板。浏览和热加载都不会写入文件。浏览器演示不读本地文件。

- macOS 为 `~/Library/Application Support/app.oxyviewer.desktop/core-v2/input.toml`
- Windows 为 `%APPDATA%\app.oxyviewer.desktop\core-v2\input.toml`
- Linux 为 `$XDG_DATA_HOME/app.oxyviewer.desktop/core-v2/input.toml`（未设置时从 `~/.local/share` 开始）
- GPUI 使用独立配置时为 `$OXY_GPUI_HOME/data/core-v2/input.toml`

## 键名

字母大小写等价。用 `Ctrl+`、`Alt+`、`Shift+`、`Meta+`（或 `Cmd+`）显式指定修饰键。
支持单个可见 ASCII 字符（加号用 `PLUS`，井号用 `SHARP`）、`Space`、`Enter`、
`Left`、`Right`、`Up`、`Down`（也可写 `ArrowLeft` 等）、`Home`、`End`、
`PageUp`、`PageDown` 和 `F1` 至 `F24`。带修饰键的标点以系统实际报告的字符为准。

鼠标支持 `MBTN_MID`、`MBTN_BACK`、`MBTN_FORWARD`、`WHEEL_UP`、`WHEEL_DOWN`、
`WHEEL_LEFT`、`WHEEL_RIGHT`。左键和右键留给选择、拖动和菜单。
只有单独绑定的移动、切图、放大和缩小命令支持键盘长按重复。每个滚轮事件独立分发。

## 命令表

命令名区分大小写。只支持表内命令，不执行脚本或系统命令。

| 场景 | 命令 | 效果 |
| --- | --- | --- |
| 工作区 | `ui.toggleSidebar`、`ui.toggleInspector` | 切换左侧栏、右侧检查器 |
| 工作区 | `ui.toggleMetadata`、`ui.toggleSharpening`、`ui.settings` | 切换当前视图元数据、显示锐化，或打开设置 |
| 网格 | `grid.moveLeft`、`grid.moveRight`、`grid.moveUp`、`grid.moveDown` | 按网格移动选区 |
| 网格 | `grid.openLoupe` | 打开当前项，焦点在文件夹时进入文件夹 |
| 单图 | `loupe.previousAsset`、`loupe.nextAsset`、`loupe.showGrid` | 上一张、下一张、返回网格 |
| 单图 | `loupe.fit`、`loupe.actual`、`loupe.cycleZoom`、`loupe.zoomIn`、`loupe.zoomOut` | 适应窗口、原始像素、循环缩放、放大、缩小 |
| 单图 | `loupe.toggleFocusAreas`、`loupe.toggleNavigator` | 切换对焦区域、导航器 |
| 标记 | `marking.rating1` 至 `marking.rating5`、`marking.clearRating` | 设置星级或清除 |
| 标记 | `marking.colorRed`、`marking.colorYellow`、`marking.colorGreen`、`marking.colorBlue` | 切换色标，再按相同颜色可清除 |
| 标记 | `marking.accept`、`marking.reject`、`marking.clearPick` | 接受、拒绝或清除旗标 |
| 标记 | `marking.repeatLastTag` | 沿用当前会话的重复上次标签操作 |

Tauri 单图默认用空格键在适应窗口、20% 和 100% 之间循环，跳过不比适屏更大的档位。
布局或照片尺寸尚未就绪时，倍率显示为「—」，仍可按空格键或输入百分比。尺寸就绪后
按累计次数切换，使用当时可用的拍摄焦点，否则以图像中心为准。切换照片或执行
`loupe.fit` 会清除未生效的循环操作。
放大和缩小按钮、滚轮缩放及捏合也可在加载期间使用。图片边界未知时保留相对倍率
和缩放点，尺寸就绪后按图片边界和 400% 上限调整。

命令按顺序派发。移动选区、切图、切视图和打开设置只能放在最后，避免后续命令误用尚未加载的目标。
评分、颜色、旗标各可出现一次，连续写在一起会合并提交。重复标签走独立流程，不能和其他标记混用。
例如 `v = ["marking.rating5", "marking.accept", "loupe.nextAsset"]` 在切图前固定原选片和编辑内容。
写入在后台完成，切图不表示已经保存成功，组合没有跨命令回滚。

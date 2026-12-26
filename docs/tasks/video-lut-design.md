# 视频 LUT 预览交互与架构

适用图库 Loupe 和独立打开的视频，Tauri 与 GPUI 行为一致。
现有播放基线见 [ADR 0011](../adr/0011-in-process-video.md) 和[格式支持](../FORMAT_SUPPORT.md)。

## 看片时怎么用

点击音量左侧的 **LUT · None**，控制条向上展开一个单选列表。所有视频共享导入的文件，
每段视频独立记住一个选择。首行固定为 None，后续按原文件名排序，保留扩展名和大小写。
不要求填写名称、选择用途或指定处理顺序，也不根据文件名或文件内的 TITLE 自动分类。

```text
┌─────────────────────────────────────────────────────────────────────┐
│ 视频 LUT     仅此视频                                  ＋ 导入…   × │
│ ○ None                                                              │
│ ○ Cool Film.cube                                                    │
│ ● SLog3_709.cube                                                    │
│ ○ Warm Print.cube                                                   │
├─────────────────────────────────────────────────────────────────────┤
│ ━━━━━━━━━━━━━●───────────────────────────────────────────────────── │
│ 00:14 / 01:36           |◀    ▶    ▶|    [ LUT · SLog3_709.cube ] 🔊 │
└─────────────────────────────────────────────────────────────────────┘
```

示例名称仅用于说明。首装只有 None 和导入入口。

| 操作 | 可观察结果 |
| --- | --- |
| 点「导入…」 | 系统单选一个 `.cube`，校验成功后加入列表并应用到当前视频。取消不改变列表或画面 |
| 在列表选文件 | 替换当前 LUT，始终基于未套表的画面重绘。面板保持展开便于比较。暂停和末帧也刷新，不跳时间、不改变声音。悬停不应用 |
| 选 None | 关闭当前视频的 LUT 并记住，恢复原播放器的色彩处理。保留所有已导入文件 |
| 切换 A → B → A | B 首次打开默认 None。返回 A 自动恢复 A 的选择。关闭窗口、重启或换桌面宿主后同样恢复 |
| 收起、Esc 或点击画面 | 收起并保留已生效选择。第一次 Esc 还焦到 LUT，第一次画面点击只收起。之后才交给播放器处理 |

**可见状态。** 收起显示 `LUT · None` 或 `LUT · 文件名`，启用时使用主题强调色。
长名截断，悬停及读屏提供完整名称。窄窗优先省略音量百分比、缩短滑杆，保留 LUT 入口、
中央播放组和静音。列表限高可滚动，None 和导入始终可达。重复文件名只在冲突时附加序号。

**加载和错误。** 导入、应用、保存各有独立反馈。单选标记跟随请求，
切换中显示「正在加载 LUT…」，收起按钮仍反映实际画面。导入失败时显示错误。
应用失败撤回单选标记，保留上一次生效的选择。
保存失败保留本次画面并提供「重试」。缺少已保存的表时显示 None 并提示重新导入，
不自动覆盖旧记录。渲染能力不足时保留观看能力并说明原因。LUT 错误不得触发关闭视频。

**宿主约束。** [React](../../apps/desktop/src/components/loupe/VideoLoupe.tsx) 用语义化按钮、
单选组和原生文件对话框。[GPUI](../../apps/desktop-gpui/src/loupe/video.rs) 在现有工具条范围内组合
Kit 按钮、Base `RadioGroup` 和 `Radio`，按稳定 ID 标识列表项。
让展开区和播放工具组成为同一测量容器的相邻子项，避免嵌套工具条抢方向键。
单选组沿用宿主的键盘交互。
展开、选文件和键盘焦点在控件内时保持显示。关闭后重启自动隐藏计时。

Tauri 的原生层和 GPUI 的部分后端只为一个控件矩形留空。沿用现有 `controls`，
展开或收起立即重新测量整块不透明面板，限高于舞台内，不改视频视口和宽高比。
避免独立浮层被视频遮住。覆盖播放、暂停、全屏、缩放及检查器开关。

## 色彩与渲染

应用只接收一个可选的 LUT ID。所有表共用采样逻辑，每帧最多查一次表。用户直接选与素材匹配的文件。
相机 Log 转换表和普通调色表可以放在同一列表中。若希望同时做转换与调色，可直接导入已经合并的表。

- **None** 沿用当前 [player](../../crates/oxy-media/src/video/player.rs) 的全部色彩处理，
  不分配 LUT 纹理、不增加绘制步骤。
- **已选文件** 默认将按源矩阵与范围解码的非线性 RGB 送入 LUT，保留未标记的相机 Log 编码。
  约定输出为 Rec.709 原色、显示 Gamma 2.4，再转换到目标 sRGB。既不重复套用源色彩变换，
  也不按文件名切换处理方式。其他输入或输出约定可能出现色差。
- **明确标记 PQ/HLG 的视频** 保留原有 HDR → SDR 映射，将映射结果转到上述 SDR 工作空间再查一次表。
  此处只依赖视频传递函数标记，不解析 LUT 用途。首版不支持直接以 PQ/HLG 编码为输入的表。

**嵌入后端。** 当前是固定版本的 `vo=libmpv`，其 [GPU render API](https://github.com/mpv-player/mpv/blob/v0.42.0/video/out/gpu/libmpv_gpu.c)
使用 `gl_video`。[mpv 0.42 的选项](https://github.com/mpv-player/mpv/blob/v0.42.0/DOCS/man/options.rst)
将 `image-lut` 限于 `gpu-next`，不能把设置属性成功当作效果已生效。
[gl_video](https://github.com/mpv-player/mpv/blob/v0.42.0/video/out/gpu/video.c)
按路径缓存用户 shader 文件。为了支持反复切换和失败回执，构建时应用
[mpv-lut.patch](../../3rdpart/video/mpv-lut.patch)，直接通过 render context 传入可选的浮点表，
在 `pass_draw_to_screen` 绑定。更新时重置缓存帧，暂停时也重新绘制。
文件内容只按数值解析，不执行用户提供的 GPU 代码。原版 libmpv 缺少该扩展时仍可正常播放。

纹理采用浮点 3D 表、R 最快、三线性插值。按每通道 domain 归一化并限制采样坐标到边界，
尺寸 N 的纹理坐标为 `(u × (N - 1) + 0.5) / N`。保留中间精度和 alpha，只处理视频有效区。
不处理黑边、控制条透明区、照片、网格与胶片栏封面。不做逐帧 CPU 回读或 JSON 传帧。

## 代码边界

- [React](../../apps/desktop/src/components/loupe/VideoLuts.tsx) 通过
  `list_video_luts` 和 `import_video_lut` 列举和导入。
  [GPUI](../../apps/desktop-gpui/src/loupe/video/luts.rs) 直接调用相同的 Core 接口。
  选择通过 `VideoAction::SetLut(Option<String>)` 进入当前会话。IPC 只传 ID、文件名和状态。
- [Core](../../crates/oxy-core/src/playback/luts.rs) 经由
  [files](../../crates/oxy-core/src/files.rs) 限量读取系统文件选择器返回的普通文件。
  导入和列举在后台执行。[会话控制器](../../crates/oxy-core/src/playback/loupe.rs)
  在打开后按视频恢复，按需加载数值表，只有明确选择且首张匹配帧成功时才写入偏好。
- [Media](../../crates/oxy-media/src/video/lut.rs) 解析、校验和上传数值表。
  [渲染线程](../../crates/oxy-media/src/video/player.rs) 在交换缓冲区或发布 IOSurface 前
  检查候选版本和 GPU 错误。失败时尝试恢复先前的表并请求重绘。

## 数据和并发

两宿主共享 `AppPaths.data_dir/video-luts-v1/`。导入时先写 `objects/<sha256>.cube`
快照，随后原子发布 `entries/<id>.json`，记录原名和摘要。ID 来自原名和内容摘要。
同名同内容复用，同名不同内容并存，不同名同内容共享对象。加载时复核摘要。
移动外部源、清理缓存、切换 None 均不删除导入文件。首版不提供移除或改名。

支持 UTF-8 3D `.cube`，上限 32 MiB，边长 2–65，必须恰有 N³ 个 RGB 三元组。
接受注释、TITLE、LUT_3D_SIZE、DOMAIN_MIN/MAX，默认域为 0–1。拒绝非有限数、
零宽或反向域、行数不符、重复指令、1D、混合 shaper 和未知指令。

[FileObservation::revision_id()](../../crates/oxy-media/src/source.rs)
作为 `clips/<revisionId>.json` 的键。图库和独立打开使用相同观测，按需查单个文件。
改名、移动或修改后按新版本处理，旧偏好保留。记录保存单个 `lutId`，显式选择 None 写入
`null`。不改 SQLite、视频、XMP 或照片元数据。使用跨进程文件锁、版本比对及同目录原子替换。
遇到其他窗口的新记录提示重开，避免覆盖。

`VideoState.lut` 的 `revision` 独立于定位代次。每个会话最多一个正在加载的表，
另保留最新目标。None 立即推进版本，无需等待旧文件读取。新请求替换尚未提交的同类命令。
`requestedId` 驱动单选标记，`applied` 驱动按钮，`pending` 和 `issue` 区分加载、应用、
保存和冲突。读取失败不覆盖已存偏好。保存失败保留已应用的画面，重试会重新提交同一选择。

## 验证

在 macOS 上先运行 `pnpm video:prepare --release`，指定真实短片和表的绝对路径。
像素回读测试需要含 BT.709、PQ 和 HLG 灰阶片的目录，参见
[播放探针](../../CONTRIBUTING.md#experimental-video-playback)。

```sh
export OXY_VIDEO_RUNTIME="$PWD/target/release/video"
export OXY_VIDEO_FIXTURES="$PWD/target/video-probe/native"
export OXY_VIDEO_LUT=/path/to/look.cube
export OXY_VIDEO_FIXTURE=/path/to/clip.mp4
cargo test --locked --release -p oxy-media --lib paused_lut -- --ignored --nocapture
cargo test --locked --release -p oxy-core --features oxy-media/video-probes --lib native_lut_reopen -- --ignored --nocapture
```

在独立资料目录中检查 A 导入、B 默认 None、重开 A、选回 None。对比暂停帧和播放中切换，
验证文件名截断、收起面板、键盘操作和自动隐藏。跨平台画面与实际相机素材的色彩需在目标环境复核。

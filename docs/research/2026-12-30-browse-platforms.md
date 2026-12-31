# 浏览和放大优化的 Windows 接续记录

本轮运行环境为 macOS、Apple M1、16 GiB、60 Hz。**以下六组 macOS 专用优化均为半完成。**
Windows 端按实测补足对应行为和验收。先确认当前后端、已有快速路径和回退条件，
再决定是否需要实现等效优化。已有共享代码在本机验证通过的部分单列在后面。
本记录保留最初的差异与验收条件。[Windows 实机复核](2026-12-30-windows-browse.md)另列实际后端、通过项和未解决的问题。

## 1.1 和 3.2 · RAW 显影接手及优先级

- macOS 的 [RAW 生产](../../crates/oxy-media/src/pipeline/raw.rs)在进入唯一显影许可前核对映射和来源。
  Core Image 可将刚完成的私有 JPEG 交给仍在等待的同一原生细节请求。
  [快速折返](2026-12-30-gpui-return.md#three-pairs-at-100-percent)的三组原生启动均从两次减为一次。
  [等待映射](2026-12-30-gpui-return.md#opening-a-raw-before-taking-the-sensor-permit)不占许可。已进入原生的调用仍要等返回。
- GPUI 使用 macOS [缓存 JPEG 取消检查](2026-12-30-gpui-delivery.md#cancelling-a-cached-jpeg-before-imageio-draws)的部分为**半完成**。
  2043.ARW 显影后提前撤销可省去 168,709,632 字节目标缓冲。已进入系统绘制的工作仍需返回。
  Windows 区分显影本身和之后的 JPEG 读取。核对实际解码器的分配、取消和失败回退，保护已接手的当前图。

- Windows 从 [后端顺序](../../crates/oxy-media/src/pipeline/raw/planner.rs)、
  [WIC](../../crates/oxy-media/src/backends/windows_wic/raw.rs)和
  [LibRaw](../../crates/oxy-media/src/backends/libraw.rs)核对。保留[扩展可选、颜色、方向、尺寸、重试及回退约束](../windows-raw.md)。
  WIC 接收路径，不能假定复用映射。[显影中折返](2026-12-30-windows-browse.md#wic-显影中折返)只允许同版本、代次、目标和后端的终态请求接手。
- 分开测显影中的 A → B → A、邻图切为当前图、不同文件争用、取消无接手者、换源及清缓存。
  [同一张 RAW 从第二顺位成为最近邻](2026-12-30-gpui-return.md#one-development-for-two-consecutive-neighbors)时，
  核对两次预读是否重复显影。已登记的当前图优先领取。记录第四张提前完成增加的纹理、内存及写入费用。
  记录原生启动次数、许可等待、焦点和视口清晰。覆盖 WIC 可用与回退 LibRaw 两组。取消后不得继续下一个后端。
  已显影 JPEG 的 GPUI 预解码接手与焦点排序可直接复测，和原生显影接手分开计数。
  用 [`rawPermit.waitUs`](2026-12-30-gpui-return.md#waiting-for-the-raw-sensor-permit-across-selections) 分开看 80 ms 快切、500 ms 切图与同图接手。
  只计首次实际获得许可并返回的后端。不要由旧任务结束时间反推许可等待，也不要把复用结果当成零等待样本。

## 1.2、3.2 和 4.1 · HIF 底图、原图与锐化

- macOS 的 [ImageIO](../../crates/oxy-media/src/backends/apple_image_io/wrapper.c)读取关联底图、分带转换并在昂贵步骤间检查取消。
  [Metal 锐化画面共享](2026-12-29-heif-delivery.md#sharing-the-metal-display-frame)仅适用于成功锐化且几何与预算满足条件的原生会话。
  [延迟写入取消](2026-12-30-gpui-cancel.md#waiting-to-write-a-sharpened-frame)还要避免等待已忙的编码器。
- macOS 两端共用的 [Metal 锐化临时缓冲](2026-12-30-gpui-foreground.md#metal-buffers-for-hif-sharpening)为**半完成**。
  一份 RGBA 加每像素一字节亮度，六对 GPUI 实窗峰值 RSS 均下降。前四对首图视口较慢，需按启动条件复测。
  Windows 分开检查 WIC 与 FFmpeg 的裁块、锐化和拼接时同时存活的缓冲。保留 CPU 边界和透明度对照，实测峰值与首次放大。
- macOS 两端共用的 [ImageIO 直接写入最终 RGBA](2026-12-30-gpui-delivery.md#drawing-into-the-final-rgba-buffer)为**半完成**。在尺寸确认和取消复核后取得 Rust 缓冲，原生绘制结束前不交付。
  Windows 核对 WIC 逐行步长、像素格式、透明度及已有输出缓冲，按实际后端检查是否还有整帧复制。保留分配器归属及失败清理，复测峰值、取消和放大。
- macOS GPUI [关闭锐化时复用每块原缓冲](2026-12-30-gpui-delivery.md#reusing-each-unsharpened-hif-crop)为**半完成**。独占领取原地转换 BGRA，并读保持 RGBA 可用。
  Windows 已对未锐化的独占 RGBA 裁块复用原缓冲。FFmpeg 压缩 JPEG 块仍单独核对 DCT 缓存复用与并读。
  保持原有裁块位置、边缘宽高、透明度和 WebView 重复读取能力。实测首张 449 的焦点和视口尾部，同机分开核对锐化开关。
- Windows 已有 [GPUI 关联底图与 Full 并发](../../crates/oxy-core/src/resources/service/loupe.rs)和
  [既有基准](../PERFORMANCE.md)。核对 [HEIF 后端选择](../../crates/oxy-media/src/pipeline/heif/planner.rs)中的 FFmpeg 及实际回退路径，
  再从[瓦片会话](../../crates/oxy-media/src/heif_service.rs)查重复复制、取消和显示缓存写入。保留 Windows 自己的关联图尺寸规则。
  按[实际产物](../../crates/oxy-media/src/pipeline/heif/artifact.rs)核对颜色。标记为 `EmbeddedOrUnknown` 的输出没有转换为 sRGB 的证明。
- 用 DSC00449.HIF 测冷、热、锐化开关、快速切走、底图缺失和 Full 失败。分别记底图尺寸、原生启动、可见首块、退出和最后归还。
  校验旋转、裁幅、接缝和锐化边缘，区分一次性接收与 WebView 可重复读取的协议。
  当前 HEIF 会话默认瓦片边长在 Windows 为 1024、macOS 为 512。核对
  [发送队列](2026-12-30-gpui-return.md#measuring-pending-full-tiles)的 6 和 24 个槽位均遵守 24 MiB 上限，边缘块按实际尺寸计算。
  [发送前持有的一块](2026-12-30-gpui-return.md#before-sending-a-tile)另计，工作线程与队列合计可高于该上限。

## 1.2 和 4.1 · HSP 与相机 HDR

- macOS [HSP Full](../../crates/oxy-media/src/pipeline/system/hsp.rs)支持接手相同在途生产，
  [分批转换并在批间取消](2026-12-30-gpui-hlg.md#leaving-the-hsp-before-jpeg-encoding)，
  [等待写入时让出转换预算](2026-12-30-gpui-warm.md#waiting-for-the-imageio-writer)。
  [Canon HDR PQ 和 Nikon HLG](2026-12-29-native-browse.md#returning-the-canon-hdr-slot-before-geometry)另有原生解码与许可边界。
- Windows 的 [HSP Full 和 Canon PQ 网格](2026-12-30-windows-browse.md#hsp-和-raw-hdr)使用随包 FFmpeg。
  S5 以限幅 HLG 主图转 sRGB，机内 SDR JPEG 仅供缩略图和预览。等待子进程、
  [分带读取](2026-12-30-windows-browse.md#full-解码与缓冲)和编码时均检查取消。
  [RAW HDR](../../crates/oxy-media/src/pipeline/raw/hdr.rs)分别核对尼康 HLG 和佳能 PQ 的独立预览。
  [佳能 PQ](2026-12-30-windows-browse.md#windows-佳能-pq-预览)和[尼康 HLG](2026-12-30-windows-browse.md#尼康-z8-hlg-预览)
  预览优先用 libheif 保留 10 位平面，在进程内分别查表转 sRGB。
  佳能 Full 另取全范围 PQ 网格，逐块校验尺寸，逐行写入画布，保留相机内嵌来源。
- 分别验证松下 S5、佳能 CR3 和尼康 NEF。核对方向、亮度、色彩与细节后再比快速切换。
  不用 SDR 预览替代 Full，不把不同后端的同名缓存当成等价像素。

## 1.2 和 4.1 · 尼康 TIFF 直读

- [条带解码、颜色和 BGRA 打包](../../crates/oxy-media/src/pipeline/system/tiff/full.rs)可复用。
  [选中图直读入口](../../crates/oxy-core/src/resources/service/loupe/tiff.rs)只放行 macOS 和 Windows 已确认本地的来源。
  [两张原图](2026-12-30-gpui-neighbors.md#reading-the-selected-tiff-strip)的每块都需与普通 PNG Full 一致。
- Windows 从 [Core 文件模块](../../crates/oxy-core/src/files.rs)核对固定卷、设备映射和各路径分量。
  UNC、映射盘、重解析点和未确认来源沿用普通 Full。不要从文件删除方式推断卷类型。
  逐块复核文件句柄的开销须另测。命中已有投影或在途请求时继续复用。
- D850、Z6 对照全部 78 块和边缘像素，检查换源、横移、折返、取消、方向与 ICC。另测读取次数、峰值和焦点到达。
  [D850 首次响应](2026-12-30-windows-browse.md#d850-首次响应与首个图层)按首个图层分组，单张与胶片栏分开。
  机内 JPEG 预览的选择和常规条带解码与直接交付分开验收。

## 2.1、2.2 和 4.1 · 系统内存压力与 GPU 计量

- [macOS 离屏回放的压力订阅](2026-12-30-gpui-delivery.md#memory-pressure-during-a-replay)为**半完成**。实窗与离屏均保留订阅时间、处理器信号及网格实际应用的级别。
  Windows 核对离屏入口能否创建和释放与实窗相同的监听，分别记录订阅成功与失败，信号合并时保留实际应用次序。
- [macOS 系统订阅](../../apps/desktop-gpui/src/app/memory_pressure.rs)和
  [Windows 监听线程](../../apps/desktop-gpui/src/app/windows_pressure.rs)共用[信号入口](../../apps/desktop-gpui/src/app/services.rs)。
  [远处缩略图](2026-12-30-gpui-admission.md#pausing-distant-thumbnails-under-memory-pressure)暂停和逐槽恢复、
  [离屏回收](2026-12-29-gpui-pressure.md#idle-memory-pressure)验证使用注入信号。
  [设备采样](../../apps/desktop-gpui/src/diagnostics/offscreen.rs)仅在能唯一归属 Metal 设备时提供分配值。
- Windows 已接入系统信号。复核警告、严重、恢复、退出与反复通知时，
  不在 UI 轮询。保留当前画面、倍率、活动租约和最近可用内容。检查远处缩略图从一个槽位逐步恢复到四个，
  严重时仅保留预算内的最近邻图。另测实际系统压力下的峰值、恢复后的再解码和放大。
- [回放脚本](../../tests/perf/gpui-perf.mjs)在 macOS 上使用 `/usr/bin/time` 或 `ps`，Windows 可设置 `OXY_GPUI_WINDOWS_RESOURCES=1` 另跑采样。
  按实际 GPU 和进程另记 CPU、工作集、专用与共享分配。保留缺失值，避免把共享内存重复相加。
  60 Hz、120 Hz 分开量合并、上传、回收与帧间隔。应用帧回调、GPU 回读与上屏时间分列。

## 2.1 和 4.2 · 目录、卷和播放

- macOS 完整目录扫描使用[批量属性](../../crates/oxy-core/src/files/bulk_attributes.rs)，
  [源版本识别](../../crates/oxy-media/src/source.rs)与 Windows 的文件句柄路径有差异。
  Windows 已在[十万文件 NTFS 目录](2026-12-30-windows-browse.md#ntfs-十万文件首屏与退出复测)复核首屏和退出。
  [首屏超预算](2026-12-30-windows-browse.md#分段复核十万文件首屏)时，分别检查枚举、属性、排序、页面到达和帧回调。
  按卷记录分页、积压、取消后占槽与物理读取，分别覆盖本地 SSD、移动盘、SMB。
  不把源文件所在卷当成缓存卷，不将热 SMB 或硬链接推算成独立冷读取。
- [播放中定位](2026-12-29-grid-work.md#skipped-frames-during-a-playing-seek)的跳帧逻辑共享，
  macOS [视频表面](../../crates/oxy-media/src/video/apple.rs)的读回和计时仅适用于本机。
  [放大之间插入视频](2026-12-30-gpui-delivery.md#playback-between-two-zooms)在 macOS 离屏检查中须处理系统主队列，
  否则三个 IOSurface 都会滞留。此项**半完成**。Windows 需在可用的嵌入窗口上调度原生消息，
  复查首次尺寸、定位后进度严格越过目标、Esc 返回原图、下一张视口和后台排空。播放器进度不能替代呈现时间。
  Windows 从 [Win32 嵌入](../../crates/oxy-media/src/video/embedded/win32.rs)与
  [D3D11](../../crates/oxy-media/src/video/d3d11.rs)查首帧、连续定位、音量、切回图片和退出释放。
- [索引与标签扫描](2026-12-30-gpui-return.md#zoom-with-indexing-and-a-tag-scan)已有独立对照。
  Windows x64 另用当前清单的 SCRFD、AdaFace 与 DirectML，验证[人物分析](../../crates/oxy-core/src/people/execution/face.rs)
  让行、持续进展和排空。分别加入视频定位、索引与扫描，再做混合负载对照。

## 共享代码和验收顺序

已显影 RAW 的 [JPEG 接手](2026-12-30-gpui-return.md#joining-a-developed-jpeg-on-the-way-back)、选中标记优先、
缩放锚点、邻图选择与提级、网格槽位、普通 Full 瓦片上限、JPEG 和 TIFF 缩略图预算、清单缓冲和跳帧逻辑先复测共享实现。
Windows 2026-12-22 的历史数据可用于定位样本，本轮仍需在同一台 Windows 机器上建立对照。
GPUI 窗口两版均用[等待目标图层构建的放大探针](2026-12-30-gpui-delivery.md#a-draw-for-each-zoom-input)。检查 `proxy=layer`，有追踪时各步 `layerOrder` 都应为 `ordered`。旧 `state` 记录只能单独复算。
共享实现还包括[标记积压时的后台摘要让行](2026-12-30-gpui-return.md#pausing-idle-summary-reads-during-a-burst)、
[最近邻 JPEG 独占输入释放](2026-12-30-gpui-return.md#releasing-the-nearest-jpeg-input-before-conversion)和
[同次选择的邻图准入记录](2026-12-30-gpui-return.md#admission-after-the-current-full)。Windows 复测要区分 RGB 转换、RGBA 原位交接和缓存命中。

已按仓库说明准备依赖、实拍文件和 Release 构建时，可从相应短测任选一条开始。每次使用独立报告目录以保留对照。

```powershell
$env:OXY_GPUI_REPORT_DIR = Join-Path $env:TEMP ("oxy-zoom-" + [guid]::NewGuid())
$photos = "tests/fixtures/cameras"
pnpm gpui:perf rapid 1 "$photos/2043.ARW" "$photos/2043.ARW" "$photos/2043.ARW" "$photos/nikon_z50.JPG" "$photos/2043.ARW"
pnpm gpui:perf rapid 1 "$photos/DSCF0075.JPG" "$photos/fujifilm_instax_mini_evo.JPG" "$photos/fujifilm_instax_mini_liplay_plus.JPG" "$photos/2043.ARW" "$photos/2044.ARW"
pnpm gpui:perf tour 1 "$photos/DSCF0075.JPG" "$photos/fujifilm_instax_mini_evo.JPG" "$photos/fujifilm_instax_mini_liplay_plus.JPG" "$photos/2043.ARW" "$photos/2044.ARW"
pnpm gpui:perf pan 1 "$photos/nikon_d850.tif" "$photos/nikon_z_6.tif"
pnpm gpui:perf heif 1 tests/fixtures/DSC00449.HIF
```

快速切换先从日志确认有在途显影。未重叠的样本另记。WebView2 只查受影响路径。
大改动按[验证方法](../PERF_E2E.md)先测同版噪声，再交替新旧版。每个主组至少三轮独立会话、各版本至少 30 次有效操作。
分别列出放大响应、焦点清晰、视口清晰、就绪率、首次、最慢、超时与失败，保留画质和资源释放检查。
只有对应平台实现、回退、像素与性能证据齐全才改变半完成状态。

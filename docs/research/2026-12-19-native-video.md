# libmpv 单文件探测与原生分辨率验证

2026-12-19 · Apple M1，16 GiB，macOS arm64，本地 SSD，Release。
延续[初版实验](2026-12-19-video-probe.md)的 libmpv 0.41.0 和系统 FFmpeg 9.0.1。
本次改动只覆盖独立 GPUI 和 Tauri 窗口。图库、照片格式、原生依赖锁定和分发包保持原状。

后续[正式 Loupe 验证](2026-12-20-video-loupe.md)记录了 macOS GPU 路径和 HDR 色调映射。
下文软件输出仍可通过独立示例复现。

## 片源和文件访问

- [扩展名表](../../crates/oxy-media/src/video/extensions.rs)提供候选提示。显式打开时，
  [files](../../crates/oxy-core/src/files.rs)拒绝网络路径、目录及已知照片类型。
  无扩展名、未知后缀和错误标成 MP4 的 WebM 均按内容打开。新增本地解码能力取决于实际链接的
  libmpv 与 FFmpeg。需要额外文件、网络或 mpv 专用脚本的输入不在范围内。
- 辅助进程复核文件版本，从同一个只读句柄通过
  [自定义流](../../crates/oxy-media/src/bin/oxy-video/input.rs)提供随机读。
  libmpv 只收到固定的 `oxyclip://selected`，回调只准打开一次。
  使用 libavformat 自动选择容器，禁用用户配置、脚本、相邻文件、外部引用、顺序章节和 MOV
  数据引用。固定 [mpv 的 libavformat 入口](https://github.com/mpv-player/mpv/blob/v0.41.0/demux/demux_lavf.c)
  并将 [FFmpeg 协议白名单](https://ffmpeg.org/ffmpeg-protocols.html#Protocol-Options)
  设为无匹配项，阻止内部协议再次打开资源。
- 回归测试用伪装成 MP4 的 M3U、FFconcat 引用本地可播放文件，用 HLS 指向临时回环监听端口。
  三种输入均报错，无画面、无监听连接，同名 XMP 未改变。播放中替换同路径文件后，
  旧会话仍可定位到原片，持旧版本重开被拒绝。此项测试不能替代系统沙箱。
  对用户明确选择的文件，系统挂载盘或同步盘的底层 I/O 仍由操作系统管理。

## 画面交付

[辅助程序](../../crates/oxy-media/src/bin/oxy-video.rs)使用
[硬解自动选择](https://mpv.io/manual/stable/#options-hwdec)的 `auto-copy` 模式，
允许失败后软件解码。用 `hwdec-current` 记录实际选择。硬解结果回到系统内存，
软件 Render API 按视频栅格尺寸生成不透明 BGRA8。关闭 VO 自动旋转，按解码器方向元数据
在渲染后旋转一次，避免软件后端对竖屏输入按错误坐标裁剪。只支持直角旋转。

[OV2](../../crates/oxy-media/src/video.rs) 每帧带 44 字节小端帧头，包含原生尺寸、
显示比例、硬解和 PQ/HLG 标志。解码画面、进程传输和纹理不随窗口缩小。
两个宿主在最终布局时按显示比例适配视口。单边上限 16384，单帧上限 256 MiB，
超限拒绝，图形设备还可能有更低上限。两个输出缓冲区轮换渲染和写入，旋转另用一个临时缓冲。
唤醒信号单独合并，写入通道没有积压槽。宿主只保留最近一个未消费的帧，定位后拒收旧代次。

## 样片实测

按[运行说明](../../CONTRIBUTING.md#experimental-video-playback)生成 5 秒动态测试图，
用 ffprobe 核对流信息。每段启用全新辅助进程，不清理系统文件缓存。
[测试](../../crates/oxy-core/tests/video_probe.rs)在宿主收到完整帧后每隔 1009 个像素取样，
与上一幅比较。计数包含启动和结束，可能漏记变化。它只能反映应用接收到的画面变化。
未测量合成器、显示器刷新、稳态丢帧率或音画偏差。

| 片源 | 原生输出 | 解码路径 | 变化画面 / 源帧 |
| --- | --- | --- | ---: |
| MKV H.264 60 fps | 3840×2160 | VideoToolbox copy | 295 / 300 |
| MP4 HEVC 12 fps | 7680×4320 | VideoToolbox copy | 59 / 60 |
| MP4 HEVC Main 10 30 fps | 1920×1080 | VideoToolbox copy | 148 / 150 |
| WebM AV1 24 fps | 1280×720 | 软件 | 118 / 120 |
| MOV ProRes 422 10-bit 24 fps | 1920×1080 | VideoToolbox copy | 118 / 120 |

- 同一批样片另测暂停、连续三次定位、继续、片尾和重播，均通过。并行编译时，
  4K60 和 8K 连续定位至最后请求画面的单次接收耗时分别约 787 ms 和 1132 ms。
  大尺寸定位还有明显延迟。
- 另测 MPEG-TS 在同一会话内从 640×360 变到 1280×720。GPUI 窗口实看 360×640
  的旋转结果和 4K 重播，Tauri 窗口实看 720×576、像素比例 64∶45 的 AVI 按 16∶9
  显示和 8K 播放结束画面。测试后关闭了窗口。AV1 验证了软件路径，未注入硬件设备故障。
- 使用 [MDN 的花朵实拍样片](https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4)
  的本地副本验证 H.264 960×540、29.97 fps、AAC，覆盖暂停、连续定位、继续、结束和重播。
  [照片性能预算](../PERFORMANCE.md)针对照片浏览。此处没有图库或预览缓存，
  [视频验收目标](../tasks/video-playback-plan.md)仍需 1080p 真窗口长时间测试。

### 1080p30 对照

复用初版 16 秒 H.264/AAC 样片，不与工作区编译或测试并行。每次重启辅助进程，
连续测 30 轮，取第 29 个有序样本为 P95。单位为毫秒。

| 操作 | 中位数 | P95 | 初版 P95 |
| --- | ---: | ---: | ---: |
| 打开到收到完整首帧 | 332 | 343 | 252 |
| 暂停定位到新代次帧 | 99 | 148 | 44 |
| 暂停时关闭 | 19 | 19 | 19 |

相比初版，当前本地 H.264 的首帧和定位耗时都增加了。多项改动同时生效，尚未分离
硬解初始化、输入探测和帧交付各自的成本。并行运行工作区测试时，另一次 30 轮的首帧
P95 升至 1037 ms，超过 800 ms 的可见首帧目标。独立运行的接收时间低于目标，
但没有计入实际呈现延迟。

## HDR 和 GPU 评估

合成 Main 10 的 PQ 和 HLG 标志均已识别，两个宿主会显示 HDR 预览提示。
[软件渲染路径](https://github.com/mpv-player/mpv/blob/v0.41.0/video/out/libmpv_sw.c)
最终输出 8-bit，未经 HDR 色调映射校准，亮度和色彩可能偏离原片。合成标志只能验证识别。

在本机独立 mpv 窗口对两段样片各运行 12 帧，指定 `vo=gpu-next`、`hwdec=auto`、
BT.2390、BT.709、sRGB 和 100 nit。两次日志均显示 VideoToolbox P010 交付给
libplacebo 7.360.1，识别出 PQ 和 HLG。虽然指定 sRGB，`video-target-params/gamma`
报告的是 `gamma2.2`，还需核实最终输出曲线。该试验独立于两个嵌入式窗口。
下一轮使用已知峰值和灰阶的实拍或校准片，在高精度 GPU 管线内先做
[色调映射](https://mpv.io/manual/stable/#options-tone-mapping)和色域转换，
再量化到 SDR。分别核对高光、黑位、肤色和宽色域。HDR 直出另需验证显示设备与合成器。

每次完整 BGRA 复制在 4K60 约 1898 MiB/s，在 8K12 约 1519 MiB/s。
优先对比 [libmpv OpenGL FBO](https://github.com/mpv-player/mpv/blob/v0.41.0/include/mpv/render_gl.h)
在独立原生表面上的呈现，测量解码回读、传输、上传及合成各段时间。
WebGL2 无法直接复用另一进程的 FBO 名称。macOS 上当前 GPUI 的 Metal `draw_surfaces`
接受全范围 8-bit 双平面 420f，需要新增经验证的表面路径才能直接处理 P010。
比较共享表面与当前 CPU 路径时，还要实测裁剪、遮挡、控件叠加、DPI、同步和销毁。
保留现有回退，直到真窗口测量和跨平台分发验证通过。

# libmpv 播放原型的 macOS 验证

2026-12-19 · [实施计划](../tasks/video-playback-plan.md) P0，macOS arm64，Release。
建议继续验证 libmpv。两个宿主已能显示同一辅助程序交付的画面。
目前没有随包发布的运行库，正式图库仍只发现照片。

> 本文记录初版 OV1。后续 OV2 已改用[单文件自动探测与原生分辨率](2026-12-19-native-video.md)。

## 运行与边界

- [构建与运行](../../CONTRIBUTING.md#experimental-video-playback)使用本机 mpv 0.41.0、
  Client API 2.5、FFmpeg 9.0.1。Cargo 固定 libmpv2 7.0.1 和 libmpv2-sys 4.0.1。
  高层绑定仅封装 OpenGL 渲染，软件输出由[独立的 FFI 模块](../../crates/oxy-media/src/bin/oxy-video/render.rs)
  处理。辅助程序约 2.5 MiB，不含动态依赖。otool 确认它链接本机 libmpv.2.dylib。
  照片路径仍使用项目固定的 FFmpeg 9.1。
- [播放会话](../../crates/oxy-core/src/playback.rs)借助 files 验证命令行指定的本地文件，
  [辅助程序](../../crates/oxy-media/src/bin/oxy-video.rs)打开前复核源版本。每段视频独占进程，
  默认静音，禁用用户配置、外部引用和相邻文件自动加载，强制 MOV 解封装。
  播放列表伪装成 MP4 的测试返回错误，同名 XMP 未改变。这些检查尚未覆盖路径在复核后
  被替换、恶意容器或所有网络协议。仅用于受信任的本地测试文件。
- libmpv 管理声音和时钟。独立线程渲染固定 1920×1080 的 BGRA 帧，单帧 8,294,400 字节。
  [管道](../../crates/oxy-media/src/video.rs)使用 32 字节 OV1 帧头。宿主保留最新完整帧，
  定位后按代次丢弃迟到结果。关闭控制管道时先暂停并停止播放，再释放渲染上下文。
  正式接入还需处理阻塞写入、按视口缩放、读句柄绑定和明确的错误分类。
- [Tauri 示例](../../apps/desktop/src-tauri/examples/video_tauri.rs)使用独立 WebView、
  仅限该窗口的实验协议和 WebGL2 纹理。[GPUI 示例](../../apps/desktop-gpui/examples/video_gpui.rs)
  使用 RenderImage 和 Kit 的 Button、Slider。没有修改正式命令、数据库、索引及缓存策略。

## 观察结果

本地 SSD 上读取 FFmpeg testsrc2 合成视频，未清除系统文件缓存。H.264 为 16 秒 MP4，
30 fps、每秒一个关键帧、AAC 音轨。HEVC 为 6 秒 MOV，30 fps、无声。两者均为 1080p、
8-bit 4:2:0。[packet_latency](../../crates/oxy-core/tests/video_probe.rs) 对每段视频新开
30 个进程，每次收到首帧后暂停、定位到分散的目标、关闭。按第 29 个有序样本计算 P95。
以下单位为毫秒，每格为中位数 / P95。

| 样片 | 打开至收到首帧 | 暂停定位至收到目标帧 | 暂停时关闭 |
| --- | ---: | ---: | ---: |
| H.264 + AAC | 242 / 252 | 37 / 44 | 13 / 19 |
| HEVC 无声 | 186 / 224 | 66 / 108 | 13 / 13 |

计时包含 files 校验和启动辅助进程。定位按新代次和播放器时间检查。没有测量显示器、
扬声器或操作系统合成器的延迟。另用交替 15/30 fps 的 H.264/AAC 片段和上述两段样片
验证画面变化、暂停、连续三次定位、继续、片尾及重播。重新播放中关闭的独立样本约
37–68 ms。早期实现直接销毁上下文曾耗时约 330–360 ms。

在临时本地应用包中查看了两个真实窗口内的色条、时间码、暂停定位和重播。
Tauri 逐帧替换按钮文案时出现点击不生效，改成文案变化时才写入，复测暂停、跳到
11.3 秒、继续和静音切换正常。GPUI 暂停后从约 4 秒跳到 11.9 秒，时间码和画面同步变化。
两个窗口关闭后均未发现遗留播放进程。

## 尚未通过的发布条件

本次未验证 Windows WebView2、Linux、随包的受控 libmpv 构建及其依赖授权。
还需在真实相机文件上测最终可见首帧、定位、十分钟音画偏差与丢帧、内存和持续传输成本。
合成片的管道计时不能代替这些指标。产品级照片混排、封面、选片与正式 Loupe 交互属于后续阶段。

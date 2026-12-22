# OxyViewer 视频播放实施方案

播放与封面已按照 [ADR 0011](../adr/0011-in-process-video.md) 改为进程内动态加载。
macOS 保留 OpenGL、IOSurface 和 Core Animation，Windows 使用应用提供的 D3D11
纹理。参见[实测记录](../research/2026-12-22-in-process-video.md)和[安装包播放检查](../PERF_E2E.md)。
下文关于辅助进程、跨进程传帧和系统 libmpv 的方案仅保留为历史记录。

2026-12-20 · macOS 已接入 Tauri 和 GPUI 正式 Loupe，支持显式打开一个本地视频。
见[运行方式](../../CONTRIBUTING.md#experimental-video-playback)、[原生分辨率验证](../research/2026-12-19-native-video.md)和[GPU 与色调映射验证](../research/2026-12-20-video-loupe.md)。
已实现图库混排、静态封面、视频筛选、只读检查器和打包流程。macOS 已实测，Windows D3D11
与 Linux X11 EGL 已接入。Ubuntu 24.04 已验证 X11 软件渲染，Windows 和 Linux
桌面安装包仍需目标系统实测。以下为原始设计，包含尚未实施的设想。
双击进入 Loupe 时首次默认静音，之后沿用上次音量和静音状态。
现有行为以[格式支持](../FORMAT_SUPPORT.md)、[预览管线](../architecture/03-preview-pipeline.md)
和[性能不变量](../PERFORMANCE_INVARIANTS.md)为准。

## 目标与取舍

让用户在照片目录中直接查看相机和手机视频。网格和胶片栏显示静态封面，进入单张视图
（Loupe）后按需播放。复用现有缩略图缓存，单独管理实时音视频。播放不修改源文件，
不生成整片代理文件，不要求用户安装系统 FFmpeg。

| 场景 | 首版行为 |
| --- | --- |
| 浏览 | 混排照片与视频，支持类型筛选。视频角标立即显示，有时长后再补充。选中、悬停和快速翻页不出声 |
| 打开 | 沿用双击或网格空格进入 Loupe，显示封面和播放键。点击播放或按空格才开播放会话 |
| 播放 | 播放、暂停、拖动定位、音量、静音、当前时间与总时长、全屏。结束停在末帧，再播放从头开始 |
| 导航 | 左右键沿用上一项和下一项。进度条有焦点时左右键微调时间。Esc 先退出全屏，再返回网格。离开视频立即停声 |
| 检查器 | 文件信息先显示，异步补充时长、显示尺寸、视频编码、平均帧率、音轨和色彩信息。未知值留空 |
| 格式 | 单个本地文件，由 libmpv 的 libavformat 后端按内容探测，解码能力跟随本机构建。优先硬解并允许回退，原生分辨率输出，按显示宽高比适配窗口 |
| 暂缓 | 字幕、多音轨切换、倍速、HDR 显示器扩展动态范围输出、剪辑、播放进度持久化。禁用网络 URL 和外部引用。4K60 与 8K 分开验证原生尺寸和实际帧率 |

扩展名只决定是否列出。无视频轨、加密、损坏或不支持的视频要给出具体原因，允许用已有的
外部打开入口。无音轨正常播放，音轨不支持或设备不可用时提示静音播放。明确标记的
PQ/HLG 源在映射通过验证前标注为未映射的 8-bit 预览，封面与播放采用相同策略。

## 选型与决策条件

优先做一个能在单图视图内播放真实文件的原型。延续 [Roadmap](../ROADMAP.md)
的宿主定位，Tauri 做发布验收，同时用 macOS GPUI 验证同一会话能否接入原生画布。
两个宿主共享播放语义，各自验证画面、焦点和窗口生命周期。

| 候选 | 优点 | 决策条件 |
| --- | --- | --- |
| Rust + libmpv | 复用解复用、解码、音频输出、音画时钟、缓冲和定位，宿主可自绘控件 | 首选验证。必须证明画面嵌入、末端显示延迟、离线分发和许可证可行 |
| 直接调用 FFmpeg 库 | 可以控制解码和 NV12 输出，复用现有工具链 | 若 libmpv 依赖无法随包发布，或交付成本实测不可接受，才验证下文备选路线。需要自行维护音频设备、时钟和同步 |
| WebView 的 HTML video | 适合做 Tauri 交互对照 | 依赖各系统 WebView 的编解码能力，无法给 GPUI 提供共用引擎，不作为统一后端 |
| 外部播放器 | 现有外部打开入口可用作降级 | 不能覆盖 Loupe 内的胶片栏、检查器和选片操作 |

**Rust 绑定。** 如果 mpvrs 指 [Cobrand/mpv-rs](https://github.com/Cobrand/mpv-rs)，
上游已经标记弃用。先评估 [libmpv2](https://github.com/kohsine/libmpv2-rs) 的事件、
属性观察、异步命令及渲染生命周期。逐项对照选定版本的
[Client API](https://github.com/mpv-player/mpv/blob/master/include/mpv/client.h)
和 [Render API](https://github.com/mpv-player/mpv/blob/master/include/mpv/render.h)。
若高层绑定缺少软件输出参数或回调支持，只在媒体辅助程序内通过
[libmpv2-sys](https://docs.rs/libmpv2-sys/) 封装缺口，确保每个句柄只有一个所有者。
原型记录 crate、原生库版本、ABI 和构建选项，通过后再固定依赖。

**构建前提。** [现有 FFmpeg](../../3rdpart/ffmpeg/source.json) 固定 9.1，
[构建脚本](../../3rdpart/ffmpeg/build.sh) 已有 MOV 解封装，解码器只含 HEVC、
MJPEG 和 rawvideo，缺 H.264 与音频。Windows 工具用 MinGW，应用用 MSVC。
macOS/Linux 的 libheif 还依赖同一套静态库，见[打包说明](../FFMPEG_PACKAGING.md)。
先用同一固定源码做独立的视频构建配置，核对 mpv 所需的音视频过滤器以及
[libass、libplacebo 等依赖](https://github.com/mpv-player/mpv/blob/master/meson.build)，
避免改变照片构建产物。统计三平台新增包体、启动成本和可重建材料。

**分发条件。** 项目提供 [AGPL 和商业授权](../../LICENSE.md)。
[mpv 默认 GPL，另有 LGPL 构建模式](https://github.com/mpv-player/mpv/blob/master/Copyright)。
优先验证 `-Dgpl=false` 和动态链接 libmpv，逐项审查 Rust 绑定、实际链接库、构建选项及
源码、替换或重链接要求。单靠配置开关或进程隔离无法判定整包的授权。未通过前仅做原型。

## 当前模块和数据流

```mermaid
flowchart LR
    UI[React Loupe] <-->|命令、布局、状态| T[Tauri]
    T <--> C[oxy-core 播放会话]
    Gp[GPUI Loupe] <--> C
    C <-->|有界命令与最新状态| M[oxy-media 解码线程]
    M <-->|进程内 Client API| H[私有 libmpv 和 FFmpeg]
    H --> A[系统音频设备]
    M --> V[IOSurface、D3D11 纹理或 X11 子窗口]
    G[网格与胶片栏] --> R[ResourceService]
    R --> P[oxy-media 静态封面]
    P <--> H
    P --> B[预览缓存与租约]
```

| 归属 | 实施入口和职责 |
| --- | --- |
| oxy-media | [video](../../crates/oxy-media/src/video.rs) 动态加载私有运行库，核对已打开文件，管理独立解码器、原生呈现和封面 |
| oxy-core | [playback](../../crates/oxy-core/src/playback.rs) 管理会话、控制、定位代次和最新帧。files 校验来源，resources 调度封面 |
| src-tauri | [video](../../apps/desktop/src-tauri/src/video.rs) 绑定窗口与会话，传递控件布局和状态，不接收视频像素 |
| React | [VideoLoupe](../../apps/desktop/src/components/loupe/VideoLoupe.tsx) 管理控件、焦点、播放区域和状态订阅 |
| GPUI | [video](../../apps/desktop-gpui/src/loupe/video.rs) 管理原生视口、控件和状态订阅，复用相同的播放会话 |

## 原始功能规划

### 文件发现和封面

- 在图库接入时使用[独立视频扩展名表](../../crates/oxy-media/src/video/extensions.rs)识别候选。核对普通枚举、macOS bulk attributes、
  [索引读写](../../crates/oxy-core/src/library/repo/index.rs)、格式筛选、排序、计数与分页。
  现有 kind 为 TEXT，沿用 schema 2。[旧快照或已完成索引](../../crates/oxy-core/src/browse/snapshots.rs)
  可先提供离线首屏，沿用后台 revalidate_directory 重新枚举，按新 revision 刷新分页。
  跨目录搜索也要覆盖从未再次打开的目录，由 library 在后台补索引。验证未变动的
  旧目录升级后能发现视频，离线失败不清空已有结果。保留用户根、标记和历史。
- 首屏只用文件摘要。封面请求沿用现有优先级、同源合并、取消和后台预热。首轮限制
  视频抽帧并发为 1，等待许可不占照片 worker，交互播放优先。探测结果按源版本在内存中
  有界复用，不为每个条目串行启动 ffprobe 和播放器。封面缓存命中时若无时长，等选中
  后再补探测。已开播放会话直接提供流信息。
- 建议 `oxy-video` 另提供静音的 poster 模式，禁用音频设备并复用选轨、旋转、色彩和降采样逻辑，
  返回摘要与一帧，media 使用现有 JPEG 编码路径。排除 attached picture，取
  `min(时长 × 10%, 1 秒)` 附近可显示帧，时长未知或定位失败则取首个可解码帧。
  缩略图长边至多 512，按像素宽高比和显示矩阵纠正画面，旋转只做一次。
- 给 [policy](../../crates/oxy-media/src/policy.rs) 和 dispatcher 增加独立封面策略版本。
  缓存身份包括源版本、选轨及抽帧和呈现策略。保留 artifact generation、lease 和浏览器
  当前目录保留规则。清预览只使静态产物和在途请求失效。连续帧不入磁盘、SQLite 或图片 LRU。
- [renderPlan](../../apps/desktop/src/lib/preview/preview.ts) 目前会为 Loupe 请求 full。
  视频显式走封面路径，前后端都禁止视频进入照片 full、邻图预解码、RAW/HEIF、锐化、
  对焦框和人物分析。切到视频时仍推进照片选择版本，防止上张照片的迟到结果覆盖画布。

### 同名文件与只读边界

[files::sidecar_path](../../crates/oxy-core/src/files.rs) 会把扩展名替换成 xmp。
例如 `C0001.JPG`、`C0001.MP4` 和 `C0001.xmp` 并存时，视频不能继承或搬走照片的 XMP。
首版视频摘要固定 `hasSidecar=false`，单文件、目录批量、索引、标签扫描和元数据任务
都跳过视频的同名 XMP。禁用视频评分、标记、标签写入、嵌入同步和人物处理。
按文件操作暂限只读打开，阻止经既有照片路径重命名、移动、复制或删除视频。
混选写操作在执行前整体提示不支持的项目，避免静默部分执行。UI 与 core 都做能力校验。
整目录迁移仍按现有文件清单处理，切换路径前取消受影响的播放并释放文件句柄。

## 播放协议与生命周期

以下为接口草案。序列化契约放在所属模块，使用 camelCase，由 `oxy-core::contracts`
显式导出。同步更新 `apps/desktop/src/lib/api.ts`、演示数据和中英文文案。
浏览器演示模拟状态和时间轴，明确标注模拟，不用于解码验收。

| 接口 | 契约 |
| --- | --- |
| `open_video` | 传浏览会话、资产标识、源版本和选择序号。core 通过 files 校验范围和当前源，先登记选择，再异步打开。返回播放会话 ID、generation 和初始快照 |
| `control_video` | 指定会话、递增命令序号及动作 play、pause、seek(positionMs)、setVolume、setMuted。串行应用，返回已接受的序号和 generation。旧请求拒绝 |
| `close_video` | 只关闭指定会话，可重复调用。旧组件卸载不能关闭新会话。打开尚未返回时也能通过选择变更取消 |
| `video-state` | 会话、generation、revision、已应用命令序号、状态、positionMs、durationMs、seekable、音量、静音、降级原因或错误。状态变化立即发布，播放进度合并至每秒约 4 次 |
| `oxy-media` 下的 `/video/{token}/{generation}/{frameId}` | 单帧二进制响应，禁止缓存。使用不可猜测、绑定窗口与会话的短期令牌。只读当前帧槽，不接受文件路径。丢失或过期直接跳过 |

**状态顺序。** 封面阶段无播放器。按播放后依次进入 Opening、Buffering、Playing。
暂停进入 Paused，定位进入 Seeking，按最后一次播放意图恢复 Playing 或 Paused。
排空后进入 Ended，失败进入 Error。所有状态均可关闭。先按选择序号拒绝迟到的 open，
再按 sessionId、generation 和 revision 拒绝过期状态。seek 推进 generation，
同一代按 frameId 去重。发布、收到响应及绘制前都复核身份。

**线程和进程。** 首版全应用最多一个活动播放会话。播放由 CoreRuntime 登记的 worker
驱动，media 管理辅助进程和管道。每个播放会话启动一次辅助程序，libmpv 直接输出声音，
PCM 不过进程边界。控制和画面分通道，stderr 限量持续排空。启动时协商协议版本、源和
输出上限。帧头带会话、generation、frameId、格式、尺寸、步长和字节数，约定字节序。
读取方先检查长度上限与乘法溢出再分配。

**输入边界。** 只接受 files 校验的只读文件，优先用受限句柄和自定义流回调，支持随机读、
取消和长度查询。禁用网络、外部引用、播放列表展开、用户配置、脚本、自动加载相邻文件、
默认按键及 OSD，参照 [mpv 选项](https://mpv.io/manual/master/)。验证伪装成 MP4 的
播放列表、外部轨和重定向不会打开第二个文件或访问网络。宿主只发送固定动作，禁止透传
任意 mpv 命令、路径或 URL。用含空格、中文和特殊字符的路径验证。

**取消和退出。** 切文件、返回网格、切目录、源改变、窗口销毁或退出时，先撤销发布权限，
请求停声、清队列并唤醒等待者。停止旧音频后才允许新会话出声。解除流读取阻塞，注销回调，
在渲染线程释放 render context 后销毁播放器。若阻塞未解除，在宿主既有退出预算内关闭管道、
终止并等待子进程。关闭超时如实报告。
锁内只换状态，文件、解码、等待和通知均在锁外。暂停限制预读，最小化默认暂停。
辅助进程意外退出时保留封面与重试入口，不影响照片浏览。

## libmpv 播放与画面交付

1. **控制。** 辅助程序的事件线程异步打开单个文件，观察 `pause`、`time-pos`、
   `duration`、`seeking`、`paused-for-cache` 和 `eof-reached`。结合文件加载、播放重启和
   文件结束事件区分正常结束、切换中止与错误。保留末帧，重播回到起点。拖动先更新本地时间，
   合并定位，松手提交最终精确定位。只允许一次定位在途，保留最后目标。旧代帧在定位前失效，
   确认本次定位后的新画面才恢复发布。命令回执不能证明目标帧已经显示。
2. **macOS 渲染。** 通过 [libmpv Render API](https://github.com/mpv-player/mpv/blob/v0.41.0/include/mpv/render_gl.h)
   绘制到 IOSurface 支撑的 OpenGL 帧缓冲。按视频方向分配原生尺寸，按显示宽高比适配。
   PQ 与 HLG 映射到 SDR。三块表面按使用权复用，状态头与 Mach 端口配对。细节见
   [GPU 验证](../research/2026-12-20-video-loupe.md)。
3. **Tauri。** WebView 负责系统选片请求、控制、状态与舞台布局。原生图层直接合成，
   页面重载、返回或关闭时解除挂载。浏览器演示隐藏入口。
4. **GPUI。** 文件菜单与单视频启动参数接入 Loupe。使用 GPUI Kit 的按钮和滑块，
   通过画布布局设置同一原生图层的位置。视频作用域隔离照片快捷键。

**后续验证。** 独立示例保留软件 BGRA 路径作对照。按 1080p30 每像素 4 字节估算，
每次完整复制约 237 MiB/s，三个紧密排列的帧槽约 23.7 MiB。分段测量渲染、传输和
最终画面，记录 CPU、内存、排队延迟和实际音画偏差。Windows 和 Linux 需要独立
验证共享纹理或共享内存的传递、裁剪、遮挡和输入焦点。各平台分别验收性能与分发要求。

## 备选方案：直接使用 FFmpeg 库

此路线仅在 P0 未通过时评估，不同时维护两套正式引擎。辅助程序使用 FFmpeg 工具链构建，
将带时间戳的 NV12 和 PCM 分别交给画面和音频消费者。用
[AVIOInterruptCB](https://ffmpeg.org/doxygen/trunk/structAVIOInterruptCB.html)
中断读取，额外协商时间基、声道布局和采样格式。

1. **解码。** [libavformat](https://ffmpeg.org/doxygen/trunk/group__lavf__decoding.html)
   打开文件、选择流并读取包。遵循 [send/receive](https://ffmpeg.org/doxygen/trunk/group__lavc__encdec.html)
   语义循环取帧，处理 EAGAIN、B 帧重排和 EOF 排空。按各流 time_base 将展示时间戳换算为
   同一微秒时间轴，统一扣除容器起点，保留音视频起始偏移。缺失 PTS 时先尝试
   best_effort_timestamp，再用已知帧时长估算并记录。平均帧率只用于展示与诊断。
2. **声音。** 用 [libswresample](https://ffmpeg.org/doxygen/trunk/group__lswr.html)
   转为协商好的设备采样率与声道布局。Rust 音频输出优先验证 CPAL。用首样本 PTS、
   已消费样本数和[设备预计播放时间](https://docs.rs/cpal/latest/cpal/struct.OutputStreamTimestamp.html)
   建立主时钟，校正重采样延迟。回调只消费有界环形缓冲，不分配、不等待、不调用 WebView。
   静音保持走时，无声视频使用单调时钟。音频欠载时输出静音并冻结媒体时间，补足后重新锚定。
   音轨先结束时由单调时钟接续，尾部不能卡住。
3. **同步。** media 在本地时钟上选取到期帧，过早等待、过晚跳过，暂停保留最后一帧。
   首轮目标缓存 200 ms PCM、最多 3 帧待显示视频，另设字节上限。使用独立音视频额度，
   避免一个满的视频队列阻塞音频和控制。提前量过大时限制解码，显示端慢时可丢弃过期视频。
   不得因消费者慢而无限堆积事件或丢掉正常音频。
4. **定位。** 拖动时即刻更新时间文本，合并请求，松手提交最终目标。使旧帧和旧音频失效，
   清空设备待播数据或重建设备流，调用 `avformat_seek_file` 定位到目标之前的可解码位置，
   `avcodec_flush_buffers` 刷新两个解码器并重置重采样器。从关键帧向前解码到覆盖目标时刻的
   画面，按样本裁掉目标之前的声音，重建时钟。暂停定位只更新画面。无法定位时禁用进度条拖动。
5. **绘制。** 独立的轻量 frame-ready 通知只携带最新帧标识，至多一个未消费通知。
   前端至多一个在途 fetch，完成或丢弃后确认并获取最新标识。seek 和断连清除旧通知，
   超时可重新订阅最新帧，避免丢失一次确认后永久停画。持有读 lease 至响应物化结束。
   WebGL2 复用 Y 与 UV 纹理，按 BT.601/709 和 full/limited range 转换，处理像素宽高比、
   旋转和镜像。画面通过 requestAnimationFrame 提交，避免每帧更新 React state。
   上下文丢失时暂停并重建资源。播放不通过 JSON 传像素或 PCM。

备选方案同样按原生尺寸输出，最终显示保持宽高比。按 8-bit NV12
紧密排列估算，1080p30 单次传输约 89 MiB/s，4K60 约 712 MiB/s，尚未计入进程复制、
协议响应和 GPU 上传。若 1080p30 不达标，按
解码、管道传输、协议物化、纹理上传和实际显示分别定位。只有传输占主导时才对比
[共享缓冲和原生渲染](native-image-presentation-plan.md)，解码占主导时评估硬解。

## 实施顺序和验收

| 阶段 | 交付与通过条件 |
| --- | --- |
| P0 技术验证 | 用独立构建的最小辅助程序和固定样片，在 macOS GPUI、Tauri 真窗口及 Windows x64 WebView2 验证播放、暂停、定位和关闭。输出性能分解、依赖清单、发布风险和采用或放弃的记录。此阶段不改图库和现有 HEIF 构建 |
| P1 混排和封面 | 接入文件发现、旧快照刷新、类型筛选、封面与只读能力。已有目录和新目录结果一致，首屏无探测，同名 XMP 不变，连续滚动不挤占照片预览 |
| P2 播放集成 | macOS 已接通会话、命令、状态、原生画面和两个 Loupe。待接入图库导航和检查器。[快捷键](../../apps/desktop/src/lib/ui/shortcuts.ts) 增加视频作用域，保留用户的照片缩放绑定，输入框和菜单优先。覆盖重试、取消、退出、故障与队列诊断 |
| P3 发布 | 在 Windows、macOS、Linux 的打包应用中分别验证真实 WebView 和音频设备。完成便携包、签名和回归测试。GPUI 单列已验证的平台。按实测更新格式支持、架构、性能和打包文档，保留未通过平台的限制说明 |

### 构建和验证清单

- 在独立视频构建配置中扩充解码器白名单，增加 h264、aac、pcm_s16le、
  pcm_s16be 和所需解析器，验证 swresample 可用。保留现有 HEIF 能力、禁用网络、
  GPL、nonfree、version3 和外部库自动检测。无需 H.264 编码器或 ffplay。
  参照 [prepare.mjs](../../3rdpart/ffmpeg/prepare.mjs) 固定源码、校验和和构建指纹，
  纳入辅助程序源码与协议版本，校验真实样本输出。保持现有 FFmpeg 工具对独立可用。
- 更新 `tauri.bundle.json`、Windows 便携包脚本、macOS 签名清单、Linux 打包、
  CI、第三方声明与可重建材料。检查各平台辅助程序及动态库加载路径与再分发要求。
  清空 PATH、移除开发覆盖，逐包验证视频和 HIF。缺少辅助程序时只禁用相关视频能力。
- 单元测试使用假时钟和乱序回复，覆盖非零起始时间、音轨偏移、长 GOP、B 帧、VFR、
  seek 风暴、EOF、过期令牌、帧长度异常、音频欠载、设备拔出、停止超时。
  增加照片与视频交替、清预览、文件替换、同名 XMP、混选和时长未知的集成测试。
- 执行 [CONTRIBUTING](../../CONTRIBUTING.md) 的 Rust 和前端检查，
  `pnpm contracts:generate`、`pnpm contracts:check`、`pnpm tauri build` 和
  `pnpm perf:e2e`。GPUI 另跑 `pnpm gpui:smoke`、`pnpm gpui:quality` 和
  `pnpm gpui:perf`，单独做真实窗口与扬声器验证。隔离 core-v2 数据和缓存，关闭测试实例。固定设备和版本，对比
  变更前后的纯照片目录及混合目录，分别记录冷、热、本地 SSD 和 NAS 结果。

### 建议性能门槛（待 P0 实测校准）

固定本地 SSD、1080p30 SDR、真实 Release 窗口，按宿主、平台和 H.264/HEVC 分开报告。
首帧和随机定位各至少 30 次，记录中位数与 P95。使用带闪光、时间码和同步提示音的
样片核对实际音画偏差。无法测得实际呈现时单列代理指标，不据此判定达标。

| 指标 | 首轮目标 |
| --- | --- |
| 点击播放至首个视频帧可见（封面不计） | P95 ≤ 800 ms |
| 松手定位至目标画面可见（关键帧间距 ≤ 2 秒） | P95 ≤ 500 ms |
| 连续播放 10 分钟 | 绝对音画偏差 P95 ≤ 80 ms，稳态丢帧率 < 1%，无持续漂移 |
| 反复切换照片与视频 100 次 | 无旧帧、串音、残留子进程或持续增长的句柄与帧缓冲 |
| 照片浏览 | 对照[现有预算](../PERFORMANCE.md)逐项报告首屏、冷热预览、滚动和预热，不放宽既有目标 |

# OxyViewer 视频播放实施方案

2026-12-13 · 设计提案，尚未实现。以下范围、技术选型和数字均为首轮建议。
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
| 格式 | 本地文件及已挂载盘上的 MP4/MOV，H.264、HEVC，首版验收 SDR 8-bit 4:2:0，AAC-LC、16 位有符号 PCM 或无声，选择一条主视频和至多一条音轨 |
| 暂缓 | MKV/WebM、字幕、多音轨切换、倍速、硬解、HDR 映射、剪辑、网络 URL、播放进度持久化。4K、10-bit 和 4:2:2 单测能力，不先承诺实时播放 |

扩展名只决定是否列出。无视频轨、加密、损坏或不支持的视频要给出具体原因，允许用已有的
外部打开入口。无音轨正常播放，音轨不支持或设备不可用时提示静音播放。明确标记的
PQ/HLG 源在映射通过验证前提示暂不支持，封面与播放采用相同策略。

## 先解决两个技术问题

1. **现有 FFmpeg 缺少解码器。** [源清单](../../3rdpart/ffmpeg/source.json)固定 9.0.1。
   [构建脚本](../../3rdpart/ffmpeg/build.sh)和本机待打包的 Windows x64
   `oxy-ffmpeg -decoders` 均只有 HEVC、MJPEG、rawvideo。已有 MOV/MP4 解封装，
   没有 H.264 或音频解码。Windows 使用 MinGW 构建独立程序，Rust 应用使用 MSVC。
   macOS/Linux 还将同一套静态库用于 libheif。详见[打包说明](../FFMPEG_PACKAGING.md)。
2. **连续播放需要时间戳和背压。** 建议随包增加一个小型 `oxy-video` 辅助程序，
   用同一套 FFmpeg 构建工具链接 libavformat、libavcodec、libavutil、libswscale、
   libswresample。每个播放会话只启动一次，音视频共用解封装和时间轴。这样 Windows
   无需从 MSVC 应用直接链接 MinGW 静态库，解码异常也能在进程边界处理。
   代价是增加一个可执行文件、协议、像素复制、签名和发布维护工作。

不选 WebView 直接播放原文件，因为这条路径无法保证使用指定的 FFmpeg 解码。
现有 CLI 适合一次性抽帧。连续输出裸像素再按平均帧率定时会丢失可变帧率和音轨偏移信息。
若原型证实跨进程复制是主要瓶颈，再比较共享内存与进程内封装，先测量每一段的成本。

## 模块和数据流

```mermaid
flowchart LR
    UI[React Loupe] -->|控制| T[Tauri]
    T --> C[core playback]
    C --> M[oxy-media 播放会话]
    M <-->|控制与带时间戳的数据| H[oxy-video / FFmpeg]
    M -->|PCM| A[系统音频设备]
    M -->|有界帧队列| F[oxy-media 二进制协议]
    F -->|NV12| V[WebGL2 画布]
    C -->|状态快照| T
    T -->|低频事件| UI
    G[网格与胶片栏] --> R[ResourceService]
    R --> P[oxy-media 静态封面]
    P --> B[现有预览缓存与 lease]
```

| 归属 | 实施入口和职责 |
| --- | --- |
| oxy-media | [AssetKind](../../crates/oxy-media/src/types.rs) 增加 `Video`。新增 `video/` 管理解码桥、探测、封面、帧队列、音频设备和时钟。辅助程序源码随 media 维护，独立于上游源码 |
| oxy-core | 新增 `playback` 模块，由 OxyApp 装配，负责选择顺序、准入、命令校验、状态发布和 CoreRuntime 停止。files 校验来源，resources 沿用已有静态预览和元数据调度 |
| src-tauri | 转发命令与事件，在[现有异步协议](../../apps/desktop/src-tauri/src/lib.rs)增加只读帧路由，绑定请求窗口和会话。窗口销毁时通知 core。桌面层不做解码或调度 |
| React | [Loupe](../../apps/desktop/src/components/loupe/Loupe.tsx) 保留导航、胶片栏和状态区，按类型挂载照片或 VideoPlayer 子组件。后者负责画布、控件、焦点和订阅清理 |

### 文件发现和封面

- 在 `AssetKind::from_extension` 识别 mp4/mov。核对普通枚举、macOS bulk attributes、
  [索引读写](../../crates/oxy-core/src/library/repo/index.rs)、格式筛选、排序、计数与分页。
  现有 kind 为 TEXT，沿用 schema 2。[旧快照或已完成索引](../../crates/oxy-core/src/browse/snapshots.rs)
  可先提供离线首屏，沿用后台 revalidate_directory 重新枚举，按新 revision 刷新分页。
  跨目录搜索也要覆盖从未再次打开的目录，由 library 在后台补索引。验证未变动的
  旧目录升级后能发现视频，离线失败不清空已有结果。保留用户根、标记和历史。
- 首屏只用文件摘要。封面请求沿用现有优先级、同源合并、取消和后台预热。首轮限制
  视频抽帧并发为 1，等待许可不占照片 worker，交互播放优先。探测结果按源版本在内存中
  有界复用，不为每个条目串行启动 ffprobe 和播放器。封面缓存命中时若无时长，等选中
  后再补探测。已开播放会话直接提供流信息。
- 建议 `oxy-video` 另提供一次性 poster 模式，复用选轨、旋转、色彩和降采样逻辑，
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
驱动，media 管理辅助进程、管道读写和声音设备。控制输入和数据输出分开，stderr
限量持续排空。启动时协商协议版本、源、输出上限和设备采样格式。只打开 core 已授权的
本地文件，禁止媒体引用外部数据和网络协议。使用参数数组或传递只读句柄，不拼 shell。
二进制消息用固定字节序、版本、类型、长度、generation、PTS 和时长，视频另带尺寸、
步长、色彩信息，音频带采样率、声道和样本数。读取方先检查长度上限与乘法溢出再分配。

**取消和退出。** 切文件、返回网格、切目录、源改变、窗口销毁或退出时，先撤销发布权限，
停声、清队列并唤醒等待者，再中断读取与回收子进程。使用
[AVIOInterruptCB](https://ffmpeg.org/doxygen/trunk/structAVIOInterruptCB.html)
配合截止时间，阻塞未解除时关闭管道、终止并等待子进程。关闭超时如实报告。
锁内只换状态，文件、解码、等待和通知均在锁外。暂停限制预读，最小化默认暂停。
辅助进程意外退出时保留封面与重试入口，不影响照片浏览。

## 音画同步和帧交付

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

首轮把输出限制在 1920×1080 像素预算内，保持宽高比，不放大小片源。按 8-bit NV12
紧密排列估算，1080p30 单次传输约 89 MiB/s，4K60 约 712 MiB/s，尚未计入进程复制、
协议响应和 GPU 上传。缩小输出无法消除原始 4K 解码开销。若 1080p30 不达标，按
解码、管道传输、协议物化、纹理上传和实际显示分别定位。只有传输占主导时才对比
[共享缓冲和原生渲染](native-image-presentation-plan.md)，解码占主导时评估硬解。

## 实施顺序和验收

| 阶段 | 交付与通过条件 |
| --- | --- |
| P0 技术验证 | 先在 Windows x64 Release 做最小辅助程序和真实 WebView2 画布，验证 H.264/AAC、HEVC、VFR、暂停与连续定位。分别测空输出、仅管道、完整显示。根据瓶颈确定帧传输路线，再固化协议 |
| P1 混排和封面 | 接入文件发现、旧快照刷新、类型筛选、封面与只读能力。已有目录和新目录结果一致，首屏无探测，同名 XMP 不变，连续滚动不挤占照片预览 |
| P2 播放集成 | 接通命令、事件、时钟、帧协议、Loupe 与检查器。[快捷键](../../apps/desktop/src/lib/ui/shortcuts.ts) 增加视频作用域，保留用户的照片缩放绑定，输入框和菜单优先。覆盖重试、取消、退出、故障与队列诊断 |
| P3 发布 | macOS、Linux 真实 WebView 与音频设备分别验证。完成安装包、便携包、签名和回归测试。按实测更新格式支持、架构、性能和打包文档，保留未通过平台的限制说明 |

### 构建和验证清单

- 扩充 `3rdpart/ffmpeg/build.sh` 的解码器白名单，增加 h264、aac、pcm_s16le、
  pcm_s16be 和所需解析器，验证 swresample 可用。保留现有 HEIF 能力、禁用网络、
  GPL、nonfree、version3 和外部库自动检测。无需 H.264 编码器或 ffplay。
  [prepare.mjs](../../3rdpart/ffmpeg/prepare.mjs) 的构建指纹包含辅助程序源码与协议版本，
  校验三个程序、解码能力和真实样本输出。保持现有 FFmpeg 工具对的独立可用性。
- 更新 `tauri.bundle.json`、Windows 便携包脚本、macOS 签名清单、Linux 打包、
  CI、第三方声明与可重建材料。检查 CPAL 各平台依赖及新增静态链接的再分发要求。
  清空 PATH、移除开发覆盖，逐包验证视频和 HIF。缺少辅助程序时只禁用相关视频能力。
- 单元测试使用假时钟和乱序回复，覆盖非零起始时间、音轨偏移、长 GOP、B 帧、VFR、
  seek 风暴、EOF、过期令牌、帧长度异常、音频欠载、设备拔出、停止超时。
  增加照片与视频交替、清预览、文件替换、同名 XMP、混选和时长未知的集成测试。
- 执行 [CONTRIBUTING](../../CONTRIBUTING.md) 的 Rust 和前端检查，
  `pnpm contracts:generate`、`pnpm contracts:check`、`pnpm tauri build` 和
  `pnpm perf:e2e`。隔离 core-v2 数据和缓存，关闭测试实例。固定设备和版本，对比
  变更前后的纯照片目录及混合目录，分别记录冷、热、本地 SSD 和 NAS 结果。

### 建议性能门槛（待 P0 实测校准）

固定本地 SSD、1080p30 SDR、真实 Release WebView，H.264 和 HEVC 分开报告。
首帧和随机定位各至少 30 次，记录中位数与 P95。使用带闪光、时间码和同步提示音的
样片核对实际音画偏差。无法测得实际呈现时单列代理指标，不据此判定达标。

| 指标 | 首轮目标 |
| --- | --- |
| 点击播放至首个视频帧可见（封面不计） | P95 ≤ 800 ms |
| 松手定位至目标画面可见（关键帧间距 ≤ 2 秒） | P95 ≤ 500 ms |
| 连续播放 10 分钟 | 绝对音画偏差 P95 ≤ 80 ms，稳态丢帧率 < 1%，无持续漂移 |
| 反复切换照片与视频 100 次 | 无旧帧、串音、残留子进程或持续增长的句柄与帧缓冲 |
| 照片浏览 | 对照[现有预算](../PERFORMANCE.md)逐项报告首屏、冷热预览、滚动和预热，不放宽既有目标 |

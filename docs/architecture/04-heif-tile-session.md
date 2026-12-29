# 04：HEIF 渐进瓦片与完整 JPEG 缓存

## 两个客户端共用的 macOS 底图

GPUI 和 Tauri 在提交前台 HEIF 原图时，都向 Core 的 `start_heif_bases` 提供当前缩略图
是否可用及接收回调。Core 让原图与底图并行，按选图代次、取消状态、缓存失效和文件版本
丢弃旧结果。预取不走这条路径。网格和胶片栏继续使用 Thumbnail。

- 已有缩略图就直接复用。没有缩略图且本次运行还未成功读过内嵌中图时，同时请求
  Thumbnail、内嵌中图和 Full。Sony 样片的缩略图来自 160 像素 JPEG。
- Media 查找主图明确关联的缩略图，按方向校正后的尺寸选择中图。长边须大于 512
  且不超过 2048 像素，宽高比误差最多 1%。ImageIO 只取已有内嵌图，要求候选唯一
  且解码后尺寸相符。中图只用于显示，不写入 4096 Preview 缓存。
- 首次成功后，无现成底图时只并行请求中图与 Full。中图缺失或不合格才补缩略图。
  两个客户端都拒绝用迟到的小图覆盖更清晰的图。

### 换图层时保持画面位置

底图的像素尺寸决定清晰度，原图经过方向校正的显示尺寸决定布局。Core 优先使用
`geometry.displaySize`，缺少时读取产物记录中的参考尺寸。GPUI 缓存网格缩略图时保留
该尺寸，Loupe 的适应窗口、缩放、平移和导航图沿用同一坐标系。例如 Sony 竖幅样片的
107 × 160 和 1080 × 1616 两层底图都铺满 4672 × 7008 的逻辑画面。
GPUI 对主画面和导航图使用相同的宽高比检查。底图与画布相差超过 1% 时，保留
底图自身比例并居中显示。此时不叠加无法对齐的局部分块，等比例匹配的中图或完整原图接替。

WebView 在显示第一层底图前同步提交布局。后续底图只替换像素，若原图显示尺寸与
当前底图或已知会话不符，就跳过该底图。若分块会话与已经显示的底图冲突，则等分块
全部完成后同时切换显示区域和像素，避免局部覆盖产生错位。

## 原生大图调度

GPUI 进入大图时先注册两个接收通道，再向 Core 的 `LoupePreviews::open` 提交选图。
Core 在选图时捕获原图请求的代次，使用独立工作线程提交底图和原图。每条队列只保留
最新的一个等待任务。底图和原图沿用各自的解码配额，任何一方均可先出图。仅浏览网格
时不启动大图。普通预览测试仍只请求预览。

- macOS 上，完整图缓存未命中时使用原生分块。
  旧配置的 `nativeTiles` 和环境变量 `OXY_GPUI_HEIF_TILES` 已停用。锐化只影响像素处理与缓存匹配。
  ImageIO 仍先解完整图，再按中心优先发布 512 像素分块。
- Windows 的 GPUI 在现有预览线程上优先读取 HEIF 主图关联的内嵌中图，与 Full 并行。
  libheif 枚举主图的缩略图，按与 macOS 相同的长边和比例限制筛选。Media 按所选
  item 的属性关联读取 `ispe` 和 `irot`，用 FFmpeg 按 ID 仅解出该帧并核对旋转后的尺寸。
  只有命中 [SHIF 编码补边规则](09-preview-content-geometry.md) 才在旋转前按声明尺寸去边。
  实测两种编码尺寸分别从 1664 × 1088 裁成 1616 × 1080、1920 × 1088 裁成 1920 × 1080。
  中图只供当前选择使用。缺失、不合格、解码失败或 Full 失败时才请求普通 Preview。
  网格与胶片栏不启动此解码。
- Linux 同时启动 Preview 和 Full。macOS 进入 FFmpeg 或 libheif
  兼容解码时，Media 在解码前通知 Core 升级底图。原图失败也会触发一次升级。
  如果底图先失败，后来的完整分块仍可独立显示。原图失败时丢弃部分分块，保留可用底图。
- 完整图缓存仍按有效锐化状态精确匹配。命中时复用 JPEG，未命中时先发布显示结果，
  再按已有稳定期与取消规则后台写缓存。相邻 HEIF 的后台预取只解码已有的匹配缓存。
- macOS 上，Media 使用 ImageIO 从租约取得的 JPEG 字节直接绘制到 RGBA 缓冲区。
  仅当产物记录确认已重编码、已转为 sRGB 且方向为 1 时使用这条路径。
  尺寸不匹配或原生读取失败时回到通用解码。Media 按行复制分块并转换为 BGRA，
  GPUI 负责接收、包装和绘制。

## WebView 大图交付

`start_heif_full` 是 WebView 完整图交付入口，由 Rust 决定返回
artifact projection 或 full-resolution tile session。按显示锐化状态精确查询现有缓存：开启时要求
`SharpeningState::Display`，关闭时要求 `None`；命中后直接展示完整 JPEG，不再次锐化。
Display projection 仅返回当前显示请求，不写入通用 `(path, level)` 未锐化 projection。

显示锐化仅针对已验证的 Sony HIF：原生入口检查有界 ftyp 中的 SHIF brand，其他来源
强制使用 None。缓存查询与瓦片生成使用同一有效开关，不因文件扩展名或通用设置而
对未验证的 HEIF 应用后处理。
分块描述通过事件发送。临时底图描述 `HeifBaseReady` 通过本次请求的 Tauri Channel 发送。
WebView 用主图显示尺寸布局，将底图画在原图画布下方，原图就绪或切图时清除底图。
RGBA/JPEG 字节都走 `oxy-media://`，不进入 JSON。底图读取结束或被丢弃时释放租约。

架构决策见 [ADR 0004](../adr/0004-heif-full-resolution-sessions.md)。

## 1. 为什么单独设计 HEIF full path

高分辨率 HEIF 可能是高位深 HEVC tile grid。完整解码会消耗明显 CPU、内存和时间。如果让
`<img>` 等一个全尺寸临时文件生成完再显示，用户会经历长时间无反馈；如果把 RGBA 像素塞进
command JSON，又会发生 base64/数组序列化和多次复制。

完整图方案把问题拆开：

- 底图可使用已有缩略图或由 Core 交付的临时 RGBA 图层；
- full display tiles：一次有身份的后台 session 解码，按后端保存 RGBA 或 JPEG tile；
- tile metadata：通过 Tauri event 发送；
- tile bytes：通过 `oxy-media://` 自定义协议按 URL 读取；
- display：Canvas 按坐标覆盖到底图；
- full cache：完成通知后，在独立后台许可下合成实际显示 tiles，使用现有 Display/None variant
  原子持久化；前台不为缓存先重建整图 RGBA，且不强制同时生成两个状态。

## 2. 组件关系

```mermaid
flowchart LR
    subgraph frontend["React"]
        loupe["Loupe"]
        basePreview["retained Thumbnail"]
        tileCanvas["HeifTileCanvas"]
        eventListener["Tauri event listeners"]
    end

    subgraph tauriLayer["Tauri"]
        startCommand["start_heif_full"]
        cancelCommand["cancel_heif_decode"]
        eventBus["heif events"]
        protocol["oxy-media protocol"]
    end

    subgraph mediaLayer["oxy-media"]
        service["HeifDecodeService"]
        backendProbe["capability probes"]
        backend["ImageIO、FFmpeg、libheif"]
        tileStore[("in-memory RGBA/JPEG tiles")]
        fullCache[("full JPEG cache")]
    end

    loupe --> basePreview
    loupe --> tileCanvas
    tileCanvas --> startCommand
    tileCanvas --> cancelCommand
    startCommand --> core["oxy-core ResourceService"]
    core --> service
    core -->|HeifBaseReady channel| tileCanvas
    cancelCommand --> service
    service --> backendProbe
    backendProbe --> backend
    backend --> service
    service --> tileStore
    service --> fullCache
    service --> eventBus
    eventBus --> eventListener
    eventListener --> tileCanvas
    tileCanvas --> protocol
    protocol --> tileStore
    loupe --> fullCache
```

`HeifDecodeService` 属于 `AppState`，因此 command、protocol handler 和后台 worker 访问的是
同一份会话状态与 tile store。

## 3. 从选中照片到绘制瓦片

```mermaid
sequenceDiagram
    participant Canvas
    participant TauriCommand
    participant HeifService
    participant Decoder
    participant EventBus
    participant MediaProtocol

    Canvas->>EventBus: 注册 tile 和 status listener
    Canvas->>TauriCommand: start_heif_full(path, generation, displaySharpening)
    TauriCommand->>HeifService: begin
    HeifService-->>Canvas: session id、尺寸、backend、status
    TauriCommand->>HeifService: 后台 decode
    HeifService->>Decoder: 解码 full image
    Decoder-->>HeifService: display-ready RGBA/JPEG tiles
    HeifService->>HeifService: 按中心优先切 512 tile
    HeifService->>EventBus: heif-tile-ready metadata
    EventBus-->>Canvas: session、generation、坐标、URL
    Canvas->>MediaProtocol: fetch oxy-media URL
    MediaProtocol->>HeifService: tile(session, generation, x, y)
    HeifService-->>Canvas: RGBA/JPEG bytes
    Canvas->>Canvas: putImageData at x、y
    HeifService->>EventBus: complete + diagnostics
```

解码完成前，前端保留 Canvas，因此首次打开仍能渐进绘制。后端使用本次 session 已经得到的
完整像素（Windows FFmpeg 网格路径则拼接已经生成的 JPEG tiles）写缓存，不会为了缓存再次解码
HEIF。缓存键由稳定 SHA-256、canonical path、平台文件身份、大小、高精度 mtime 与统一 policy
revision 及 presentation 组成；现有 sharpening 字段区分 Display 和 None，查询严格匹配。
瓦片发布后立即释放前台 decode gate 并报告显示完成。JPEG 落盘使用独立的串行锁，不属于
loupe 完成条件。会话等待约一秒再尝试写入，避免为快速掠过的照片编码大图。
此时仍占用一个 Core Full 工作线程。[切图取消会话](../research/2026-12-29-gpui-fit-input.md#cancelling-a-completed-heif-session)
会唤醒稳定期或等待串行写入许可的线程。开始编码后仍按原生调用的取消能力退出，
返回前继续占用工作线程。写入前复核源版本和取消状态。

前端先安装 listener 再启动 command，避免非常快的后台事件在订阅前丢失。即使 event 早于
`sessionId` 赋值到达，组件也会暂存 `pendingTiles`，拿到 session 后再筛选并绘制。

Windows FFmpeg 的源网格 JPEG 会在解码进程仍运行时发布。每个输出使用 image2 的
`atomic_writing`：关闭临时文件后才重命名为最终 JPEG。Rust 每 10 ms 检查尚未发布的最终文件，
一旦可读就存入 tile store 并发送事件；同一批就绪文件按中心优先处理，不等待尚未完成的中心
瓦片。进程成功退出后补读最后一批，并确认每个预期输出都已发布。取消、超时、读取或发布
失败均先终止并回收子进程，再清理临时目录。

首块发布前的解码失败仍可按 backend plan 回退。首块发布后禁止在同一 session 内换后端，
避免把不同布局、方向或颜色的瓦片混到已经显示的内容里；该 session 报告失败，前端隐藏部分
Canvas、取消尚未完成的读取，并继续显示预览底图。失败会话不会进入完整 JPEG 缓存写入。

## 4. Session 数据结构

`HeifDecodeSession` 是发给前端的公开信息：

| 字段 | 作用 |
| --- | --- |
| `id` | 区分不同 session |
| `generation` | 区分前端选择代次 |
| `width`、`height` | 设置 Canvas 像素尺寸 |
| `tileSize` | Windows fallback 为 1024；macOS 等平台为 512，以保留更快、更稳定的中心优先渐进绘制。Windows FFmpeg 源网格 JPEG 路径按容器网格发布，不受该 fallback 大小限制 |
| `backend` | 实际计划使用的后端 |
| `acceleration` | hardware/software/unknown |
| `status` | session 创建时为 decoding；terminal 状态通过 event 交付 |

service 内部的 `ActiveSession` 还持有 `AtomicBool cancelled`。启动新 session 时：

1. 取出旧 active session；
2. 设置旧取消 flag；
3. 清空旧 tile store；
4. 安装新 session；
5. 返回新 session metadata。

因此模型是“全应用同一时间最多一个选中 HEIF full session”，与放大镜只有一个 active asset
相匹配。

## 5. `generation` 与 `sessionId` 为什么都需要

异步系统的典型问题是：用户快速切到 B，A 的晚到结果却覆盖 B。

```mermaid
sequenceDiagram
    participant User
    participant CanvasA
    participant RustWorkerA
    participant CanvasB

    User->>CanvasA: 选择 A，generation 1
    CanvasA->>RustWorkerA: 开始 session A
    User->>CanvasB: 快速选择 B，generation 2
    CanvasB->>RustWorkerA: 新 session 取消旧 session
    RustWorkerA-->>CanvasB: A 的迟到 tile event
    CanvasB->>CanvasB: generation 不匹配，忽略
```

- `generation` 由前端递增，保护组件选择代次；
- `sessionId` 由 Rust 生成，保护后端会话身份；
- tile store key 同时包含 session、generation、x、y；
- event listener 同时校验 generation 和 session ID。

两层身份使 UI remount、command/event 时序交错和后台迟到结果都更难污染当前画面。

## 6. 后端选择

`begin` 先读取图片尺寸，再按运行平台和运行时能力选择：

1. 选择当前平台经 probe 可用且接受该文件的首选 adapter；
2. 按平台顺序尝试 FFmpeg 路径；
3. 最后使用 libheif software compatibility backend。

macOS 当前平台 adapter 是 ImageIO，Windows 有 WIC 探测。能力“存在”不代表一定使用，更不代表确认了 GPU。无法从公开 API 验证时，
acceleration 必须报告 `Unknown`，不能为了 UI 好看标成 `Hardware`。

已验证 Sony 的显示锐化在 macOS 优先使用 Metal。整数亮度、边缘延拓、截断和透明度
与 CPU 一致。两个临时共享缓冲区各限制在 256 MiB，计算成功后才替换输入。
Metal 不可用时继续使用逐块 CPU 处理。该步骤不改变解码器加速类型。

```mermaid
flowchart TD
    begin["begin HEIF session"] --> platformProbe{首选平台 adapter 可解此文件?}
    platformProbe -->|是| platformBackend["平台 backend"]
    platformProbe -->|否| ffmpegProbe
    ffmpegProbe -->|是| ffmpegBackend["FFmpeg software"]
    ffmpegProbe -->|否| libheifBackend["libheif software"]
```

真正 decode 时仍可能失败，适配器内部必须保留 fallback 和可操作的 diagnostics。

前台按当前文件的 `ffprobe` stream/grid JSON 判断 FFmpeg 是否可处理，并在进程内按路径、
大小和修改时间复用该结果。选图链路不再先启动 `ffmpeg -decoders` 和 `ffprobe -h`；这些
通用检查只用于显式能力查询。解码器缺失或不兼容仍通过执行阶段的错误和回退报告。

## 7. 解码、切片和中心优先

当前非 grid-aware early decode 路径先得到完整 `DynamicImage`，再按 512 tile 裁切。瓦片坐标按
tile 中心到整图中心的平方距离排序，因此最接近画面中心的 tile 先发布。对默认居中的放大镜，
这比严格左上到右下更快呈现用户关注区域。

每个 `HeifTile` 包含宽、高和显式 payload：`Rgba { stride, bytes }` 或 `Jpeg(bytes)`。tile 放入
service 的 HashMap，event 只携带可定位它的 metadata 和 URL。

“标准”高倍查看锐化在从完整规范 RGBA 裁切显示瓦片时执行轻量亮度 unsharp mask。计算仍从
完整图读取相邻像素，所以 512 px 瓦片边界不会产生格状接缝；规范 RGBA 本身保持未锐化，
可作为未锐化派生源。最终显示瓦片可合成为 Display full cache，命中后不再锐化。用户关闭锐化时只查询 None。

需要区分两种路径：Windows FFmpeg 源网格 JPEG 在各自编码完成后立即发布；其他先返回
完整 `DynamicImage` 的 backend，中心优先仍只优化**完整解码之后的发布顺序**，没有让 HEVC
只解中心区域。FFmpeg 同样会完成整张图，当前没有按视口跳过源网格组件。

## 8. 自定义协议响应

协议 URL 形如：

```text
oxy-media://localhost/tile/{session}/{generation}/{x}/{y}
```

Tauri handler 解析五段 path，读取 tile，并返回：

- RGBA tile 使用 `Content-Type: application/octet-stream`，源网格 JPEG tile 使用
  `Content-Type: image/jpeg`；
- `Access-Control-Allow-Origin: *`；
- `x-oxy-width`、`x-oxy-height`、`x-oxy-stride`；
- body 为紧密排列的 RGBA8 bytes 或已编码 JPEG bytes。

Canvas 按响应类型构造 `ImageData` 或解码 JPEG。找不到 tile 返回 404。协议不是公开
网络服务，只在应用内部为 WebView 提供二进制桥梁。

## 9. 取消语义

HEIF session 比统一 preview 有更强的取消：

- 新 session 会设置旧 session 的 atomic flag；
- React effect cleanup 调用 `cancel_heif_decode`；
- worker 在 decode 前和每个 tile 发布前检查 flag；
- backend decode 已经进入一次不可中断调用时，仍可能要等该调用返回后才能观察 flag。

因此它是“阶段间协作取消”，还不是所有 native codec 都支持的即时抢占。取消后 worker 发布
`Cancelled` status；前端卸载后也会通过 `disposed` 防止绘制。

## 10. 状态与诊断

状态枚举包括 decoding、complete、failed、cancelled。begin 返回 decoding，后台完成后 event
给出 terminal status。

`HeifDiagnostics` 记录 backend、acceleration、codec、decode 时间、tile publish 时间、总时间和
fallback reason，并仅随当前 session 的 status event 交付；service 不再维护另一份全局“最近诊断”。

## 11. 内存边界

full RGBA8 的理论内存约为：

```text
width × height × 4 bytes
```

例如 7008 × 4672 约 125 MiB，仅计算一份紧密 RGBA；decoder 中间帧、完整 `DynamicImage`、
tile copies 和 Canvas backing store 会继续增加峰值。当前开始新 session 时清空旧 tile，但单个
session 的 RGBA backend 仍可能同时持有完整图和所有瓦片。缓存编码在串行 HEIF cache-write lane
中执行。Windows FFmpeg 的兼容 JPEG tiles 直接做 DCT 系数拼接，保留完整输出和最大单 tile 的
量化系数，按这两部分加 8 MiB 余量检查 256 MiB 预算；33 MP 样本的系数部分约 219.6 MiB。
超过预算或不兼容的输入回退到像素组装，保留按每像素 4 字节计算的 256 MiB 上限。
纯 JPEG 瓦片只分配 RGB 画布，5344 × 9504 的画布从约 194 MiB 降到 145 MiB。
无 sRGB 转换声明的 RGB 画布用固定的 libjpeg-turbo 按行编码为质量 95 的 4:4:4 JPEG，
复用拼接器的取消和写入错误处理。含 RGBA 的会话继续在组装时保留透明度，
已转换的 sRGB 内容沿用原有 profile 写入路径。DCT 拼接写独立临时文件，成功后才写入发布路径，
避免回退时的空文件挡住像素编码器的无覆盖写入。进行并发或预加载优化前仍须测量峰值 RSS。

## 12. 本章检查点

- 为什么 event 不直接携带 RGBA 数组？
- 为什么 512 JPEG 要保留到 Canvas 瓦片覆盖？
- 中心优先发布是否等于中心优先 HEVC 解码？
- 新选择怎样阻止旧 tile 覆盖？
- “取消 session”为什么仍可能等 native decoder 返回？
- acceleration 为 Unknown 与 Software 有何区别？

下一章：[05：状态、数据与安全边界](05-data-and-state.md)。


## 2026-09-10：缓存状态闭环与后续优化

后台保留不可变 tile Arc 快照，dwell 后组装，不重新解码 HIF。DCT 适配层从内存读取 JPEG，
逐 tile 熵解码和复制量化系数，再使用固定 Huffman 表写入 ArtifactCache 临时文件。
libjpeg-turbo 3.2.2 静态链接；C 层捕获错误与 longjmp，回调返回后才跳转，禁止跨 Rust 栈跳转。
读、拷贝、写各阶段检查取消；完整覆盖、无重叠、内存预算、源版本及缓存 generation 均校验。
当前接收 8-bit sequential YCbCr 4:4:4 JPEG（允许各分量均为 1×2 的实际采样配置）；
带色度子采样的 JPEG 会在新拼接边界产生跨 tile 插值，故回退像素路径。
ICC/EXIF、progressive/arithmetic 编码或不兼容量化/采样/对齐也会
回退像素路径，损坏流及缺失/重叠布局直接失败并清理临时文件。输出沿用既有 orientation/color/
sharpening；已知 sRGB 由发布层补 ICC，unknown 不冒充 sRGB。
前台常驻 worker 仍未接入，详见 [前台/后台加速 TODO](../tasks/hif-performance-plan.md)。

# 08：按源表示规划 thumbnail 与 full

状态：**已实现并完成 Windows 验收**。2026-09-12。
实测与未达预算项见[验收报告](../research/jpeg-thumbnail-scroll-2026-09-12.md)。

本设计细化 [ADR 0006](../adr/0006-semantic-render-level-graph.md) 的原生方法选择，
先用于大尺寸 JPEG，再逐步接入 RAW 和其他格式。
实施顺序及卡顿治理见[已归档任务计划](../archive/plans/jpg-quality-and-scroll-performance.md)。

实现入口：`oxy-metadata-parser::jpeg_preview` 解析 APP1/MPF，
`oxy-media/formats/jpeg.rs` 执行有界头部读取，`pipeline/jpeg/planner.rs` 判断内嵌候选资格，
`delivery.rs` 提供缓存和生产者共用的交付约束；`pipeline/jpeg.rs` 选择候选并执行回退。
`pipeline/jpeg_transform.rs` 负责共享 JPEG 编码，`pipeline/thumbnail.rs` 负责缓存派生与交付兜底。JPEG 小图使用现有静态 libjpeg-turbo 的 IDCT 缩放，
然后以质量 90 编码到最长边 512；PNG/WebP 使用保留 alpha 的小 PNG。
libjpeg 接收调用方指定的目标尺寸；转换预算和执行共用同一 `DecodePlan`。
HEIF 服务继续拥有 tile 适配、输出文件和发布生命周期。此次整理保留缓存策略字符串与序列化格式。
结构整理验证：Rust workspace 格式、Clippy、测试及前端 211 项测试、类型检查、生产构建通过。
Sony/Lumix 外部 JPEG 夹具的输出尺寸、读取量和解码像素与整理前一致；编码文件仅有生成的
sRGB ICC 创建时间不同。真实 HIF 系数拼接回归通过。本次未重复完整 NAS 滚动性能矩阵。
完整 JPEG 继续使用主图资源。媒体协议通过后台线程 materialize，主图 DOM 使用异步解码，
等待解码完成后才替换已有图像；这不改变 full 的质量定义。

当前限制：探测总预算 1 MiB，候选前缀最多 64 KiB、最多解码三个候选；超限或不能验证的候选
回退主图。JPEG 规范化目前接受 8-bit 灰度/RGB像素与 RGB ICC，不能确认的 ICC 不会被重新标为
sRGB。转换许可最多两个任务、合计估算 256 MiB；若完整系数缓冲区放不下，
仅允许 libjpeg 在解压前确认的单扫描 JPEG 使用缩放 IDCT。估算计入压缩来源、
元数据解码器复制的头部、缩小后的像素、重采样和工作缓冲区。头部截止于第一个
SOS 段末尾，无法确定边界时仍按完整输入复制和计费。多扫描无法预留系数时明确失败。
对于整图解码超过 256 MiB 的 JPEG，GPUI 底图允许有界的半尺寸 IDCT，
随后缩放至 4096 长边。全分辨率请求仍保留原始细节要求。

GPUI 接收完整压缩产物后，若 JPEG 超过 64 × 1024² 像素，仅接受单扫描、
每边至多 16384 像素且不需要拉伸的原生区域。保留压缩字节，适屏时使用底图。
首次生成适屏预览时，选中 JPEG 的区域解码器可共用本次读取并校验过的原图。
缩略图已可绘制时即可响应放大，只有压缩数据时继续保留输入。命中近期预览而
没有原图字节、或无法提前建立区域来源时，仍走原有 Full 路径。
缺少缩略图时，GFX 100、100 II、100RF、100S 和 100S II 的 11648 × 8736
相机 JPEG 可临时显示 640 × 480 的 FPXR 预览。要求原始相机软件标识、无裁切、
主图与 EXIF 缩略图方向一致、明确 sRGB、无 ICC 和编辑标记。只解析连续且完整的
富士目录、属性和预览三个 APP2 段。校验内外两层 4:2:2 布局和子图扫描范围，
使用主图方向旋转一次。失败时继续等待正常底图。该预览不写入缓存，也不提供原始细节。

放大后由独立的单个工作线程解码当前视口，队列只保留一个待处理请求。
方向和裁幅在直立坐标中定义，读取时逆映射到源像素，逐行保留色度采样上下文，
按 ICC 转换后分为 1024 像素图块。选图或视口改变会取消过期请求。
每次最多解码 4096 × 4096 像素，超出时优先中心细节，外围需要对齐的底图。
基线单扫描 JPEG 可按重启间隔建立区域索引。4:4:4 要求每行 MCU 有一个重启间隔，
4:2:2 允许每行包含多个完整间隔。符合条件时只转换所需列，并在左右边界各保留
一个可用的色度样本供插值。首次从第 64 行或之后读取时校验 RST0 到 RST7 序列和总数，
每 64 行记录一个偏移。区域解码从最近的索引位置开始，复制调整后的头部，借用原始压缩数据。
取消不缓存半成品索引。

每行多个重启间隔且每个间隔至少 64 像素时，可同时记录每个间隔的起止位置，表大小上限
1 MiB。包含色度边界后仍不超过半行的区域，只复制所需的完整间隔，重排 RST 编号并
调整帧宽高。单次复制上限 8 MiB。超限或尚无索引时使用整行，其他布局沿用逐行路径。

无裁切的 RGB8 原图超过完整解码预算时，适屏预览可共用该来源的重启索引。在完整的
重启周期处分成上下两段，半尺寸 IDCT 直接写入同一个 RGB 缓冲区的不同区域，
再按原顺序执行缩放、方向和颜色转换。解码与缩放共用一个辅助线程名额，无法立即
取得时不排队。任一段失败或取消都不交付部分画面。

TIFF 的 thumbnail 和 preview 最长边分别为 512 和 1620，通常交付 PNG。
小图缓存按目标匹配。常规解码估算超出 256 MiB 时，另一条路径在同一池中
为文件映射和工作区申请许可。仅接受已校验的单条带、未压缩、8 位交错 RGB，
每边至多 16384 像素，总面积至多 64 × 1024² 像素。小图可直接借用 RGB 缩放，
或使用校验过的尼康机内预览并继承主图 ICC。
[正向的 1620 × 1080 机内预览](../research/2026-12-30-gpui-neighbors.md#preserving-the-camera-jpeg)
完整解码通过且无需变换时，可把没有附加元数据的 JPEG 直接写入预览缓存。
有主图 ICC 时必须完整写入单个 APP2 段，无法保留时继续使用 PNG。
已缓存的 PNG 仍有效。后台分析从该 JPEG 取样时先按原尺寸解码，再沿用 RGBA 缩放，
确保小尺寸输入一致。Full 仍从主图按直立方向逐行写入暂存 PNG，完成后才发布。

上游 RAW 显影及平台解码器仍有各自的工作集。
该许可覆盖新的 JPEG/PNG/WebP 小图规范化及已有大缓存的派生，不是整个进程或既有 RAW/HEIF
解码器的总内存上限。完整图像保留、原生 registry 和协议响应沿用各自独立预算。

## 1. 目标与现状

同一张照片的 `thumbnail` 和 `full` 表达不同质量需求。JPEG 与 RAW 遵循同样的请求、
选择、缓存和呈现流程；各格式对“完整质量”的定义仍由其策略决定。

现有前端 `renderPlan()` 已让 JPEG 和 RAW 分别请求 `generatedImage:thumbnail` 与
`generatedImage:full`。实施前的缺口在 `pipeline/dispatcher.rs`：JPEG 的所有等级均注册原图。
因此，只有前端两个不同 query key，并不能避免缩略图读取与解码整张原图；现在原生 thumbnail
路径通过表示选择与有界转换补齐这一层。

历史上的静态 planner 已被 dispatcher 取代，见 [07 的最终收敛](07-media-refactoring.md)。
这里新增的 planner 用于**基于实际源表示选择输入与转换步骤**，不是恢复另一份静态格式矩阵。

“高质量 JPG”不新增为 AssetKind，也不按文件体积或 Make 字符串判断。
所有 JPEG 进入相同策略；通过按需探测，判断主图是否已满足缩略图交付预算、有哪些有效内嵌图。
小 JPEG 可以复用原图，大 JPEG 必须选择或产生适用的小图。

## 2. 三层职责

```text
React renderPlan(kind, surface, platform)
  只决定语义请求及展示方式
          ↓
Tauri get_preview(path, level, priority, rank)
  沿用 projection、去重、调度、取消与版本控制
          ↓
oxy-media dispatcher → 请求策略 → 有效缓存 / 有界源探测
          ↓
纯函数 representation planner
  输入：请求约束、已验证候选、后端能力
  输出：直接交付 / 提取 / 转换 / 有序回退
          ↓
executor → 显示规范化 → v3 artifact / registry → projection
```

- planner 不打开文件、不解码、不访问 SQLite、不创建线程、不发布结果。
- JPEG/RAW 的容器知识提供候选；backend 执行具体操作；executor 承担 I/O、取消和失败回退。
- 源探测在实际媒体请求的后台执行阶段发生，绝不进入目录首屏摘要、列表分页或 React render。
- 当前范围不重写 HEIF 会话、RAW full lane 或现有统一队列。

### 2.1 模块命名与职责

- `pipeline/dispatcher.rs`：应用入口、格式分发和统一交付检查，不决定各格式的目标尺寸与后端回退。
- `pipeline/{jpeg,raw,heif}/planner.rs`：集中请求契约、候选资格、候选顺序和等级策略。
  planner 只消费已获得的源信息或探测结果，不执行文件探测、解码或发布。
- `pipeline/{jpeg,raw,heif}.rs`：执行各格式的流程；HEIF 的已有 `artifact.rs` 继续负责产物生成，
  父模块集中运行时探测、后端回退执行及尝试诊断，不再另拆 executor/probe/diagnostics 文件。
- `backends/`：具体解码库与平台适配，不承担跨后端排序策略。

JPEG 原 `selection.rs` 和 HEIF 原 `backend.rs` 分别由对应 planner 取代，文件总数不增加。
简单的 raster/system 流程继续留在原文件中，不为目录对称强建 planner。模块名表达职责，
`plan_*` 表示纯规划，`probe_*` 表示需要运行时探测，`execute_*` 表示执行已有方案。

## 3. 两类契约：质量与交付成本

仅判断“足够清晰”不够。全分辨率图片也足够清晰，但不适合成为整目录缩略图的浏览器输入。

当前模型由最低真实拥有方定义：媒体表示与 PreviewResult 在 `oxy-media::types`，应用请求/投影在 core::resources::types，经显式 exporter 生成 TypeScript：

| 模型 | 含义 |
| --- | --- |
| `PixelDimensions` | 中性像素宽高；`EncodedDimensions` 和 `DisplayDimensions` 是不同 Rust 类型，通过方向显式转换 |
| `SourceImage` | 源版本、候选 ID、`ImageOrigin`、候选的编码/显示尺寸；缓存派生保留这一身份 |
| `ArtifactFacts` | 实际输出编码/显示尺寸、输出 EXIF 方向、覆盖与采样、完成的处理步骤、字节保真状态 |
| `CacheRequest` | `DetailRequirement`、`ArtifactRequirement`、呈现要求和策略版本；由格式 planner 建立 |
| `VariantIdentity` | 呈现策略、目标和策略版本；不再把来源或加工方式写成同一个表示枚举 |
| `DeliveryLimits` | 浏览器交付的最大边和编码字节，与清晰度要求、解码内存预算分别判断 |

`ImageOrigin` 只有 `PrimaryImage`、`EmbeddedPreview`、`RawSensor`。MPF 被缩小和重编码后仍来自
`EmbeddedPreview`，但 `processing` 会记录 Decode/Resize/Orient/Encode，`byteIntegrity` 为
`Reencoded`。Sony HIF 若仅补写 EXIF 方向，则记录 MetadataEdit/MetadataAdjusted；未改变载荷时才
记录 SourcePayload。LibRaw 未提供原始载荷保真证据的提取结果使用 Unverified。

`DetailCoverage` 记录主图参考尺寸、参考坐标中的内容覆盖、剩余采样尺寸与是否发生降采样。
原生细节由这些事实推导，不保存独立 `native_detail` 布尔值。缩小后再放大不会增加剩余采样尺寸，
也不能重新满足更高细节要求。LibRaw full 使用实际显影输出确定原生有效区域，避免把元数据尺寸的
细微差异记录为一次并未发生的缩放。`PreviewGeometry.contentRect` 仍描述输出画布中的内容区域，
与参考主图坐标中的覆盖区域各有用途。

RAW 的格式入口在 `oxy-media/src/formats/raw.rs`。`RawFormat` 统一识别扩展名，
只用于选择探测器。`RawSource` 在需要时按源版本打开输入，验证相机裁幅、内嵌画幅、
带黑边的图标和显影原生尺寸。新增机型规则放在对应格式模块，并覆盖相同尺寸但证据
不充分的反例。`pipeline/raw.rs` 负责缓存、执行顺序、取消和回退。

LibRaw 适配层保留候选目录顺序，将最多八个候选的尺寸、编码类型及已确认的
Sigma DNG 裁幅交给 `formats/raw/preview.rs`。普通缩略图优先选满足目标的最小图，
无足够大的图时选最大的可用图。仅接受 JPEG 的请求按面积选最大合格图，同值保留首项。

Nikon NEF 仅在 MakerNotes 的 CropArea 能解释方向校正后的小幅对称边框、
且平台全图输出与有效尺寸完全相等时，才用该有效区域作原生参考。若唯一 JPEG 是
160×120 或其竖版、比例与已验证区域不符，预览改用显影。Sigma fp 系列 DNG
在 640×480 缩略图有黑边且能找到匹配有效裁幅的大 JPEG 时，改用大图派生。
无可用相机 JPEG 时，LibRaw 根据请求选择半采样或受全图许可限制的全采样。
无法满足终态请求的显影输出继续尝试下一后端，禁止通过放大补足细节。

planner 的操作计划不写入 `processing`；生产者只在操作成功后记录事实。HEIF 会话记录实际解码
后端，并区分 JPEG DCT 瓦片拼接与像素瓦片组装。`PreviewKind` 仅作为界面展示标签由事实派生，
不用于反推来源、清晰度或缓存资格。

候选 ID 绑定 `SourceRevision` 与解析规则版本；区间使用经校验的绝对 `u64` offset/length，
不能以“第 2 张图片”或一个可复用 URL 作为跨源版本身份。

### 3.1 首批 JPEG 策略

| 请求 | 最终质量与交付 | 首选路径 | 回退 |
| --- | --- | --- | --- |
| `thumbnail` | 内容最长边目标 `min(512, 主图内容最长边)`；不放大小图冒充清晰度。编码画布最长边 ≤512、像素 ≤512²、编码体积 ≤2 MiB | 合格的小缓存；足够清晰且与主图对应的内嵌图，必要时在 native 缩小 | native 解码主图并缩小 |
| `full` | 当前 JPEG 主图的原始细节与呈现；不得以 MPF 预览替代 | 原图受控资源 | 不支持的呈现由合格 backend 转换；失败保留底图并报告错误 |
| 显式 `preview` | 本轮保留现有 JPEG profile 的 thumbnail 复用关系；不是一个新 4096 解码阶段 | 同 thumbnail | 同 thumbnail |

512 是当前 JPEG thumbnail **策略参数**，不进入语义枚举、组件分支或 IPC `maxSize`。
2 MiB 是拟定的交付保护上限，不是实测最优值；生成的小图及适用 ICC 元数据需受此上限约束。
编码体积超限时重新规范化有界元数据/产物，仍无法满足则返回明确错误，不退回大原图。
不为达到字节上限无限降低画质。

交付限制必须在两个维度同时成立：有效内容足够清晰，包含 padding 的实际画布也不超限。
如果 padding 使两者冲突，先依据已确认的 contentRect 裁去 padding，再缩放。

小 JPEG 若本身满足像素、体积和方向/色彩条件，可直接交付；其 full/thumbnail 允许共享
底层资源，但仍是两个独立语义 projection。新策略不要求每个等级都制造一份文件。

### 3.2 与 RAW 对齐的边界

对齐的是“等级 → 质量条件 → 合适源表示 → 必要转换 → 交付”，不是强制相同解码器或
完全相同 full 定义：

- JPEG full 必须对应主图；MPF 的 Large Thumbnail 即使很大也不能标成 full Satisfied。
- RAW full 表示满足 planner 的完整查看要求；当前优先接受双边覆盖源尺寸至少 90% 的
  相机 JPEG，不满足时继续 development。最大有效 JPEG 仅是提取候选，不等于 full。
- RAW thumbnail 接入时，内嵌 1616/1920 像素 JPEG 作为转换输入，最终交付同样受缩略图上限约束。
- HEIF 的经识别 160 像素快速 thumbnail 属于已有独立策略。本轮不把它强制升级为 512，
  不改变 full tile/session 行为；未来接入时保留其资格规则和真实 fixture。

RAW full 的要求由 `pipeline/raw/planner.rs::RawFullPlan` 生成：将当前 90% 双边覆盖
换算为向上取整的 `MinimumDimensions`，并用 `ExactVariant` 绑定已完成候选选择的来源；
显影候选独立要求 `NativeDetail`、`ImageOrigin::RawSensor` 和应用后的 sRGB 呈现。
`cache/model.rs` 只检查这些通用能力，不包含 RAW 格式分支、百分比阈值或候选选择规则。
新生成结果和磁盘命中共同使用 `satisfies`，不再在 executor 重复判断覆盖率。

macOS 的 `pipeline/raw/hdr.rs` 在缓存未命中时调用 `formats/raw/hdr.rs` 校验 CR3 的 PQ 和 NEF 的 HLG。
元数据解析器只借用容器中经过边界验证的 HEVC 图像。ImageIO 通过共用的 HEIF
单图封装解码，将 SDR sRGB 结果按 EXIF 方向交付。全图网格需要 CMT1 尺寸匹配，
复用 full 的双边覆盖条件、独立缓存目标和全图解码许可。每块之间检查取消。
缺失完整网格时继续普通 RAW 路径。显式重新显影跳过网格。所有机内图均保留
`EmbeddedPreview` 来源，不能用于要求传感器原生细节的请求。

CR3 的 AspectInfo 与 RW2 的 IFD0 矩形分别映射到有效传感器区域。
ARW 仅在显影画布与 SubIFD 像素网格吻合且比例发生变化时应用 Sony 裁剪区域。
`RawCrop` 在方向变换前校验裁幅，按实际编码尺寸换算边界，随产物保存直立坐标的
`PreviewGeometry`。已经裁切的相机预览无需重复裁切。全尺寸显影若包含传感器边框，
在有尺寸依据时按传感器坐标裁切。此前不带裁幅的 RAW 缓存按策略版本失效。
只有通过 RW2 目录校验的 `Rw2Crop` 才会应用 `formats/raw/geometry/panasonic.rs`
中的高分辨率、额外边距和扩展画幅规则。其他格式共用 `RawCrop` 的坐标变换。
SIGMA fp CinemaDNG
只在帧率、CFA、有效区域和对称的默认裁幅均吻合时，接受精确匹配的原生输出。
Sony α7 V 的 Type 6 ARW 可使用经验证的 IFD2 相机 JPEG，来源仍为内嵌预览。
部分压缩 ARW 的 LibRaw 尺寸是补齐到 512 像素的存储网格。原判定不满足时，
只在传感器尺寸、默认裁幅、EXIF 及 IFD2 JPEG 共同证明有效画幅后，
按有效画幅的完整双边尺寸判定内嵌交付。四通道 ARQ 单独校验通道布局和数据长度。
其他受支持的 ARW 布局核对相机裁幅、EXIF、传感器与 LibRaw 网格。偏移的裁幅
保留相机选定的起点，不能假设居中。初代 DSC-RX0 的 12 位 ARW2 缺少两组
裁切标签。仅当四项均缺失，型号、机身 ID、单条完整数据、EXIF 和 MakerNote
互相印证时，才按 4832 × 3224 网格上的 (12, 12) 起点确认 4800 × 3200 有效区。
中、小尺寸 NEF 用 CropArea 记录的成像区核对显影网格。D850 中尺寸上下边距不同，
另用 RawImageCenter 核对偏移。D6 中尺寸若无法直接取得有效画幅，
只在 4786 × 3194 的完整显影网格上按机内矩形裁切。
GFX 50、GFX 100 和部分 X-Trans、Bayer RAF
交叉核对 RAF 目录、FujiIFD 传感器网格与数据长度、
内嵌 EXIF 的型号和方向，以及 LibRaw 实际测得的画布。X-Trans 还需核对 6×6 滤色阵列。
紧密打包的 Bayer 另核对 1024 字节头、位深、行宽、完整数据长度和横竖画幅字段。
X-E3 的压缩布局在 6032 × 4028 显影网格上从传感器第 6 行起算，
裁幅起点从 (16, 15) 换算到 (16, 9)。X-T200 和 X-T50 的两个已验证布局中，
若 0x115 与画幅冲突，仅当传感器网格、裁幅、EXIF 和内嵌 JPEG 帧头
等证据共同确认 3:2 时接受该原生尺寸。不得仅由标称比例推算裁切坐标。
RW2 若右侧另有留白，
依据传感器边界及 LibRaw 的行列调整重建解码网格。只在网格和完整有效区域
都能精确解释时接受相机原生尺寸。区分完整传感器、有效区域及已裁幅输出，
按实际像素坐标映射一次。GH5S 的 16:9 模式有一种已验证的 4020 × 2258
输出，保留左上角，去掉右侧 4 列和下侧 2 行。G9 的 5264 × 3912 传感器若在
5202 × 3900 系统显影中保留边缘，按已验证的网格去掉右侧 18 列和下侧 12 行。
IFD0 的 JpgFromRaw2 可按 512 字节扇区计长。
若末扇区仅写入前半段，核对 JPEG 结束标记和对齐填充，只发布到结束标记。

缓存仍保存各等级可用的真实产物：较小的最大内嵌 JPEG 可保留作 interim，无法满足 full
时继续显影；已缓存的合格 JPEG 或显影 full 会先于 interim 复用。候选查询合并读取同源
manifest，保留锁后复查、generation、活动发布及资源 lease。图像事实模型使用 v3 schema
和对应策略版本；同版本下已生成的合格 JPEG 与显影 full 均可复用，旧 v2 不读取、不迁移。

macOS 的 HEIF 网格只在 512 像素显示请求时优先读取经验证的中尺寸关联图。
先核对唯一候选、方向、色彩声明、像素布局、文件区间和主图关联，再解码
1620 × 1080 的 PQ 或 HLG 图，或无旋转的 1620 × 1080、1920 × 1280 JPEG。
核对输出长边和比例，记录内嵌来源。缺少证据或解码失败则回到主图流程。
这条路径不满足放大或原生细节请求。

macOS 的 HEIF 放大预览以主图的实际长边为请求上限。ImageIO 必须从主图创建，
原尺寸请求且解码后两条显示边精确匹配才允许复用为原生细节。其他预览仍标记为
降采样。能被全图复用的原生 HEIF 主图预览按全图 JPEG 质量 95 写入，
其余解码预览保持质量 90。v14 和 v15 的原尺寸解码预览可能经过较强压缩，
部分 v14 数据还缺少 PQ 转换，禁止继续复用这些原生主图。缩小预览、
独立全图和相机内嵌图继续按各自的条件匹配。

缩小的 HEIF 预览若已转换到 sRGB，带有 ICC 且像素为 RGBA8，可按质量 90
直接交给 libjpeg-turbo 做 4:4:4 编码。编码过程检查取消，写盘仍需同步和
原子发布。读取带 ICC 的 RGBA8 图像时，先解析并验证 RGB 配置。只有配置与
Little CMS 生成的 sRGB 逐字节相同（不计创建时间）时才省略恒等变换。
测试枚举所有 8 位 RGB 组合并校验 alpha。其他配置仍走原有色彩转换。
每个工作线程可分别复用程序生成的 DCF Adobe RGB 和[已验证的 Nikon Adobe RGB 配置](../research/2026-12-30-gpui-warm.md#reusing-a-nikon-adobe-rgb-transform)
对应的 RGBA8 转换器。后者核对完整 ICC 的长度、厂商和 SHA-256。每次仍转换像素，不保留其他相机的配置。

### 3.3 160×120 小图的处理决定

本轮 JPEG thumbnail 使用一次最终合格小图回复，不引入“160 首帧 → 512 升级”的新生命周期。
160×120 IFD1 图对于本批大主图不满足最终质量，MPF 预览是更合适的输入。

这是有意选择：当前 `folderThumbnailCache` 以源身份缓存后，会阻止相同源再次 capture；
`api.ts` 对 thumbnail interim 也没有沿用 full 的持续订阅处理。
直接先发布 160 并标记完成，会使整目录缓存钉住低清图；标记 Interim 又要求补齐订阅与替换。
未来如首图延迟实测需要该功能，应单独引入 quality/resource revision 比较、保留升级订阅、
旧 Blob 的延迟释放和单调质量替换测试，不新增一个 `tiny` 语义层级，也不把小图伪装为 Satisfied。

## 4. 有界探测与通用 JPEG 候选

本次实际核查：241 个 Sony JPEG 和 69 个 Panasonic JPEG 均有 160×120 IFD1 图，
MPF preview 分别为 1616×1080 与 1620×1080。全部文件的主图方向为 Rotate 270 CW。
这证明这两个目录具备提取条件，不代表所有相机或后期导出的 JPG 都有相同结构。

### 4.1 解析与读取

1. JPEG marker 扫描在 SOS 前读取必要的 APP1/APP2/SOF，跳过无关 payload，不扫描主图压缩流找 JPEG 魔数。
2. IFD1 解析 ThumbnailOffset/Length；MPF 解析 endian、索引、各 MP entry 的 type/flags/dependency。
3. 各 offset 相对于其所属 TIFF/MPF 数据基点计算，解析时统一转换为绝对区间；不能照搬 ExifTool
   已规范化的输出值作为规范中的相对 offset。
4. MPF 只接受类型及主图依赖关系明确的预览。排除 primary、自引用、stereo view、gain map、
   depth 等不同语义图像；不选择“文件里的第二个 JPEG”或“最大 JPEG”代替关联验证。
5. 通过 seek 读取所选候选的头部和字节范围；读取范围前后校验 SourceRevision。源变化时取消
   旧计划并重新 admission，不能把旧 offset 用在新文件上。

初始探测预算：读取缓冲 64 KiB，累计元数据 payload ≤1 MiB，marker ≤4096 个，MP entry
≤64 个；均用命名配置集中定义。超限记录 `probeBudgetExceeded`，走普通主图缩小路径。
元数据预算不等于所选图像的读取预算；候选图片还需通过独立编码大小和解码像素预算。
没有 MPF 是正常能力缺失，不是异常；负探测结果只能按源 revision 有界缓存。

检查 offset 加法溢出、越界、截断 IFD、循环引用、长度不一致、JPEG 格式、实际 SOF 尺寸、
解码失败。坏预览只淘汰该候选；主文件不可访问/源已变化/取消不得反复读取其他候选。
依赖正常 I/O 返回的取消不等于能强制中断 SMB 内核读；不得承诺取消时间硬上限。

### 4.2 模块归属与扩展点

| 位置（规划） | 职责 |
| --- | --- |
| `oxy-metadata-parser/src/jpeg/mpf.rs` 等纯解析模块 | 解析传入的 JPEG segment / TIFF 数据及索引，返回小型结构和受校验区间；不执行 NAS I/O |
| `oxy-media/src/formats/jpeg.rs` | 有界 marker/seek 读取、候选构建、容器关联验证 |
| `oxy-media/src/formats/jpeg/quirks.rs` | 仅放有 fixture 支持的方向/色彩/padding 等格式变体规则 |
| `oxy-media/src/delivery.rs` | 通用尺寸／编码字节约束与直接交付判断；缓存不依赖 pipeline |
| `oxy-media/src/pipeline/jpeg/planner.rs` | JPEG 请求契约、内嵌候选资格、排序及尝试上限 |
| `oxy-media/src/pipeline/jpeg_transform.rs` | 共享 JPEG 缩小／编码，返回字节、尺寸及呈现信息 |
| `oxy-media/src/pipeline/thumbnail.rs` | 读取缓存派生输入、适配缩略图交付并发布结果 |
| `oxy-media/src/backends/libjpeg.rs` 与 `backends/libjpeg/` | 参数化 IDCT 解码、系数拼接及安全 FFI；不拥有 HEIF 缓存或输出文件 |
| `oxy-media/src/pipeline/jpeg.rs` | 执行计划、尝试回退、复用 ArtifactCache 和 registry |
| 现有 `backends/`、`presentation.rs`、`cache/encode.rs` | 解码、方向、色彩、缩放、编码；按实际功能需要提取共享函数 |
| `oxy-core::files` / `oxy-media::SourceRevision` | 应用路径安全与媒体源事实分别拥有；不把应用目录策略放入媒体质量规则 |

模块名为规划位置，不是当前已经存在的 API。优先复用现有 IFD 解析和 reader，避免第二份 TIFF parser。
不给每个 vendor 建 executor，不引入插件框架或巨型 decoder trait。新 vendor 若遵循标准 MPF，
通过候选资格验证即可走通用路径；有真实差异时补局部规则和 fixture。
RAW 后续把 LibRaw 的候选/执行能力接入同一契约；不在纯 planner 中调用 LibRaw。

后期编辑可能保留已经过期的内嵌预览，只有尺寸匹配不能证明内容一致。发现编辑历史、
几何/方向冲突或未经验证的呈现关联时，保守使用当前主图缩小；不能只凭 Make 放行。
对支持的相机原始 JPEG 做主图与预览的配对视觉验证；源 revision 只证明读取一致性，
不证明编辑软件维护了预览内容。

## 5. 选择顺序与执行

同一个源版本和请求策略下：

1. 查有效 projection / 小 artifact：只有质量、呈现和 DeliveryLimits 全部满足才能直接交付。
2. 已有高清 artifact 如果满足源/呈现条件，可作为 native 派生输入；不得直接返回给 thumbnail。
3. 必要时探测源候选，排除不符合内容/呈现关联的表示。
4. 优先满足质量的低成本候选：已经合格的小图优于需要缩小的内嵌图；合格内嵌图通常优于主图。
   同类候选按需要解码的像素与编码字节排序，选择结果确定；已知本地有效缓存可优先于 NAS 重读。
5. 执行提取、解码、应用方向/色彩、必要内容裁剪、等比缩放、编码；再验证实际输出。
6. 发布符合当前请求的资源。unsupported / malformed candidate 进入下一候选；取消、
   source stale、不可恢复 I/O 结束本次计划，不启动 expensive fallback。

planner 不保证任意输入都能生成 thumbnail：所有合格 backend 失败时返回错误，保留已显示
的旧像素，不把整个大 JPG 作为“应急 thumbnail”交给浏览器。

JPEG full 可以跳过 MPF 探测，直接按现有主图资源路径处理；不等待 thumbnail 或其派生锁。
thumbnail 与 full 仅共享不可变源事实/已完成 artifact，不强制共享一个取消 token。

## 6. 方向、色彩、几何与内存

- 提取图可能不带自身 Orientation，使用经过验证的外层方向，避免漏转或重复旋转。
  产生缩小 artifact 时在 native 应用全部 8 种 EXIF 方向并规范化方向元数据。
- 子图 ICC 优先；只有资格规则证明子图与主图使用相同色彩解释时才继承主图 ICC。
  显式 EXIF sRGB 可作为依据；不能给未知 RGB/CMYK/AdobeRGB 直接贴 sRGB 标签。
  转换使用合格 decoder 与已有 lcms2 能力；无法建立可靠子图色彩关系时回退主图。
- 重新编码的 JPEG 首版使用现有质量 90 路径，并写入实际输出 ICC。色彩转换后的 sRGB 与
  “保留相机编码字节”分别标注，不混用 provenance。已有足够小的合格图无需重复转码。
- `PreviewResult.width/height` 表示交付图像的实际尺寸；`geometry.displaySize` 表示源的逻辑显示尺寸，
  `contentRect` 表示交付图像中的内容区。缓存命中和首次生成必须给出同样几何。
- 不通过“黑色像素检测”自动裁图。只有经确认的 padding 规则允许裁剪；不确定就换候选或主图。
- 转换的临时解码内存按源候选像素、位深、输出与后端缓冲估算后预留；不能按 512 的输出尺寸估计大图输入成本。
  独立预算设计见任务计划，registry 编码字节限制不等于解码像素或 WebView 总内存上限。

## 7. 缓存、投影与浏览器保留

### 7.1 缓存替代规则

`DetailRequirement::Display` 检查剩余采样尺寸；完整原生细节也可以满足较大的显示请求。
保留这种“可以作为输入”的能力；新增 planner 的交付校验，区分：

```text
质量/呈现成立 + 交付上限成立 → DeliveryReady
质量/呈现成立 + 交付上限不成立 → DerivationInput
源版本/呈现/内容关联不成立 → Reject
```

不能让现有 `ArtifactCache::lookup` 提前注册并回复超限资源。实现使用 `BoundedThumbnail`
约束正常 lookup，另查可派生的较大缓存，在派生完成后才发布 thumbnail。

所有当前 preview policy 加入 `facts-v1` 版本，缓存目录和 manifest 升为 v3，不读取或迁移旧
artifact/projection 语义。旧 v2 目录保留但不再参与命中、容量统计或维护，避免启动时递归清理。
`cache/store.rs` 取代带版本号的实现文件名；版本仅由 schema 与目录常量控制。

产物身份包含 `SourceRevision`、`VariantIdentity`、完整 `ArtifactFacts` 与编码内容。发布、active
复用、manifest 恢复、SQLite projection 和缩略图派生都保留事实。发布和恢复验证源版本以及坐标
一致性，磁盘校验精确比较实际编码宽高，不再用横竖交换的宽松匹配掩盖方向错误。原有 generation
fence、lease、完成时复核、非阻塞发布和清单修复保持不变。

### 7.2 必须保留的生命周期

按源+等级进行 admission 去重；源探测、缓存 I/O、编码和事件发送不持有全局队列/projection 锁。
生产锁后重查，clear generation fencing，descriptor 恢复乐观校验、active publication、lease
连续性、切目录与晚到结果校验均沿用现有契约，详见 [性能不变量](../PERFORMANCE_INVARIANTS.md)。

缩略图交付后，浏览器直接 fetch 小 JPEG Blob 并 decode、保留其 Image，不再走大图 Canvas/PNG
转换。可见 Thumbnail 与后台 preload 统一使用该保留入口；现有 onload capture 不再对同一小图
多做一次 Canvas 转码。浏览器副本就绪后释放 native lease，整目录保留不被通用 LRU 或虚拟卸载淘汰。

本次采用 native resize，未新增 Worker；浏览器拒绝未知超限输入，不能恢复主线程大图 toBlob。
PNG/WebP 在 native 生成保留 alpha 的小 PNG，既有 TIFF/HEIF 小图入口也必须满足交付边界。

## 8. 对前端和公共契约的影响

- 保持 `get_preview` 入参、`RenderLevel`、`PreviewResult` 及 `ImageProjection` 的语义。
- 前端不发送 vendor、EXIF offset 或像素选择；继续请求 thumbnail/full，Loupe 立即启动 full，
  只复用已经存在的 thumbnail 底图。
- 明确 JPEG profile 的命名与独立策略，补 JPEG grid/loupe 方法身份及资源选择回归；不为
  其他 vendor 复制 React 分支，也不改变浏览器 demo 的无原生环境行为。
- 性能诊断在 `PreviewDiagnostics` 中添加可选 `sourceReadBytes`、`sourceReadCalls`、`probeMs`，
  配合既有 backend/totalMs 区分提取路径与总耗时。新增序列化字段放入真实 owning types，并刷新生成 TS。
  诊断按需采集、每请求汇总，不能逐步同步打印或同步写 localStorage。

## 9. 首批接受标准

1. 两组真实 JPEG 在冷 thumbnail 请求中只读取必要头部及合格内嵌段，交付图 ≤512；热请求不重读主图像素。
2. full 仍显示主图完整尺寸与细节；thumbnail artifact、MPF preview 不能误命中 full。
3. 无 MPF、坏 MPF、未知 vendor、普通小 JPEG、旋转/镜像、padding、ICC/色彩不明确与编辑过的 JPEG 均有明确路径。
4. cache hit、高清派生输入、旧 projection、跨实例恢复与切目录取消不绕过新交付限制。
5. 首图、整个目录预热、滚动和内存由真实 Release WebView 验收；不能用 native Ready 或请求返回代替小图已绘制。
6. 本文是设计，不是性能通过记录。实施与验证项均记录在任务计划中。

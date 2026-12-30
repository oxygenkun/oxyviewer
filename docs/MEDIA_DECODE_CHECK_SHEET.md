# 媒体格式解码检查表

本表按“格式 × 清晰等级”列出当前实现的解码/显示方式。单元格内自上而下表示回退顺序；上一项不可用或解码失败时才尝试下一项。

清晰等级：

- `thumbnail`：网格和胶片栏使用的最快表示。
- `preview`：进入放大镜后的适窗表示。
- `full`：用于像素检查的最佳可用表示。

> `WebView 原文件`表示不经过 OxyViewer 的生成式解码流水线。缓存命中会直接返回已有产物，不列入解码回退顺序。

macOS 上 GPUI 和 Tauri 在原图解码的同时用 ImageIO 读取 Sony HIF 内嵌中图（长边上限 1664）。
能复用网格缩略图时直接显示，首次直开另取缩略图占位。中图不改变下表的缓存等级。
SHIF 的无独立颜色标记小 JPEG 仅在主图明确为有限范围 1/13/5 时展开亮度和色度范围。
macOS 的 HLG 特例先验证关联 HEVC 缩略图，再要求 ImageIO 仅从内嵌图生成 512 像素底图。
Sony α7 V Type 6 ARW 可使用尺寸与活动区域吻合的 IFD2 相机 JPEG。
macOS 通过 Core Image 显影的 RAW 全图以最高质量写入 JPEG，实测保留 4:4:4 色度。
缩略图、预览及其它显影后端的质量设置保持不变。旧版 macOS RAW 全图缓存按需重建。
当 JPEG 缩略图的保守内存估算超过预算时，最多读取 1 MiB 文件头核算实际采样和补齐边界，
解码前复核系数占用。探测失败只允许单扫描路径。转换池仍限制为 256 MiB。
GPUI 对超过 64 × 1024² 像素的单扫描 JPEG（包括 RAW 显影产物）在放大时
按视口解码原始像素。详见[表示规划](architecture/08-representation-planning.md)。
GPUI 的 FFmpeg 瓦片路径并行请求预览和原图。各清晰等级的回退顺序见下表，启动条件见 [HEIF 会话](architecture/04-heif-tile-session.md)。

| 格式与清晰等级 | Windows | macOS | Linux |
| --- | --- | --- | --- |
| **JPEG/JPG** | WebView 原文件 | WebView 原文件 | WebView 原文件 |
| **PNG** | WebView 原文件 | WebView 原文件 | WebView 原文件 |
| **WebP** | WebView 原文件 | WebView 原文件 | WebView 原文件 |
| **RAW**（ARW/ARQ/CR2/CR3/NEF/NRW/DNG/RAF/RW2/ORF）· `thumbnail` | LibRaw 内嵌 JPEG / bitmap（目标 512）<br>↓<br>LibRaw 按目标尺寸选择半采样或全采样 | LibRaw 内嵌 JPEG / bitmap（目标 512）<br>↓<br>Apple ImageIO JPEG（512）<br>↓<br>Apple Core Image RAW JPEG（512）<br>↓<br>LibRaw 按目标尺寸选择半采样或全采样 | LibRaw 内嵌 JPEG / bitmap（目标 512）<br>↓<br>LibRaw 按目标尺寸选择半采样或全采样 |
| **RAW**（ARW/ARQ/CR2/CR3/NEF/NRW/DNG/RAF/RW2/ORF）· `preview` | LibRaw 内嵌 JPEG / bitmap（目标 4096）<br>↓<br>LibRaw 按目标尺寸选择半采样或全采样 | LibRaw 内嵌 JPEG / bitmap（目标 4096）<br>↓<br>Apple Core Image RAW JPEG（4096）<br>↓<br>Apple ImageIO JPEG（4096）<br>↓<br>LibRaw 按目标尺寸选择半采样或全采样 | LibRaw 内嵌 JPEG / bitmap（目标 4096）<br>↓<br>LibRaw 按目标尺寸选择半采样或全采样 |
| **RAW**（ARW/ARQ/CR2/CR3/NEF/NRW/DNG/RAF/RW2/ORF）· `full` | LibRaw 近全尺寸内嵌 JPEG（覆盖源显示尺寸至少 90%）<br>↓<br>合格的 Windows WIC RAW full JPEG<br>↓<br>LibRaw full development | LibRaw 近全尺寸内嵌 JPEG（覆盖源显示尺寸至少 90%）<br>↓<br>Apple Core Image RAW full JPEG<br>↓<br>Apple ImageIO full JPEG<br>↓<br>LibRaw full development | LibRaw 近全尺寸内嵌 JPEG（覆盖源显示尺寸至少 90%）<br>↓<br>LibRaw full development |
| **HEIF/HEIC/HIF** · `thumbnail` | 已验证的 Sony HIF 内嵌 JPEG（160×120）<br>↓<br>FFmpeg auxiliary preview（512）<br>↓<br>libheif scaled preview | 已验证的 Sony HIF 内嵌 JPEG（160×120）<br>↓<br>Apple ImageIO 已验证的关联图（512）<br>↓<br>Apple ImageIO 主图（512）<br>↓<br>FFmpeg scaled frame<br>↓<br>libheif scaled preview | 已验证的 Sony HIF 内嵌 JPEG（160×120）<br>↓<br>FFmpeg auxiliary preview（512）<br>↓<br>libheif scaled preview |
| **HEIF/HEIC/HIF** · `preview` | 已验证的 Sony HIF 内嵌 JPEG（160×120）<br>↓<br>FFmpeg auxiliary preview（4096）<br>↓<br>libheif scaled preview | 已验证的 Sony HIF 内嵌 JPEG（160×120）<br>↓<br>Apple ImageIO（4096）<br>↓<br>FFmpeg scaled frame<br>↓<br>libheif scaled preview | 已验证的 Sony HIF 内嵌 JPEG（160×120）<br>↓<br>FFmpeg auxiliary preview（4096）<br>↓<br>libheif scaled preview |
| **HEIF/HEIC/HIF** · `full` | **FFmpeg 可用：**<br>FFmpeg JPEG tile-grid<br>↓<br>FFmpeg RGBA fallback<br>↓<br>libheif full decode<br><br>**FFmpeg 不可用：**<br>Windows WIC（仅开启硬件加速且该文件受支持）<br>↓<br>libheif full decode | **GPUI 或 WebView 锐化**<br>ImageIO RGBA → FFmpeg RGBA → libheif RGB<br>**WebView 未锐化完整 JPEG**<br>ImageIO → FFmpeg → 8192 兼容预览 | FFmpeg full tile session<br>↓<br>libheif full decode |
| **TIFF** · `thumbnail` | 便携解码，最长边 512 PNG | ImageIO 或便携解码，最长边 512 PNG | 同 Windows |
| **TIFF** · `preview` | 便携解码，最长边 1620 PNG 或经校验的尼康机内 JPEG | ImageIO 或便携解码，最长边 1620 PNG 或经校验的尼康机内 JPEG | 同 Windows |
| **TIFF** · `full` | 便携解码，原尺寸 PNG | ImageIO 或便携解码，原尺寸 PNG | 同 Windows |
| **Sigma X3F 4.x** · 所有级别 | 校验后提取原尺寸机内 JPEG | 同左 | 同左 |
| **LUMIX HSP** · `thumbnail` / `preview` | IFD2 机内 JPEG | 同左 | 同左 |
| **LUMIX HSP** · `full` | 不支持 | 已验证的 HLG 主码流在内存封装为 HEIF，使用 ImageIO 输出原尺寸 sRGB JPEG | 不支持 |

TIFF 小图不放大。常规解码超过转换预算时，各平台仅尝试符合条件的单条带 RGB。
尼康 D850 和 Z 6 的[正向机内预览](research/2026-12-30-gpui-neighbors.md#preserving-the-camera-jpeg)
完成解码校验后可保留 JPEG 和父级 ICC。需要旋转、缩放或无法写入配置时交付 PNG。
Full 从主图逐行写入 PNG。
原机样片目前在 macOS 验证，其他平台的条目描述实现路径。

## FFmpeg 缺失时的检查重点

- JPEG、PNG、WebP、RAW 和 TIFF 路径不依赖 FFmpeg。
- macOS 上已验证的佳能 HDR PQ CR3 和尼康 HLG NEF 会先用 ImageIO 解码机内 HEVC，
  转换成 SDR sRGB。缩略图和预览使用独立于全图的预览图像。佳能 CR3 全图逐块解码，
  尺寸需匹配 EXIF 且满足双边覆盖要求。Z8 的 HLG 预览不满足全图要求，放大仍走显影。
  未通过结构校验或解码失败时按表中顺序回退。用 `--scope hdr --full` 核对裁幅和配对 HIF。
- RAW 包含 COOLPIX NRW 及索尼像素位移合成的 ARQ。CR2 若同时包含合适的机内 JPEG
  和 16 位位图，优先取 JPEG 生成缩略图。CR3、RW2 和显影后的 ARW 会核对机内裁幅。
- 用 `--scope active --full` 核对 ARW、ARQ、NEF、RAF 和 RW2 的实际显示宽高。对完整尺寸的
  RW2 第二张机内 JPEG 还需核对内嵌来源。加 `--system-raw` 可另查系统显影色差。
  HSP 的系统色差只用于诊断，FFmpeg 参照仍参与判定。
- `--scope embedded --full` 核对 RAW 内嵌图的实际交付来源、方向、机内裁切和 Metal
  原尺寸区域。先按拍摄画幅裁切，再按 RAW 方向显示，不能放大小预览作为对照。
- `--scope heif --full` 包含纵向佳能 PQ、索尼 HLG 及 4096 长边上下的机内输出尺寸。
  小尺寸 HEIF 在 macOS 必须验证原尺寸请求与实际主图双边尺寸，避免误选未转换的 PQ 数据。
  可供 Full 复用的原生 HEIF 主图按 JPEG 质量 95 写入缓存。另用 Metal 原尺寸区域与
  参考解码器对照，捕捉整图缩小后被平均的细节误差。
- Sony SHIF 内嵌 JPEG 未能确认补边且与主图比例不一致时，回退主图解码。
  GPUI 可复用完整、稳定的 HEIF 主图预览，临时占位图不进入该缓存。
- HEIF/HIF 的 `thumbnail` 与 `preview` 会跳过 FFmpeg并回退到 `libheif`；已验证的 Sony 160×120 内嵌 JPEG不受影响。
- Windows HEIF `full` 在开启硬件加速时可先尝试 WIC，否则回退到 `libheif`。
- Linux HEIF `full` 直接回退到 `libheif`。
- macOS HEIF `full` 首选 ImageIO；只有 ImageIO 失败时才涉及 FFmpeg及后续回退。
- FFmpeg 后端同时要求兼容的 `ffmpeg`、`ffprobe`、HEVC decoder，以及 `ffprobe -show_stream_groups` 支持。

## 发布检查

- [ ] Windows 安装包在没有系统 FFmpeg 的干净环境中完成全部格式与等级检查。
- [ ] macOS 安装包在没有 Homebrew FFmpeg 的干净环境中完成全部格式与等级检查。
- [ ] Linux 安装包在没有系统 FFmpeg 的干净环境中完成全部格式与等级检查。
- [ ] 按 [FFmpeg 打包说明](FFMPEG_PACKAGING.md) 构建，确认安装包内的 `oxy-ffmpeg` 与 `oxy-ffprobe` 成对存在，清空 PATH 后校验通过，并包含对应源码和许可证。`OXY_FFMPEG_DIR` 仅作显式诊断覆盖。
- [ ] 使用至少一个普通 HEIF、Sony HIF 和每个目标 RAW 厂商 fixture 验证实际回退顺序。
- [ ] 对最终失败记录完整 backend attempt diagnostics，而不是只记录最后一个错误。

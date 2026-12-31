# 浏览、选片与放大优化计划 · 先整理加载策略，再优化性能

## 当前任务和验收范围

本轮已做[筛选后多选汇总、最后修订核对和旧 Full 队列释放](../research/2026-12-31-gpui-revisions.md)。768 条路径的最终修订已逐张合入，真实写入和后台排空仍需分测。快速切图两轮新版进程峰值均较高，下一次在相同交付阶段核对压力与恢复。

上轮已做[连拍续页、接手前取消与实窗配对](../research/2026-12-30-gpui-browse-checks.md)。下一次放大复核先检查输入和图层尺寸。实窗高度有 720 和 721 点两种，不能直接按启动顺序合并。RX0 II 分开看预读中途取消、接手和独立解码，GFX 50S II 保留两次较慢的视口。以下 13 项仍按原验收条件跟进。

原计划 57 项，43 项已通过当前环境的行为检查，1 项按已验证的本机范围收口，13 项仍有待办。3.2 的勾选只确认同次选择先完成当前 Full，跨选择等待仍存在。**macOS 专用优化为半完成**，跨平台状态按[Windows 接续表](#macos-专项和-windows-接续)单列。复选框只记录原条目的本机进展。优先 GPUI，WebView 只为受影响的路径做短测。发现新机会或反例时，更新对应条目的复现、验收或停止条件。

| 顺序 | 对应待办 | 下一步 | 验收或停止条件 |
|---|---|---|---|
| 1 | [2.2 每帧工作量](#22-限制每帧工作量)，2 项 | [拆分耗时](../research/2026-12-30-gpui-focus.md#waiting-for-the-inbox-during-zoom)和[放大期间真实评分](../research/2026-12-30-gpui-focus.md#rating-writes-in-the-zoom-window)已测。已分开核对[前台结束与编辑完成](../research/2026-12-30-gpui-focus.md#watching-the-edit-job-independently)。[两次慢预览时序](../research/2026-12-30-gpui-focus.md#jpeg-work-during-the-two-slow-previews)不同。[适屏 JPEG 分段](../research/2026-12-30-gpui-focus.md#timing-a-fitted-jpeg-before-ui-delivery)已测。[DCF 转色](../research/2026-12-30-gpui-focus.md#color-conversion-with-and-without-a-full-handoff)只在居中放大等底图时借用线程。[等待适屏图的 Full](../research/2026-12-30-gpui-focus.md#requesting-full-when-fit-arrives)已提前提交。[切图后屏外回复](../research/2026-12-30-gpui-focus.md#scrolling-away-while-a-selected-reply-is-pending)不再唤醒网格。下一次里程碑分组复核 GH7 首图、RX0 II、GFX 50S II 和 800D 慢解码，不再调整标记唤醒或提前普通适屏 | 逐张核对最新修订。保留最后一批到账时间、首图和 HIF 波动。分开看合并、上传和回收，120 Hz 另用实机 |
| 2 | [4.1 像素与内存](#41-像素与内存)，2 项 | [D850 远邻实测](../research/2026-12-30-gpui-neighbors.md#returning-to-a-distant-tiff)确认额外扣除压缩输入拖慢放大，已撤回。[正在解码的 TIFF](../research/2026-12-30-gpui-neighbors.md#joining-an-in-flight-tiff-decode)已在 macOS 实窗验证接手。下一步核对真实压力与恢复，Windows 单测来源与接手时序。[像素释放后复核压力](../research/2026-12-30-gpui-warm.md#recovery-while-releasing-neighbor-pixels)已通过注入检查。[macOS 锐化临时缓冲](../research/2026-12-30-gpui-foreground.md#metal-buffers-for-hif-sharpening)每像素 8 → 5 字节，首图等待有波动 | 保留 24 MiB 队列上限，分开记录进程和 GPU 峰值。匹配启动条件后若放大仍可复现回退，撤回对应改动 |
| 3 | [4.2 后台竞争](#42-按数据源和工作类型协调准入)，3 项 | SSD 已分测索引、标签及视频定位后返回放大，补齐[选中图命中后的文件读取保护](../research/2026-12-30-gpui-foreground.md#reading-a-selected-file-after-a-projection-hit)。已有预热 SMB 短测，补独立物理设备、移动盘和 SMB 冷热对照。真实人物推理混跑转 Windows x64 同进程验证 | 同卷和异卷分别记录，逻辑分卷只验流程。保护在途事务，后台长期无进展则恢复原准入 |
| 里程碑 | [阶段 0](#基线事件和计时)，6 项 | [实窗 JPEG 同版波动](../research/2026-12-30-gpui-neighbors.md#repeated-zooms-on-one-jpeg-build)已有四个主组，首图另列。[macOS Metal 系统呈现](../research/2026-12-30-gpui-focus.md#matching-a-zoom-layer-to-metal-presentation)已测居中放大、[平移和连续切图](../research/2026-12-30-gpui-focus.md#presentation-across-pans-and-timed-visits)。补其余格式、缓存、任意连续手势、Windows、WebView 和真实 120 Hz | 先测同版噪声，按锐化、底图、Full 准入等分组。主组各至少 30 次有效操作、3 轮独立会话。保留首次、最慢、缺画面和失败样本，放大独立放行 |

日常只跑[本次改动对应的检查](#按改动范围控制测试时间)。硬件受限的项目继续列为待验。macOS 与 Windows 的差异见下表。

- 1.1 本机已验[显影中折返](../research/2026-12-30-gpui-return.md#three-pairs-at-100-percent)和[已缓存 RAW 预解码接手](../research/2026-12-30-gpui-return.md#joining-a-developed-jpeg-on-the-way-back)。只确认同源重叠时一次生产、未命中走正常 Full，颜色和放大分组另验。
- 3.2 已验[同次选择的准入顺序](../research/2026-12-30-gpui-return.md#admission-after-the-current-full)。跨图许可仍可能等待。限制远邻和全部 RAW 邻图均已撤回。本机保留当前 Full 立即启动、选中优先及单槽，停止调整预读距离。后端可安全中断时再验证跨图等待。

### macOS 专项和 Windows 接续

以下六组均为**半完成**，分别归入原条目，不重复计入待办总数。参见[平台差异和验收条件](../research/2026-12-30-browse-platforms.md)与[Windows 实机复核](../research/2026-12-30-windows-browse.md)。本轮短测保留失败和慢样本，尚未按每个主组至少 30 次有效操作放行。

| 所属任务 | macOS 已有的实现或验证 | Windows 实测与剩余工作 |
|---|---|---|
| 1.1、3.2 | RAW 映射后再申请许可，Core Image 同源显影交接、已显影 JPEG 在绘制前取消 | [WIC 显影中折返](../research/2026-12-30-windows-browse.md#wic-显影中折返)三对实窗均从两次显影降至一次，2043.ARW 焦点中位数 4209 → 2436 ms。已测前台、预读接续和无人接手取消。不同 RAW 仍可能等许可，LibRaw 与已显影 JPEG 单列 |
| 1.2、3.2、4.1 | ImageIO 关联底图、直接写入最终 RGBA、转换取消、Metal 锐化画面复用、单字节亮度缓冲与未锐化独立瓦片原地转换 | WIC 已补尺寸和分配检查，GPUI 未锐化的独占 RGBA 裁块原地转换。锐化后用 libjpeg 直接编码拼接的 RGBA，[449 两秒复访](../research/2026-12-30-windows-browse.md#wic-锐化复访)开关各三轮均命中。FFmpeg 大块按实际像素限流，两种设置均命中。仍需按 WIC 和 FFmpeg 分查锐化临时缓冲、回退色彩和首次延迟 |
| 1.2、4.1 | 松下 HSP 原图接手和分带取消，Canon HDR PQ、Nikon HLG 特定解码路径 | [S5 主图](../research/2026-12-30-windows-browse.md#松下-s5-主图与交接)已交付 5984 × 4000，三轮实窗接手均只解一次。[Canon PQ 0637](../research/2026-12-30-windows-browse.md#windows-佳能-pq-预览) 用 libheif 保留 10 位信号并查表转 sRGB。实窗冷预览 P95 从 899.28 降至 330.49 ms，超预算从 30/30 降至 1/30，保留 1203.80 ms 慢样本。[增加计时后](../research/2026-12-30-windows-browse.md#冷预览分段复测)先后 60 次和 30 次均达标，末批 P95 为 323.81 ms，历史慢样本原因待查。[冷 Full 中位数](../research/2026-12-30-windows-browse.md#windows-0637-单进程对照)从 3415 降到 1378 ms。[Z8 HLG](../research/2026-12-30-windows-browse.md#尼康-z8-hlg-预览) 原生预览冷帧 P95 从 935.65 降至 396.90 ms，超预算从 30/30 降到 0/30。[Full](../research/2026-12-30-windows-browse.md#full-解码与缓冲) 保留随包颜色转换，S5 分带编码，Canon 网格逐行写入。[D3D11 转色实验](../research/2026-12-30-windows-hdr-gpu.md)中 S5 有收益，R50 模拟缓存后局部色差超标。其他机型和分组实窗待验 |
| 1.2、4.1 | 本地卷 D850、Z6 逐块直读与焦点排序 | 固定本地卷 78 块与 PNG 逐像素一致。[D850 首次响应](../research/2026-12-30-windows-browse.md#d850-首次响应与首个图层)旧对照混合了缩略图和预览图先到的样本。同程序单张五对响应中位数 118.52 → 118.91 ms，视口 1435.68 → 160.05 ms。资源峰值待验。另按[短巡检](../research/2026-12-30-gpui-neighbors.md#joining-an-in-flight-tiff-decode)核对 D850 已缓存的 Full 产物是否进入同源解码接手 |
| 阶段 0、2.1、2.2、4.1 | 系统内存压力事件、实窗和离屏订阅、分级回收与恢复，Metal 单设备采样及[图集同步写入计时](../research/2026-12-30-gpui-focus.md#marks-and-tiles-in-the-same-window)，[独立探针](../research/2026-12-30-gpui-focus.md#matching-a-zoom-layer-to-metal-presentation)关联场景、GPU 结束和 Metal 呈现 | 按选择和提交编号配对 Windows 的画面覆盖、GPU 完成和系统呈现。已接入 Windows 系统通知，复核警告、严重、恢复及退出，实测进程工作集及分设备 GPU 计数。仍需实际系统压力和 60/120 Hz 各自的合并、上传与回收数据 |
| 2.1、4.2 | 完整扫描批量属性、APFS 临时名称页的索引让行、卷识别、原生视频表面读回和离屏主队列交接 | [十万文件 NTFS 交错复测](../research/2026-12-30-windows-browse.md#ntfs-十万文件首屏与退出复测)首屏 P95 从 311.18 降至 176.79 ms，超预算从 10/30 降至 0/30。[后续一次首屏 954 ms](../research/2026-12-30-windows-browse.md#raw-与缓存修复后的-ntfs-复测) 未定位。[新增分段计时](../research/2026-12-30-windows-browse.md#分段复核十万文件首屏)，构建后首次 216.64 ms，两版各 30 次均未超预算。修复关窗时未交付的原图租约，三秒退出连续十次读取和 UI 租约均归零。已测 D3D11 嵌入播放、定位和 DirectML 独立推理。持续索引、移动盘、SMB 和前后台混跑仍待验收 |

标记优先与每帧接收预算、缩放锚点、预读选择和提级、普通 Full 瓦片队列、放大等底图时的 JPEG 转色与 Full 提交、已显影 JPEG 接手、缩略图预算及视频跳帧等为共享逻辑。Windows 先复测，再针对可复现差异调整。

<details>
<summary>此前实窗、离屏对照与撤回记录</summary>

- [Full 首次调用前提级和取消顺序](../research/2026-12-30-gpui-admission.md#a-selected-full-joining-after-dequeue)已覆盖。macOS 内存压力下[只暂停远处缩略图](../research/2026-12-30-gpui-admission.md#pausing-distant-thumbnails-under-memory-pressure)。正常压力下[100 张照片热滚动](../research/2026-12-30-gpui-admission.md#normal-operation-in-a-60-hz-window)两版均完整保留、零重读，P95 16.68 → 16.69 ms。混合放大实窗四对，已有底图的 32 次响应 16.04～16.69 ms。新版首次 D850、RAW 和 HSP 偏慢，只有这一轮 HSP 未接手预读。反序未复现，前两张的波动尚未解释。

- [跳过已接手的 HSP](../research/2026-12-30-gpui-hlg.md#five-rapid-selections)后，等当前分带完成就能退出。80 ms 快切三对实窗中，下一张 S5 视口清晰 1433/1417/1317 → 817/817/816 ms，Nikon HIF 1233/1133/1149 → 1000/967/1000 ms。正常逐张放大另测六对，最后一张 S5 中位数 708 → 692 ms。[首张 Z50](../research/2026-12-30-gpui-hlg.md#startup-variation-in-the-ordinary-sequence)在五图序列里 312 → 372 ms，最慢 596 ms 时尚未启动 HSP 原图任务，单独打开 307 → 308 ms。混合起步波动仍需复核。

- [松下 HSP 原图转换](../research/2026-12-30-gpui-hlg.md#five-photos-at-60-hz)已和 HEIF 共用一次最多四带的并行绘制。六对普通 Release 实窗，每版共 30 次放大。两张 S5 从输入到整个视口清晰的中位数分别为 1108 → 183 ms、1558 → 683 ms，已有底图时响应 16.43～16.68 ms。整轮墙钟 4.65 → 2.75 秒，进程 CPU 4.87 → 5.08 秒，峰值 RSS 929.6 → 931.9 MiB。每张仅 6 次，不报分组 P95。
- 原先整张占用并行名额时，快速切到 Nikon HIF 会退到 2883 ms，已撤回。[短批交接](../research/2026-12-30-gpui-hlg.md#sharing-the-draw)允许 HIF 预约下一批，直接移交原图缓冲。[五张实拍](../research/2026-12-30-gpui-hlg.md#camera-output-and-limits)的 20 份新旧输出逐字节一致。3 张独立色彩参照仍超限，保留失败与原阈值。
- [胶片栏重定位](../research/2026-12-30-gpui-hlg.md#reading-summaries-after-the-filmstrip-moves)不再先发出旧范围的 32 条摘要。筛选只剩一张时，隐藏的胶片栏不再给远处缩略图提级，首块可见后继续目录预热。网格中重设预读再进入单图，旧邻图详情批次仍失效。

- [首图前连续缩放与拖动](../research/2026-12-30-gpui-warm.md#dragging-at-the-zoom-limit)已修复。超过 400% 时，拖动 (42, −30) 不再被缩为 (21, −15)。触边后换锚点、缩小再拖动也与已有原图一致。单方向 256 次移动合并为一次。超出 128 次不同操作后，早期输入按累计位移近似。
- 内存压力持续时，[单图切到同一路径的网格](../research/2026-12-30-gpui-warm.md#returning-to-the-grid-before-fit-starts)也能回收旧预览。松下 S5 [缩略图](../research/2026-12-30-gpui-warm.md#a-thumbnail-beside-an-s5-full)少预约 10,497,600 字节。Full [等候 ImageIO 写锁](../research/2026-12-30-gpui-warm.md#waiting-for-the-imageio-writer)时占用从 212,304,915 字节降到 0。
- [D850 热缩略图](../research/2026-12-30-gpui-warm.md#reusing-a-nikon-adobe-rgb-transform)六组中位数 5.47 → 3.59 ms，首次适屏 48.64 → 49.21 ms。后续四图中 D850 单次热缩略图 4.93 ms。[缓存清单](../research/2026-12-30-gpui-warm.md#writing-one-cache-manifest)单条发布由 366 次写入合并到 1 次，显式刷新后再同步。
- [五张实拍六对实窗](../research/2026-12-30-gpui-warm.md#five-photos-in-a-real-window)，每版 30 次放大，其中有底图各 24 次，响应都在 16.49～16.69 ms。两张 TIFF 的视口中位数基本持平，末张 HSP 为 1541.61 → 1533.30 ms。新版前两轮超过 1600 ms，追加三对未复现。[画质复核](../research/2026-12-30-gpui-warm.md#quality-and-fast-checks)中两张 HSP 的原有严格颜色偏差仍超限，新旧截图逐字节一致。每组仍只有六次，未按 30 次放行。


- [GPUI 打开目录约 3 秒后关窗](../research/2026-12-30-browse-pressure.md#closing-a-folder-after-three-seconds)已单独覆盖。100 张不同 JPEG，六轮在 69～75 张缩略图就绪时都还有 4 项在途，后台收尾 0.78～10.99 ms，租约、读取和未结生产者归零。停留至预热完成时两版均保留 100 张，热滚动无重复请求，P95 16.70 和 16.68 ms。首次窗口 RSS 相差 80.4 MiB，后两对差距均不足 3 MiB。
- [筛选后的多选计数](../research/2026-12-30-browse-pressure.md#counting-selected-photos-in-a-filtered-grid)只在变化时重算。[富士 JPEG 缩略图发布](../research/2026-12-30-browse-pressure.md#releasing-jpeg-decode-space-before-publication)少占 97,076,946 字节的转换额度，保留原槽位。三张实拍预览预算与画质均通过，D850 热缩略图 5.44 ms，单次超过混合套件 P95 参考值 4 ms。

- [同一次快速切图的前 3 秒及排空](../research/2026-12-30-browse-pressure.md#work-in-the-first-three-seconds)可直接复算。实窗中 TIFF 从 PNG 改为直读后，预览工作线程累计占用从 2.405 降至 1.816 秒，排空时从 6.843 降至 5.078 秒。包含等待和并发，进程 CPU 时间为 8.13 和 7.92 秒。仅一对记录，未在第 3 秒关闭。
- [转换池同时预约的字节](../research/2026-12-30-browse-pressure.md#overlapping-conversion-reservations)在三次普通 Release 实窗中均为单份许可 246,335,664 字节，五张实拍 JPEG 离屏回放达到两份合计 146,585,239 字节。预约、源图、逻辑像素、GPU 和 RSS 各自计数。新旧版本反序对照中首次读取波动很大，后四次重访视口相差至多 0.05 ms。旧版一次总用时 9.43 秒，原因未明。

- [80 ms 间隔快速切图 100 次](../research/2026-12-30-gpui-neighbors.md#one-hundred-rapid-selections)实窗中，D850、Z6 交替 50 轮，末张视口 283.26 → 33.26 ms，响应均为 16.58 ms。旧版 98 个取消任务写入约 1.17 GiB 临时 PNG，新版 99 次 Full 全部直读，未写 Full PNG。最长停留 110.48 → 123.17 ms，取消尾时 P95 2,743 → 2,912 µs。两版各一次实窗，仅两张照片，不能据此宣称普遍改善。

- [Z6 直读的居中条带](../research/2026-12-30-gpui-neighbors.md#centering-a-z6-strip-band)保持 D850 布局，只改变 Z6 的纵向分块。新文件身份三对实窗，150 ms 组焦点与视口中位数 350.00 → 266.64 ms。整图合并中位数 615.06 → 642.84 ms，单次进程总用时最高 8.20 秒，后者原因不明。复访窗口时间基本持平。Z6 从 24 块变为 30 块，像素总量和排队上限不变，两张实拍共 84 块按行和优先焦点交付完全一致。
- [实窗无帧回调](../research/2026-12-30-gpui-neighbors.md#when-display-callbacks-stop)满 10 秒且窗口不可见或非分页 Full 已完成时，主动关闭并保留失败数据。单独隐藏测试进程后实际截获一次，三个计时点已齐也未当作通过。可见慢图、分页和离屏照旧。

- [放大到来时重排未读条带](../research/2026-12-30-gpui-neighbors.md#zoom-arriving-between-tiff-reads)只调整尚未发出的瓦片，不重启当前读取。原 PNG、顺序直读、重排后，D850 重访 50 ms 组视口中位数为 600.03、183.34、33.32 ms。三轮重排版共 18 次 TIFF 放大，其中 8 次输入时 Full 已就绪。Z6 首访仍有约 350 ms 的慢样本。
- [新文件身份复测](../research/2026-12-30-gpui-neighbors.md#new-file-identities)用本地 APFS 副本，不假定系统缓存已清空。七次中六次正常退出，重排版一次在 Z6 有响应后缺失焦点和视口，120 秒被终止。独立副本复测通过，原因未定。旧追踪可直接[按选片复算](../research/2026-12-30-gpui-neighbors.md#identifying-a-strip-session)，已逐一匹配 60 次 TIFF 直读。

- [macOS GPUI 逐块读取尼康 TIFF 主图](../research/2026-12-30-gpui-neighbors.md#reading-the-selected-tiff-strip)仅在本地卷、经验证的 D850 和 Z6、无可用 Full 投影或在途生产者时启用。两张实拍全部 78 块与原 PNG 解码逐像素一致。普通 Release 三对七张实窗中，D850 首访 50 ms 组视口清晰中位数 733.37 → 49.98 ms，Z6 首访 150 ms 组 149.98 → 16.65 ms，进程峰值 RSS 中位数 1019 → 823 MiB。D850 首访最慢 233.33 ms。每次仍读全图，折返可能重读源文件。两版各 18 次 TIFF 操作，分组样本量不足。

- [尼康 TIFF 适屏预览](../research/2026-12-30-gpui-neighbors.md#preserving-the-camera-jpeg)沿用通过完整校验的原始 JPEG，D850 和 Z6 的预览文件分别减少 75% 和 76%。新旧两版各三轮实窗，底图就绪中位数分别从 59.80 到 40.86 ms、43.19 到 18.29 ms。D850 一次响应 33.20 ms，Z6 首轮视口需要 749.88 ms。另一次普通 Release 中两张放大响应均约 16.6 ms，但视口仍需 1,633.39 和 750.02 ms。保留原始 Full 路径。[额外预热](../research/2026-12-30-gpui-neighbors.md#a-preview-ahead-of-a-tiff-preload)导致 Z6 三轮都错过已就绪的 Full，已撤回。

- [首张图出来前从边缘缩放切到显式倍率](../research/2026-12-30-gpui-neighbors.md#switching-zoom-modes-at-the-edge-before-the-first-layer)先按适屏相对倍率限位，再切换到 100% 或 75%。12 种组合与有首图时一致。[同帧快速折返](../research/2026-12-30-gpui-neighbors.md#a-page-reply-between-pan-and-draw)不让迟到的区域回复覆盖目标页，受控场景少一次重读。两张 GFX 100 实拍分区对照像素一致，正式版实窗折返分别用时 33.31 和 33.32 ms。实窗按顺序操作，回包时序由单测另行验证。

- [选中订阅在临时图返回前加入 Full](../research/2026-12-30-gpui-neighbors.md#promoting-the-next-full-call)时，升级沿用原任务并按选中优先级申请额度。不同选片代次单独复核。Z50 切到 2043.ARW 实测只显影一次。切到 D850 时，[未完成 PNG 的额外刷新](../research/2026-12-30-gpui-neighbors.md#stopping-a-partial-tiff-write)已阻止，仍有 38～46 MB 先前写入的暂存内容被放弃。两张 TIFF 的适屏与 Full 预留之和都超出 256 MiB。后续对照同时检查底图、原始细节和丢弃字节，保留同源复核和无读者取消。

- [同帧切图后立即缩放](../research/2026-12-30-gpui-neighbors.md#a-gesture-between-navigation-and-layout)沿用已绘制区域的中心。滚轮和捏合保持光标锚点，回放偏移从错误的 (367, 140) 恢复至 (80, −60)。[被替换的分页](../research/2026-12-30-gpui-neighbors.md#replacing-a-queued-page)保留原选择与视口版本。隐藏的[手动扫描进度](../research/2026-12-30-gpui-cancel.md#hidden-manual-scan-progress)单独到达时不再触发绘制。

- [第一张底图到来前立即放大](../research/2026-12-30-gpui-neighbors.md#holding-distant-reads-before-the-first-base)时暂停远处缩略图。两版各 10 轮，底图前远处开工 7 → 0，总开工量不变。D850 视口中位数 877.47 → 872.62 ms，最慢 898.10 → 1,569.93 ms。[分段复测](../research/2026-12-30-gpui-neighbors.md#timing-the-tiff-upgrade)也遇到一次逐行转换 1,009 ms，等转换许可仅 1 µs。仍不能认定放大提速。

- [内存压力下撤回等待中的远邻 Full](../research/2026-12-30-gpui-neighbors.md#pressure-while-waiting-for-core)，保留最近一张和独立读者。HIF [等待写锁时取消](../research/2026-12-30-gpui-cancel.md#waiting-to-write-a-sharpened-frame)的暂存输出 777 → 0 字节。[撤回、瓦片释放和生产结束](../research/2026-12-30-gpui-cancel.md#when-the-tile-store-is-empty)分别计时，三次快速取消到仓库释放仅 32～38 µs，原生工作仍持续 52～123 ms。

- [居中 100% 放大带 ICC 的 TIFF](../research/2026-12-30-gpui-neighbors.md#color-conversion-on-the-original-rgba-buffer)时，保留 RGBA，借用空闲的 JPEG 辅助槽进行色彩转换。六对四图实拍，D850 视口清晰每对都更早，中位数 902.96 → 713.68 ms。Z6 为 164.94 → 166.22 ms，末张 HIF 为 327.10 → 326.17 ms。逐块像素一致。另试[改用三通道](../research/2026-12-30-gpui-neighbors.md#rejected-packed-color-conversions)时末张 HIF 反复变慢，已撤回。

- [TIFF 和 HSP 放大](../research/2026-12-30-gpui-neighbors.md#distant-thumbnails-during-zoom)已有底图时，先让当前可见细节进入图层再恢复远处缩略图。每版 12 轮各 10 张，首块可见细节前开工的远处读取合计 48 → 0，每版总数仍为 48。保留可见和附近请求，未撤销在途读取。首张底图到达顺序仍影响首次响应。

- [远邻逐块转换](../research/2026-12-30-gpui-neighbors.md#rgb-memory-during-predecode)时计入压缩输入与 RGB 实际容量。Z6 仅剩 98,117,632 字节时，避免再分配 97,348,608 字节的输出。最近一张和已接管的当前图不受影响。[标签扫描](../research/2026-12-29-browse-admission.md#between-missing-tag-branches)在每个缺失分支复核前让行，恢复后保留重新出现的目录。

- [每个放大和平移目标](../research/2026-12-30-gpui-neighbors.md#each-target-layer)分别记录输入、完整图层和覆盖回调。两张富士实拍 10 个视口均可关联。[内存采样](../research/2026-12-30-gpui-neighbors.md#compressed-input-and-live-pixels)遇到共享缓存忙时跳过该帧的缓存统计，输入、源图和瓦片分时计数。尚不能据此判定物理呈现或 WebView 峰值。

- [GPUI 居中放大 TIFF](../research/2026-12-30-gpui-cancel.md#centering-a-tiff-upgrade)时，临时图升级按完整尺寸先送焦点。与已修复租约的版本交替跑六对，两张实拍每对视口都更早清晰。D850 中位数 992.91 → 905.04 ms，Z6 为 206.61 → 164.78 ms。像素就绪到整图合并增加 13.54 和 4.89 ms，首张 JPEG 响应中位数 30.78 → 36.43 ms。所有瓦片逐字节一致，实窗仍待复核。

- [HIF 切图取消](../research/2026-12-30-gpui-cancel.md#storage-replay)不再重查缓存。各三轮九次取消，Full 任务退出中位数 SSD 645 → 26 µs，SMB 1,382 → 33 µs。缓存锁受阻时，旧任务超过 1 秒仍在等待，新版在 2 ms 内退出。单次读取的实拍会话取消后，服务端未取瓦片从 129,916,928 字节降到零。末张放大时延仍待更多样本。
- [TIFF 的临时文件、瓦片和租约](../research/2026-12-30-gpui-cancel.md#release-decisions)已复核。尼康 Z6 全图像素少占 23.2 MiB，逐块一致，最终六对放大视口中位数 201.86 → 189.48 ms。D850 有一次 1,754 ms 长尾，首张 JPEG 视口中位数 196.88 → 204.23 ms。中间版有一次退出残留 1 个 UI 租约，修复后六轮均归零。

- [预读命中后立即居中放大](../research/2026-12-30-gpui-tiles.md)时，按行交付要到第三批才能看清焦点的 JPEG 优先发送中心和视口。三对实拍中，尼康 DSC_0293 视口清晰中位数 122.11 → 58.44 ms，富士 GFX 146.67 → 62.11 ms。尼康整图合并 185.49 → 205.24 ms。佳能 R6 反序复测未重现最初的变慢。四张逐块像素一致，15 次新版命中都少读一份压缩输入。实窗仍待复核。
- [持续扫描](../research/2026-12-29-browse-admission.md#scanning-through-the-last-zoom)采用 30 张实拍的隔离副本和硬链接，共 7,680 条路径。三轮末次放大时已处理 2,780～2,939 条内嵌标签，28.04～28.56 秒全部完成。扫描前后视口清晰 P95 为 771.10 和 774.52 ms。另在 4,096 项多选中，[标记未变时免重算](../research/2026-12-29-gpui-stages.md#unchanged-marks-in-newer-summaries)让统计失效从 128 次降到 0 次。
- [内存警告下撤销远邻 RAW 显影订阅](../research/2026-12-29-gpui-pressure.md#withdrawing-a-distant-upgrade-at-warning)。实拍 ARW 另一订阅者仍拿到最终显影。选中图取用或撤销邻图时，按 1 MiB 边界停止剩余摘要计算。

- 从尼康 Z50 JPEG 切到松下 S5 HSP，[选中图接手正在转码的邻图](../research/2026-12-29-native-browse.md#selecting-an-hsp-during-neighbor-conversion)。三对回放中视口清晰中位数从 3,037 降至 1,566 ms。另做六对[分块写入机内 SDR 预览](../research/2026-12-29-native-browse.md#streaming-the-camera-sdr-preview-during-hsp-full)，稳定预览从 1,508 降至 61 ms，响应从 23 降至 17 ms。视口最慢两次比对照慢 36 和 55 ms，反序三对未重现。S1R 仍等转换额度。S5、S1R 保留原始细节色差失败。
- [首图出现前缩放再平移](../research/2026-12-29-gpui-pressure.md#panning-before-any-image)与已有缩略图时一致。[按绘制边界判断瓦片可见性](../research/2026-12-29-gpui-pressure.md#visible-tile-updates)，独立视频遮挡的三次局部更新通知降到零，仍合并瓦片并通知完成。[4,096 项待复核的标签](../research/2026-12-29-gpui-stages.md#rereading-tags-on-the-current-photo)中，当前照片从第 64 批提前到第 1 批。
- [TIFF、HSP 转换](../research/2026-12-29-browse-admission.md#tiff-and-hsp-conversion-priority)保留分派优先级，HEIF 和 HSP 等待转码锁时响应取消。[PNG 编码复用 RGBA8 整帧](../research/2026-12-29-native-browse.md#ownership-at-png-encoding)。[直接借用缓存 JPEG 输入的试验](../research/2026-12-29-native-browse.md#rejected-borrowed-input-for-cached-jpeg)因六对中四对内存足迹升高而撤回。
- [适屏预览分块打包](../research/2026-12-29-gpui-pressure.md#gpui-jpeg-replay)在 10 张 JPEG 的三对 Release 离屏回放中，中位耗时从 17.64 降至 1.69 ms，适屏帧回调从 229.63 降至 216.69 ms。已有底图时的放大响应 P95 从 24.19 变为 24.55 ms，进程峰值基本持平。实窗因锁屏未复核。

- [确认移出隐藏照片](../research/2026-12-29-gpui-pressure.md#releasing-hidden-photos-after-successful-removal)后回收适屏图和邻图。用尼康 Z50 实拍像素模拟成功回调，近期缓存释放约 32 MiB。另已支持[从日志复算整图和瓦片共存量](../research/2026-12-29-gpui-fit-input.md#pixels-held-at-the-last-tile-send)。[两种暂停 RAW 远处预热的试验](../research/2026-12-29-gpui-window.md#holding-distant-thumbnails-during-raw-zoom)均已撤回。

- [选中图先到时撤销迟到的邻图写入](../research/2026-12-29-gpui-pressure.md#a-neighbor-finishing-its-digest-after-full)。用 2043.ARW 的显影结果固定交错顺序后，邻图缓存少留 168,709,632 字节。另已修正 [HDR 许可归还时机](../research/2026-12-29-native-browse.md#returning-the-canon-hdr-slot-before-geometry)和[同一父目录分批索引的让行](../research/2026-12-29-browse-admission.md#between-two-commits-for-the-same-parent)。

- [RAW 显影期间居中放大](../research/2026-12-29-gpui-fit-input.md#centered-detail-during-a-raw-upgrade)按最终尺寸先送焦点瓦片。三对 10 张离屏回放里，12 次显影升级的焦点清晰中位数从 842.35 降到 775.38 ms，整图像素就绪到全部合并则从 150.20 增到 169.07 ms。全部 30 次清晰 P95 从 1,252.89 降到 1,171.04 ms，中位数从 218.99 增到 225.32 ms。就绪均为 3 次。

- [当前放大接手 Adobe RGB 邻图](../research/2026-12-29-native-browse.md#when-a-selected-zoom-joins-the-jpeg-decoder)时，四张带扫描短测里 A7R IIIA 清晰从 406～411 降到 274～307 ms，30 张混合组仅一轮明显改善。[等待接手时切图](../research/2026-12-29-gpui-handoff.md#waking-a-superseded-jpeg-consumer)会及时唤醒消费者。[网格遮挡下的严重内存压力](../research/2026-12-29-gpui-pressure.md#the-fit-texture-behind-the-grid)可释放 15,859,712 字节的适屏映射，保留大图与全部高清瓦片。压力为注入信号。
- [按改动选短测](../PERF_E2E.md#网格与胶片栏快速检查)。复用构建时 JPEG 接手、RAW 升级与交付阶段 15 项合计 0.50 秒，邻图和目录让行 7 项合计 1.18 秒，缩放与打包 11 项合计 1.02 秒，人物分组 4 项合计 0.84 秒，移除后回收 8 项合计 0.39 秒，首图平移、瓦片与标签 13 项合计 0.39 秒，预读瓦片、撤销和摘要 10 项合计 0.48 秒，HIF 取消和 TIFF 短测 13 项共 0.60 秒，视频覆盖 4 项共 0.47 秒，GPUI 日常 273 项合计 2.10 秒。实拍和跨格式对照按里程碑追加。WebView 保留受影响路径抽查。

- [居中 100% 的大幅 Adobe RGB JPEG](../research/2026-12-29-native-browse.md#color-conversion-during-a-centered-zoom)借用空闲的 JPEG 辅助槽原地转换。三对五张实窗中，Z7 焦点清晰从 900～933 降到约 783 ms，A7R IIIA 从约 583 降到 433～450 ms。混合窗口基线锁屏中断，已保留失败记录。混合离屏各 90 次，视口 P95 从 907.62 降到 789.57 ms，已有底图最慢响应从 43.05 增到 61.01 ms，就绪 12 → 11。

- 颜色转换优化前的[60 Hz 实窗对照](../research/2026-12-29-gpui-fit-input.md#window-comparison-after-centered-jpeg-delivery)每版各 30 次 JPEG 和 90 次混合放大。JPEG 视口清晰 P95 从 1,015.66 降到 953.25 ms，混合从 900.01 增至 950.00 ms，已有底图响应最慢 16.68 ms。单跑混合第 13～18 张未复现该回退，混合时延仍未放行。

- 此前[30 张混合实拍的六轮窗口对照](../research/2026-12-29-native-browse.md#mixed-window-milestone)每版各 90 次放大。已有底图的响应 P95 两版均为 16.64 ms，焦点和视口清晰 P95 从 1,016.66 降至 900 ms，输入前已就绪 9 → 12 次。首次无底图响应最大值从 163 增到 173 ms，立即放大的视口清晰中位数增加一帧。混合进程峰值未稳定下降。六轮主测试完整退出，另一次补测因锁屏超时。

- [GPUI 读取途中内存压力升高](../research/2026-12-29-gpui-pressure.md#pressure-during-a-neighbor-read)时，三对实拍均免去 339～362 ms 的超额邻图解码。另三对在首块后[只复制 1 MiB](../research/2026-12-29-gpui-handoff.md#cancelled-file-reads)。[缩放与平移之间没有绘制](../research/2026-12-29-gpui-pressure.md#zoom-and-pan-before-the-next-draw)时保留偏移，已通过尼康原图及混合放大离屏检查。[持续严重压力时切到网格](../research/2026-12-29-gpui-pressure.md#grid-selection-after-the-first-trim)再回收约 64 MiB。[相同两次滚轮输入](../research/2026-12-29-gpui-pressure.md#successive-zoom-inputs)不再因中间是否绘制相差 11 个逻辑像素。压力为模拟信号。正常压力下四张实窗平移和回到原点各约一帧。相关 9 项可单跑，用时 0.49 秒。

- [GPUI 居中 100% 的 JPEG](../research/2026-12-29-gpui-fit-input.md#centered-jpeg-at-full-submission)在提交 Full 时固定一次目标。三对 Release 离屏各 30 次放大，视口清晰 P95 从 937.88 降到 868.67 ms，已有底图响应 P95 从 25.22 降到 24.13 ms。选中到整图合并 P95 从 1,045.33 增到 1,099.95 ms。上方实窗同项 P95 下降，最大值上升。

- [GPUI 首帧前缩放和切图取消](../research/2026-12-29-gpui-fit-input.md)已在本机 Release 离屏复测。三对 HIF 切 RAW 回放里，HIF 取消后占用工作线程的最长时间从 32.36 降到 0.83 ms。JPEG 远处预热等可见细节进入放大图层。每版 30 次放大，焦点 P95 从 990.80 降到 970.57 ms，最慢一次从 1,013.71 升到 1,078.27 ms。待实窗复核。

- [GPUI 静止期间回收远邻](../research/2026-12-29-gpui-pressure.md#idle-memory-pressure)在模拟严重内存压力时释放了 45.81 MiB，最近邻仍被下一次 Full 命中。[缩略图上的提前拖动](../research/2026-12-29-gpui-pressure.md#dragging-before-the-source-size-arrives)已保留到原图首帧。

- [大目录首屏与后续根索引](../research/2026-12-29-browse-admission.md#waiting-for-a-first-page-to-finish)分开等待。连续选片期间，小目录树可用时间中位数从 1,149 降到 319 ms，六轮均在浏览结束前就绪。登记后的原图读取 P95 从 8.71 变为 8.95 ms，无索引时为 8.94 ms。该对照只衡量 Core 调度。

- [GPUI 视频覆盖与标签批次](../research/2026-12-29-gpui-stages.md#covering-a-thumbnail-before-the-next-frame)修复缩略图刚画出就打开独立视频时，隐藏照片仍新启动 Full 的问题。返回同一选择后保留倍率，只提交一次。[可见元数据与标签刷新重叠](../research/2026-12-29-gpui-stages.md#overlapping-summary-requests)时只查一次，含十万条关联的后台查询中位数 45.73 → 22.89 ms。
- [Full 分段追踪](../research/2026-12-29-gpui-stages.md#timing-the-selected-full)区分读取、共享校验、解码、已有瓦片、交付和离开后的工作。四次离屏共 15 个选择，退出无租约或追踪丢失。已修正同图重选计数，旧版 180 次实窗放大可原样复算。
- [三秒停留与切图](../research/2026-12-29-gpui-stages.md#three-seconds-on-the-first-photo)时，按租约长度提前跳过远邻 JPEG 每次少复制 13.3 或 19.7 MB。尼康六对离屏视口清晰中位数 66.26 → 80.67 ms，撤回。提前释放压缩数据和瓦片队列唤醒也没有稳定改善，均已撤回。

- [同张 RAW 预读转选中](../research/2026-12-29-native-browse.md#selecting-a-raw-during-development)时，旧请求取消，匹配的等待者独立验证与发布刚完成的临时 JPEG。Sony FX3 JPEG 切到 2043.ARW 的三组实窗中，每次显影 2 → 1 次，视口清晰中位数 1,583 → 917 ms。探针记录原任务，未扩大许可。
- [Adobe RGB 直接转换](../research/2026-12-29-native-browse.md#camera-jpegs-in-adobe-rgb)保留三通道源直到切瓦片。五张照片的三组实窗中，进程峰值占用中位数 1,258 → 979 MiB。19 张实拍 JPEG 画质检查通过。
- [HIF 临时底图和胶片栏](../research/2026-12-29-native-browse.md#overlapping-heif-thumbnail-reads)共用缩略图时，晚到的读取可以在其他图片发布后完成。另修复了[多根索引](../research/2026-12-29-native-browse.md#a-root-arriving-between-index-commits)等待。持续浏览时注册第二个根到目录树可用的中位数 1,984 → 562 ms，两个根都完成。

已完成多轮实现与 Release 对照，放大响应仍有未通过项。覆盖 GPUI、Tauri、`oxy-core` 和 `oxy-media`。详见[逐阶段实测、失败记录与取舍](../research/2026-12-28-browse-zoom.md)和[后续实测](../research/2026-12-28-browse-work.md)。

- 已保留选择归属与优先级分离、共享邻图规则、当前 Full 复用、早期倍率和锚点修复、分页增量处理、离屏缩略图完成后的摘要唤醒、邻图预算预检、连拍边界复用和瓦片转换合并。
- [第二轮选片与翻页验证](../research/2026-12-28-browse-work.md)覆盖两端 9 组共用邻图输入和 1 组折叠连拍后的反向取消、GPUI 十万项跨页 Shift 选择、结果合并与纹理提交成本，以及选片时并行索引和标签扫描。WebView 刷新未变更来源的摘要时继续复用在途邻图请求。
- [GPUI 离屏连续切目录](../research/2026-12-28-browse-work.md#switching-directories)跑了 3 轮各 20 次，首张缩略图进入网格的 P50/P95 为 32/47 ms。各检查点未发现旧图强引用，最后读租约和 UI 租约归零。十万项跳页加载了 640 项，其中 Shift 选中 274 张。
- [ImageIO 提前取消对照](../research/2026-12-28-imageio-cancellation.md)在打开来源后及转换 sRGB 前检查失效。30 张 HIF 快速选片叠加 HDR 负载时，取消后剩余时长 P95 从 3940 ms 降到 296 ms。保留 3 秒退出上限，不能保证系统调用提前返回。
- [固定相机清单](../research/2026-12-28-imageio-cancellation.md#complete-camera-manifest)覆盖 1,040 张，19 项服务 P95 达标。对应渲染路径核对全部通过，严格颜色对照有 297 张与历史报告相同的失败，另按原尺寸局部核对时有 4 张 HSP 超限。SSD 与 SMB 各做了 3 轮 30 张 HIF 配对，采样像素一致，Full 服务交付有小幅变慢的迹象，仍需核对窗口时延。
- 跟随移动焦点的瓦片重排、快滚收缩、邻图 A/B/C 和 ImageIO 单缓冲试验未满足放行条件，已撤掉试验代码。当前 Full 不加等待，邻图仍默认 2 张，整目录缩略图保留规则不变。
- [第三轮 GPUI 离屏内存](../research/2026-12-28-browse-work.md#offscreen-loupe-memory)共 27 个进程、1,302 次选择，均正常退出且租约归零。近期与邻图同时保留的像素峰值 255.2 MiB，HIF 平移时进程 RSS 峰值约 3.27 GiB，仍需归因解码临时分配和纹理。
- [解锁后的正式窗口](../research/2026-12-28-browse-work.md#window-replay-after-unlock)在 SSD 和 SMB 各做了 3 轮 30 张不同 HIF 的逐张放大及快速切换。已有底图时 GPUI 响应 P95 均为 16.7 ms，本地立即放大的视口清晰 P95 仍为 1,083 ms。两组照片不同，不能比较介质快慢。此次 12 个进程未复现退出超时。
- [WebView 目录和放大检查](../research/2026-12-28-browse-work.md#webview-retention-and-zoom)区分普通图像缓存、整目录 Blob、逻辑像素及 WebKit 进程采样。1,100 张 PNG 和 HIF 的热滚动均未新增原生请求，切换 20 次目录后无失效图像或租约残留。
- [最初两组视频与扫描对照](../research/2026-12-28-browse-work.md#mixed-playback-and-scans)遇到锁屏中断。[后续三组完整配对](../research/2026-12-28-browse-work.md#three-complete-mixed-pairs)完成 180 次放大与 6 次播放、定位、释放，后台扫描各完成 2,430 张。人物推理、持续混合压力、120 Hz、移动盘和跨平台仍待验证。
- [WebView 来源与增量更新](../research/2026-12-28-browse-work.md#webview-source-changes-and-incremental-updates)修复旧请求晚到、解码失败、同时间戳文件替换和尺寸对象持有像素的问题。按路径通知订阅者并按使用顺序保留租约。回放 1,101 条缩略图结果时，前端累计更新时间从 46～52 ms 降至 5～6 ms。整目录预热时延未证实有同等改善。
- [Full 等待与取消重叠](../research/2026-12-28-browse-work.md#full-worker-occupancy)使用同一时钟，按槽位同时占用计算。30 张 HIF 快速切图各跑三轮，GPUI 离屏 40/70 次、Tauri 窗口 25/59 次有效启动遇到两个槽位均在处理已取消工作。Tauri 在最后会话结束前采样，另有 3 次不能判定。
- [首个 WebView 回调](../research/2026-12-28-browse-work.md#zoom-before-the-first-webview-callback)仍会超过两个刷新周期。切图后立即放大已有 Full 的照片也能复现。图层实验未满足放行条件。下列勾选表示已执行对应工作，验收失败与未覆盖的情形以实测记录为准。
- [GPUI 连续离屏浏览](../research/2026-12-28-browse-work.md#continuous-offscreen-browsing)运行 32 分 45 秒，完成 3,831 次选择和 7,662 次平移，首尾各四轮可归属像素峰值均为 523.5 MiB。按缩短测试的要求提前结束，缺少这轮的退出租约记录。
- [超大 JPEG 平移](../research/2026-12-28-browse-work.md#overlapping-jpeg-pages)在同一选择内保留匹配瓦片。两张富士照片各横移、纵移和斜向折返后，新增瓦片从每张 18 块降到 9 块，逐字节核对一致。斜向返回仍需解码整个矩形。
- [WebView 平移与 HEIF 租约](../research/2026-12-29-loupe-pan.md)修复放大前取整导致的边界偏移。3 张 HIF 和 2 张 ARW 的 25 步窗口检查中，最大偏差为 0.172 CSS 像素。原生底图不再提前结束 WebView 缩略图的 UI 租约。实图协议读取和解锁后正式窗口复测通过。普通放大最后一张已就绪 RAW 响应 188 ms，未通过时延目标。
- [WebView 缩略图传输复用](../research/2026-12-29-loupe-pan.md#sharing-a-thumbnail-during-transfer)让排队任务在取消时归还租约，已启动的传输继续服务其他订阅者。真实 HIF 内嵌 JPEG 的无窗口 WebKit 对照中，两名读者的模拟原生申请和续租各从 2 次降至 1 次。后续窗口复测的 5 张照片共提交 5 次缩略图申请，未见加载错误。
- [Full 双槽与目录切换](../research/2026-12-29-loupe-pan.md#full-workers-and-directory-changes)验证 A → B → A 时两个旧任务仍占槽，新选择与放大共用一个结果。修复了已准备、尚未入队的瓦片请求在离开目录后仍可启动的问题。递归搜索仍覆盖当前照片时保留选择。
- [WebView 早期输入与快速折返](../research/2026-12-29-loupe-pan.md#input-before-the-first-usable-size)覆盖空格、按钮和滚轮。无窗口 WebKit 的 6000 × 4000 JPEG 在尺寸到达前按一次、两次、三次空格，最终分别为 20%、100%、适屏。折返时等待本次 Full 挂载后才预读邻图，缓存命中仍可直接复用。未测屏幕呈现时延。
- [GPUI 首帧前的缩放](../research/2026-12-29-loupe-pan.md#gpui-input-before-the-first-frame)保留滚轮和捏合位置，按源尺寸处理空格和百分比。2 倍屏离屏回放中，真实 RAW 首张有效画面保持了适屏的 4 倍和 (−60, 120) 的偏移。复位后在首帧前按两次空格落在 100% 和拍摄焦点。正式窗口时延待测。
- [RAW 缩略图派生读取](../research/2026-12-29-loupe-pan.md#raw-thumbnail-input-leases)修复内部读取 4672 × 7008 JPEG 时多申请一次 UI 租约的问题。同一对 RAW 与 HIF 离屏平移回放，原来退出时 UI 租约为 1，修复后两次 UI 和读取租约均为 0。样本不足以判断放大时延变化。

- [GPUI 预览到 Full 的焦点映射](../research/2026-12-29-loupe-pan.md#gpui-anchor-at-full)修复纵向 7 个设备像素的漂移，同裁幅 RAW 测试误差在半个设备像素内。正式窗口两张图平移折返后租约归零。
- [WebView 导航图和 HEIF](../research/2026-12-29-loupe-pan.md#webview-navigator-and-heif-delivery)复用已显示的图像和裁剪，取消后丢弃排队或迟到瓦片，完整覆盖画布才能上报 Full。迟到缩略图不再打断已开始的 Full 解码。
- [30 张 RAW 的三轮交替配对](../research/2026-12-29-loupe-pan.md#raw-delivery-decision)中，WebKit 画布交付降低了首个平移和立即放大的等待，但放大前就绪数从 62/90 降到 59/90，多张 NEF 的焦点清晰变慢。已撤回画布方案。常规构建 25 步检查位置正确，首张 RAW 移到边角仍等了 230 ms。

- [混合浏览下的资源恢复](../research/2026-12-29-loupe-pan.md#restoring-full-during-mixed-browsing)修复 Full 恢复时误撤销目录缩略图和邻图归还租约后仍使用旧地址的问题。单根大目录索引会在提交图片批次后检查前台压力。30 张 RAW 各三轮，图像错误 18 → 0，放大前就绪均为 48/90。有底图时响应 P95 为 40 → 34 ms，仍超出两帧。一张 CR2 连续三轮焦点清晰变慢，单独五张短对照没能复现，保留为未决项。

- [WebView 相对缩放与 HEIF 预读](../research/2026-12-29-loupe-pan.md#relative-zoom-across-a-rounded-preview)修复预览升级后滚轮和捏合锚点漂移、预读命中却隐藏及超预算逐出当前图。实拍 HIF 已有可信原图尺寸时，三张大图的原生 Full 请求从 3 次降至 2 次。未知尺寸时仍可能先解码。正式窗口两种锐化缓存往返 8 次均为 8～9 ms。
- [胶片栏边界复查](../research/2026-12-29-loupe-pan.md#filmstrip-boundary-and-immediate-zoom)发现中间版本在目录末尾保护了远处 HIF，挤掉最后一张 RAW 的预读。修正后两次五张短测的两张 RAW 均在放大前就绪，最后一张焦点清晰均为 13 ms。另一张 RAW 首次平移到边角仍需 209/189 ms。

- [普通邻图淘汰后的交接](../research/2026-12-29-loupe-pan.md#neighbor-eviction-after-successful-preload)覆盖预读成功后再被浏览器缓存淘汰的情形。撤销旧地址、延迟模拟续租时，WebKit 图像错误从 1 次降到 0 次，Full 仍立即提交。五张 RAW 的正式窗口中，两版均有两张在输入前就绪。
- [GPUI 大图折返](../research/2026-12-29-loupe-pan.md#returning-to-fit-and-reusing-a-pending-jpeg-strip)复用缺块完全一致的在途请求，受控平移中三次提交合为一次。相对缩放回适屏后释放瓦片。两张 102 MP JPEG 的窗口回调均约 16.7 ms 回到适屏，首张无底图时焦点清晰仍需 1096 ms。

- [JPEG 局部转换](../research/2026-12-29-loupe-pan.md#cropping-a-422-jpeg-strip)对符合条件的 4:2:2 大图保留边缘色度样本，减少无关列的转换。五张 GFX 共 65 个区域与对照逐字节一致。两张图各三次离屏往返的平移中位数分别为 185 → 161 和 93 → 69 ms。首张缩略图到达时间仍有波动，另有一次 121 ms 的平移。正式窗口对照因锁屏未完成。

- [WebView 大批选择和缓存维护](../research/2026-12-29-loupe-pan.md#scrolling-a-large-selection)在十万项全部选中后上下滚动，四次更新每次读取远处 ID 从 297,016 次降为 0。未测可见窗口绘制。缓存清理开始前检查共享前台压力，额外等待约五秒封顶，持续混合负载效果未测。
- [GPUI 复用 JPEG 原图](../research/2026-12-29-loupe-pan.md#sharing-the-selected-jpeg-original)避免为缩略图元数据复制全部压缩字节，保留 256 MiB 预算。六次离屏配对，首张和第二张原图焦点清晰中位数分别为 941 → 758、686 → 165 ms。首张无底图的输入响应仍约 562 ms。返回适屏后有时还要等清晰预览，探针已覆盖再次放大。
- [快速切换原图](../research/2026-12-29-loupe-pan.md#cancelling-original-publication)修复取消后仍为无人接收的原图注册地址的问题。五次选择结束时曾剩 1 个 UI 租约，修复后三轮均归零。正式窗口及更大的独立样本待测。

- [GPUI 首张 GFX 的临时底图](../research/2026-12-29-loupe-pan.md#camera-backing-before-the-first-thumbnail)只在尚无缩略图时使用，不写入缓存。继续缩小时，首帧前从 100% 开始的步进也会在适屏处停下。
- [JPEG 重启间隔与适屏解码](../research/2026-12-29-loupe-pan.md#decoding-only-nearby-restart-intervals)核对五张 102 MP 实拍的 30 个原图窗口和五张完整适屏预览，全部与原路径逐字节一致。四次离屏配对首张原图清晰中位数约 755 → 99 ms，适屏预览从选图算约 804 → 547 ms。缩回适屏时仍可能等待约 300 ms 才升级。缺少正式窗口和更多独立样片，未放行。
- [100 次连续选片](../research/2026-12-29-loupe-pan.md#rapid-selection-during-compilation)按 80 ms 目标循环五张 GFX。编译期间最后一次放大响应 149 → 93 ms，两版均超两帧。编译结束后各约 28 ms，原图清晰 212 → 112 ms。四个进程退出时读取和 UI 租约均归零。

- [十万项调度与热滚动](../research/2026-12-29-grid-work.md)在无窗口 WebKit 中复查三次选图，每次去掉 99,999 条后台意图，保留 40 条视口意图。120 个模拟来源全部完成真实浏览器解码，滚动未新增申请，释放调用从 240 次降到 120 次。GPUI 无匹配筛选刷新后仍能完成缩略图和摘要。60 张实拍的热滚动 P95 均为 23.56 ms，末页变慢，整体时延未放行。
- [预读原图与超预算图片](../research/2026-12-29-grid-work.md#cache-boundaries-and-quick-checks)在不扩大 256/512 MiB 限制下，避免 GPUI 适屏副本挤掉即将消费的 Full，避免 WebView 单张超限时清空其他缓存。实际命中率和正式窗口放大仍需复测。

- [WebView 热视口和传输复用](../research/2026-12-29-grid-work.md#warm-viewport-and-pending-folder-copies)实测十次滚动的排序调用从 10 次降到 1 次，预热传输尚未结束时挂载同图的申请从 2 次降为 1 次。无窗口 WebKit 使用模拟原生边界和真实解码，未测窗口时延。
- [JPEG 转换与胶片栏保护](../research/2026-12-29-grid-work.md#jpeg-conversion-waits)沿用原来的两个转换槽和 256 MiB 上限。60 张实拍三轮预热中位数从 3113 降至 2433 ms，首次跳页从 760 降至 405 ms。首张放大回退的前两个版本已撤掉。最后三组配对中首张焦点清晰从 829 降到 791 ms，有底图时 P95 从 942 升至 971 ms，仍待正式窗口复测。

- [GPUI 已预读 JPEG 交接](../research/2026-12-29-grid-work.md#prefetched-jpeg-handoff)对同一对照片做了六轮双向交替。第二张放大前有底图且命中预读时，焦点清晰中位数从 239 降至 85 ms，视口从 240 降至 87 ms，首个响应从 24.98 到 25.44 ms。三张实拍的原图 Metal 细节检查通过。样本少且仅有离屏时延，未作为阶段放行依据。

- [缩略图入队与启动](../research/2026-12-29-grid-work.md#waiting-for-thumbnail-work)按发起者和启动优先级复算 6 轮日志。可见项等待工作线程 P95 最多 1.071 ms，耗时主要发生在启动之后。[人物分析](../research/2026-12-29-grid-work.md#separating-people-analysis-in-saved-traces)按六个阶段单列，不与预览作业混算。
- [旋转 JPEG 原图](../research/2026-12-29-grid-work.md#rotating-native-jpeg-detail)在三轮各 30 张的离屏配对中，GFX 50S II 焦点清晰中位数 1153 → 975 ms，X100VI 为 781 → 632 ms。三张原图逐字节一致。未旋转的第 28 张有一轮未提前就绪。首次无底图仍超时，正式窗口待测。

- [正向 JPEG 瓦片内存](../research/2026-12-29-grid-work.md#upright-jpeg-tile-memory)三组 30 张配对中峰值 RSS 中位数 1921 → 1673 MiB，保留像素峰值未变。Sigma 全部 70 块瓦片逐字节一致，七张 Metal 原图核对通过。提前就绪 20/90 → 19/90，离屏时延不作正式放行依据。

- [慢缩略图](../research/2026-12-29-grid-work.md#slow-thumbnail-workers)单列最久占用 Core 工作线程的生产、排队与取消时长。之前六轮滚动中，最长占用 463～503 ms，均来自目录预热。该值不含 GPUI 交付和整个界面在途时长。

- [Nikon 机内缩略图](../research/2026-12-29-grid-work.md#nikon-thumbnails-before-the-first-frame)只在相机元数据和三段边界均通过核对时使用。18 张实拍通过 Metal 检查。三组 30 张配对，首张放大响应中位数 179 → 42 ms，缩略图逻辑读取量下降 62.8%，提前就绪均为 12/90。已有底图时响应 P95 25 → 26 ms。无底图时仍超过两个刷新周期。
- [GPUI 选择与缓存分组](../research/2026-12-29-grid-work.md#linking-gpui-selections-to-preview-work)分别关联 Core 产物和预览像素复用，复算旧日志无需再跑窗口。缺少记录时保留未判定组。

- [WebView 重叠视口摘要](../research/2026-12-29-grid-work.md#overlapping-visible-metadata)只合并尚未返回的同版本请求。模拟原生回复延迟时十次网格滚动，路径从 176 条降到 40 条，40 张照片均收到摘要。未测真实 XMP 读取、混合压力和窗口时延。

- [GPUI 普通 JPEG 放大交接](../research/2026-12-29-grid-work.md#explicit-zoom-during-jpeg-fit)在缩略图帧回调后按剩余容量提前启动 Full。三组各 30 张离屏配对，首张焦点清晰中位数 786 → 497 ms，视口清晰 807 → 521 ms。已有底图时响应 P95 25.5 → 25.4 ms，焦点 P95 760 → 770 ms。提前就绪均为 12/90，短序列峰值 RSS 增加约 137～155 MiB。首次响应和正式窗口仍待验收。

- [大幅竖拍 JPEG 直接生成瓦片](../research/2026-12-29-grid-work.md#rotating-rgb-directly-into-native-tiles)保留小图原路径，撤掉了会推迟下一张响应的全尺寸试验。三组各 30 张，峰值 RSS 中位数 1791 → 1571 MiB，GFX 焦点和视口清晰 867 → 769 ms，提前就绪均为 12/90。已有底图时响应 P95 24.9 → 25.0 ms，最慢一次 33.49 ms。三张旋转照片的全部瓦片和整图逐字节一致。

- [WebView 部分命中与折返](../research/2026-12-29-grid-work.md#partially-retained-viewports)在 120 张已保留 105 张的模拟桥接回放中，十次滚动调度项 504 → 65，图片请求均为 18 次。延迟调度回复后返回起点，重复调度从一次降到零。最终均解码保留全部 120 张。未测正式窗口帧时间。

- [WebView 网格跳转](../research/2026-12-29-grid-work.md#grid-jumps-and-trailing-thumbnail-subscriptions)保留前方缓冲，只推迟后方远处新卡片的申请。模拟桥接三次跳转，缩略图申请 341 → 333，取消 122 → 114。最终保留 600 张，折返三处均解码 20/20，零新增申请、零重复释放。缩小前方缓冲会增加空白，已撤回。仍需正式窗口和 Core 速度分档验证。

- [GPUI 补页期间连续切目录失败](../research/2026-12-29-grid-work.md#interrupted-gpui-paging)修复原目录只剩前 128 项的问题。两次离屏回放分别补齐 600 张测试图和 140 张实拍 JPEG，热滚动没有重复请求，退出租约归零。真实断网和正式窗口时延仍待验证。

- [GPUI 视口完全缺页](../research/2026-12-29-grid-work.md#capacity-for-a-missing-viewport)时限制新预热，保留选中图优先。三对各 140 张实拍，恢复补页前的在途请求均为 4 → 1。恢复后末张就绪中位数 328 → 274 ms，整目录预热中位数 5.88 → 6.12 秒。十万项跳到 90,000，载入 640 项，用时 93 ms。只测离屏代理值。

- [滚动速度与折返](../research/2026-12-29-grid-work.md#scroll-position-samples)已记录 GPUI 网格和 WebView 网格、胶片栏的逐步位移、视口尺寸和实际间隔。600 张 GPUI 热滚动每步都跨屏，140 张只有起步跨屏。已按[步长与速度](../research/2026-12-29-grid-work.md#distinguishing-grid-jumps-from-sustained-motion)区分快滚与跳页，仍需正式窗口复核。三次 WebKit 跳页请求 333 → 323。GPUI 折返时首批四个空槽改取前进侧。三对实拍热滚动均零重取，帧间隔 P95 略高。

- [胶片栏冷图折返](../research/2026-12-29-grid-work.md#replacing-an-expired-filmstrip-image)修复了旧图失败后过早释放新资源的问题。两对 WebKit 模拟回放中，新资源提前释放后续租失败 70/36 → 0/0。原有 35 条过期路径仍需重新取图，[旧 ID 续租明确失败后](../research/2026-12-29-grid-work.md#confirmed-registry-eviction)的冗余释放每轮 69 → 0，另有 3～5 次未确认失效的重复释放。

- [WebView 首张底图失效](../research/2026-12-29-grid-work.md#first-frame-with-an-expired-base)时，直接用健康的 Full，不再因底图续租失败重复请求它。隔离 WebKit 模拟桥接回放从 500 ms 内无图变为 13 ms 显示 Full，未测真实显影和屏幕呈现。

- [GPUI 临时缩略图与缩放锚点](../research/2026-12-29-grid-work.md#an-intervening-fit-frame)修复了先指定百分比或原始尺寸、再滚轮缩放时锚点被适屏帧清零的问题。六次三图离屏对照中 HIF 焦点清晰中位数 166.38 → 165.22 ms。新版最慢 256.68 ms，正式放大验收仍未通过。

- [GPUI 热网格](../research/2026-12-29-grid-work.md#warm-grid-prepaint)在已载入照片的缩略图都完成后跳过调度，新增页仍参与预热。140 张不同实拍 JPEG 的 100 步热滚动两版均零重取，帧间隔 P95 基本不变。

[性能预算](../PERFORMANCE.md)、[性能不变量](../PERFORMANCE_INVARIANTS.md)和[架构边界](../ARCHITECTURE.md)继续有效。

</details>

## 一、实施顺序与边界

按最新优先级，重点优化和验证 GPUI。WebView 保留受影响路径的短测。日常迭代复用构建和已有记录，关键里程碑再扩大实机对照，未测条件单列。

先用现有行为建立对照，再把分散的同一条规则收回到一个维护点。整理期间保持请求顺序、Full 启动条件、预读上限、缓存和可见行为。通过等价性检查后，按阶段改变调度策略，每轮只改变一个可验证的因素。

把「切到下一张，立即放大看焦点，缩回，继续切图」当作主流程。普通单次选择沿用当前 Full 启动时机，允许更早复用已有结果。
**首轮不延迟当前图 Full，不给放大加防抖。** 先从远处缩略图、过期工作、未使用的邻图解码和重复 UI 计算中节省资源。
只有证明连续快速切图时有明显浪费，才单独试验延后中间图片的昂贵工作。每阶段都要验证突然放大第一张和最后一张。

| 顺序 | 优先级 | 交付内容 | 进入下一阶段的条件 |
|---|---|---|---|
| 0 | P0 | 固定现有行为与最小性能基线 | 能回放选择、邻图和放大场景，保留原版测量 |
| 0.1 | P0 | 分开请求目的、资源等级与调度优先级 | 邻图提级不改变当前选择，普通 Full 与 HEIF 通过同组测试 |
| 0.2 | P0 | 明确浏览状态归属 | 两端按同一语义提供必要事实，保留各自的显示状态 |
| 0.3 | P0 | 提取当前已重复的加载决策 | 两端使用同一规则，原有重复分支已删除 |
| 0.4 | P0 | 理清任务准入与执行边界 | 沿用已有队列和预算，行为、画质和时延对照通过 |
| 1 | P0 | 让当前图和放大请求优先，减少旧任务占槽 | 原始细节和选中预览无回退，过期工作减少 |
| 2 | P0 | 滚动、翻页、目录切换和 UI 分帧处理 | 卡顿下降，目标视口更快就绪，热滚动不退化 |
| 3 | P0 | 调整邻图预读，保护频繁放大与来回比较 | 预读成本下降，首次及连续放大通过对照 |
| 4 | P1 | 降低内存峰值、像素复制和后台竞争 | 内存与 I/O 收益可复现，后台任务持续推进 |
| 5 | P2 | 按剩余瓶颈决定是否扩展区域解码或改变缓存策略 | 单项独立验证，行为变化另行决策 |

阶段 0.1～0.4 按实际调用链小步迁移，第一条链路选「当前图 A 和邻图 B 的 Full 请求」。每步独立提交，旧版构建和测试保留为对照，生产代码只留一个决策入口。
阶段 1～5 按表中顺序评估。没有可复现收益的实验回退，移除不用的分支、开关和观测代码。只有确实需要运行时对照时才临时保留两种策略。

## 二、阶段 0 · 固定现有行为与测量方法

[60 Hz 窗口复测](../research/2026-12-29-gpui-fit-input.md#window-comparison-after-centered-jpeg-delivery)将主对照 12 个进程、短组复核 12 个和平移 2 个分开统计。两版 JPEG 输入时已有视口细节各 3/30，混合各 12/90。首次无底图和整图完成单列，未测物理呈现。

[普通生产的首次来源访问和解码入口](../research/2026-12-29-grid-work.md#source-access-and-first-decoder-entry)已按作业编号写入同钟记录。30 张 JPEG 都有两项时间，19 张间隔至少 10 ms，其中 16 张的转换准入等待与间隔相差不超过 2 ms。直传、后续升级及未布点路径仍有空值，不推算物理读取量。

[按输入时可画内容复算](../research/2026-12-29-loupe-pan.md#slow-responses-with-full-at-input)三轮 WebView 混合浏览，已有底图的 85 次中，5 次超两帧均发生在首个回调前。第九张 CR2 三轮均在输入时已有 Full，响应 226、74、157 ms。此项仍未放行。

[离线时序复核](../research/2026-12-29-loupe-pan.md#actual-zoom-input-timing)区分计划和实际输入延迟。WebView 两次计划立即放大分别在选择后 31、7 ms 发生。GPUI 原窗口 30 次 RAW 放大拆成 10 个格式及时序组，离屏无文件清单时不推断格式。两端仍需按同组介质和缓存状态解释就绪率。

先给现有入口补行为测试，记录两端各自的请求目的、资源等级、有效优先级、任务归属、启动条件及失效结果。异步任务按必须满足的先后关系断言，允许完成顺序受设备影响。
架构整理前先测同一组选片、立即放大、热滚动和切目录场景。下表其余指标随对应优化补齐，复用现有探针，避免为重构先建一套监控系统。

现有 [WebView 缩放探针](../PERF_E2E.md#loupe-大图缩放回归)会等到 `fullReady` 后再缩放，适合验证几何。
它没有覆盖「刚切图就放大」。[真实相机样本](../research/2026-12-24-camera-integration.md)中，相机内嵌预览和 RAW 显影的完整交付 P95 分别约为 345 ms 和 19.5 s，包含 CPU 拼合与检查。两条路径必须分开测。

### 基线事件和计时

[居中放大的焦点和视口瓦片发送](../research/2026-12-29-gpui-fit-input.md#timing-the-centered-tiles)已有单独标记，仅在确有分组目标时输出。两次五张实拍离屏中，2043.ARW 像素可用后 1.41 和 1.52 ms 送齐焦点，随后 22.99 和 20.45 ms 收到覆盖回调。行序交付的 NEF 和原生 HIF 未写入该标记。旧记录不推断交付目标，实窗呈现另测。

[取消读取的实际复制量](../research/2026-12-29-gpui-handoff.md#cancelled-file-reads)按卷和读取方式与成功字节分列。同一压力回放的两侧都预约 24,226,941 字节，新版在复制 1,048,576 字节后停止。18 份旧日志的报告逐字节一致。尚不能推算物理 I/O。

- [GPUI 分页首屏分段](../research/2026-12-29-loupe-pan.md#timing-the-first-native-window)按同一选择和视口版本拆开原图物化、临时预览、主线程接收、区域排队、解码、瓦片构造、合入和焦点回调。3 个实窗首张 GFX 100RF 物化分别为 168、119、19 ms，主线程交接分别为 0.05、38、107 ms。用现有 `--pan-step` 报告复算，不把启动延迟计作解码，缺项留空。

[WebView 普通 Full 按选择归因](../research/2026-12-29-loupe-pan.md#ordinary-full-requests-by-selection)用同源选择、请求编号、作业版本及本次资源编号核对。30 张 RAW 实窗中 24 次命中、6 次新任务，全部关联到最终画面，27 份资源在快照前观察到显式释放。最后 3 份缺少退出证据。

[异步缓存写入](../research/2026-12-29-grid-work.md#asynchronous-cache-writes)已关联原生资源编号。30 张 JPEG 共写入 1,738,123 个逻辑字节，30 次均晚于 UI 归还，最晚相差 128 ms。未计物理写入、清单、独立 HEIF 存储或失败前的部分数据。只改报告时直接复算日志。

[WebView 的 HEIF 响应](../research/2026-12-29-heif-delivery.md#offscreen-tiles-at-actual)已排除仅在视口外绘制的瓦片。没有底图时，模拟首块越界、第二块可见的回放由第 1 帧改为第 2 帧响应。有底图时仍计第 1 帧。旧报告无法据此复算。

[原生租约关联](../research/2026-12-29-grid-work.md#following-native-pins-after-ui-release)在共用注册表中按进程内资源编号和持有令牌关联生产、缓存命中、读取和界面释放。四张实拍图离屏回放，8 个资源全部可关联，12 次读取均归还。仅在预览追踪外另开租约追踪时采集明细。[WebView 实窗](../research/2026-12-29-grid-work.md#window-checks-after-unlocking)的 21 次读取全部归还，11 个发布资源中有 9 个可见显式 UI 释放。实际呈现时间和全部界面租约归还仍待验证。

[HIF 分段对照](../research/2026-12-29-heif-delivery.md)新增原生解码尝试、首块发布、全部发布和 GPUI 的焦点及整图合并记录。12 张不同照片各三轮离屏回放，按相同 24 MiB 上限容纳更多小块后，全部发布到合并的 P50/P95 从 286/799 ms 降至 88/171 ms。焦点 P95 为 664/666 ms，不能认定首个清晰画面变快。实窗待测。

[WebView HIF 替代图](../research/2026-12-29-loupe-pan.md#expired-heif-artifact-during-replacement)续租成功后不再因旧租约过期而重复申请 Full。隔离 WebKit 交接从 3 次降至 2 次，两份租约各释放一次。

[WebView 焦点与视口](../research/2026-12-29-heif-delivery.md#webview-tile-timing)按画布代次识别补齐区域的绘制，使用请求编号关联原生记录。两项 HEIF 监听并行注册，确认都已就绪再申请 Full。无窗口 WebKit 对照中每项监听模拟 8 ms 延迟，启动等待从 24 ms 降到 11 ms，九块像素核对一致。未测实际 Tauri 通信成本。

[邻图解码返回时的选择状态](../research/2026-12-29-grid-work.md#neighbor-work-after-a-change-of-selection)通过旧日志按发起选择复算。此前 JPEG 重叠试验两版共 180 次选择，26 次邻图解码返回时均已切图，合计约 4.40 秒。这里统计输入缓冲字节与经过时间，不能当作物理读取量、CPU 或前台等待。

[离线统计](../research/2026-12-28-browse-work.md#producer-and-consumer-counts)已分别计算请求、共用生产、缓存命中、在途峰值和取消尾时。缺少原始读取字节的样本保留为空。人物分析可单独统计领取、推理、保存及等待，领取和接收含末次空结果。真实人物推理、跨进程内存、物理 I/O 和屏幕呈现仍未完整关联。

[GPUI 按选择复算 Core 和画面时间线](../research/2026-12-29-gpui-handoff.md#following-a-selection-through-core)。26 份实窗 232 次放大和 5 份离屏 14 次放大均能关联到首次瓦片合并、焦点回调和 Full 合并。普通 Full 区分底图与细节共用作业、RAW 升级换地址和最后归还。31 份日志读入后复算约 45 ms。补录临时图后首次进入原生解码的时间。另测 JPEG 切到 2043.ARW 时两处记录均为 2,999 µs，旧日志无此字段。此批旧日志没有系统呈现时刻。放大与全部视口变更仍需分别核对。

[GPUI 回放逐步关联视口](../research/2026-12-29-browse-admission.md#matching-a-replay-step-to-a-page)。两张富士大图与四张混合实拍共 22 步，放大、平移、折返、适屏和再放大都有起止。复用页面时不重复计入解码。六轮旧窗口日志的 180 次选择原字段不变，新增[邻图生产与归还](../research/2026-12-29-browse-admission.md#matching-neighbor-work-to-the-selection)关联 27 次。两端任意连续手势的实际呈现仍待验证。

[GPUI 100% 输入时的焦点和视口覆盖](../research/2026-12-29-gpui-fit-input.md#coverage-at-zoom-input)单独记录，保留整图就绪率。前后各 3 轮四图回放，更新后每轮 1 次全部就绪。6 份旧窗口日志 180 次放大复算结果逐字节一致。[两次帧回调](../research/2026-12-29-gpui-fit-input.md#preview-callbacks-after-returning-to-a-photo)均复核选择编号，JPEG 折返不再把上一张的开始时间记到下一张。

- [ ] 在两端记录同一次选择、缩放与视口变化的关联标识。包括输入、入队、开始读取、开始解码、底图可画、目标瓦片提交、目标画面出现、Full 完成、取消及最后释放。只在探针打开时采集详细记录。

  **[macOS Metal 呈现时间，半完成](../research/2026-12-30-gpui-focus.md#matching-a-zoom-layer-to-metal-presentation)。** 独立诊断版在 60 Hz 实窗按同次选择、输入和画面覆盖关联 GPUI 场景、提交、GPU 结束与系统呈现。原型五窗首次检查确认 20/23 次视口呈现，响应回调比呈现早 15.98～49.33 ms。禁止给回调固定加一帧。集成版三窗共提交 59 次，5 次呈现时间为零，均来自 D850 首图底图。首次检查确认 11/12 次视口呈现，另一次在 59.207 ms 后复查确认，原始缺值保留。计时截止于系统呈现，面板发光时间未知。保留正式依赖和原回放。Windows、WebView 与 120 Hz 另验。

  **[平移、折返和连续切图，macOS 半完成](../research/2026-12-30-gpui-focus.md#presentation-across-pans-and-timed-visits)。** 按场景绑定选片编号、视口操作、点击序号与各自的输入时刻。60 Hz 四窗 62 次提交，4 次末帧复查补全，3 次呈现时间为零。GFX 100RF 横移后折返，系统呈现比回调早 0.55 ms。切回适屏时已有底图，升级帧在 GPU 结束后仍没有确认呈现。快速切图首次点击有提交但呈现为零，第三次没有画出底图。分别保留缺值，同图重选和再放大不能借用上一步。保持原有回放节奏，不为补齐数据延长停留。还需核对连续手势与 120 Hz 实机。

  **[取消复制后的读取租约](../research/2026-12-30-gpui-neighbors.md#returning-a-cancelled-read-pin)。** 邻图生产可能已经成功。离屏样本首笔读取在离开后 79 µs 归还，后续复用使同一资源最后解除读取延至 72,627 µs。复算 51 份追踪，54 次取消中 46 次可按同一令牌归还，8 次证据不足。分开记复制取消、生产结束、最后解除读取和像素持有者。还需关联取消时的实际呈现及跨端最后释放。

  **[焦点瓦片与图层拆段](../research/2026-12-30-gpui-focus.md#from-merged-pixels-to-a-layer)。** 旧探针在 D850 首次输入时视口为空，两次均漏记合并。改为输入时固定倍率，到块时用布局给出的视口。两次实窗合并到焦点层分别为 3.89、4.33 ms。GFX 横移、折返和再放大保留独立焦点层，适屏不记焦点。366 份历史报告的 3,729 次输入复算数值未变。此批历史记录没有呈现数据，新版已另验两张 GFX 的系统呈现，跨端对照仍待补。

  **校正 [HIF 锐化实窗设置](../PERF_E2E.md#选择后立即放大)。** 实窗脚本此前固定关闭锐化。仅对明确设定的回放开启，报告缺失开关按旧版关闭处理。汇总和配对拒绝混用。两种文件顺序各三对锐化实窗已分开复算。纯文本日志仍须单独注明设置。

  **[拆分 HEIF 完成到 Full 合并](../research/2026-12-30-gpui-delivery.md#reading-the-heif-handoff-after-native-completion)。** 复算 132 份追踪、408 次交付，三段之和与原始总时长逐条相等。队列汇总到合并的中位数在 60 Hz 实窗为 3～7 µs，离屏为 16.7～17.4 ms。仓库释放通知可能晚到，保留与汇总的有符号差值。不能据此推算 GPU 上传、最后取块或上屏时刻。只改报告时复算旧日志即可。

  **已修正 [GPUI 实窗回放](../research/2026-12-30-gpui-delivery.md#a-draw-for-each-zoom-input)。** 旧版 22 份实窗记录中，首次 100% 的 90 条有 45 条回调提前、28 条缺目标层、17 条顺序正确。保留原始记录，禁止跨口径配对。改后混合实窗 4/4、[HIF 实窗](../research/2026-12-30-gpui-delivery.md#hif-in-a-60-hz-window) 180/180、离屏含横移和折返 6/6 均先构建目标层。关闭追踪的两张 GFX 也完成适屏回收和再次放大。图层构建和回调都不能代替屏幕呈现时间。

  **[补齐两个相邻预读的生产任务号](../research/2026-12-30-gpui-return.md#advancing-toward-the-same-raw)。** 两次预读交接同一显影时，接收方的 `neighborProducers[].reusedRawJob` 标出原生产者。21 份报告新增 5 条已验证的交接，其余字段不变。

  [GPUI 原图交接](../research/2026-12-30-gpui-hlg.md#identifying-the-original-hsp-decoder)现区分预读实际解码与前台接手。两次五图实窗共四次 S5 放大，三次预读在解码前退出，一次预读任务 68 解码、选中任务 72 发布，均无重复解码。跳到 Nikon 时，旧预读取消后 183 ms 退出，选中请求未发布。四个窗口均无丢行，租约和读取归零。
- [x] 在单个时钟域计算间隔，跨进程只关联事件或先校准。区分解码完成、应用帧回调、GPU 回读、真实呈现。只有代理数据时明确标注。测试中的 GPU 回读与纯计时分轮执行。
- [x] 按原因记录工作量。至少分出选中、可见、邻图、整目录、用户主动分析。共享生产按实际工作计一次，另记消费者。记录取消后剩余运行时长及阻塞新目标的时间。
- [ ] 分别统计进程和 WebView 内存、解码像素、临时缓冲、纹理、读取和缓存写入字节、CPU 时间、峰值在途量及退出后未释放租约。共享内存避免重复相加。诊断不得阻塞队列或增加常驻轮询。

  **[直返小图关窗时的初始租约](../research/2026-12-30-gpui-delivery.md#closing-a-grid-of-small-originals)。** 取消或换源时，仅结束本次未交付原图的初始宽限期。12,288 个小 PNG，三秒关窗时均有 4 张在途，旧版 5 次有 4 次剩 1 个 UI 租约，新版 5 次均归零。100 张不同实拍 JPEG，4 次均无残留，最长收尾 12.46 ms。[NTFS 十万文件](../research/2026-12-30-windows-browse.md#退出时的两处交付检查)分别复查发布前取消与已入内存但双通道均未送达的情况。首次修复后 6 次租约归零。保留三秒下限，提前唤醒须复核截止时间。

  [GPUI 去重后的工作线程占用](../research/2026-12-30-gpui-warm.md#overlapping-workers-during-the-last-zoom)已按同一时钟复算。六对实窗中，前 3 秒至少一个工作线程在途的中位数 2524.62 → 2529.74 ms，排空时 3632.35 → 3621.64 ms。同时两个或更多线程在途的全程中位数 2181.94 → 2867.45 ms。末张 HSP 的旧邻图取消后可能仍在等待原生返回，不等同于重复解码。

  [TIFF 取消导致的临时文件写入](../research/2026-12-30-gpui-neighbors.md#stopping-a-partial-tiff-write)按生产任务单列。Z50 切到 D850 三次，预读放弃的暂存内容各 38.94、38.28、46.02 MB。选中图仍各写入 71.15 MB。单行取消时析构额外写入 83 → 0 字节。没有据此推算物理 I/O 或放大提速。

| 指标 | 起止定义 | 验收方式 |
|---|---|---|
| 放大响应 | 输入到首个按目标倍率与锚点绘制的画面 | 已有可画图时争取下一帧，P95 不超过两个刷新周期。无底图时另报输入到第一张正确画面 |
| 焦点清晰 | 输入到点击位置附近固定区域首次显示与当前源、裁幅、锐化一致的原始细节 | 100% 下取目标周围 256 × 256 设备像素，边缘按有效画面裁剪。放大缩略图、临时底图不计入 |
| 视口清晰 | 输入到当前视口所有需要的原始细节均出现 | 和焦点清晰分别记录，防止只优化中心而边缘长期模糊 |
| 放大前就绪率 | 按下放大时目标区域已经有可绘制原始像素的次数占比 | 区分内存像素、仅有编码缓存、正在解码、未开始。另报选择到细节就绪时间 |
| 滚动与切换 | 连续帧间隔、停止到全屏缩略图就绪、最后一次切图到稳定预览 | 报 P50、P95、最大值、超过两个刷新周期及 50 ms 的帧数，同时记录滚动中可见图片覆盖率 |
| 无效工作 | 一次浏览会话内未展示、未被其他需求复用的推测工作 | 分别报任务数、CPU 时间、读取与写入字节。首次显示前离开和最终产生可复用磁盘缓存分列 |

### 对照和放行条件

[复算 22 个旧窗口](../research/2026-12-30-gpui-browse-checks.md#replaying-the-jpeg-comparisons)共 79 对操作。配对报告区分 Full 独立取得载荷和复核共享输入，另记适屏与前台 Full 解码。GH7 三次慢响应均早于同图 Full 解码，首个可见优先级缩略图在适屏解码开始 145～210 ms 后才启动，不能解释起步阶段的延误。记录了窗口条件时，逐选择核对窗口、输入视口、响应图层、比例和刷新周期。历史无此记录的会话单独复算。

[已保存的 GPUI 实窗报告](../research/2026-12-30-gpui-neighbors.md#pairing-saved-window-samples)可用 `node tests/perf/gpui-zoom-report.mjs --compare` 后接成对的基线和候选文件。按场景、清单顺序、会话和输入位置核对，分开统计底图、Full、适屏复用、预解码和两次 Core 请求的准入状态。短组列出所有原始数据。两组 TIFF 和一组 GFX 共 18 份记录、12 对操作，读入后合计 6～8 ms。20 份普通报告的输出逐字节不变。实际负载、顺序和系统缓存由录制时另记。

[按格式、输入延迟和适屏复用分组复算](../research/2026-12-29-gpui-fit-input.md#preview-reuse-at-the-same-zoom-delay)。176 份窗口存档中既有指标逐项一致，含副本共 3,193 次放大。2 份事件不全的模拟报告仍被拒绝。12 张循环中，JPEG 延迟 150 ms 的两组已有底图响应 P95 均为 16.66 ms。复用适屏的 3 次视口清晰中位数 16.66 ms，未复用的 6 次为 183.31 ms。访问次序和其他缓存状态也不同，不能单独归因。旧记录没有焦点和视口就绪标记。

- [ ] 同机、相同视口、缩放比例、图片顺序和输入时序，独立临时配置交替运行旧版、新版。使用真实不同照片，合成十万路径仅测目录规模。分别记录首次、磁盘热、已解码热、OS 和 NAS 缓存条件、并行负载。
- [ ] 主场景每个版本每组至少 30 次有效操作，至少三轮独立会话。记录首次和最慢样本，样本不足时列原始数据。P99 只在有足够长的连续记录时报告。超时、失败和缺失画面单列，不能从结果中消失。

  **[保留整批结果](../PERF_E2E.md#实窗锁屏与离屏复测)。** 旧脚本每成功一轮即覆盖报告，存档中有 8 份 SIGTERM 无法区分超时与中断。现只在全部成功后发布，失败单列原因和此前完成的样本。放大改为逐选择验证。复算 443 份有场景和清单的存档，与离线报告判断一致，441 份通过，1 份模拟记录缺画面事件，1 份普通放大混入同图重选。四张照片的实窗报告按相同大小模拟 30 轮，累计序列化从 13,287,285 降至 856,883 字节，仅说明脚本写入量。以后每批用独立目录，已中断的批次不进分位数。
- [x] 延续十万文件首屏 300 ms、热预览 150 ms、冷预览 800 ms、滚动主线程无超过 50 ms 长任务等现有预算。另跑[相机服务预算](../PERFORMANCE.md#camera-service-budgets)，服务耗时和用户等待分表。
- [ ] **放大是独立放行条件。** 按宿主、格式、缓存状态和操作时序分别对比放大响应、焦点清晰、视口清晰的 P50/P95 和就绪率。先做同版重复测量确定噪声范围，再固定比较规则。任一组有可复现回退就停用对应优化，波动无法解释时扩大样本再决定。不能用平均 CPU 降低抵消放大变慢。

  **[GPUI 本地 JPEG 同版校准](../research/2026-12-30-gpui-neighbors.md#repeated-zooms-on-one-jpeg-build)。** 8 个独立进程各 48 张实拍，按顺序两两配对，四组各 40、40、40、36 对操作。0、50、150、500 ms 输入的响应绝对差 P95 分别为 0.19、0.03、0.07、0.05 ms，焦点与视口为 33.29、16.72、33.32、0.05 ms。立即放大最大差 166.79 ms。先核对就绪率，再比较逐对时延。超出同版范围先复测慢图及反向顺序，范围内可复现回退也停用。其余 8 个短组共 36 对列出原始值，首图、OS 缓存、其他格式和宿主不得套用。全部 384 次放大有图层与回调、无失败，未测物理呈现。

  **[按组验就绪率](../PERF_E2E.md#选择后立即放大)。** 60 对合成记录中，复用适屏组从 29/30 降至 0/30，另一组相反，两版合计均为 29/60。配对报告现同时保留组内两侧的 Full、焦点和视口就绪率及未知数。只有已知预览比例相符才可合并，缺失值不能证明同屏。实窗仍需记录输入时的视口、比例和刷新率。合成反例不计放行次数。

  **[相同输入条件仍需区分 Core 准入](../research/2026-12-30-gpui-foreground.md#core-admission-in-matched-window-samples)。** 明确场景、追踪完整的 247 个会话中，同清单、位置、首层及预解码等状态下仍有 9 组 JPEG 混合命中与新排队，另 9 组 TIFF 混有条带直读。三对 30 张旧窗口重算，15 → 20 组，90 对逐次耗时和差值不变。先拆两端的底图与 Full，再按组核对 30 次及 3 个独立会话。新排队可能命中磁盘，不能代替首次、磁盘热、已解码热和 NAS 条件。

  [相同延迟下区分预读命中和解码接管](../research/2026-12-30-gpui-tiles.md#recomputing-full-merge-times)。176 份旧窗口报告含归档副本，3,193 次放大中 544 次可确认选中至整图合并，498 次可确认输入后合并。另记输入时就绪率，不把缺失记录当成未命中。读入后复算约 0.16 秒。
- [ ] 架构整理以消除重复和行为等价为目标。阶段 1 起每项优化至少改善一项预先指定的指标。既测前 3 秒短暂停留，也测停留至后台排空的总消耗，区分削峰和实际减少工作。验证没有错图、黑闪、缩放复位、画面跳移或细节损失。

## 三、阶段 0.1～0.4 · 先收拢重复决策

| 职责 | 归属 | 本轮保留的差异 |
|---|---|---|
| 识别实际输入、可见范围、显示顺序、当前可画内容 | GPUI 与 Tauri | 虚拟列表、渲染回调、GPU 纹理、Blob URL、浏览器解码及回收 |
| 解释浏览行为、决定请求目的及加载范围 | `oxy-core::resources` | 宿主能力以小量明确输入表达，Core 不持有窗口、DOM 或纹理对象 |
| 选择代次、调度、合并、提级、取消、后台避让 | 已有 ResourceService、资源队列和 `jobs` | 元数据、目录树、图片各自维护所需的工作线程和失效语义 |
| 表示能力、文件与缓存校验、解码、像素、硬预算、租约 | `oxy-media` | 保留不同格式的执行路径和平台回退，文件发现仍经 `oxy-core::files` |

### 0.1 先解决优先级会影响当前选择的问题

[当前 Full 选择逻辑](../../crates/oxy-core/src/resources/preview.rs)用 `priority != Preload` 判断是否调用 `select_full`。如果为了预读把 B 的优先级调高，按现有入口重新提交就可能使 A 的 Full 和 HEIF 会话失效。先解开这个耦合，再做邻图提级实验。

- [x] 从 [ResourceService](../../crates/oxy-core/src/resources/service.rs) 的 `background_full_admission_preserves_selection_and_rejects_late_work` 扩展测试。先固定当前调用者的语义，再补同一目的不同优先级的用例。
- [x] Core 内先用一个小枚举或两个明确入口区分「选中当前图」和「依附当前选择的预读」。沿用 `RenderLevel` 表达所需资源，沿用 `PreviewPriority` 和 rank 表达执行顺序。目的属于请求消费者，不加入媒体缓存键，避免同图重复生产。
- [x] [普通 Full](../../crates/oxy-core/src/resources/service.rs) 和 [HEIF Full 及缓存邻图](../../crates/oxy-core/src/resources/service/heif.rs)共用选择捕获逻辑，仍在阻塞派发前取得代次。预测请求只能绑定有效选择，提级不得替换当前路径。用户真的切到 B 时走正式选择流程，重新校验代次和可复用产物。
- [x] 先在内部明确 GPUI 调用目的。[Tauri 命令](../../apps/desktop/src-tauri/src/commands/preview.rs)若仍只有优先级，旧语义只在入口转换一次。两端都能明确传达目的后才允许提高预测请求优先级。确需调整契约时同步更新 API、浏览器演示及生成物，删除已无调用方的兼容分支。

| 回放操作 | 必须满足的结果 |
|---|---|
| 无当前选择时请求预读 B | 拒绝请求，不产生新选择 |
| 选 A，预读 B，提升 B 的排队优先级 | A 的选择代次和有效订阅者不变，A 的 HEIF 会话不被取消 |
| 选 A，预读 B，随后真正选 B | 只有显式选择改变归属。旧回复不能越过新代次，兼容结果按现有证明复用 |
| A → B → A，旧 B 迟到或清缓存 | 不覆盖新 A，不泄漏租约，不让过期生产重新发布 |

### 0.2 复用已有状态，明确谁记录什么

- [x] 对照 [GPUI 选择入口](../../apps/desktop-gpui/src/app.rs)、[GPUI 浏览顺序](../../apps/desktop-gpui/src/workspace.rs)和 [Tauri 单图](../../apps/desktop/src/components/loupe/Loupe.tsx)。宿主提供当前选择、浏览方向、按真实展示顺序取得的有限候选及可见范围。复用已有选择和目录代次，不再复制一份完整图库或选择状态。
- [x] 同一选择下，胶片栏滚动、主图平移和目录切换分别更新其拥有的范围。只把已有规则需要的事实传给 Core。放大意图、速度和近期操作计数在阶段 1～3 首次使用时再添加。连续视口变化按最新值合并，放大反馈留在宿主，不等待一次 IPC 往返。
- [x] 用相同操作序列验证前进、反向、目录边界、跳页、筛选、折叠连拍、视频和取消。分别记录两端已有差异，迁移时保留，若要更改产品行为则拆为单独实验。共用输入已覆盖前进、反向、两端边界、缺页、筛选和视频跳过，新增折叠连拍反向回放验证两端拒绝同一邻图的过期交付。

### 0.3 按调用链抽取可测试的共享规则

- [x] 先迁移 [GPUI 预解码](../../apps/desktop-gpui/src/loupe.rs)与 [Tauri 预解码](../../apps/desktop/src/components/loupe/LoupePredecoder.tsx)中重复的邻图决策。Core 按当前图就绪条件、方向、有序候选和用户上限决定哪些请求可以发出。先保持现有默认 2 张、0 关闭、无循环、单个预测任务及原有启动时机。
- [x] 由宿主报告本地画面是否已就绪、实际发起展示并管理资源。GPUI 的 `photo_stage` 可继续提供触发时机，Full 是否需要启动由已有单图流程判断。Tauri 保留传输、订阅和浏览器解码。先验证两端接入，再删除对应重复判断、无用计时器和失效测试替身。
- [x] 再审查[缩略图调度](../../crates/oxy-core/src/resources/thumbnails.rs)和 [WebView 视口排序](../../apps/desktop/src/lib/preview/previewScheduling.ts)。提取两端相同的选择和范围规则，保留网格行、胶片栏、浏览器挂载及请求槽位差异。仅在已有请求或合并后的范围变化中传递必要数据，禁止把全目录或每帧同步决策搬过 IPC。
- [x] 同一规则在 Core 用表驱动测试覆盖。宿主只测试事件映射、请求实际提交、取消和呈现。[迁移前后九组轨迹](../research/2026-12-28-browse-work.md#neighbor-migration-replay)的候选、请求数量及优先顺序一致。未新增重复、漏请求或串行等待步骤。含缺页的输入仍按宿主各自的边界处理。

### 0.4 收紧准入边界，停止继续抽象

- [x] 让 [现有调度器](../../crates/oxy-core/src/jobs.rs)继续合并作用域和排队任务，[前台保护](../../crates/oxy-core/src/jobs/foreground.rs)继续负责后台避让，[Media 解码限制](../../crates/oxy-media/src/decode_control.rs)继续执行硬上限。列清每处负责排队、复用、取消和拒绝的代码，合并对同一条件的重复判定。保留 I/O 后的必要复核。
- [x] 区分「调度意图改变顺序」「实际请求开始生产」「宿主已经显示」。测试重排、同图多消费者、最后一个消费者离开、原生调用未返回、缓存清理和退出。保持原有线程数量、预算和静默期，资源压力自适应留到阶段 4。
- [x] 每次提取写清原先哪两处规则重复、现在由谁负责、删除了哪些旧分支。只出现一次且职责清楚的逻辑留在原地。优先用现有模块内的小函数与值类型，避免引入新 crate、全局调度器、统一缓存接口或只做转发的服务层。

**架构整理完成条件**：同一条邻图决策只改一个位置，两端集成测试能证明请求真正执行。源码中没有两套长期并存的策略。现有选择、启动、取消、缓存、画质和放大对照通过，未增加每帧 IPC、全目录扫描或常驻工作线程。达到这些条件就进入性能阶段，暂不扩展尚无调用者的接口。

## 四、阶段 1 · 当前照片和放大请求先行

[第九张 CR2 离屏复核](../research/2026-12-29-loupe-pan.md#isolating-the-ninth-cr2-in-webkit)中，先裁视口再缩导航图可缩短平移后的快照耗时，但首张仍可达 153 ms，四角有 12 个像素不同。未采用。

[来源更换后迟到的拍摄详情](../research/2026-12-29-loupe-pan.md#camera-details-after-replacing-a-file)按缩略图与原图共用的来源字段隔离。旧路径、编号和时间戳相同但长度变化时，WebKit 放大从错误的 100% 和 +300 px 恢复到 20% 和 −120 px。长度与时间戳均未变化仍需 Core 复核。

[WebView 空格放大](../research/2026-12-29-loupe-pan.md#webview-space-with-late-metadata)在 Full 早于元数据时保留一次拍摄焦点定位。实图离屏复现 20%、100%、适屏原偏移均为 0，修复后分别为 −120、−600、0 CSS 像素。HEIF 接管画面后按新尺寸映射焦点。

[WebView HEIF 交接](../research/2026-12-29-loupe-pan.md#late-heif-preview)在异尺寸底图晚到时隐藏冲突瓦片，过期缓存图与尺寸同步替换。[GPUI 空格放大](../research/2026-12-29-loupe-pan.md#gpui-space-before-focus-is-available)按源尺寸先设置倍率，匹配画面和元数据到达后只定位一次。锁屏期间使用离屏 WebKit、状态回归及 Metal 画质检查，未追加正式窗口时延样本。

入口为 [Core 单图调度](../../crates/oxy-core/src/resources/service/loupe.rs)、[GPUI 单图](../../apps/desktop-gpui/src/loupe.rs)、[GPUI 完整图交付](../../apps/desktop-gpui/src/loupe/full.rs)和 [Tauri 单图](../../apps/desktop/src/components/loupe/Loupe.tsx)。

### 1.1 保留快速路径，减少无关争抢

[RAW 远处缩略图暂停试验](../research/2026-12-29-gpui-window.md#holding-distant-thumbnails-during-raw-zoom)。保持四槽和可见优先不变，已有底图后暂停远处预热。2043.ARW 在首块可见前的远处启动每轮 4 → 0，但 CR2 开头的 10 张机内预览组视口清晰 P95 从 318.70 增到 339.38 ms，部分预热拖到下一张。改为适屏图到达后才暂停，机内预览组六对回放中所有远处请求均早于适屏图提交，仍测到 137.96 → 150.55 ms 的视口中位数，无法归因。两种策略均撤回。

[导航器拖动](../research/2026-12-29-gpui-pressure.md#dragging-the-navigator-between-zoom-steps)使用最新倍率。20% 放大到 25% 后向左拖 12 个逻辑像素，中间是否绘制均得到 183.67 的偏移。[空格连按和分页图切换视口](../research/2026-12-29-gpui-fit-input.md#distant-reads-before-the-new-viewport-is-drawn)时，胶片栏延后远处 JPEG 读取，直到新视口已检查且有可见细节。两张 GFX 亿像素照片离屏平移 1024 px、返回原点、适屏清空分页瓦片、再次放大均通过，退出无残留读取和租约。

[分解 RAW 瓦片等待](../research/2026-12-29-gpui-fit-input.md#waiting-for-the-next-raw-tile-batch)。四张 ARW 的三对离屏短测里，逐行和居中优先各 12 次。像素就绪至整图合并中位数 153.91 → 167.58 ms，每张发送等待超过 1 ms 的次数 6 → 7。仅在临时测量中让两帧间的就绪任务继续执行，整图合并 35.63 → 36.81 ms。保留正式回放、瓦片数量和字节上限，实窗差异待测。

[GPUI 显影期间居中放大](../research/2026-12-29-gpui-fit-input.md#centered-detail-during-a-raw-upgrade)在开始交付前取一次居中目标。10 张 RAW 新旧各 3 轮，12 次显影升级焦点均提前，18 次直接满足的机内预览仍按行交付，焦点中位数 188.17 → 192.97 ms。显影后的瓦片从像素就绪到全部合并中位数 150.20 → 169.07 ms。另有四张带扫描短测，首轮显影慢，放大等待增加 81 ms。实窗与整图完成时间待复核。

[切图或清空时唤醒等待邻图 JPEG 的 Full](../research/2026-12-29-gpui-handoff.md#waking-a-superseded-jpeg-consumer)。按请求编号和选择代次撤销接手，单独关闭预读仍保留有效消费者。合成阻塞条件下，切图后等待线程返回的中位数从 13,509 降到 8 µs，清空从 13,496 降到 7 µs。保留关闭兜底，不把线程退出时间等同于首帧响应。

[连续滚轮放大](../research/2026-12-29-gpui-pressure.md#successive-zoom-inputs)每次都按当前画幅限位。尼康 Z 50 两次滚轮事件中间有无绘制，图像上沿的差异从 11 个逻辑像素降为 0。另覆盖滚轮后切换到 100% 或 75%。最终四图离屏往返全部回到原位，前三张焦点耗时高于上次单轮结果，未据此放行时延。

[GPUI 缩放后立即平移](../research/2026-12-29-gpui-pressure.md#zoom-and-pan-before-the-next-draw)按新倍率限位。两次输入之间未绘制时，偏移从错误归零恢复为 (−79, 60)。切换视口后远处预热必须等待新视口有可见细节。Z 50 实拍适屏切 100% 并立即横滑保留了 8 个逻辑像素。4 张离屏平移折返都回到原位，5 张相机原生细节和预览预算通过。尚缺实窗时延。

- [GPUI 首张 RAW 在缩略图可画后提前申请 Full](../research/2026-12-29-gpui-window.md#zoom-during-a-cold-raw-preview)。只在明确放大、机内预览合格且有余额时生效。实窗两组三对首张焦点中位数 335 → 284、385 → 329 ms。第一组峰值中位数增加 40 MiB。收紧预算后两对十二张离屏复测首张焦点均提前，后续 22 次已有底图的响应最慢仍有 33.5 ms。换源与清缓存回归通过。正式窗口扩大样本待测。

[RAW 邻图取消期间的交付](../research/2026-12-29-gpui-window.md#rejected-raw-full-handoffs)修复一次无人接收的嵌入预览仍占用 5 秒发布宽限期。六轮 12 张 RAW 离屏回放有三轮实际命中竞态，均完成缓存写入，两类租约归零。[明确放大时把 RAW 补位收紧到单槽](../research/2026-12-29-gpui-window.md#a-single-reader-during-explicit-raw-zoom)没有稳定改善焦点时延，已撤回。锁屏时实窗首帧未交付，未计入时延。解锁后复测两轮共 24 次，首张无底图响应 162/176 ms，末张 Full 已就绪时均为 16.6 ms，退出无残留租约。

- [GPUI 单张 Nikon JPEG 的提前放大](../research/2026-12-29-loupe-pan.md#explicit-zoom-over-a-standalone-embedded-preview)复用已经显示的合格机内预览和在途原图。Z 8 初版峰值 RSS 增加约 148 MiB，已将原生 RGBA 与临时图计入准入，Z 8 保留原顺序。Z 50 分开构建时首次响应六对均慢。用同一构建交替开关后，焦点六对均提前 74～115 ms，视口提前 74～108 ms，响应四快两慢，峰值 RSS 增加 7～9 MiB。适屏帧五对稍晚，最大差约 18 ms。回到适屏再放大复用原瓦片。未达到分组放行样本量。

- [GPUI 复用已核验的原图大小](../research/2026-12-29-loupe-pan.md#source-size-on-the-original-path)在请求、结果和读租约路径一致且字节完整性为 `SourceFile` 时省掉一次文件摘要查询。六项实拍及合成回归通过。机内预览仍按源文件显示大小。离屏三张短测只确认交付和退出，未证实帧耗时收益。

- [GPUI 取消失效的原图读取](../research/2026-12-29-loupe-pan.md#cancelling-an-original-read)覆盖底图、Full 和邻图。每复制 1 MiB 复核选择或代次。五张本地大图各在首块后模拟切换，复制量合计 260.8 → 5.24 MB，三张 SMB 文件 37.94 → 3.15 MB。完整读回字节一致。实窗快速切图的读取都早于切换完成，8 对放大首张焦点 6 对慢、2 对快。同版重复相差 195 ms，最慢新版读图 18 ms、交接 135 ms，尚不能放行。复制量不代表物理磁盘或网络流量。

- [GPUI 重复点选当前照片](../research/2026-12-29-loupe-pan.md#reselecting-the-current-photo)保留倍率、位置、在途 Full 和已有瓦片。9 组配对里，连续两次点选均只新建一次媒体选择。间隔 500 ms 时三个样本响应约 17 ms。启动时两张 HIF 的 80 ms 组变慢，另加前导照片后，首张无底图的 HIF 仍等了 133 ms。

[WebView 放大时复用已定位的照片](../research/2026-12-29-loupe-pan.md#reusing-the-displayed-photo-during-zoom)。当前项前有一万条记录时，两次尺寸更新和一次空格放大从重复读取三万次编号降到零。三组实窗各 25 步几何检查通过，已就绪的末张 ARW 仍有一次超过两帧，第一张 ARW 的首次平移仍需 140～195 ms。

[WebView 筛选后保留审阅照片](../research/2026-12-29-loupe-pan.md#keeping-a-photo-open-after-filtering)时，底图订阅与缓存保护持续有效。分页位置缺失或来源变化时暂停按索引取邻图，恢复后按新位置判断方向。四个回归均在旧版复现。

[GPUI 放大已预读的 RAW](../research/2026-12-29-loupe-pan.md#zooming-a-prefetched-raw-before-fit)时，首帧缩略图可画就复核放大需求，命中后不必等适屏转换。三组正式窗口对照中，末图响应约 16.6 ms，焦点和视口清晰均从约 200 ms 降到 33.3 ms。冷显影单独验收。

[WebGL 共享纹理试验](../research/2026-12-29-loupe-pan.md#sharing-one-webgl-texture-between-views)中，复用上下文后上传仍需 52 ms。主图六块取样一致，导航图像素有差异。未引入生产路径。

[WebKit 工作线程交付试验](../research/2026-12-29-loupe-pan.md#worker-delivery-of-a-camera-jpeg-in-webkit)在第九张 CR2 的内嵌 JPEG 上把挂载后两次回调的间隔从 199/187 ms 降到 17/16 ms，但准备耗时从 135/130 ms 增至 225/231 ms，另一轮达到 516 ms。没有启用。

[GPUI 先按空格再收到首张 JPEG 缩略图](../research/2026-12-29-grid-work.md#space-before-the-first-jpeg-thumbnail)时，倍率解析前继续按单槽补位。三组实窗首次同时启动从 4 项降到 1 项，均显示 20% 且退出租约归零。第三组略慢，未确认稳定时延收益。

[WebView 放大期间暂缓目录预热](../research/2026-12-29-grid-work.md#directory-warmup-during-webview-zoom)最多 500 ms。五轮 30 张 RAW 实窗，第二张 Full 加载前新增目录请求均从 3 次降至 0 次，加载中位数 202 → 182 ms，整目录保留中位数 1324 → 1359 ms。已就绪 CR2 响应仍超两帧。

[WebView 同轮替换放大请求](../research/2026-12-30-browse-pressure.md#replacing-a-webview-zoom-hold)时，目录预热保留原候选和首个 500 ms 截止时间。换目录只派发新候选。三个回归在旧版均失败，修复后通过。

[同一 CR2 的 WebKit 图层和导航图短测](../research/2026-12-29-loupe-pan.md#webkit-layer-and-navigator-cost)中，图层、裁剪和同步解码都超过两帧。整图位图配缩小导航图两次分别为 31 和 148 ms，裁剪交付后首次平移仍可能耗时 129 ms。均未纳入生产。

[GPUI 在适屏解码时按空格](../research/2026-12-29-grid-work.md#space-during-jpeg-fit-in-the-window)，在当前帧登记回调，下一帧按实际倍率和选择复核。7728 × 5152 JPEG 正式窗口三组配对，观察到 Full 启动从 47～67 ms 提前到 31～32 ms，首个 20% 样本有波动。离屏未能复现原延迟。

[WebView 首帧前先按 100% 再滚轮](../research/2026-12-29-loupe-pan.md#wheel-input-after-an-early-pixel-target)已保留锚点和 RAW 可见裁幅。2043.ARW 实窗提前输入与就绪后输入均为 15,904 像素宽，中心偏移误差小于 0.21 CSS 像素。常规构建两轮五张均显示正确，25 步平移检查通过。末张已就绪时首个回调仍出现 155 ms。

[RAW 折返升级](../research/2026-12-29-grid-work.md#resuming-a-cancelled-raw-upgrade)修复临时结果阻止再次请求 Full 的问题。离屏 WebKit 依次显示 A、两个 A、一个 A、B、A、B、A，首次折返重新申请一次，第二次折返复用最终图。多个读者共享升级，已收到终态时不重发。[实窗回切](../research/2026-12-29-grid-work.md#real-raw-return)在 1616×1080 中间图后切走，再返回时成功显示 7952×5304 传感器图。旧请求取消后 1787 ms 才结束，回切请求到 Full 加载为 3815 ms。背景编译中，仅作正确性核对。

[GPUI 显式放大 JPEG](../research/2026-12-29-gpui-window.md#distant-thumbnails-before-the-first-jpeg-tile)时，已有底图到首块细节之间不新增远处预热。三对实窗各 30 次放大，首张期间新增远处任务每轮 4 → 0，总启动数仍为 10。每版已有底图 27 次，响应 P95 均为 16.6 ms，首张无底图最慢 473 → 498 ms。最终正式版首张响应 415 ms，焦点 1065 ms。未扩大到 HIF、其他格式或无底图时。

[JPEG 首块细节的可见性](../research/2026-12-29-gpui-fit-input.md#the-first-visible-jpeg-tile)改为使用绘制时的视口和裁幅检查。首张的第一块瓦片合并后还需 70～94 ms 才有可见细节。三轮远处读取均在此后启动，焦点覆盖前启动的次数从 2/3/2 降到 1/1/2。每轮仍读取 10 张。0 ms 组清晰中位数从 748.17 升到 767.91 ms，不能据此放行全部时序。

[GPUI HIF 暂停远处缩略图](../research/2026-12-29-heif-delivery.md#holding-distant-thumbnails-during-zoom)试验已撤回。三组 12 张的首张响应有所改善，但 30 张对照出现一次底图缺失，首张响应 165 → 772 ms。新增匿名媒体返回类别和工作线程接收结果，撤回后同序 30 张首次响应 155 ms。旧日志只确认未取消，无法判定底图失败原因。

[HIF 并发转换试验](../research/2026-12-28-imageio-cancellation.md#concurrent-hdr-draws-during-rapid-hif-selection)在每批转换后检查取消。16 段时 Sony 末张焦点从 632～715 ms 降至 351～366 ms，但六对放大响应均变慢。8 段时 30 张混合回放三对末张响应也都变慢。已撤回，保留转换前检查和返回时拒绝过期结果。锁屏期间只测了离屏代理。

[GPUI 单独打开 Nikon JPEG](../research/2026-12-29-grid-work.md#one-jpeg-without-a-filmstrip)时，从同一份原图中解码临时底图。三组离屏配对首次正确画面中位数，横拍 330 → 35 ms，竖拍 185 → 36 ms。无底图按独立指标报告。焦点和视口未证实变快，仍需正式窗口和更多样本。

[100% 或显式百分比下提前平移](../research/2026-12-29-gpui-pressure.md#dragging-before-the-source-size-arrives)等原图尺寸可用后再逐轴限位。离屏回放中延后 Nikon 缩略图尺寸提示，拖动 (42, −30) 后原图首帧保留该偏移。常规四图往返均回到零，单组响应比之前慢 0.07～3.25 ms。[固定媒体层再交替回放三对](../research/2026-12-29-gpui-pressure.md#checking-the-four-response-times)，未再次出现四张同时变慢，末张已就绪的 Nikon 三对均较慢，中位数 21.03 → 21.10 ms。不能据此放行实窗时延。

[适屏相对缩放后切到 100% 或百分比](../research/2026-12-29-gpui-fit-input.md#changing-the-zoom-mode-before-layout)保留早期偏移。无效捏合不再抹去待处理的空格键与焦点。[JPEG 适屏取消](../research/2026-12-29-gpui-fit-input.md#cancelling-jpeg-fit-between-strips)在条带间检查。两张实拍的 6 次受控取消均完成 2 段，6 次完整处理均为 4 段并与串行像素一致。

- [x] 在阶段 0.2 的输入上增加放大、平移及最新目标区域。复用目录与选择代次，仅为同图区域请求补充必要的视口序号。平移只替换区域需求，不使仍有效的整图生产失效。显式放大直接提交，不排在普通滚动节流之后。
- [x] 当前图有可绘制像素时立即更新倍率和锚点。如果第一张图尚未出现，保留缩放意图并应用到首个有效画面。当前 Full 已就绪则直接使用，在途则复用并提级，尚未开始则立即申请。按实际竞争保护当前图，优先暂停会占用当前图所需资源的远距离解码、转换及邻图生产。

  **折返验收，原生交接半完成。** macOS 选择 2043.ARW，显影开始后切到 JPEG，在首次显影返回前重新选择原 RAW 并立即放大。[三对实窗](../research/2026-12-30-gpui-return.md#three-pairs-at-100-percent)原生显影均从 2 次降到 1 次。适屏缓存状态一致的两对视口清晰 1917 → 1133 ms、1683 → 1017 ms。第三对只有新版复用适屏，1700 → 983 ms，单列。只交给已登记、同源同请求、同缓存目录及代次的当前 Full。旧请求仍返回取消。无人等待时清理私有结果，不延长保留期。

  **调整预热规则。** JPEG、TIFF 和 HSP 沿用首块可见前的保护。对 [RAW](../research/2026-12-29-gpui-window.md#holding-distant-thumbnails-during-raw-zoom) 和 [HIF](../research/2026-12-29-heif-delivery.md#holding-distant-thumbnails-during-zoom) 全面暂停远处缩略图的方案已撤回，分别出现下一张放大变慢和底图缺失。保留现有供图，发现具体资源争抢时只对该资源做试验，同时检查当前和下一张。

  [WebView 在竖图尺寸到达前横向滚动](../research/2026-12-30-gpui-admission.md#wheel-input-before-a-portrait-has-dimensions)时，纵向锚点不再受横图占位尺寸限制。隔离 WKWebView 直接读取 1.25 倍下的位移，纵向 −5.33 → −40 像素。连续平移保留到首个有效布局，换图清零。

  [首图晚到时的拖动和锚点](../research/2026-12-30-gpui-warm.md#dragging-at-the-zoom-limit)按真实 400% 上限还原。只在等待尺寸时记后续动作。已覆盖先触顶再缩回、转百分比以及拖动后切换锚点。

  [Full 出队后新加入的选中图](../research/2026-12-30-gpui-admission.md#a-selected-full-joining-after-dequeue)能在首次媒体调用前提级，交付 Interim 后按存活订阅再核对。两位订阅者沿用同一次生产和发布版本。旧订阅迟到取消不再把同路径新请求推到同级队尾。已经开始的原生调用仍不能抢占。

  [已加入同一 Full 的选中订阅](../research/2026-12-30-gpui-neighbors.md#promoting-the-next-full-call)会在交付临时图后提高下一次调用的优先级，受前台保护。D850 先预读、再由选中图加入的受控回归通过。订阅撤回后保留邻图原优先级。[跨选择回放](../research/2026-12-30-gpui-neighbors.md#switching-to-a-different-selection)中，RAW 只显影一次，TIFF 旧任务先取消，后续 Full 另行申请。仍需保护底图响应和来源版本。
- [x] 只撤销失效消费者。对未开工请求重排，对执行中任务优先保留已有进度。在读文件、昂贵解码、转换、复制和提交之间检查取消。原生阻塞返回前仍计入并发和预算。不能重启同一份 Full 丢失等待者。
- [x] 覆盖 A → B → A、旧选择晚到、邻图升为当前图、两条旧原生调用仍在执行、切目录、清缓存和关闭。验证同源合并、有效订阅者、资源租约和退出超时。

### 1.2 按格式交付原始细节

- [大图颜色转换](../research/2026-12-29-native-browse.md#color-conversion-during-a-centered-zoom)只处理 Full 提交时已确定的居中 100% 目标，未被选中图接手的邻图和普通 Full 保持串行转换。两段独立检查取消，任一段失败都不发布。四张实拍整图每块 BGRA 一致，六张相机服务和细节检查通过。混合离屏中 Z7 与 Z7 II 各三次均改善，索尼接手预读。这组最慢响应在 HIF，实窗待复测。

- [居中 JPEG 瓦片交付](../research/2026-12-29-gpui-fit-input.md#centered-jpeg-at-full-submission)只调整提交时已知 100% 目标的整图源，按中心、其余可见、屏外顺序交付。当时预读成品沿用行序，已提交的 Full 不跟随平移改序。合并到首块可见细节用时在 1 ms 内的有 0/30 → 21/30。横拍和旋转实拍逐块像素相同。150 ms 组视口中位数 93.84 → 110.84 ms，无底图首张最慢响应 323.67 → 334.69 ms，整图完成也变慢。上方实窗 150 ms 组中位数 99.98 → 99.97 ms。500 ms 组第四张在两对短测中多等一帧，六次主测均在输入前按原行序解码。
- [预读 JPEG 的后续对照](../research/2026-12-30-gpui-tiles.md#paired-playback)先验证来源再按原坐标移交。若含 Begin 的前两批已覆盖焦点则保留行序，避免 R6 整图交付和内存回退。两张大图的可见细节更早到达，放大响应、整图完成和实窗呈现仍分开判定。

- [关闭锐化时共享 HIF 整帧](../research/2026-12-29-heif-delivery.md#rejected-sharing-without-sharpening)的试验已撤回。六对各五张实窗，发布中位数 28 → 不足 1 ms，但焦点 P95 从 359 增至 404 ms，已有底图的焦点 P95 也从 200 增至 233 ms。

- [GPUI 复用 Metal 锐化的 HIF 画面](../research/2026-12-29-heif-delivery.md#sharing-the-metal-display-frame)。同一份像素供原生瓦片和延迟写盘读取。三对五张实窗原生发布中位数 83 → 34 ms，进程峰值中位数 2579 → 2319 MiB。已有底图响应最慢均为 16.7 ms，首张焦点最慢 480 → 510 ms。三对十张离屏原生发布中位数 52 → 31 ms，首张响应变慢。保留复制和拼接节省，首张等待与更长会话的整窗峰值未放行。

- [GFX JPEG 重启标记扫描](../research/2026-12-29-loupe-pan.md#seeking-jpeg-restart-markers)按 256 KiB 检查取消并复用已发布的索引。五张实拍各 137 个分条起点、198,745 个区间边界完全一致。内存中建索引 24.39～38.23 ms 降到 13.47～16.37 ms。8 个 GPUI 实窗中首张焦点 3 对改善、1 对变慢。两张 Metal 画面与原对照一致。仅确认索引收益。

| 路径 | 保留的能力 | 首轮改动 |
|---|---|---|
| JPEG、PNG、WebP | GPUI 部分底图直接从 Full 原始资源生成，Tauri 可直接显示原文件 | 保留原文件快速路径，避免把资源等级 Full 当作已经解码全图。检查重复读取、转换与上传 |
| RAW | 机内预览可先显示，必要时继续显影 | 正常选择沿用现有升级时机，显影期间保留底图。优先判断是否已有满足原始细节要求的产物 |
| HEIF / HIF | 关联底图与 Full 可以并行，支持独立回退 | 保留并行启动。可重排的瓦片先送焦点及视口。复用需匹配源版本、画幅和锐化状态 |
| 超大 JPEG | GPUI 已支持按区域加载 | 复用已覆盖区域和边缘余量。拖动只保留最新缺失区域，先保留仍然正确的重叠像素 |
| 必须整图解码的格式 | 保留现有解码与画质 | 解码后先转换和上传目标区域。不能将交付顺序优化计为减少整图解码量 |

[GPUI 大 JPEG 换页](../research/2026-12-29-loupe-pan.md#incompatible-preview-over-a-moving-jpeg-page)按当前视口完整覆盖决定是否隐藏不兼容底图。已测移动一像素、失败、折返、调整尺寸和补齐。两张实拍大图的窗口横移和折返均完成，裁幅不兼容由定向测试覆盖，未作实机逐帧比对。

[方向、色彩和锐化复核](../research/2026-12-29-grid-work.md#orientation-color-and-sharpened-edges-during-handoff)覆盖 EXIF 1～8、P3、Adobe RGB、RAW 可见裁幅、同文件原尺寸局部读回及 Metal 锐化边界。8 个控制样片和 3 张实拍通过。既有四个相机色彩差异仍单列，未对物理屏幕颜色作结论。

- [x] 临时底图到最终画面按当前方向和裁幅映射锚点。几何不兼容时保留可靠底图直到可完整切换，禁止混贴。检查焦点、边角、EXIF 方向、RAW 可见裁幅、ICC、锐化及 100% 同文件像素。
- [x] 验收切图后立即放大、连续平移再反向、缩回后再放大。首个改动应减少放大时仍占用资源的过期工作，不能让首个原始细节等待更多阶段。

## 五、阶段 2 · 快速滚动、翻页和切目录

### 2.1 让加载范围跟随视口

- [GPUI 在四个槽位都占用时重排](../research/2026-12-29-grid-work.md#reordering-queued-thumbnails-in-a-full-viewport)已覆盖方向反转、筛选、同级先后顺序和独立视频隐藏网格。仅重排等待中的缩略图，选中项保持独立提级。四轮实窗的 36 张 JPEG 均无重取，热滚动 P95 为 16.68～16.69 ms。只有一次离屏回放观察到启动前提级，实窗跳页未证实普遍提速。十万项跳到 90,000 用时 56.37 ms，加载 640 项，初次打开和 20 次切目录均无旧图残留。

- [GPUI 单独滚动胶片栏](../research/2026-12-29-grid-work.md#independent-filmstrip-scroll-during-full)已加入质量检查。在 20 项胶片栏显式启动真实 ARW 的 Full，连续派发五次滚轮、横向滚动与折返。选中编号、Full 起始时刻和倍率不变，原接收端拿到瓦片并正常完成。

- [补齐最后缺页](../research/2026-12-29-grid-work.md#closing-the-last-gap-before-the-viewport)后，末页 640..643 在已加载列表中的位置从 128..131 回到 640..643。网格和胶片栏均在下一次布局前重算，Core 优先取第 640 项。四项回归编译后共 0.17 秒。

- [GPUI 网格与胶片栏切换](../research/2026-12-29-grid-work.md#switching-between-grid-and-filmstrip)到第一次真实布局之间，完成补位和摘要都不能提级旧轴范围。保留选中项与一个普通预热槽。短测覆盖反复补位、折返、空筛选和单张无胶片栏。十万项目录跳到第 9 万项用时 97.51 ms，加载 640 项。

- [GPUI 快照边界](../research/2026-12-29-grid-work.md#gpui-neighbors-at-a-page-boundary)限制网格与胶片栏相邻请求，避免跨过未载入的页面。十万项跳到 90000 只载入 640 项，Shift 选中 274 项。WebView 按页隔离失败，边缘页失败后仍可加载当前视口。

[WebView 网格调度](../research/2026-12-29-grid-work.md#admitted-grid-cards-and-native-priorities)与卡片共用启动范围。四列跳页将 56 条调度意图缩至 32 条，保留已启动订阅。101 张实拍三对普通滚动未证实整体提速，另测 30 张 JPEG 四次热跳转零重复请求。

[WebView 网格跳页](../research/2026-12-29-grid-work.md#first-grid-request-for-the-active-photo)让同批可见的活动图先发，保留视口调度提级。101 张实图三组交替短测中，选中图从第 7 个请求提前到第 1 个。每轮全量解码保留，四次热跳转零重复。原生启动和画面就绪时间未稳定改善。正式构建最后一张已就绪 RAW 放大仍需 190 ms。

[30 张 JPEG 原生计时](../research/2026-12-29-grid-work.md#jpeg-work-under-the-conversion-limit)中，从解码开始到媒体返回累计 1809 ms，其中解码 1626 ms。注册后至返回的 45 ms 不能全部归到转换准入，未调整并发。

[WebView 同批缩略图先发可见请求](../research/2026-12-29-grid-work.md#visible-thumbnail-dispatch-order)。首跳前八个申请中可见项从 0 变为 8，两轮可见项最长原生排队 717/753 → 293/413 ms。第二跳有快有慢，全部申请数有所增加。锁屏后只核对原生记录，解锁后的窗口等待仍需复查。

[一张 RAW 和 100 张 JPEG 的实窗跳转](../research/2026-12-29-grid-work.md#filmstrip-jumps-in-a-window)两版均未取消主图 Full，回网格后保留 101 张，热滚动零请求。新版本两轮折返等齐时间较长，最后一次跳转比旧版多缺一张。单独收窄前方两张尚未证实实窗请求数减少。

[屏外缩略图直接交给目录](../research/2026-12-29-grid-work.md#offscreen-thumbnail-transfers)后，两对实窗原生读取合计 542 → 346，热滚动零请求。选中图 Full 无取消，第三次跳转缺一张。一次旧地址失败后 30 ms 内保留替代图。停止后等齐时间未稳定改善。新版本 25 步平移和折返通过，末张已就绪 RAW 放大仍用 58、106 ms。

[离屏副本传输失败时等待已发出的替换结果](../research/2026-12-29-grid-work.md#retrying-an-offscreen-thumbnail-during-replacement)。两次跳页均保留 101 张，热滚动零重取。可见卡片仍各有一次地址失败，11 和 99 ms 后显示替代图。[后续修复](../research/2026-12-29-grid-work.md#confirming-a-thumbnail-after-release)仅让已归还且尚无像素的旧地址等待已有续租。模拟折返每次 11 → 0 个图像错误，实窗三次各 1 → 0 个，均保留 101 张。首跳原生结果和第二次等齐时间偏慢，尚未通过时延验收。

[WebView 慢滚排序复测](../research/2026-12-29-grid-work.md#slow-filmstrip-ordering-with-a-fixed-start)先固定探针从单图打开，避免混入网格请求。101 张实拍三对窗口，主图 Full 均零取消。慢滚提前一屏每轮少发 1～6 次缩略图申请，但首段停止时首张等待 84/0/0 → 485/112/26 ms，已撤回排序试验。

[GPUI 胶片栏可见范围](../research/2026-12-29-grid-work.md#gpui-filmstrip-intersections)排除仅预挂载的边缘项和间隙。反向慢滚时四槽均交给前方，快滚时两侧各两张。实拍五张 JPEG 已有底图时响应约 17 ms，无底图首张 297 ms。

[胶片栏跳转和折返](../research/2026-12-29-grid-work.md#filmstrip-jumps-and-reversals)在 WebKit 中保留后方十二张，只在大幅跳转时推迟前方最远两张。四次跳转的缩略图申请 317 → 311，主图 Full 一次、零取消，热滚动零重取。双向缩短的版本因反向缺图已撤回。GPUI 按水平位移和耗时排序，切回网格时重置方向。十万项离屏跳至 90,000 用时 91 ms，加载 640 项。[五张 JPEG 三轮实窗对照](../research/2026-12-29-grid-work.md#window-checks-after-unlocking)未稳定复现第 3、5 张响应略慢。末张焦点清晰在预解码命中时为 50～100 ms，未命中时为 333～367 ms。

[组合筛选与跳页预热](../research/2026-12-29-grid-work.md#warming-a-folder-after-combined-filters)修复标签和星级一起使用时漏掉同目录文件的问题。顺序前缀五万项、六次跳页时，单个预热游标重复检查前缀的次数从三十万降至零。离屏 WebKit 两版均解码保留 192 张，热滚动零请求。组合筛选本身的计时来自离屏回放。

- [x] [GPUI 网格](../../apps/desktop-gpui/src/browsing/grid.rs)和 [WebView 网格](../../apps/desktop/src/components/browsing/AssetBrowser.tsx)提供视口位移和经过时间。Core 在阶段 0.3 的范围规则中按每秒经过的视口数区分慢滚、快速滚动和大幅跳转。进入和退出使用不同阈值，实际参数用阶段 0 的轨迹校准。
- [x] 慢滚优先选中项、可见项、前方一屏和少量反方向缓冲。快滚保留缓存命中和当前可见请求，缩短昂贵的预读范围。拖动滚动条直接取最新目标页，停止或反向立即重排。分别处理网格和胶片栏，单独滚动胶片栏不得取消主图 Full。
  [GPUI 慢滚停止](../research/2026-12-29-grid-work.md#ending-a-slow-scroll)后，若尚有因预测提级的远端请求，150 ms 时无需等下一张完成即可按最新方向复核。四槽回归核对反向、新旧截止时间和提前完成。切换视图和[独立滚动胶片栏](../research/2026-12-29-grid-work.md#independent-filmstrip-scroll-during-full)保持主图。WebView 依照既有回退结论保留折返缓冲，仅限制远端新挂载，网格和胶片栏短测通过。此项确认调度规则，实窗跳页和放大时延单独验收。
- [x] GPUI 维持四个缩略图槽位上限。试验交互期间限制远处预热占槽，等待取消的任务仍占槽。Tauri 区分 DOM 预挂载与实际图片请求，避免只改调度意图却没有减少请求。[慢文件](../research/2026-12-29-grid-work.md#slow-thumbnail-workers)单独记录占槽时间，先限制昂贵后台生产，保证选中项可提级。
- [x] 保留首屏后持续补页、可见页插队和整目录预热。繁忙时降低远处任务准入，稳定后从原游标恢复，筛掉的同目录文件排最后。GPUI 用最新范围重排，Tauri 继续限制整目录后台请求在途量。用户主动筛选、范围选择和键盘跨页可直接提高所需页优先级。
  [GPUI 缺页时保留容量](../research/2026-12-29-grid-work.md#capacity-for-a-missing-viewport)，Shift 沿用已加载项的选择语义。WebView 显式范围请求优先补齐跨度，整目录缩略图单槽预热，[跳页时保留已处理前缀](../research/2026-12-29-grid-work.md#keeping-the-sequential-prefix-across-jumps)。正式窗口验收另列。
[WebView 文件夹卡片](../PERF_E2E.md)不再计入待显示缩略图。混合视口等待照片，纯文件夹等占位符清空，空网格仍等待。已用假时钟复测，未将无图视口当成首张 0 ms。

- [x] 验收 10 万项跳页、连续反向滚动、筛选、含文件夹卡片、跨页 Shift 选择、从胶片栏回网格。跟踪空白持续时间、停止后全屏就绪和整目录排空时间。热滚动保留既有零重复请求要求，空闲后确认浏览器真正解码并保留全部缩略图。

  按场景分别验证。[十万项与 Shift](../research/2026-12-28-browse-work.md#sparse-range-selection)使用合成路径和 WebView 分页测试，未解码十万张。另有 [GPUI 文件夹卡片短测](../research/2026-12-29-grid-work.md#jumping-past-folder-cards)、[实窗胶片栏回网格](../research/2026-12-29-grid-work.md#filmstrip-jumps-in-a-window)、[实窗停止后缺图和全屏就绪](../research/2026-12-29-grid-work.md#webview-coverage-after-stopping)。101 张照片三轮新版末页仍等首张 1205/1342/477 ms。滚动中每八步采样，无法据此确定物理呈现或帧间是否持续空白，性能放行另计。

### 2.2 限制每帧工作量

[筛选后的多选汇总](../research/2026-12-31-gpui-revisions.md#filtered-selections)从较小集合求交集。十万张全选后筛到 100 张，32 次修订后的状态栏计数中位数 0.4664 → 0.0011 ms。只测查询。4,096 条路径的乱序回归逐张核对评分和修订。[36 轮实窗注入](../research/2026-12-31-gpui-revisions.md#last-mark-delivered)中，768 张最后一条修订在生产者结束后 5.822 ms 合入。前台结束 3735.4 ms，租约复核另等 5414.45 ms。保留首图与 HIF 的单次结果，不计入真实写入。

[连拍续页合入](../research/2026-12-30-gpui-browse-checks.md#updating-the-grid-after-a-burst-page)只复查可能延长的末组和新页。十万条已加载下标，每页 64 条，空闲时 32 对更新中位数 1.390 → 0.016 ms，网格顺序逐次一致。未计文件识别和整帧绘制。36 张不同 JPEG 的热滚动 P95 两版均为 16.69 ms，零重读。

[单图先构造主图，再按新胶片栏视口取摘要](../research/2026-12-30-gpui-hlg.md#reading-summaries-after-the-filmstrip-moves)。选中第 94 号照片时，不再先把旧游标从 32 推到 64。筛选只剩一张后，缩略图回调或重绘先清空隐藏胶片栏范围，保留网格返回位置。[网格重设预读](../research/2026-12-30-gpui-hlg.md#cancelling-a-metadata-batch-in-the-grid)也不再因同一选择转单图而使旧详情批次复活。

[首批尺寸消息单独计数](../research/2026-12-29-gpui-fit-input.md#keeping-the-existing-first-batch-limit)试验已撤回。第六块不再等待，但 18 块一张的实拍中，总发送等待中位数从 6.32 增至 12.31 ms。保留原交付上限和每批 6 项。

[GPUI 网格合并图像、元数据和进度通知](../research/2026-12-29-gpui-handoff.md#grid-notifications)。36 张 JPEG 三组实窗从 69/69/68 次降至 35/32/29 次，热滚动 P95 仍为 16.69 ms。单图扩展另测每版 50 次，第 5 张两次错过邻图交接，焦点升至 367 ms。撤回单图扩展，保留原像素合并。

[切目录时关闭 GPUI 旧缩略图的回复通道](../research/2026-12-29-gpui-window.md#retiring-a-folder)。读租约已取得时取消，未复制字节，两类租约归零，同路径重读成功。连续切换 20 次，首图 P50/P95 为 32.5/46.4 ms，无旧图强引用。

[GPUI 合并批量标签筛选](../research/2026-12-29-gpui-window.md#updating-a-filtered-selection)后，十万条合成路径的主线程回写从约 790 降到 8 ms，未计写库。36 张实拍空筛选三组配对均完成全部预热和摘要，热滚动无重复请求、无超过 50 ms 的帧。

[筛选网格的多选计数](../research/2026-12-30-browse-pressure.md#counting-selected-photos-in-a-filtered-grid)与检查器复用选择摘要。10 万项选中、筛选保留 5 万项，三对 Release 每次均从 33 次扫描降至 1 次。其余 32 次查询原来合计 48.78～50.99 ms，现均不足 1 µs。只度量合成路径上的计数开销。

[GPUI 四槽占满时反向选图](../research/2026-12-29-gpui-window.md#a-completed-thumbnail-before-selection)只领取一份已返回结果，新选择同步拿到槽位，省去一次取消。顺序快切曾有四对末张焦点变慢，同一二进制复核没有命中此分支。正式版三次末张均为 416.5 ms。只确认反向场景的调度收益。

[GPUI 窗口绘制前领取选中缩略图](../research/2026-12-29-gpui-window.md#drawing-a-ready-selection)只在单图无底图时尝试一次。30 对实窗中首图层 P50 从 125 降到 77 ms，响应从 139 降到 130 ms。两次 Core 交付偏晚，首图层 P95 从 144 变为 153 ms。已有底图的次张 RAW 响应均约 16.6 ms。60 个窗口退出时租约归零。

- [GPUI 完成消息](../research/2026-12-29-heif-delivery.md#queueing-completion-after-the-last-tile)排在最后一块瓦片后，沿用原有数量和字节上限。三对相同积压下提交等待从 10～18 ms 降到 1 µs 以内。队满仍会等待，窗口实测有两次焦点变慢。

- [ ] 在 [GPUI 网格](../../apps/desktop-gpui/src/browsing/grid.rs)合并同帧的图像、摘要和进度刷新，在单图合并同帧的图像刷新。优先提交当前放大、焦点瓦片和选中图。普通标记与标签按余量领取，对可暂停的生产者限制待交付字节和数量。WebView 仅回归受影响路径。两端仍需在里程碑核对持续积压时的最后修订、响应和排空时间。

  **调整原来的合并范围。** [单图扩大合并](../research/2026-12-29-gpui-handoff.md#grid-notifications)曾错过两次邻图交接，保留单图输入、配置和可见进度的独立唤醒。共用事件线程不等待 UI，事务内不等名额。[WebView HEIF](../../apps/desktop/src/components/loupe/HeifTileCanvas.tsx)可能在遮挡时暂停绘制回调。保留原生会话的微任务启动、取消与租约归还，不将这些操作推迟到下一帧。仅有通知数下降不能作为放大提速证据。

  **[切图后重查积压](../research/2026-12-30-gpui-focus.md#a-changed-selection-while-marks-wait)。** 原先单独测试手工更新了唤醒路径，实际切图和清选却沿用旧值。现在有积压时复用单槽通知，在接收端核对新选中图。优先项提前排空后取消定时器，仍有余项时保留最初的期限。已用实际加载路径覆盖切换前已排队、切换后才到和旧选择不再唤醒，另验提前排空后不消耗下一帧的名额。

  **[可见的选中图同帧领取](../research/2026-12-30-gpui-focus.md#taking-a-selected-thumbnail-during-grid-draw)。** 已送达的选中图仍可能多画一次占位。测试窗口滚离首行再折返，旧版两份回复均未领取，新版仅选中图进入当前图集，普通图仍等原回调，无重复请求。GPUI 的 `UniformList` 用同一个回调测量首行，实际只显示首行时也给出 `0..1`。该范围仍异步接收。只有能在绘制前确认可见性时再试，必须同时覆盖只显示首行、首行已滚出和返回首行，不能在离屏测量时消耗回复。240 张三秒退出只验回收，不能推断选片耗时。

  **[选中图滚出网格后才收到回复](../research/2026-12-30-gpui-focus.md#scrolling-away-while-a-selected-reply-is-pending)。** 旧版在第 2 张已离屏时仍通知重绘。现在按实际显示顺序和已测视口判断，保留图片、补位和摘要调度。首屏、视口未定和单图选中项仍可唤醒。96 张图的回归中旧版多发通知，新版零通知且折返命中图集。普通 Release 实窗 48 张不同 JPEG，前后热滚动 P95 均为 16.69 ms，重复请求和错误均为零。该窗口未强制制造回复晚到，收益只认定为少一次无用通知。

  **[切目录和关窗时立即丢弃已送达的旧缩略图](../research/2026-12-30-gpui-focus.md#releasing-a-queued-thumbnail-on-folder-exit)。** 单槽关闭后仍有旧接收者，现每槽只尝试领取一次。弱引用验证旧回调前图片即释放，同下标新请求不受影响。240 张 JPEG 三秒退出正反两对，每窗仍有 4 个请求，最终错误、租约、读取和追踪丢行均为零。首屏分别慢 8.97、7.37 ms，首个目录页接收时已见相近差距。保留样本，不据此推断回收速度或内存收益。

  **[底图耗时分段](../research/2026-12-30-gpui-focus.md#timing-a-fitted-jpeg-before-ui-delivery)。** 同版第 17 张 RX0 II 两次底图耗时 418.752、453.321 ms，未与 Core 缩略图、预览或 Full 工作重叠。另测三窗各 19 张，54 次转换可拆分，3 次已见 Full 而离开，底图不全不计。GFX 解码 334～336 ms。原慢样本未复现，不能把它归因于稳定的转色开销。

  **[撤回无条件借用线程](../research/2026-12-30-gpui-focus.md#color-conversion-with-and-without-a-full-handoff)。** 七图实窗中 800D 转色从约 100 降至 51～55 ms，但已有 Full 接手的两对视口分别 250.00 → 283.34、250.00 → 266.69 ms。另一次由接手变为重新读取，249.99 → 500.02 ms，不与接手组混算。

  **[只在居中放大等适屏主图时并行转色](../research/2026-12-30-gpui-focus.md#lending-a-worker-only-when-zoom-waits-for-fit)。** 沿用空闲辅助槽，仅限选中原图、已有可画底图、居中 100%、未裁剪的内置 DCF Adobe RGB JPEG。无预读接手、未准备提前放大且没有活动 Full 时才考虑借用。两张实拍逐像素一致，辅助槽忙时仍串行。七图 800D 六次都接手，视口两对近似，另一次输入早一帧，从输入算慢 16.63 ms，从选片算近似。十一图中 800D 均在等待，转色 96～98 → 51～59 ms，视口回调 533.33 → 516.69、500.00、483.32 ms。仅中间一对产物的生产者也相同。RX0 II 同路径仅一对，533.12 → 516.33 ms，另两对命中状态不同。共 108 次均有回调及 Full 合并。保留首次和最慢值，不据此放行，Windows 待验。

  **[等待适屏图后立即提交 Full](../research/2026-12-30-gpui-focus.md#requesting-full-when-fit-arrives)。** GFX 两次适屏图在 400 ms 刚过时到账，Full 推迟到 417 ms。复算八窗 384 次放大，有 168 次先画缩略图且已响应输入，主图合入到 Full 请求中位间隔 7.44 ms，65 次超过半帧。现仅对上一帧已有可画底图、仍在居中 100% 的 JPEG 在合入时走原请求。复核代次、遮挡、倍率、平移、尺寸和接手状态。小图和预读交接仍走原路径。

  **[两构建五对和同程序三对](../research/2026-12-30-gpui-focus.md#startup-and-a-single-executable-check)。** 同程序下 12 对的主图合入到请求间隔 0.459～14.217 → 0.046～0.087 ms。末对 RX0 II 和 GFX 仍各慢一帧，两张主图均较晚。两构建对照中 800D 五对从输入算均快一帧，从选片算三对提前、两对持平。共 176 次每次仅一笔 Full，回调与合并齐全。GH7 三次慢首图在主图合入前已启动 Full，解码 230～314 ms。同程序未复现。保留原样本，下一次里程碑复核首次启动、缓存及解码，暂不改其他格式、普通适屏和预读规则。Windows 另验。

  **[普通标记和标签按刷新周期让行](../research/2026-12-30-gpui-focus.md#sharing-a-frame-across-many-small-receives)。** 只在批间让出执行权，仍会在两次绘制之间处理多达 105 个非空批次。现在每轮收到 4 批或累计花掉刷新周期的 10% 后，普通路径留在原队列等下次渲染。无重绘时只为积压安排一次延时唤醒。选中图、配置、进度和 Full 独立交付。每批各 256 个路径或 128 KiB 的上限、最新修订、旧路径顺序和回执保留。

  **[60 Hz 实窗结果](../research/2026-12-30-gpui-focus.md#foreground-results-at-60-hz)。** 768 个不同相机路径，各注入 36 轮评分和标签变更。以 D850 开头的 8 个窗口中，普通合并超 1.667 ms 从 88/502 降至 1/561 个有合并工作的间隔，四个窗口的累计合并耗时 273.580 → 109.184 ms。新版末批标签较晚，最晚 1,793 ms。改用 800D 开头的四窗另计，超时 28/214 → 2/242。12 窗前台结束和退出时逐张核对最新评分和修订，全部命中且两个队列均排空。当前直接注入内存，只验证界面合并。

  **[真实编辑和正式构建](../research/2026-12-30-gpui-focus.md#committed-ratings-and-ordinary-builds)。** 实际写入隔离旁车，分别持有 1、2、512 个回执，前台切到下一项后可直接唤醒，4、5、515 项评分在 14、18、435 ms 内交付，末项失败正常上报。此处控制收件端，实窗放大同时写入的结果另列。两次无额外路径的普通 Release 窗口均通过，预览回调最大 254.45、216.66 ms，退出租约及丢失事件为零。每版各一次，不能据此推断放大提速。

  **[拆分推迟交付耗时](../research/2026-12-30-gpui-focus.md#waiting-for-the-inbox-during-zoom)。** [先前的 1.886、3.513 ms](../research/2026-12-30-gpui-focus.md#the-second-hif-during-a-burst)未重现。四窗 36 轮注入中，最长一次 698.5 µs，等锁占 689.8 µs，选中路径检查和安排定时器各不超过 5.3、4.1 µs。生产端只比较新到路径的两对结果方向不一，撤回该试验。保留帧预算和现有锁，真实编辑出现持续超时再测。

  **[四张原图放大时写入 768 项评分](../research/2026-12-30-gpui-focus.md#rating-writes-in-the-zoom-window)。** 后台只改临时副本。较小实拍输入两窗在放大中分别合并 109、168 个回执，前台结束累计 304、323 个，最后交付为 3777、3574 ms。退出时逐张核对均为四星。较大输入一窗的首个回执在前台结束后才来，另一窗在任务返回前关闭，仅 130 张显示四星。保留未完成样本。回执可被新修订替换，不能用回执个数代替最终评分。

  **[编辑返回和短时关窗分测](../research/2026-12-30-gpui-focus.md#watching-the-edit-job-independently)。** 十张实拍持续放大，编辑在 4162 ms 返回，最后一个可见回执在 4165 ms 到达。前台在 7796 ms 结束，逐张核对 768 项均为四星且修订号非零，254 个有合并的间隔均未超预算。四张短测在 2130 ms 关窗，前台和关窗均只观测到 278 项，不能据此判断未观测部分的落盘结果。核对编辑完成时不要借用退出宽限期。

  **调整下一步。** 混跑时的预览超时已复算，见本节开头的分段结果。十张首轮 GFX 50S II 预览回调 966.67 ms，同版无编辑与有编辑分别 499.93 和 449.98 ms。短测 800D 预览 845.21 ms，其中像素处理 784.05 ms，未编辑组分别 746.49 和 690.26 ms。[复算同一批日志](../research/2026-12-30-gpui-focus.md#jpeg-work-during-the-two-slow-previews)，800D 的 Full 与底图重叠 582.60 ms，首个评分回执晚于预览。GFX 的 Full 均在底图后才启动，慢样本与其他缩略图仅重叠 9.85 ms。无共同成因，保留普通 Full 和缩略图准入。已记录解码、缩放、方向和转色，不再仅为这两份旧样本追加回放。独立正式版四图的[预览回调](../research/2026-12-30-gpui-focus.md#checking-the-ordinary-release-executable)最长 481.13 ms。保留旧版 HIF 视口 950 ms、新版约 900 ms 的慢样本。D850 开头四对中三对变慢，HIF 解码波动 415～950 ms。800D 开头两端都与标签重叠的一对视口 433.32 → 383.31 ms。按时序、来源和并发分组放行，停止无分组重复短测。

  **[已有绘制机会时交付焦点瓦片](../research/2026-12-30-gpui-focus.md#a-focus-tile-queued-before-layout)。** 普通通知先触发绘制时，GPUI 放大画面按序领取当前 Full 通道中已就绪的至多六条更新，不等待、不重复通知。隔离窗口的这次绘制从 0 块变为含中心的 5 块，余下两块按序接收。同一选择替换通道、空格键和错误结束均已验证。四个 60 Hz 实窗的 16 次输入顺序正确，尚未证明实际延迟稳定下降。[同一窗口补入标签](../research/2026-12-30-gpui-foreground.md#counting-ui-delivery-during-a-scan)时，首批已交付含选中图的 256 条，另有 257 条排队时焦点瓦片已可画。再补 255 条后全部 768 条变更和 7 块瓦片均交付。[60 Hz 实窗同时积压](../research/2026-12-30-gpui-focus.md#marks-and-tiles-in-the-same-window)已分别测到合并、图集同步插入和回收。GPU 完成与呈现另计，120 Hz 仍需实机。

  [选中图已应用相同修订](../research/2026-12-30-gpui-return.md#a-selected-photo-receiving-the-same-metadata-twice)时，稍后到达的重复标记不再额外通知。四项检查覆盖放大、批次先到的网格、失败和恢复、输入设置及可见进度，执行 0.14 秒。两次真实可见变化仍各自立即通知。尚需核对高峰积压时的交付顺序。

  **标记与标签积压。** [4,096 条更新](../research/2026-12-30-gpui-return.md#a-backlog-of-marks-and-tags)的首次处理从 4,096 条减至 256 条，调试环境单次耗时 8.96 → 0.61 ms。选中图、配置和进度优先。换图、修订替换、筛选、标签与排空已验证。跨批编辑的上限见下。

  **[普通标记和标签连续补入](../research/2026-12-30-gpui-foreground.md#repeated-changes-to-the-first-paths)。** 每批更新选中图和排序靠前的 255 个路径时，排序靠后的 255 条旧请求在第二批交付数从 0 提升到 255。选中项每次优先，其他老路径先于新路径，同路径的修订原位更新。两组共用原预算。选中项单条占满预算时，普通路径要等后续有余量的批次。11 项短测执行 0.30 秒，另测 512 条容量、515 条刷新全部完成。只改顺序可使用[三个过滤词](../PERF_E2E.md#网格与胶片栏快速检查)。

  **[标签复核遇到整批重试](../research/2026-12-30-gpui-foreground.md#the-current-photo-during-metadata-retries)。** 原先优先取标签只覆盖重试未占满的批次。4,096 个路径，末张在单图视图中选中，仅改标签或还要重试时均从第 64 批提前到首批。仍分 64 批，每批 64 条，每个路径只读一次。保留本批已取的可见和顺序摘要，不额外发起元数据读取。网格中滚出屏幕的选中项不提级。16 项定向检查执行 0.27 秒。这里只确认摘要批次顺序。焦点瓦片与普通通知同帧的检查见本节开头。

  **调整反压位置。** [GPUI 的共用事件线程](../../apps/desktop-gpui/src/app/services.rs)同时处理选中图、HEIF 和普通标记。[元数据状态](../../crates/oxy-core/src/resources/metadata.rs)只保留最新修订，不能靠重读完整还原被覆盖的状态和落盘失败。排除在收件端阻塞或丢弃尾部的方案。[GPUI 后台摘要已在申请时让行](../research/2026-12-30-gpui-return.md#pausing-idle-summary-reads-during-a-burst)。513 条重复标记时额外请求 32 → 0，余下一批时只唤醒一次并恢复 32 条。持续补入不延长本次等待。1,100 条路径离屏正序末张视口 44 → 63 ms，反序命中状态不同，未据此判断提速。

  **跨批上限的边界。** [批量评分](../../crates/oxy-core/src/metadata/service.rs)成功的路径逐个刷新，失败前的成功项也须发布。标签修改按批，扫描按目录，导入按根通知，不对所有来源套用逐路径限制。现有发布持生命周期锁，部分刷新还持路径或写入锁。若要硬上限，需先在可暂停的后台工作拿锁前预约，按 GPUI 消费、取消和退出归还，并保留前台通道。直接缩短共享通道或在事务中等待 UI 均排除。

  **[批量评分、旗标和颜色刷新已限流](../research/2026-12-30-gpui-delivery.md#holding-back-post-edit-refreshes)。** 只在写完后、取得路径锁前预约两批共 512 条，选中图和单张编辑独立。每次读和通知共用名额，按消费、覆盖和失效归还。暂停消费时实测 512 条普通项和 1 张选中图，前台能读取下一张。恢复后 515 项全部交付、最后失败仍上报，耗时 496 ms。持有未读结果退出也通过。此上限仅针对批量编辑来源，单个元数据值及其他来源的总字节另计。

  **[标记和标签的字节预算](../research/2026-12-30-gpui-delivery.md#byte-budgets-for-queued-marks-and-tags)。** 收件箱仅保留路径和展示、失效所需字段，选中图仍收完整投影。64 条长标签的保留量 534,784 → 267,136 字节。每轮两组各限 256 条或 128 KiB，超大单项独立通过。批量编辑刷新在路径锁前按 512 路径、256 KiB 预计投影准入。读后按该次最大投影修正，已在途项可超出。验证改短标签后唤醒、替换、取消、错误和退出。剩余工作集中到其他来源及交付前在途量，保留选中通道。

  **[摘要只移交可用标记和错误](../research/2026-12-30-gpui-delivery.md#filtering-the-summary-reply)。** 先前只在普通事件过滤 Loading，后台摘要仍把整批送回 UI。两处共用提取规则，32 条均为 Loading 时送回的标记数组容量为零。原始选择、申请和标签行保留。定向 13 项 0.37 秒。100 张实拍实窗两对热滚动 P95 均为 16.69 ms。首轮新版预热慢 1.53 秒，交换顺序未复现。日常运行 `summary_rows_`。

  **[仅按路径筛选不提级](../research/2026-12-30-gpui-delivery.md#filters-that-only-use-the-path)。** 96 张 JPEG 无选中、读取积压，切到仅视频时多发 32 → 0 条。扩展名无命中时同样让行，收到有效唤醒仍能继续 32 条。普通目录中依赖评分、颜色、旗标或标签的筛选保留即时读取。[图库索引已筛选](../research/2026-12-30-gpui-delivery.md#filters-applied-by-the-catalog)时，96 条命中无可见项，积压期间多发 32 → 0 条。选中项和可见项仍立即读取。

  **[重试和词表复用](../research/2026-12-30-gpui-delivery.md#reusing-a-vocabulary-between-batches)。** 同目录扫描后，重试第 70 项不会在后续 96 项里重复，后到的失败和编辑仍能单独再读。十万条合成关联、1,000 个标签，32 个后续批次中位数 60.160 → 0.167 ms。只复用同一只读连接上数据库未变时仍被持有的词表和排序索引，路径关联与内嵌版本照读。首批和写入后约 61 ms。持续写入期间未消除整库统计，不据此放行实窗或放大。

  **[扫描期间复用词表](../research/2026-12-30-gpui-foreground.md#reading-summaries-during-a-tag-scan)。** 每批先提交一条非空内嵌观察值，后续 32 批的中位耗时两次分别从 60.382、60.599 ms 降至 0.178、0.174 ms。词表修订号仅跟随标签定义和有效关联，单独调整排序或使用时间也会失效。初始化十万条关联一慢一快，写入开销待确认。当时冷读与调整实际关联后仍需约 61 ms。手工加减单个标签的后续验证见下项，放大和实窗门槛不变。

  **[手工加减单个标签](../research/2026-12-30-gpui-foreground.md#one-tag-edited-between-grid-batches)。** 旧词表仍在且同一事务两端修订完全匹配时，只在摘要的同一快照重读该标签的有效计数和最近使用时间。十万关联、1,000 标签，Release 连续 12 对，32 张摘要中位数 27.339 → 0.403 ms，读者持有的旧值和完整重算逐项核对。高负载复算另 12 对中位数 35.595 → 0.451 ms，保留完整重算首次 149.368 ms。非受控写入后仍需 28.815 ms。全表顺序扫描在按标签连续和单标签占 90% 两组各 12 对均变慢，停止该方向。没有改变事务、镜像写入或多标签扫描策略。

  **[计费延续到读取结束](../research/2026-12-30-gpui-foreground.md#xmp-held-by-active-readers)。** 后台线程已领取 262,145 字节 XMP、空队列仍允许继续预热的用例已复现。现等读者释放再唤醒，关停无需等待仍在读取的路径。超限只推迟普通预热，单条、正在准备的读取和优先任务可超出预算。100 张不同实拍各一份同样大小的 XMP，60 Hz 两版活动窗口都完成 100 条摘要和缩略图，热滚动 P95 均 16.68 ms，零重复和残余租约。旧版运行时还有编译负载，不比较预热速度或进程峰值。

  **初版[大 XMP 进入队列后的批内让行](../research/2026-12-30-gpui-foreground.md#xmp-buffers-in-the-reader-queue)。** 只限普通顺序预热。排队的 sidecar 和内嵌包按缓冲容量统计，超过 256 KiB 在下一条前停，未提交后缀可续读。当时单条可超限，活动读取、可见、选中、筛选和混有重试或编辑的批次另计。活动读取现已计入，见上项。隔离实盘 262,145 字节单项足以让行，合并不重复计费，出队与切目录唤醒。100 张实拍各带同等大小 XMP，两版均完成且无重复或泄漏。窗口均未激活，不作 60 Hz 验收。

  **[顺序摘要预热已限流](../research/2026-12-30-gpui-delivery.md#summary-reads-awaiting-a-worker)。** 初始 Loading 不进入待合并收件箱，普通工人被慢读取占用时仍可能持续排队。每批后检查 Core 等待读取的路径，超过 32 条就暂停下一批，回落或切目录在锁外唤醒。仅这一来源连续提交时最多排队两批共 64 项。选中、可见、筛选、重试和已提交编辑仍可继续。实测挡住工人后 64 条返回 Loading，切换范围撤掉 32 条，补满后选中详情仍先返回。旧等待失效与无消费者恢复均已验证。其他来源与单条字节另计。 一对百张实拍窗口均走完摘要和缩略图，热滚动 P95 均 16.69 ms，无重复请求。

  [已显影 RAW 的焦点交付](../research/2026-12-30-gpui-return.md#focus-on-a-cached-sensor-result)在首块前核对居中 100% 目标。显影首访、普通缓存、缓存放大各 48 块逐字节一致，居中时首块命中焦点。四对首块到焦点均缩短，输入到视口有一次增加 50 ms，排序前已多等 59 ms。另一次在首张倍率变为 1.616 时中止，尚未请求 Full。保留失败，整体放大时延未放行。

  [独立播放遮挡网格](../research/2026-12-30-gpui-cancel.md#thumbnails-behind-a-standalone-player)时，选中项和原视口的缩略图回调仍合并、补位，额外通知从两次降到零。退出播放与图库视频胶片栏按可见性刷新。
  [独立播放时迟到的缩放提示和底图](../research/2026-12-30-gpui-delivery.md#photo-delivery-behind-a-standalone-video)继续合并，额外通知 1 → 0。Esc 后恢复照片和倍率，保留图库视频、失败及 Full 完成的通知。仅验证状态与通知，播放帧率待混合负载复核。
  [独立播放器后的元数据](../research/2026-12-30-browse-pressure.md#metadata-behind-a-standalone-player)仍更新评分、摘要和选中版本，两次回调的重绘通知从 2 降到 0。退出时刷新一次，图库视频仍允许元数据刷新。6 项检查复用构建后执行 0.62 秒。
  [GPUI 同帧图像通知合并](../research/2026-12-29-grid-work.md#gpui-image-notifications-between-renders)保留首次立即通知，后续像素仍立即接收。三轮五张 HIF 和 RAW 的通知从 55/57/57 降至 23/20/21，绘制次数接近，未证明帧率改善。
  [Core 初始通知](../research/2026-12-29-grid-work.md#initial-preview-events)每个新任务只发一次 Loading，保留加入已有任务和命中缓存时的补发。WebView 五张实拍无错误，已有底图响应最长仍需 154 ms。
- [ ] 测量从结果合并到纹理上传的耗时。普通结果合并按刷新周期的约 10% 让行。回收先与 5% 对照，实测持续超出才试验分批。按 60/120 Hz 分测。时间用尽就让出下一帧，不能将已有可画的主图卡在普通任务后。60 Hz 现已对普通标记与标签生效。缩略图、主图插入和回收单独量测，120 Hz 实机待测。

  **[macOS Metal 图集计时，半完成](../research/2026-12-30-gpui-focus.md#foreground-results-at-60-hz)。** 以 D850 开头的窗口，回收峰值 0.249 / 0.098 ms，维持立即释放。按绘制合计，适屏图写入最高 7.408 / 10.857 ms，瓦片最高 10.443 / 13.547 ms。焦点最后一块从合并到同步写入最多 22.125 / 25.653 ms，不能据此判定 GPU 完成或屏幕呈现。另测的 Metal 呈现与本批图集写入不在同一次回放，禁止拼接推算。保留选中图片优先。另有一次租约宽限期内合并 12.124 ms，含缩略图回调 8.833 ms，和前台放大分列。Windows 接续按其图集实现、实际呈现及刷新率分开核对。
- [x] 切目录先推进代次、撤销旧订阅、取消任务并隔离旧集合。对允许分批回收的纹理及 Blob URL 限时分批释放，原生租约按原时机移交或释放。限制等待回收的总字节，内存压力和退出时优先排空。检查连续切换 20 个目录后占用回落。
  [WebKit 两次各切换 20 个目录](../research/2026-12-29-grid-work.md#web-content-memory-over-twenty-switches)，从 269 张切到每目录 96 张，内容进程 RSS 回落约 82 MiB，第 10 和第 20 次接近。清空后图片归零，进程未马上归还全部内存。[GPUI 纹理回收](../research/2026-12-28-browse-work.md#offscreen-texture-costs)实测未超配额，保留即时释放，不新增纹理积压。驱动实际回收时刻未测。
- [x] Tauri 在[预热器](../../apps/desktop/src/components/loupe/BackgroundPreviewPreloader.tsx)、[主列表](../../apps/desktop/src/App.tsx)和 [XMP 预热](../../apps/desktop/src/lib/hooks/useSidecarMetadata.ts)按页追加候选与去重键，避免每次从头扫描。查询、顺序、源版本或目录变化时按范围重建。GPUI 将多条筛选结果合并更新，保持滚动锚点和选择。
[WebView 分批撤销旧 Blob URL](../research/2026-12-29-grid-work.md#retiring-webview-folder-urls)已保留。3,300 张离屏模拟前台切换从 8/7/7 降至 2/3/2 ms，代价是最长 576 ms 才排空。后台降频超时已修复。[前台 WKWebView](../research/2026-12-29-grid-work.md#foreground-frame-after-retiring-urls) 逐帧复查后将上限从 32 降到 16 MiB。1,614 个地址三轮首帧间隔从 23 降至 17 ms，切换同步段仍为 2 ms，1,076 个时同步段从 1 增至 1～2 ms。未含网格绘制和原生传输。

[热缩略图重新挂载](../research/2026-12-29-grid-work.md#query-subscriptions-during-warm-remounts)时跳过两个停用的查询。WebKit 30 次跳转新增订阅从 2,400 降到 0，仍核对投影与释放。100 张实拍 JPEG 热跳转均零请求，最长间隔 69 → 56 ms，仍超 50 ms。

[切目录的超时帧计数](../research/2026-12-29-grid-work.md#folder-callback-thresholds)随原场景采集。实机 60 Hz，30 张 JPEG 热跳转没有超过两帧的间隔。连续切目录 163 个间隔里 5 次超过两帧，其中 1 次达到 70 ms。清理最长 3 ms，仍需归因。已记录最长间隔的起止时刻，复测 174 个间隔，最长 36 ms，位于首屏返回与 40 个预览入队期间。

- [x] 验收首次、热滚动和大批缓存同时命中时的帧间隔、主线程最长工作、回收积压峰值。重复切目录不得残留旧图、失效 URL 或租约，保留单项删除和撤销的局部失效语义。

  [GPUI 从初次回调统计到预热完成](../research/2026-12-29-gpui-window.md#grid-loading-and-folder-retirement)，36 张实拍 JPEG 和 96 张 PNG 的最长回调间隔 23.59、23.68 ms，期间缩略图回复分别只占 24、46 µs。两组热滚动 100 个间隔，最长 16.69、16.74 ms，零重复请求，退出无租约。切目录在真正清理前取弱引用，20 次共检查 1,125 张旧图，其中 8 张在发出打开请求后到达。同步清理最长 123 µs，清理后旧图强引用峰值为零。[隔离配置重启](../research/2026-12-29-gpui-window.md#disk-hits-after-a-fresh-process)后三轮各 36/36 命中，预热 209～215 ms，预热间隔最长 25.30 ms，最长间隔内每轮均无缩略图回复。单项删除保留已选纹理与视口，撤销保留其余删除与筛选的回归通过。[三组独立进程的主线程 CPU](../research/2026-12-29-gpui-window.md#main-thread-cpu-between-callbacks)按相邻回调计，冷加载、全命中和热滚动的单间隔峰值为 3.88、5.11、6.64 ms。启动到首次回调另计 74.77～87.98 ms CPU。此处验收范围为 60 Hz 的 GPUI 与已有 WebView 抽查。不能据此拆出框架内单个任务或屏幕呈现时刻。120 Hz 仍待实机。

  [WebView 冷加载与热跳转](../research/2026-12-29-grid-work.md#frame-gaps-during-cold-and-retained-browsing)覆盖 30 张相机 JPEG、96 和 1,100 张 PNG，热跳转最长回调间隔 19/25/30 ms，零重复请求。切目录 20 次后无旧图、待撤销 URL 和租约，最长同步清理 6 ms，切换间隔 P95 36 ms。主线程其他工作和冷加载最长 79 ms 间隔尚未归因。

## 六、阶段 3 · 让预读服务于下一次放大

入口为 [GPUI 邻图任务](../../apps/desktop-gpui/src/app/services.rs)、[预览缓存](../../apps/desktop-gpui/src/loupe/warm.rs)、[Tauri 邻图预解码](../../apps/desktop/src/components/loupe/LoupePredecoder.tsx)和 [Core 前台保护](../../crates/oxy-core/src/jobs/foreground.rs)。

### 3.1 先把不可能用上的请求挡在解码之前

[GPUI 邻图临时回复后的订阅](../research/2026-12-29-gpui-handoff.md#an-interim-raw-neighbor)保留到切图或停止预读。2043.ARW 的同源订阅从 2 降至 1，另一请求在原代次收到 7952 × 5304 传感器画面。未证明原生显影能提前归还槽位。

[RAW 升级与退出](../research/2026-12-29-gpui-handoff.md#leases-during-a-raw-upgrade)已修复两处无效租约。Full 查询跳过未达标的临时图，保留其他查看者的租约和 Preview 底图。单张 ARW 退出时 UI 租约 1 → 0，JPEG 切到 ARW 和四张混合格式均为 2 → 0，读取租约均为 0。锁屏中断的实窗对照单列。六组离屏检查保留 3 秒退出上限，不计入实窗时延。

- [GPUI 转到正在生成瓦片的 JPEG](../research/2026-12-29-gpui-window.md#switching-during-jpeg-tile-conversion)只让已解码的最近邻在紧接着的同图选择中完成转换。Full 不等待。三对十张实窗的第五张命中 0/3 → 3/3，焦点 483/483/516 → 50/50/50 ms。每版 30 次放大，已有底图响应 P95 均为 16.6 ms，全部焦点 P50/P95 为 425/950 → 317/933 ms。进程峰值中位数增加 8 MiB。已测继续切图、换源、预算不足和清空缓存。

- [GPUI 改变预读张数](../research/2026-12-29-grid-work.md#stopping-prefetch-with-a-selected-consumer)撤回旧邻图的 Core 请求、阻止下一条邻图详情读取。已由当前 Full 接管的 JPEG 可以交付一次，切图或清缓存仍会失效。六对双图实窗，旧版接管 3 次、新版 2 次，第二张响应 16.58～16.67 ms，未证明命中率相同。独立视频期间收到 HIF 和详情的回复时，回到照片后才发新一批邻图，确认复用原瓦片。

- [GPUI 各格式邻图读取后复核](../research/2026-12-29-grid-work.md#checking-every-neighbor-after-the-read)补齐最近的 RAW、TIFF、HEIF、PNG 和 WebP。多占用 1 字节或代次失效时不再进入预解码。JPEG、ARW、HIF 和返回 JPEG 各两对实窗，已有底图的 12 次响应回调为 16.49～16.64 ms。新版首张无底图时为 179.01 和 246.82 ms，未通过整体放大验收。

- [GPUI 共享余额和近期预览写入](../research/2026-12-29-grid-work.md#rechecking-the-shared-preview-budget)在读取最近 JPEG 后再次复核余额。适屏帧正好占完余量时允许解码，多 1 字节时跳过。切到网格新选择或图库视频后，旧适屏帧不能再写入，已缓存访问记录和邻图代次保留。三张实拍中第二张确认接管前一张的在途邻图，退出时读取与租约归零。

- [GPUI 快速折返](../research/2026-12-29-grid-work.md#a-returning-jpeg-claimant)时，前一位接收者退出且解码尚未交付，新选择可重新核对并接手同一 JPEG。受控测试确认只交付一次。WebView [重获资源](../research/2026-12-29-loupe-pan.md#reacquiring-a-full-neighbor)后继续核对来源与有效期，短测 25 个平移检查通过。

[GPUI 迟到缩略图](../research/2026-12-29-grid-work.md#a-thumbnail-arriving-after-selection)保留邻图已解码提示，到缩略图可绘制时才消费。Canon R6 六组离屏配对，Full 请求间隔中位数 193 → 28 ms，焦点和视口 215 → 69 ms。无底图时首次响应 28.16 → 28.29 ms，新版有一次 33.60 ms。[正式窗口三组配对](../research/2026-12-29-grid-work.md#thumbnail-handoff-in-the-window)中响应仍约 33 ms，焦点与视口 183～200 → 50 ms。

[缩略图首帧复查](../research/2026-12-29-grid-work.md#checking-a-neighbor-at-the-first-frame)覆盖邻图刚完成转换、仍在计算摘要的时序。受控离屏回放中，命中时焦点和视口从 212～221 ms 降至 51～73 ms，两边各有一次提前取消仍需约 350 ms。无额外重绘，未改变正常放大准入。

[GPUI 实际取用的预解码像素](../research/2026-12-29-grid-work.md#attributing-a-consumed-neighbor)按进程和选择编号去重。第五张立即放大时六次有四次确认命中，焦点清晰 73～75 ms，其余两次 346～354 ms。只按解码返回计数会多算一次。[原图退出租约](../research/2026-12-29-grid-work.md#closing-a-cancelled-original-before-projection)在投影前取消或源版本不符时释放未交付的独占地址，最初 11 个离屏进程均归零。后续发现[写入投影期间取消](../research/2026-12-29-grid-work.md#cancellation-during-the-projection-write)仍可残留一个租约，现已在发布前复查，回归覆盖取消后从持久化记录恢复新地址。修复后六次五张选片均归零。允许前一次选图的邻图解码继续到 Full 启动的试验增加了 CPU 和内存成本，已撤回。

- [x] 保留用户设置的 0～20 张上限和默认 2 张。0 关闭推测性邻图预解码，仍允许当前图正常加载。尊重筛选顺序、折叠连拍、目录边界和视频跳过规则。
- [x] GPUI 目前取到 Full 投影后才检查邻图像素能否放入缓存。在提交前用已有尺寸、格式、可用预算预判，结果返回后再按真实尺寸复核。未知成本时仅允许低成本探测或缓存命中，不为预估额外扫目录。
- [x] 两端先查是否已有满足目标的近期预览、在途生产或可恢复产物。资源不足先放弃推测性工作，保护当前图和最近实际查看的照片。避免在持锁时读取、计算摘要或释放大块像素。

[普通邻图预算短测](../research/2026-12-29-loupe-pan.md#ordinary-full-under-pixel-pressure)使用 Canon EOS R6 原图。只剩 64 MiB 时，已知尺寸的 JPEG 省去原图申请，未知尺寸的资源返回后省去续租。解除保护后再次预读成功。RAW 按实际返回尺寸判断。两端沿用 Core 的恢复和在途合并，适屏像素不能充当 Full 细节。仍需按 3.2 单独验证持续负载和窗口时延。

[WebView 普通邻图折返](../research/2026-12-29-loupe-pan.md#retained-full-neighbors)在已解码像素与缓存租约都在时复用。离屏 WebKit 模拟桥接，重复预读请求和续租各从 2 次减至 1 次，失效后重新加载并释放。选中仍提交 Full，窗口放大待测。[已选原图再成为邻图](../research/2026-12-29-loupe-pan.md#a-selected-full-becoming-a-neighbor)也可复用。WebKit 模拟桥接的两次消费者共申请和续租各一次，清空后像素和持有者归零。

### 3.2 分三次独立试验

[松下 HSP 分带交接](../research/2026-12-30-gpui-hlg.md#leaving-the-hsp-before-jpeg-encoding)保留同一写锁和转换额度。HEIF 可接管下一批并行绘制，取消的前台 HSP 在解码后、每批绘制后及编码前检查。取消的邻图只有在精确匹配的接收者已登记又离开时才中止绘制。三张小 JPEG → S5 → 另一张 S5 的 80 ms 快切实窗中，旧邻图取消后占用 793/785 → 178/198 ms，末图视口清晰 1433/1417 → 817/817 ms。正常停下放大时仍可接手私有 JPEG。未扩线程或硬预算。

[Canon HDR PQ 全尺寸网格](../research/2026-12-29-native-browse.md#returning-the-canon-hdr-slot-before-geometry)在编码后、源几何复核前归还唯一显影许可。阻塞复核时前台试取从失败变为成功，取消后重试重新解码。缩略图和预览也提前归还各自的许可，包含 Nikon HLG。两张实拍 CR3 的原生细节和预览预算均通过，首次预览最慢 91.93 ms。

[当前 Full 接手 JPEG 后借用空闲辅助槽](../research/2026-12-29-native-browse.md#when-a-selected-zoom-joins-the-jpeg-decoder)。四张带扫描离屏三对，A7R IIIA 视口清晰 406～411 → 274～307 ms。30 张混合带扫描每版 90 次，已有底图响应 P95 从 28.35 降到 26.87 ms，视口清晰 P95 从 784.31 降到 779.37 ms，就绪 13 → 12。只有一轮索尼接手明显加快。最慢 RAW 增加 104 ms，Core 排队 37 µs，工作线程 996 ms。保留仅在转换前验证当前居中放大且槽位空闲时借用的条件，未扩大预读。

[按选择定位 JPEG 接手](../research/2026-12-29-gpui-handoff.md#timing-the-consumer-of-a-live-jpeg)。同一会话内必须同时有生产端和接收端标记，单列预读发起方、顺序和完整解码时长，接收端等待另计。旧窗口和离屏共 360 次放大复算，22 次交接均匹配，其余字段一致。

[提前保留最近 JPEG 邻图的转换槽](../research/2026-12-29-gpui-handoff.md#rejected-reservation-before-jpeg-decode)另做六对实窗。放大前就绪 3/60 → 10/60，但第 3 张交接不稳定，焦点和视口 P95 从 733 升至 750 ms。试验已撤回。

[RAW 显影排队](../research/2026-12-29-loupe-pan.md#two-raw-files-waiting-for-one-sensor-slot)保留一个名额，释放后先处理已排队的当前图。三组对照中，旧版有一次后台先完成，当前图耗时 2,648 → 1,503 ms。不能中断已经运行的原生解码，持续前台压力下后台进度另验。

[WebView 放大时第二张邻图晚一帧](../research/2026-12-29-loupe-pan.md#second-neighbor-after-a-zoom-frame)已撤回。三轮各 30 张 RAW，普通邻图开工 106 → 87，已证实供选中画面使用 77 → 74，放大前就绪 46 → 41，有底图时响应 P95 从 113 增至 126 ms。离线报告按作业核对取消、显示与缓存写入。

[GPUI 在途 JPEG 解码接管](../research/2026-12-29-grid-work.md#selecting-a-jpeg-during-neighbor-decode)确认前次邻图与同图新 Full 的转换重叠了 41～81 ms。选中图独立验证投影和字节后，直接接管仍在运行的转换。三轮各 30 张不同照片，5 次接管的焦点清晰时间提前 154～222 ms。放大前 Full 就绪 12/90 → 13/90，已有底图的响应 P95 为 26.03 → 28.40 ms。第三轮两次超两帧，短回放和正式窗口未复现。双图正式窗口三组中有两组接管，清晰时间分别提前 100 和 67 ms。未证明其他来源的邻图无竞争。

[放大后等待帧回调再预读](../research/2026-12-29-grid-work.md#starting-neighbors-after-a-zoomed-frame)的两个 GPUI 试验均已撤回。延后全部申请时，六对实拍回放的第五张响应均变慢。只延后解码时，过期转换总时长从 2812 ms 降至 13 ms，保住了 Core 命中，但四对的第五张响应仍均变慢。未用 CPU 收益抵消放大回退。

以下试验共用阶段 0.3 的邻图决策入口。宿主只报告事件和执行结果。每次只增加该试验用到的状态，回退时一并删除无用状态。

| 试验 | 触发和操作 | 退出或回退 |
|---|---|---|
| A · 适屏邻图 | 当前清晰底图出现且当前 Full 有保障后，在空余资源内只试读顺序方向下一张。复用可用机内预览或已有产物，HEIF 保留仅预读匹配缓存的限制 | 当前图放大、反向、预算不足或与当前图争抢解码时撤回。不能生成独立低成本底图的格式沿用现有路径 |
| B · 连续检查焦点 | 一次主动放大就保护下一次选择的 Full。近期连续多张放大时，允许一张邻图提前准备原始细节。A/B 反复比较优先保留两张已看过的画面 | 连续数张未放大、跳转目录或压力升高后收缩。只用会话内计数，不保存浏览历史或自动改变倍率 |
| C · 快速略过 | 仅在 A/B 仍有昂贵浪费时试验。初始候选为连续三次同方向切图、间隔均小于 120 ms，且近期无放大。最多暂缓 80 ms 尚未启动的昂贵显影。保留当前底图、版本验证、缓存命中和廉价 Full | 放大、焦点检查、停止、反向或明确定位立即解除等待。已有工作不反复重启。如果最后一张清晰变慢，撤掉 C，保留 A/B 的独立收益 |

- [x] 对照当前策略、A、A+B、A+B+C。固定用户设置和内存预算，单列放大前就绪率、首次突然放大、最后一张放大和最近两张往返命中。逐项保留通过放行条件的策略。

  [GPUI 实窗四组对照](../research/2026-12-29-gpui-window.md#directional-predecode-with-real-zoom-input)共 48 个隔离会话。JPEG 走现有直接交付，每组 30 次放大，就绪 4、6、5、3 次。A 的过期转换减少，焦点中位数却从 167 增到 267 ms，B 的接管收益不能稳定复现。两张折返各组适屏命中均为 6/6，Full 就绪 3/6。C 由真实选片间隔和方向触发，快速 HIF 后立即放大时原生启动 21 → 13 次，但停下约 150 ms 再放大时，两轮末张焦点从 17 增到 67、83 ms。三项均不采用。保留默认两张与当前 Full 原启动时机。此项结论限 GPUI JPEG 和 HIF，未另造 RAW 适屏生产路径。

- [x] **同次选择的本机准入。** 当前图和邻图共用解码资源时，先证明同次选择内邻图不会推迟当前 Full。若原生调用不能抢占且没有空余能力，就等当前工作完成。不得靠增加工作线程、扩大硬预算来掩盖竞争。

  **跨选择的原要求受原生后端限制，条件具备后重开。** 不承诺下一次换图零等待。已进入的不同 RAW 同步调用不可抢占，实测等待 836.878 ms。禁用预读只把同一调用移到之后的选中请求，仍等 1,035.676 ms，且失去慢切接手。两种限制均撤回。当前停止调整距离和预读数量，保留前台优先。后端支持中断或可用许可条件改变时，重新执行 80 ms 和 500 ms 三张 JPEG → 2043 → 2044，分别验收等待和接手。Windows 分后端接续。

  **[同次选择的 GPUI 准入顺序已验](../research/2026-12-30-gpui-return.md#admission-after-the-current-full)。** 158 份去重旧日志中 551 次邻图申请均在当前 Full 合并后，间隔 25～7,822 µs，514 次有工作线程启动。补充样本中 84 次没有合并事件，保留缺项。为小尺寸 JPEG、PNG、WebP 单记 `OriginalAsFull`，实拍首个申请晚 238 µs，后两张均命中。切换到另一张后的余时单独验收，不能用同一选择内的顺序证明没有等待。

  **已缓存 RAW 的折返。** [显影 JPEG 正在预解码](../research/2026-12-30-gpui-return.md#joining-a-developed-jpeg-on-the-way-back)时，核对投影、源版本、原生细节、几何和压缩字节后只交付一次。两对命中时末张视口清晰 316 → 166、315 → 181 ms。反序一对新版未启动预解码，正常读取用 299 ms，保留未命中。不同文件的不可抢占调用另测许可等待。

  **不同图的显影许可。** [阻塞映射与替换来源](../research/2026-12-30-gpui-return.md#opening-a-raw-before-taking-the-sensor-permit)已验证。旧邻图等待映射时，前台首次申请许可从失败变为成功，取消后不进入原生解码。旧任务还会在原生返回后收尾，已有一例结束时间晚于下一张首解码 1,045 µs。已改为记录首次申请、取得和归还后的时间。只把申请到取得计入等待，区分后端回退与发布。

  **[限制远邻 RAW 的方案已撤回](../research/2026-12-30-gpui-return.md#rejecting-a-limit-on-distant-raw-files)。** 三张小 JPEG → 2043.ARW → 2044.ARW，每张停留约 80 ms，最后一张立即放大。原版由第二顺位启动显影，限制后改由最近邻启动，末张申请到解码仍等 915～1,037 ms。保留两张预读和正常 Full 的启动时机。切换后已进入不可抢占调用的等待单独记录。

  **[跨选择的 RAW 许可等待已直接测量](../research/2026-12-30-gpui-return.md#waiting-for-the-raw-sensor-permit-across-selections)。** 三张小 JPEG → 2043.ARW → 2044.ARW。80 ms 快切，末张等唯一许可 836.878 ms。全部 RAW 邻图只读缓存时，仍由第四张选中请求启动显影，末张改等 1,035.676 ms。500 ms 对照中失去接手，视口清晰 747 → 1,276 ms。撤回试验。维持原生单槽、当前 Full 立即启动和同源接手。当前约束下无法保证后续每一张均无等待。若原生调用可安全提前释放或取消再重开，Windows 单列。

  **[同一张 RAW 的两次预读接续](../research/2026-12-30-gpui-return.md#one-development-for-two-consecutive-neighbors)，平台半完成。** GPUI 离屏 500 ms 切换，2043.ARW 从第二顺位变为最近邻。以它为终点的两对显影均从三次降为一次，视口清晰 1,444 → 263、1,517 → 261 ms。继续切到 2044.ARW 时三对中第一对末张视口清晰慢 30 ms，另两对均快约 200 ms。只允许已登记且匹配的后台 RAW 终态接收，前台优先。没有增加许可或设置延迟。[Windows WIC](../research/2026-12-30-windows-browse.md#wic-显影中折返) 已验证连续两次预读复用同次显影。LibRaw 待接续。

  [松下 S5 的两项定序检查](../research/2026-12-30-gpui-warm.md#waiting-for-the-imageio-writer)保留原两槽和 256 MiB 上限。映射与缩略图的预约可以和另一张 S5 Full 并存，后台 Full 遇到忙写锁时让出转换额度。已进入 ImageIO 的调用仍需等返回。

  [JPEG 主图生成缩略图](../research/2026-12-30-browse-pressure.md#releasing-jpeg-decode-space-before-publication)在注册表发布时保留原文件、成品、16 MiB 余量和原槽位。DSCF1025.JPG 预约 117,293,802 → 20,216,856 字节，可容下 D850 的下一块。两对三张实窗中转换许可没有重叠，已有底图时放大响应 16.64～16.69 ms。该结果只能证明预算冲突已消除，不能推断普遍提速。

  [大 TIFF 缩略图已编码待发布](../research/2026-12-30-gpui-neighbors.md#conversion-space-while-publishing-a-thumbnail)时仅扣住源映射和成品字节，保留原槽。实拍验证 D850 缩略图发布与 Z6 主图直读原先合计超出 256 MiB 上限 11,590,400 字节，现在可以并存。两槽都在使用或仍在转换的竞争仍待验证。合并版两张 TIFF 实窗横移 1024 像素再折返，四次视口回调 16.64～16.71 ms，首张无底图响应约 212 ms。

  [大幅 TIFF 写临时文件](../research/2026-12-30-gpui-cancel.md#staging-a-large-tiff)时只在实际转换阶段占用额度。用缓存锁挡住 D850 邻图申请磁盘租约，Z6 预览第一次准入由失败变为通过。运行中的原生转换仍不能抢占。

  [同一来源放锁唤醒](../research/2026-12-29-gpui-fit-input.md#waiting-for-the-same-source)三组交替对照中，9 次交接从 18.15～33.70 ms 降到 5～11 µs，获锁后复核取消。[HIF 稳定期与缓存写入许可等待](../research/2026-12-29-gpui-fit-input.md#cancelling-a-completed-heif-session)在切图时可唤醒，三次后续 RAW 排队 14,349/27/25 → 31/33/28 µs。已开始的原生工作保留许可至返回，其他格式和混合负载仍待验证。

  [RAW 邻图持有机内图提取锁时切图](../research/2026-12-29-gpui-pressure.md#cancelling-a-raw-neighbor-during-lookup)，磁盘查询未命中后先复核取消。空文件和 2043.ARW 对照中，取消后启动提取均为 1 → 0，同一路径的新预览仍返回 1616 × 1080 的机内图。未中断执行中的原生调用。

  [RAW 等待缓存租约](../research/2026-12-29-native-browse.md#staging-before-the-raw-sensor-permit)时不占唯一显影许可。复现缓存独占锁阻塞后台预读，前台首次申请由失败变为成功。两组 JPEG → ARW 离屏对照均只显影一次。未限制已启动且不可抢占的显影，未证明对所有格式和时序无影响。

[WebView 连续选片复用](../research/2026-12-28-browse-work.md#retaining-a-browser-decode-on-a-ready-step)已覆盖 A 切到已就绪的 B 时，保留同一张 C 的浏览器解码。隔离 WebKit 回放中 C 的提交和解码调用均从两次降至一次。[解锁后三组九张短对照](../research/2026-12-28-browse-work.md#window-handoff-check)的预读提交从 28 次降至 25 次，两个版本都出现了 Full 已就绪但等待超过 200 ms，未证明时延改善。[预读画布试验](../research/2026-12-28-browse-work.md#first-draw-of-a-decoded-photo)出现下一张等待变长，未采用。

## 七、阶段 4 · 控制内存峰值和后台竞争

[JPEG 缩略图按行缩放](../research/2026-12-29-grid-work.md#scanline-jpeg-thumbnails)在 1456 × 1092 样本中将中间像素从 8.53 MiB 降至 17.1 KiB，权重表另计。100 张实拍逐字节一致。GPUI 两组 30 张累计缩放 107～147 → 35～36 ms，WebView 一组 101 次为 391 → 138 ms，热滚动均无重复请求。WebView 长滚动受锁屏节流超时。整目录排空与窗口时延收益未证实。

### 4.1 像素与内存

[重置单图和关窗](../research/2026-12-31-gpui-revisions.md#pending-full-tiles)先关闭旧 Full 通道并释放尚未合并的瓦片。队列上限仍为 24 MiB。[快速切图](../research/2026-12-31-gpui-revisions.md#rapid-selection)后 RX0 II 同尺寸一对视口回调 366.52 → 333.19 ms，解码本身相差 31.684 ms。反向一对高度不同，均为 316.51 ms。两轮新版进程峰值均更高，不据此认定放大或内存改善。

[邻图解码接手前的字节比对](../research/2026-12-30-gpui-browse-checks.md#leaving-during-an-input-comparison)在开始前和每段最多 1 MiB 后复核取消。同一不可变分配免遍历。2,097,153 字节的两份输入在首段后切图时，各跳过 1,048,577 字节。D850 实窗有成功接手，也有前台解码和分带直读，不能据此推断 RSS 或放大提速。24 MiB 队列上限不变。

[TIFF 换色试验保留](../research/2026-12-30-gpui-return.md#packing-a-nikon-strip-during-its-first-pass)。D850 带 ICC、Z6 无 ICC，共 69,778,176 像素逐块一致，两张 Metal 采样误差均为零。D850 六次条带工作时间均缩短，Z6 一次变慢。两对实窗峰值 RSS 上升，不能据此认定内存下降。

[移除成功后回收 CPU 像素](../research/2026-12-29-gpui-pressure.md#releasing-hidden-photos-after-successful-removal)。只在当前会话确认移出隐藏路径时复用回调，撤销仍在计算摘要的邻图写入及撤销期内重开产生的近期写回。保留已借出的预览和其他路径。尼康 Z50 适屏图 33,558,528 → 0 字节，测量范围为近期缓存。样片始终保留。

[末块发送时整图与复制瓦片的共存下界](../research/2026-12-29-gpui-fit-input.md#pixels-held-at-the-last-tile-send)用原日志即可复算。60 次 JPEG 有 8 次交付发生在两帧之间，六轮各自峰值均约 402 MiB。两次混合回放每轮可复算 4/5 张，2043.ARW 均约 321.8 MiB。预制瓦片、分页、原生 HIF 和缺记录的选择不计。不能推断解码器内部缓冲和 RSS。

[近期适屏缓存](../research/2026-12-29-gpui-pressure.md#packing-fit-while-the-selection-can-change)每处理至多 1 MiB 输入复核选片、压力和预算。4096 × 2732 实拍像素在处理首块后模拟撤销，中位耗时从 17.41 降至 0.030 ms。透明像素保留原始色值。GPUI 离屏两版各 30 次，打包 P95 从 20.18 降至 2.11 ms，放大时各有 3 次就绪。进程峰值约 1,540 MiB。适屏解包另测略慢，保留原实现。

[邻图已准备像素但仍在计算摘要](../research/2026-12-29-gpui-pressure.md#a-neighbor-finishing-its-digest-after-full)时，选中 Full 命中或改为本地解码均会撤销同图的迟到写入。过期 A 不能影响 A → B → A 后的新 A。7952 × 5304 RGBA 实拍缓冲在固定时序下的邻图额外保留量从约 161 MiB 降至 0，未测发生频率和进程峰值。

[网格覆盖照片时的适屏纹理](../research/2026-12-29-gpui-pressure.md#the-fit-texture-behind-the-grid)纳入原有严重压力检查。Metal 离屏使用临时 JPEG，告警时仍占 15,859,712 字节，严重压力后映射从同样大小变为 0，回到大图保持 0。原有 5 块 Full、选择和 CPU 画面均保留。独立视频共用检查入口，尚未单独注入压力。

[严重压力下首次回收后换网格选中图](../research/2026-12-29-gpui-pressure.md#grid-selection-after-the-first-trim)会让邻图线程复查受保护的预览。三对实拍均将旧比较图的 67,117,056 字节释放，已借出的图仍可读取。仅观察 CPU 缓存，未测系统实际内存压力。

[GPUI 最近邻读取途中遇到严重压力](../research/2026-12-29-gpui-pressure.md#pressure-during-a-neighbor-read)时复核 128 MiB 上限。三对实拍离屏回放中，首块后触发时复制量从 24,226,941 降到 1,048,576 字节。读完后触发时，三次均免去 339～362 ms 的无效解码。限内 Canon 两侧均命中，前台已接管的解码继续。模拟信号，未证明整机峰值、物理 I/O 或实窗放大改善。

[GPUI 整图源和已合并瓦片的同时占用](../research/2026-12-29-gpui-fit-input.md#full-source-pixels-during-tile-delivery)按离屏帧与工作线程的同一时钟核算。首张大 JPEG 在六类逻辑像素 293.63 MiB 外仍持有 172.28 MiB RGB 源图，合计 465.92 MiB。2043.ARW 在 GPUI 侧合计 328.58 MiB。5 个会话共 201 帧，23 帧能确认重叠，未累计预读成品、设备分配和 RSS。尚缺队列中的瓦片、解码器内部缓冲和帧间峰值。

[严重压力下释放隐藏的 GPUI 适屏纹理](../research/2026-12-29-gpui-handoff.md#releasing-a-hidden-fit-texture)。模拟严重信号后，24 块原图瓦片仍可用，首次适屏少用 43.5 MiB，重新放大后导航图只重传一次。13 对完整回读一致，四对实窗各九次重新放大均约一帧。静止窗口等待正常绘制，未降低分配峰值。

[macOS GPUI 内存压力](../research/2026-12-29-gpui-window.md#memory-pressure-during-a-photo-comparison)按系统事件收缩。警告时停远邻，严重时限制最近一张为 128 MiB，下一次适屏或 HEIF Full 工作线程释放未用缓存。已有两张适屏图的实拍折返两组均命中 4/4，切走后压力组少留 48.4 MiB。大图三对中第五张预解码均命中，下一次选择前近期缓存少 64 MiB。停掉全部预读的版本使焦点从 50 增到 266 ms，已撤回。压力组一次折返焦点 150 ms，反序两侧各有一次未及时命中。模拟等级没有制造实际系统压力，进程峰值、不可见纹理和其他平台仍待验证。

[GPUI 适屏缩放共用一张 RGB 目标图](../research/2026-12-29-gpui-window.md#jpeg-fit-scratch-buffers)。两线程各复用一份滤镜缓冲，6 张实拍图像素一致，5 张大图的独立转换进程峰值下降 32～56 MiB。初版三对十张实窗峰值中位数从 1432 降到 1330 MiB，五张复测却从 1214 升到 1366 MiB。已有底图的 27 次放大两版响应 P95 均为 16.6 ms，焦点 P95 均为 917 ms。最终版先拆分可写行再交给线程，两对十张离屏峰值均下降，焦点最慢值 995 → 1031 ms。仍不能认定整窗峰值或长尾稳定改善。

[GPUI 邻图转换期间复核余额](../research/2026-12-29-gpui-window.md#losing-space-while-converting-a-neighbor)。两张 JPEG 在第一块后人为减少 1 MiB 余额，转换从 24/54 块变为各 1 块，已接管的 Full 不受预读余额限制。慢切两张邻图均命中，快切均未命中。未证明日常触发频率或进程峰值改善。

- [GPUI 超大 JPEG 的 RGB 区域](../research/2026-12-29-loupe-pan.md#rgb-pages-for-oversized-jpegs)直接生成缺失瓦片。4096² 源缓冲从 64 降到 48 MiB。两张实拍各 108 块 Metal 读回一致，旋转图整图遍历 1148 → 831 ms，正向图变化小。交换顺序后两张首图各有一次慢样本，首次放大尚未放行。

[远处 JPEG 逐块复核](../research/2026-12-29-gpui-window.md#compressed-input-and-rgb-during-neighbor-conversion)保持压缩输入、RGB 源和全部 BGRA 的预算，最近邻仍按保留像素计算。两张实拍均在首块后模拟适屏图占去 1 MiB，远图由转换 24 块降为 1 块。真实窗口中 500 ms 两张邻图均命中，80 ms 均未命中，未估计预算竞争频率。

[GPUI 远邻 JPEG 预算](../research/2026-12-29-grid-work.md#distant-jpeg-working-set)将压缩输入、RGB 源与 BGRA 瓦片重叠占用纳入预检。试验版和最终版各三组慢切，作废的远邻解码合计从三次降到零，最近邻和最后放大图均命中。未证明放大加速或进程峰值下降。

[WebView 受保护画面已占满预算](../research/2026-12-29-grid-work.md#no-room-for-an-unknown-neighbor)时，未知尺寸的 RAW 邻图也在申请前让行。记录桥接调用的隔离回放中，两次无效申请降为零，腾出空间后恢复正常解码，清理后租约及像素归零。

[GPUI 实际图像纹理分配](../research/2026-12-29-grid-work.md#image-atlas-allocations)按同帧纹理编号去重。两张 JPEG 来回切换时 27 张映射图像共用 25 张纹理，峰值 116.4 MiB。HIF → RAW 为 55.6 MiB，36 项混合目录热滚动结束为 32.2 MiB。仅采样当前仍持有图像的图集，不能推算全部 GPU 驻留或解码临时缓冲。

[适屏 JPEG 文件头](../research/2026-12-29-grid-work.md#jpeg-fit-metadata-input)在五张实拍图上将元数据解码器的输入从 54,053,109 字节降至 255,820 字节。全图和回退仍读完整输入。两张实拍图适屏像素逐字节一致，六组实窗未证明耗时或 RSS 下降。2043.ARW 与机内预览的 Full 色差在两版均为 4.95，超过 3，系统显影对照无超限。

[为提前放大回收一张较早的适屏图](../research/2026-12-29-grid-work.md#rejected-eviction-for-early-jpeg-zoom)已撤回。三对末张焦点从 333～350 降至 183 ms，但两对首张折返从 50～67 升至 133 ms。

[GPUI 预读 JPEG 直接移交瓦片](../research/2026-12-29-grid-work.md#moving-prepared-frames-into-the-selected-photo)保留每像素 4 字节的预算。两张照片的离屏回放中，横拍组峰值从 416～465 降至 345～398 MiB，竖拍从 766 降至 613～614 MiB。竖拍第一对视口慢 12 ms，不能推断整体时延改善。两种把像素转换推到选中后才做的方案已撤回。

[GPUI 同帧像素复算](../research/2026-12-29-grid-work.md#simultaneous-pixel-peaks)复用 6 轮各 30 张 JPEG 的离屏日志，每组三轮约 0.05 秒。第 27 张的同帧峰值均为 547.7 MiB，进程峰值为 1996～2063 MiB，仍待区分解码临时空间和纹理。

[单一 Metal 设备的分配采样](../research/2026-12-29-gpui-window.md#metal-allocation-at-frame-boundaries)复用 `OXY_GPUI_ATLAS=1`。两张 HIF 锐化开启时采到设备分配峰值 680.1 MiB，同帧图集只有 11.1 MiB。两者与逻辑像素和 RSS 不可相加。多设备不推测，普通构建不采样。解码临时空间、帧间尖峰和 WebView 设备分配仍缺。

[GPUI 共享缓存按同一帧复算](../research/2026-12-29-gpui-pressure.md#measuring-the-shared-cache)。已有放大回放第 8 张采到 268,394,496 字节，离上限 40 KiB，六类像素总量在第 27 张达到峰值。六轮混合实窗的编码载荷峰值均为 307,004 字节。采样间隔内的临时分配仍缺。

- [ ] 先分别测量 GPUI 最近预览与邻图共享的 256 MiB、Tauri 通用图片缓存的 512 MiB，以及各自独立的目录缩略图、当前画面、瓦片、解码临时空间和 GPU 分配。这些独立限制无法代表进程总内存。

  **[macOS Metal 锐化缓冲，半完成](../research/2026-12-30-gpui-foreground.md#metal-buffers-for-hif-sharpening)。** 保留 RGBA 副本，另存每像素一字节亮度。Sony 449 每次减少 98,224,128 字节，两项设备测试通过。M1 六对离屏的 Metal 采样峰值均为 529.72 → 436.05 MiB。六对实窗 RSS 峰值均下降 91.83～132.87 MiB。两个口径不相加。前四对首图视口变慢，前三对在锐化前已有额外等待，后两对反向。保留内存收益，阶段 0 按同启动条件复核，若确认放大回退则撤回。Windows 按实际后端另测。

  **[逐次核对设备峰值](../research/2026-12-30-gpui-foreground.md#metal-buffers-for-hif-sharpening)。** 36 次离屏选择的最高 Metal 分配采样均比首块合并早 14.489～43.551 ms。新版 17 次为 457,228,288 字节，另 1 次为 424,476,672 字节。Full 合并后的 36 次末次采样均为 297,730,048 字节。24 次切换后首个采样瓦片归零，仍有 19.06～62.03 MiB 设备分配。macOS 半完成，保留 Windows 复测。已检查的 162 份去重追踪仅有压力订阅，无真实警告或恢复，后续等自然事件，避免以注入或订阅代替。

  **[HIF 写入方提前释放整帧](../research/2026-12-30-gpui-foreground.md#releasing-the-hif-frame-after-encoding)。** 原图或共享显示帧交给编码器后，尺寸复核及落盘不再占用写入方的引用，未读区域仍可独立取图。macOS 两次 Release 检查中，449.HIF 原帧 130,965,504 字节，原生 140 块、缓存 35 块，前后 RGB 误差相同，提交用时 25.28 和 31.41 ms。未确认进程峰值变化。Windows 需复核整帧写入和独立的裁块拼接分支。

  **新增第四张已完成的内存对照。** [两张 RAW 连续切换](../research/2026-12-30-gpui-return.md#memory-and-writes-after-completing-the-fourth-photo)时，单次显影使第四张也能完成。三对 RSS 峰值均增加 252 MiB，缓存写入从 20.24 增至 40.14 MB。第四张原图瓦片 0 → 160.9 MiB，图集 15.1 → 178.6 MiB。继续区分等待合并、已显示和下一张启用后仍保留的像素。按同一时刻和所有权核对，不能将图集、设备和进程数字直接相加或靠推迟当前图降低峰值。

  **[Full 队列字节已实测](../research/2026-12-30-gpui-return.md#measuring-pending-full-tiles)。** 启用追踪才记录成功发送后的队尾实际尺寸。RAW 6 块、HIF 24 块都达到 24 MiB，JPEG 18 MiB，TIFF 12.25 MiB。包含全部瓦片的交付峰值不再累加队列。三次切至第五张后，首个采样的旧瓦片均归零，当前持有图像可达的图集 178.6 → 15.1 MiB。不能据此判定整机内存已释放。工作线程正准备的一块、已取未合并部分和原生仓库待分开验证。

  **[工作线程与队列](../research/2026-12-30-gpui-return.md#before-sending-a-tile)同刻采样。** JPEG 20 + 4 MiB，D850 8 + 0.25 MiB，HIF 24 + 1 MiB，RAW 24 + 4 MiB。24 MiB 队列上限未变。[GPUI 接收](../../apps/desktop-gpui/src/loupe.rs)每次合并后才取下一块，每流已取出未合并至多一块。对于 1024² 和 512² 的 BGRA，队列和两端各一块的理论上界分别为 32、26 MiB。不是额外分配或实测峰值，不含已合并像素、已预制的其余瓦片、原生仓库及解码器内部。

  **[原生仓库已按会话和代次实测](../research/2026-12-30-gpui-delivery.md#unread-heif-payloads)。** 24 MiB 只约束发送队列。未锐化三张 HIF 未取块峰值 73.13、82.31、69.90 MiB。锐化时 139 个区域只计一张约 124.90 MiB 的共用显示帧。首块后取消，独立求和与记录均为 129,916,928 字节。两处独立峰值不能相加。裁块时仍持解码许可，排除在这里等 UI 腾空间的方案。若调整上限，先证明不会占住前台许可或推迟首批裁块。

  **[邻图转换](../research/2026-12-30-gpui-return.md#buffers-during-neighbor-preparation)。** 静态 RGB 转为 BGRA 时，压缩输入、RGB 和瓦片同刻为 109.6、146.5 MiB。第二张是正常压力下的远邻，不能判定严重压力下越界。核查同一张 Z50 作为最近邻时，收到严重压力后、还未交给当前 Full 的新工作能否减少临时占用。保护已接手图、已保留的最近邻和正常压力下的放大时机，不把像素转换推迟到用户点开之后。

  **[接管解码后的压缩输入](../research/2026-12-30-gpui-foreground.md#sharing-compressed-bytes-while-waiting)。** 完整核验并成功接管后，当前 Full 改用邻图的同一份输入，生产失败仍可独立回退。两对五张实窗折返均接手 2043.ARW，单份 19,898,689 字节。只减少等待期间重复持有，适屏读者仍可保留原副本。输入比较时仍有两份，不据此推断总峰值。首次旧版热滚动 P95 33.36 ms，新版首次第二张视口 367 ms，反序均未复现。

  **[最近邻 JPEG 提前释放压缩输入](../research/2026-12-30-gpui-return.md#releasing-the-nearest-jpeg-input-before-conversion)。** 解码交接关闭且转换已登记、独占输入时，将原有校验提前到第一块 BGRA 之前。五对 500 ms Z50 均命中，同时容量 146.5 → 138.0 MiB，RSS 均 350～351 MiB。视口中位数 62.80 → 61.51 ms，最慢一对增加 10.50 ms，不能宣称提速。模拟严重压力后已保留的 Z50 仍可命中。128 MiB 是严重压力下新邻图保留像素的限额，临时占用仍须单列。

  **[已撤回 JPEG 分段释放试验](../research/2026-12-30-gpui-delivery.md#rejected-rgb-row-trimming)。** Z50 带 270° 旋转。忽略方向读出的 138.0 → 111.5 MiB 不适用于浏览，实际两边均为 138.0 MiB。正向 EOS 200D 五对都命中，转换缓冲 160.2 → 126.7 MiB，但进程峰值 RSS 五对均升，中位数 376.3 → 438.6 MiB。撤回收缩和开关。保留两张实拍按原应用入口解码，检查无压力、首块前严重压力、首块后严重压力并在第二块后接手，6 次均命中、方向与逐块像素一致。只有在能证明两种方向均降低进程峰值且不拖慢放大时才重开。后续优先检查原生内部临时分配与持续压力下的恢复。

  **[macOS 未锐化 HIF 独立瓦片复用，平台半完成](../research/2026-12-30-gpui-delivery.md#reusing-each-unsharpened-hif-crop)。** 保留生产端裁块，独占时原地转 BGRA，并读仍保留 RGBA。30 对三图离屏中每对峰值 RSS 都下降，P50 1,368.94 → 1,345.61 MiB。首张视口 P95 317.20 → 327.26 ms，按正序和反序未复现同向回退，已另做实窗对照。三张相机检查与 Metal 回读通过，Windows 留待接续。

  **同版噪声与追加样本。** 旧版第三张同序重复时输入为 153.5、169.3 ms，视口回调相隔 22.1 ms，两版各八次预跑均有一帧级波动。用修正后的同一测量方式，固定 449、511、526 三张 HIF、0/50/150 ms 输入、关闭锐化与新配置，已另做 30 对离屏进程，正反各半。每张单列就绪状态、响应、焦点、视口 P50/P95、最慢和首样本。相同方向跨顺序重现的放大退化须追查并暂停，超过一帧直接停用。实窗独立验收。

  **[60 Hz 实窗完整配对](../research/2026-12-30-gpui-delivery.md#hif-in-a-60-hz-window)。** 另做同序三图 30 对，正反各半，180 次输入的图层和回调均有序，60 个进程退出无缺样或遗留。每对峰值 RSS 均下降，P50 1,395.55 → 1,380.80 MiB。首图视口 P95 562.82 → 555.46 ms，P50 348.64 → 364.55 ms，最大 588.65 → 645.72 ms。正反序配对中位数分别多 0.98、1.19 ms。两版各自最慢样本在裁块前的原生解码已用 547、601 ms。首块发布到视口回调 P50 27.78 → 22.98 ms，正反序未见同向变慢。保留内存优化，首图放大仍未放行。下次先用同版隔离映射、ImageIO 建图和绘制的耗时及暂存，再决定是否调整。

  **[ImageIO 直接写入最终 RGBA，macOS 半完成](../research/2026-12-30-gpui-delivery.md#drawing-into-the-final-rgba-buffer)。** 方向和尺寸确定、复核取消后，由 Rust 按需提供可失败的归零缓冲，原生同步借用并在返回前完成所有分带。449 在交接点少一份 130,965,504 字节的复制。两端共用，Windows 待核对 WIC。5 张实拍共 20 份预览、缩略图、整图采样和 Metal 局部回读逐字节一致，3 张 Sony 相机预算和 40 组 GPU 回读通过。

  **同一裁块版本单测这次交接。** 三张 HIF 另做 30 对 Release 离屏进程，180 次放大图层顺序正确。每对峰值 RSS 都下降，P50 1,346.45 → 1,214.53 MiB。449、511、526 三张视口 P95 285.86 → 267.37、165.38 → 162.25、76.65 → 63.91 ms。511 单次最慢 278.54 ms，原生解码 325 ms，输入晚于解码启动。526 响应 P95 增加 2.50 ms，按顺序配对未稳定复现。两对实窗分别减少 132.25、128.95 MiB，首图视口一对慢 13.90 ms、一对快 8.07 ms。只确认内存收益，不能沿用此前 30 对实窗验收新版放大。重测时分开图像源创建、解码与绘制，保留慢样本。

- [ ] 在现有硬限制之上协调新增工作的预计成本。压力升高先停止远距离生产，再回收未用邻图和不可见纹理，最后收缩近期缓存。保护当前显示、正在放大的区域和活动租约。回升时逐步恢复，防止反复驱逐再解码。

  **[撤回非 JPEG 远邻解码前额外扣除输入](../research/2026-12-30-gpui-neighbors.md#returning-to-a-distant-tiff)。** D850 的 Full 输入与 RGBA 短时合计 252,914,561 字节。隔离测试保留 32 MiB 邻图时，合计多于余额 18,033,537 字节，单独保留 RGBA 仍能命中。最初普通慢切只有最近邻，直接重复点击也不符合顺序放大报告。改用[十次点击的慢切](../PERF_E2E.md#网格与胶片栏快速检查)，确认第 4 次选择的远邻拿到同一 Full 产物。两对实窗中，额外限制将 D850 解码推迟到最近邻，两次换图时都还没完成。选中后再次解码，焦点和视口从 166.41、166.46 ms 变成 666.60、683.28 ms。进程峰值没有下降。撤回后确认第 6 次选择重新命中，焦点和视口均为 166.40 ms。保留原共享缓存预算及 JPEG 和 RGB 转换检查，临时输入单列。

  **调整验收。** 不再用压缩输入加直接保留的 RGBA 总和限制所有远邻。系统压力和空闲恢复仍需实测。慢切回归继续要求已解码命中。另测来不及完成的解码，不能将两者混组。

  **[缩短停留后的 TIFF 接手](../research/2026-12-30-gpui-neighbors.md#joining-an-in-flight-tiff-decode)。** 保留原预算，省去第二次访问 800D。此时 D850 只在最近邻开始解码，切到前台时仍在执行。原版与撤回限制后的版本都重复解码。现在限完整、已满足原生细节的 TIFF 主图，沿用[版本及内容验证](../../apps/desktop-gpui/src/loupe/warm/recent.rs)、单个等待者、切图取消与失败回退。三对 60 Hz 实窗中，前台重复解码从 3 次降为 0 次，焦点和视口从 699.94、716.59、683.27 ms 降至 199.92、216.57、216.58 ms。响应均为 16.55～16.58 ms。长顺序仍命中，视口 166.47 ms。平台无关的 GPUI 代码只做了 macOS 实测。Windows 单列同产物接手、预解码命中和分带直读，不混入任一组的放行样本。

  **[压力事件接入离屏回放，macOS 半完成](../research/2026-12-30-gpui-delivery.md#memory-pressure-during-a-replay)。** 早期离屏运行未订阅系统压力。新版本记录订阅、收到的信号和网格实际应用的级别。8 张实拍注入 5 次信号，网格合并为 4 次，最终全部恢复。新实窗和离屏均观察到订阅，未出现实际级别变化。后续系统压力和恢复检查需要应用内信号佐证，进程外读数只描述环境。Windows 独立检查离屏订阅和退出。

  **[缓存 JPEG 在绘制前取消，macOS 半完成](../research/2026-12-30-gpui-delivery.md#cancelling-a-cached-jpeg-before-imageio-draws)。** 2043.ARW 在申请输出前取消，避免 168,709,632 字节分配，保留输入副本和已接手选中图。撤回手动填零，改用可失败的归零分配。最后三对首张视口差异约 +240、−266、−110 ms，次张没有稳定回退。只确认取消收益。40 组 Metal 无像素差异，独立 RAW 颜色误差仍为 4.95 > 3。Windows 需核对显影后的实际 JPEG 路径。

  **[取出预制像素后的取消](../research/2026-12-30-gpui-delivery.md#cancelling-verification-of-a-prepared-photo)。** 已移出邻图缓存的像素仍由 Full 保有。改为每 1 MiB 及最后一段结束时复核当前选择。注入切图后，Z50、EOS 200D 分别免读剩余约 7.56、4.88 MiB 输入，放下 82,673,664 和 96,000,000 字节像素。有效命中完整核验，普通压力不会中断。六对连续选图全部命中，首次新版视口 79.49 ms 的慢样本保留，额外等待在发块之后。后续按输入、校验、图层分别核对。

  [GPUI 网格和胶片栏](../research/2026-12-30-gpui-admission.md#pausing-distant-thumbnails-under-memory-pressure)收到警告时暂停远处缩略图，继续选中、可见和附近读取。8 张实拍原先全部预热，注入警告后只读 2 张，切目录后严重压力下另选一张共读 3 张。恢复信号后紧接警告仍为 3 张，正常时无需输入就能补齐 8 张，无重复请求。仅注入通知，未对系统施压。

  **[像素回收期间压力恢复](../research/2026-12-30-gpui-warm.md#recovery-while-releasing-neighbor-pixels)。** 释放后重读压力，再决定是否撤销远邻 RAW 升级。提前恢复、释放后恢复均保留订阅。持续警告和严重压力下，实拍共享订阅均从 2 减到 1。11 项检查执行 5.36 秒。这里只注入压力，真实系统信号和 Windows 恢复仍待验。

  [连续严重压力下切换路径](../research/2026-12-30-gpui-warm.md#returning-to-the-grid-before-fit-starts)不依赖新适屏请求完成。旧预览逻辑字节 288 → 0，最近邻 192 字节和借出的读取保留。测试注入压力，未推算 RSS。

  [D850 邻图被撤销](../research/2026-12-30-gpui-cancel.md#rejecting-the-d850-interim)后只结束被拒收的内嵌图地址首次保护期。相同文件另一个地址、共享结果、已续租地址和在途读取继续有效。

  [macOS GPUI 停留在同一张照片时](../research/2026-12-29-gpui-pressure.md#idle-memory-pressure)，借用已有邻图线程处理严重压力。真实 JPEG 模拟通知后，邻图像素从 130,704,384 降到 82,673,664 字节，选中图保持不变，最近邻仍能命中。线程若在等待原生调用，回收也要等其返回。未制造系统级内存压力。

  [远邻 RAW 已返回机内图](../research/2026-12-29-gpui-pressure.md#an-outstanding-raw-upgrade)但仍在显影时，严重压力只撤销远邻订阅。2043.ARW 实拍复测观察到订阅从 2 降到 1，另一请求仍以原版本收到完整显影，退出时两类租约归零。

  [警告下也撤销远邻](../research/2026-12-29-gpui-pressure.md#withdrawing-a-distant-upgrade-at-warning)，不释放已有像素。迟到的唤醒会核对当前压力。压力恢复后，限流不影响已有订阅。

  [严重压力下比较两张照片](../research/2026-12-29-native-browse.md#replacing-a-file-under-critical-pressure)时，同路径文件确认换源后移出旧适屏图，保留读者和另一张预览。模拟压力下旧图强引用 2 → 1，未测实际进程回收量。

- [x] 对实测的大图峰值逐项比较完整 RGBA、瓦片复制、BGRA 转换和上传成本。优先合并兼容转换、复用有限缓冲、减少整图与所有瓦片同时存活的时间。维持色彩、透明度、方向及原始细节要求。
- [x] 比较连续 30 分钟浏览、两张反复放大、12 张循环、反复切目录的峰值与稳定占用。固定目录完成预热后应趋于稳定。另报随当前目录保留张数增长的成本，避免把有意保留误判为泄漏。

### 4.2 按数据源和工作类型协调准入

[五张实拍加 750 条后台路径](../research/2026-12-30-gpui-hlg.md#background-scanning)离屏短测，两张 HSP 的视口清晰分别从 1070、1544 ms 降到 170、722 ms，索引 4232 → 2481 ms，标签扫描 4769 → 3059 ms。两版前台结束时内嵌标签读取都未完成，仍缺持续浏览进度和独立文件负载的证据。

[人物分组首次读取](../research/2026-12-29-browse-admission.md#before-the-initial-feature-query)从解析会话目录起共用原有让行时限。前台与读连接均占用时取消，旧版 1 秒后仍停留在分组阶段，新版在读连接归还前已退出。保留提交前复核和事务。5 张混合实拍离屏带扫描和空载各一次，耗时 3.40 和 3.24 秒。索引和标签用时 532 和 556 ms。持续人物推理仍未测。

[同一父目录写入子目录列表](../research/2026-12-29-browse-admission.md#between-two-commits-for-the-same-parent)时，后台索引在部分提交和进度通知后、重取写锁前检查前台和取消。257 个临时目录下，持续前台压力时最后一个子目录在 304～316 ms 后写入，空闲时 19～22 µs。迁移锁仍覆盖发现阶段，多个批次的等待可累积。

[GPUI 放大时并行索引和标签扫描](../research/2026-12-29-browse-admission.md#zoom-with-an-index-and-a-tag-scan)使用临时照片副本。SSD 离屏两组各 90 次，开启扫描后已有底图响应 P95 从 27.36 变为 26.76 ms，视口清晰 P95 从 765.86 增到 779.33 ms，输入前就绪 13 → 12。索引 669～689 ms 完成，标签 1,132～1,170 ms 完成。所有超过 50 ms 的模拟帧间隔均在后台完成后出现。仅前段有重叠，持续负载、人物推理和实窗仍待验证。

[后台驱逐跳过未使用的第二次清点](../research/2026-12-29-browse-admission.md#background-eviction-without-a-second-inventory)。Core 后台不取返回用量，精确查询继续复扫。2,048 个空源目录和单个暂存文件的 Release 对照中，初始检查次数相同，删除到返回从 44.6～45.9 降到 0.133～0.147 ms。租约、取消、清单修复和并发清理仍走原有检查。

[使用已有特征的人物分组](../research/2026-12-29-browse-admission.md#grouping-existing-person-features)在复查参考图、枚举目录、首次观察源文件前复用前台保护。持续前台读时至少让出一个 300 ms 周期，仍在保护解除前完成。取消不发布部分结果，复查发现参考图换源时保留旧工作区。仅测本机隔离数据库和合成特征，Windows 原生推理及混合负载待测。

[索引等待临时名称列表](../research/2026-12-29-browse-admission.md#waiting-for-a-first-page-to-finish)时释放迁移锁，也允许先补全的另一根恢复。最终清理仍等前台空闲。[人物登记](../research/2026-12-29-browse-admission.md#enrolling-person-analysis-tasks)在下一次读取前让行，持续前台保护下首批 256 项提交后仍可推进余下 8 项，等待期间可取消。未验证真实模型推理。[预览写盘成功回调](../research/2026-12-29-browse-admission.md#cache-writes-after-a-selection-change)在旧投影失效时也通知合并清理，不重发旧画面。

[普通预览排队和实际文件读取按卷分列](../research/2026-12-29-gpui-handoff.md#where-reads-and-queueing-occur)。同三张 HIF 的两轮 SSD、SMB 实窗正确区分原图和本地缓存卷。已启动任务的排队峰值均为 1，暂不降低并发。单独注册原文件，流式完整复制中位数 SSD 2.18 ms、SMB 6.78 ms。解码器直接读取、物理 I/O 和移动盘未覆盖。

[手动扫描比对已列出的子目录](../research/2026-12-29-gpui-handoff.md#matching-cached-branches-during-a-tag-scan)改为遍历一次。1 万个合成子目录全部命中，集合匹配中位数约 1490 → 0.53 ms，不含数据库、磁盘和元数据。仍复核独立根、消失后重现的分支、代次和取消。

[自动标签预热折返](../research/2026-12-29-gpui-handoff.md#returning-during-automatic-tag-warming)时，已中断的 A 重新排队。返回已完成的 A 时撤销 B，单张 JPEG 的过期标签导入从 1 降至 0。仅在 Core 直接替换请求时复现，宿主已先发出停止时可能避开这个时序。

[一个根写完后给其他根让行](../research/2026-12-29-gpui-window.md#another-root-before-idle)。第二个根的目录可用时间约 1678 → 1018 ms。三组在 1440 ms 时都已写完两个根的 36 张，旧版第二根仍在等。前台 Full 原图读取 P95 为 14.36 → 11.71 ms。迁移、取消、刷新及完成事件分别回归。大目录尚有写入批次或外部慢盘时的等待另测。

[新根索引在连续浏览时推进](../research/2026-12-29-gpui-window.md#starting-an-index-during-continuous-browsing)。每 80 ms 读取一张原图，目录就绪约 1670 → 330 ms。三组都在浏览期间写入了 36 张。最终清理等待空闲，总完成时间基本不变。前台读取 P95 从 13.75 降至 11.64 ms，最慢一次从 15.96 升至 23.82 ms。共享快速列表、其他根和外部设备仍需单独核对。

- [已读索引切片](../architecture/02-folder-browsing.md#5-持久目录索引)在持续前台保护下，每次恢复最多等 300 ms，仍忙时只推进一个批次。513 项回归覆盖连续保护和取消，目录枚举中也检查取消。新读取和最终清理仍等空闲。

- [手动标签扫描](../research/2026-12-29-grid-work.md#manual-tag-scanning-during-continuous-browsing)在持续浏览下每等待一个静默期可接收 8 ms 的新工作。18 次实拍 JPEG 原图读取期间，两轮首次观察到进展从 1682/1673 ms 提前到 330/333 ms。自动预热仍等空闲，镜像仍在目录批次结束时唤醒。

- [缓存清理](../research/2026-12-29-grid-work.md#yielding-between-eviction-batches)在每 32 个删除候选之间最多让行 300 ms。两轮各 256 个临时文件，前台连续读取期间处理了 160 个，全部清完约 1.68 秒。空闲时为 41～49 ms。锁外等待，恢复后复核代次、文件和租约，未测大库枚举和物理 I/O。

[末页等待与并发试验](../research/2026-12-29-grid-work.md#where-the-last-grid-page-waits)区分 Core 排队和 JPEG 转换等待。预留四个可见槽位使末页首张三轮都变慢。限制普通 JPEG 在途四张，末页全部就绪快 167～615 ms，但前段慢 30～111 ms，两轮立即折返更慢。两种策略均已撤回。用 `scroll-report.mjs --native` 可从已有日志复算启动时可见的任务，无需重跑。

- [ ] 在 Core 复用现有前台保护和各队列。按数据源观察读取延迟和积压，先调节后台并发。分别测 SSD、移动盘与 SMB，避免根据 CPU 核数推断 I/O 能力。UI 和异步执行线程不直接探测磁盘，I/O 不跨队列锁。

  **[选中图命中后继续保护文件读取](../research/2026-12-30-gpui-foreground.md#reading-a-selected-file-after-a-projection-hit)。** 三轮 GFX 50S II 在普通媒体任务结束 389～401 ms 后命中，仍需从同一个租约资源复制 27,664,613 字节，已超出 300 ms 静默期。Core 在选中 Fit 或 Full 文件复制和来源复核期间继续保护前台，完成、取消或换源即释放，不续静默期，不扩到内存载荷、预读或解码。四图对照、索引、索引加标签扫描各准备 800 条临时路径。扫描组前台在 2.19 秒结束，标签在 4.97 秒完成，三组退出时租约、读取和追踪丢行均为零。无法推断物理读盘量。

  **[调整放大验收](../research/2026-12-30-gpui-foreground.md#switching-only-the-read-guard)。** 普通 Release 三对中 GFX 视口均慢一帧。固定同一程序只切换读取保护，六对中五对较早，一对较晚。800D 前三对慢一帧，后续两对持平，另一对慢 66.71 ms。800D 的 Full 已复用底图输入，未再次复制。保留 GFX 适屏解码 449.69 ms 与 800D Full 解码 353.25 ms 的反例。只确认读取保护范围和后台进展。下次 JPEG 里程碑要按实际输入时刻、首次命中、共享读取和在途接手分别比较，不能把跨构建的一帧差或多组平均作为放行依据。

  [SSD 和 SMB 上的同三张 HIF](../research/2026-12-30-gpui-cancel.md#storage-replay)各做三对半秒切图。12 个会话共 36 次取消，退出无未结任务、遗留租约或丢失事件。SMB 数据已预热，未接入移动盘。
  **[叠加本地扫描](../research/2026-12-30-gpui-delivery.md#a-local-scan-during-ssd-and-smb-zooms)。** 800 条临时路径，SMB 前台第二、三张视口两对均慢 8.63～13.50 ms。该卷普通预览排队最长 51 µs，已启动任务重叠峰值 1，不含原生 HEIF。延长浏览时对照组也出现单次原生解码 456 ms。未证明调低并发有益，暂不改准入。后续用独立设备上的不同照片补移动盘和 SMB。

  **[单独指定扫描卷](../research/2026-12-30-gpui-foreground.md#placing-the-scan-on-another-volume)。** 只移动计时前准备的私有副本，数据库和缓存留在本地，按前台位置报告同卷、异卷或未知。两张实拍 JPEG 共六次 Release 回放，默认及指定父目录均能清理副本，同卷、异卷、混合顺序正确。12 次放大全部有画面，三次扫描均在放大结束前读完，无遗留租约。APFS 镜像与前台仍共享 SSD，不能用这组数调整并发或验收独立介质。
- [x] 可见标记、当前筛选、拍摄焦点和编辑依赖立即加载。合并重叠视口的摘要请求。只有确认没有消费者时才延后完整 EXIF 和邻图详情。保留选中元数据专用能力及 XMP 版本检查。
  [WebView 重叠视口](../research/2026-12-29-grid-work.md#overlapping-visible-metadata)仅合并同版本在途申请，模拟滚动 176 → 40 条。GPUI 用已处理前缀、提前处理集合和单个在途批次去重。主图尺寸、焦点和编辑依赖仍取选中详情。未延后这些读取。邻图详情在选中详情返回后按设置、方向和筛选顺序预读。专用线程在后台被阻塞时能完成另一条选中请求，同尺寸同时间换源、XMP 版本和编辑后失效均有回归覆盖。

  [GPUI 每批一次读取标签统计](../research/2026-12-29-grid-work.md#one-tag-snapshot-per-gpui-batch)已保留。十万条合成关联、每批 32 张的内存库读取从约 44 降至 22 ms。重复 Ready 回复不再让多选统计失效。四轮离屏实图回放均在空筛选时完成 36 张摘要和缩略图，热滚动零重复。尚缺磁盘大库并发写入时的前台测量。
- [x] [连拍分组](../../apps/desktop-gpui/src/browsing/bursts.rs)逐批保留必要边界，避免每次复制全部已扫描路径。以全量结果作对照，覆盖跨页连拍、筛选变化、代表图变化及展开状态。
- [ ] 标签扫描、索引、人物分析、缓存维护在批次边界按前台压力让出资源。持续浏览期间验证能取得进展。只限制新任务准入，不中断提交、镜像同步、文件操作和恢复流程。缓存清理保留代次、租约和跨进程复核。
  **[200 条实拍 JPEG 路径的扫描](../research/2026-12-30-gpui-foreground.md#scanning-200-real-jpeg-paths)。** 100 张照片在两层各一份。新旧普通测试构建初扫均超过 8 秒，保留失败。新版 Release 初扫 2.59～6.96 秒，复扫 15～33 ms，三次均识别 200 条且无失败。100 张独立解析首轮 2.88 秒，文档解析占 2.82 秒。macOS 顺序访问提示和首 MiB 预取单轮差异不足以下结论，维持现状。不能跳过 JPEG 首段之后的元数据。若继续试读盘策略，需同时观察同卷放大和后台完成，不以单次总耗时决定。

  **[清点期间到来的前台读](../research/2026-12-30-gpui-foreground.md#before-the-first-eviction)。** 打开缓存时空闲，清点结束已忙时，在首个删除锁前让行至多 300 ms。打开时已忙则不叠加，后续仍每 32 项检查。单个实盘候选验证停止时保留文件，持续有读者的 33 项仍可排空。需结合真实缓存、放大与后台完成时间复核。

  **[单根索引等待首屏补全](../research/2026-12-30-gpui-delivery.md#index-progress-after-a-provisional-page)。** 已能切到另一根，只有一个根时仍可能一直等静默。原测试持续前台读时 2 秒超时。现只在索引实际等候时让目标目录和已占锁的扫描复用 300 ms 让行、8 ms 分片。拿锁复核，取消或换根即撤销。两文件复现用例在超时前完成补全，索引只提交原快照，迟到文件未混入。最终清理仍等空闲。非 Windows 入口按目录大小提示启用，Windows 实测单列。

  [检测领取晚于最后一张保存](../research/2026-12-30-browse-pressure.md#a-detector-claim-after-the-last-save)时，同一代已结算的检测线程正常结束。公开领取、编码领取、取消和换代仍拒绝。旧版两条定序测试复现，修复后人物执行层 24 项通过。未运行 Windows DirectML。
  [其他目录扫描](../research/2026-12-29-grid-work.md#scanning-a-different-folder)有变化时，GPUI 已保留当前单目录的摘要游标并重新读取全局词表。36 张真实 JPEG 带 XMP 的三组热缓存对照中，额外元数据申请从 36 次降到 0 次。同目录、混合来源和范围不明仍完整复核。

  当前新人物推理只支持 Windows x64 DirectML。此机为 macOS，工作区的 YuNet、SFace 不符合当前 SCRFD、AdaFace 清单。[已在领取下一张检测任务前让行](../research/2026-12-29-grid-work.md#foreground-admission-for-person-analysis)。三组 80 ms 合成前台读取期间新增领取从 11～12 张降至 0，16 张均按序提交。持续占用约 303 ms 后仍可继续，等待中可取消。真实推理混跑待 Windows 验证。

  **核对真实推理的入口。** [刷新特征](../../crates/oxy-core/src/people/service.rs)在 macOS 仍明确拒绝启动。已有特征分组、准备输入和[单独运行 DirectML](../research/2026-12-30-windows-browse.md#目录播放和人物分析)均不能代替混跑。Windows x64 在[临时配置的模型目录](../../crates/oxy-core/src/app.rs)准备校验通过的运行时、SCRFD 和 AdaFace。单测的 `OXY_TEST_MODEL_ROOT` 不会改变临时 GPUI 配置。复用[离屏扫描](../../apps/desktop-gpui/src/diagnostics/offscreen/scan.rs)的独立副本和同一 OxyApp，在开始计时后用 `start_grouping` 刷新特征。保留前台结束时已完成数、最终结果、失败、取消和退出耗时，和无分析组配对。

标签扫描因暂停而提前唤醒镜像的实验已撤回。虽然能更早通知已提交请求，但同名 JPEG 与 RAW 共享 XMP，提前写入可能改变本轮后续照片导入的 sidecar 来源。保留原有目录批次边界。

- [x] 混合目录优先复用视频封面，限制离屏封面生产。播放及定位优先于预热，不延迟明确播放操作。检查首帧、连续播放、音量偏好和切换后资源释放。
  [定位过程中丢弃帧的等待](../research/2026-12-29-grid-work.md#skipped-frames-during-a-playing-seek)已移除。24 fps 播放中定位的 60 个样本 P95 从 134 降到 84 ms，独立读回 60 个编号帧的最大偏差为 78 ms。macOS 音量 35 经切换、静音和退出后恢复正确。1080p30 单次与连续定位各 30 次，原生首帧 P95 为 72 和 70 ms，仍不能判定屏幕呈现达标。

  [GPUI 独立播放时的隐藏网格](../research/2026-12-29-grid-work.md#hidden-grid-during-standalone-video)仅按后台优先级补入普通缩略图。三组定位回放的可见和附近请求从每次 4 个降到 0 个，返回后 36 项热滚动无重复。首帧即退出时首次跳页变慢，固定播放至 350 ms 后未复现。图库内播放保留胶片栏优先级。

  [磁盘封面复用](../research/2026-12-29-grid-work.md#video-poster-cache-hits)修复 PNG 类型，单次命中源文件属性检查从 3 次降到 1 次。四种 GPUI 封面限流方案分别拖慢首次跳页或折返，均已撤回。保留原生两个封面生产槽，仍需混合压力下验证可见首帧和定位。
- [ ] 每项分别在无后台任务和混合负载下运行。对比放大等待、掉帧、I/O、内存及后台完成时间。若后台长期无进展，恢复原准入策略后再调配额。

  **[修正离屏扫描与正式窗口的差异](../research/2026-12-30-gpui-foreground.md#counting-ui-delivery-during-a-scan)。** 旧回放观察 Core 事件，未启动选中元数据和批量更新接收，不能用于判断界面交付策略。[八份旧样本](../research/2026-12-30-gpui-foreground.md#what-the-two-photo-scan-exercised)仍保留，新版程序第二张较慢的现象尚未归因。现在对照、仅索引、索引加标签三组均启用两个接收任务，前台结束时固定计数，新旧回放不能混组。两张实拍共 512 条路径的扫描中，Core 已读 175 条时，GPUI 已取 3 条标记和 0 条标签变更。此场景只检查资源竞争。持续交付积压另用 2.2 隔离窗口复现。

  **[两张照片之间插入视频定位](../research/2026-12-30-gpui-delivery.md#playback-between-two-zooms)。** macOS 离屏回放现能在索引、手动扫描期间播放静音片，定位至 2500 ms，确认进度到 2542 ms 后返回原图，再放大第二张。已保留首次缺运行时及三个 IOSurface 滞留的超时。仅视频回放额外处理 macOS 主队列，Windows 嵌入播放仍需接续。对照、索引、扫描各 800 条临时路径，完成后无遗留 UI 或读租约。记录播放器状态，实际呈现、独立存储卷和人物分析混跑未验。

  **[撤回整段原图加载保护](../research/2026-12-30-gpui-delivery.md#foreground-protection-after-a-direct-original-hit)。** 6 对离屏扫描中第二张视口清晰中位数 404.75 → 358.22 ms，扫描结束却从 2235.97 延至 2621.00 ms。6 对退出前进度都减少，另有系统编译干扰的 2 对单列。保留原准入。后续先定位同卷读或转换期间的争用，只有能限于具体阶段且不明显拖慢排空时才重试。日常停止重复这组试验。恢复原准入后重新构建 Release，最终流程检查确认定位后进度 2542 ms，返回后第二张视口清晰 409.56 ms，退出前标签进度 251/800，随后全部完成。5 个资源均已释放，无丢行或残留。

  **[8 张独立 HIF 的交叉对照](../research/2026-12-30-gpui-delivery.md#independent-hif-inputs-during-a-local-scan)。** 同一版、SSD 或 SMB 前台、本地临时副本扫描，不用硬链接。64 次交付完整，4 轮扫描离开前均读完 8 张标签，最后的索引完成通知晚 280～295 ms。两对 SSD 叠加扫描时首张视口慢 34.94 和 297.15 ms，主要差异在 ImageIO 首块前，原生任务排队最长 1.428 ms。SMB 两对方向不同。第二轮后观察到系统内存压力和低磁盘空间，不合并统计。

  **[系统压力恢复后追加短测](../research/2026-12-30-gpui-delivery.md#repeating-the-local-start-after-pressure-subsided)。** 每次进程前后记录压力、交换区、磁盘、负载。两张首图视口同版相差 27.79 ms，扫描两对为 +12.25、+5.08 ms。八张同版相差 47.78 ms，扫描为 +25.41、+455.35 ms。最大差异中 ImageIO 到首块增加 373.57 ms，HEIF 排队仅 1.61 ms。另一轮第 5 张起变慢，此前标签读取已经完成。两次同版差值只为描述波动。

  **[仅索引与叠加标签分开测](../research/2026-12-30-gpui-delivery.md#separating-indexing-from-tag-reads)。** 增加 `OXY_GPUI_ZOOM_SCAN=index`。8 张独立 HIF，同版正反顺序，48 个目标均有画面。首张仅索引比对照快 19.16、17.22 ms，追加标签比仅索引慢 22.80、9.57 ms，组合比对照分别 +3.64、−7.65 ms。两组标签均在放大结束前读完。第二张有一次视口 322.73 ms，首块合并到焦点回调 156.31 ms。单列这次离屏异常，不把回调耗时当成解码。

  **调整下一步。** [首张 HIF](../research/2026-12-30-gpui-delivery.md#first-local-hif-remains-open)在三组对照中没有稳定复现同方向差异，保留原准入和 Full 启动时机。停止重复短测。下次涉及索引、标签调度或正式放行时，按 8 张实窗分组核对首张及次张慢样本。2 张短测只检查流程。同一 SSD 上的逻辑分卷只作回归检查。继续单列独立物理设备、移动盘、后台 SMB、人物和视频实际呈现混跑。

  [RAW 折返时的索引和标签扫描](../research/2026-12-30-gpui-return.md#zoom-with-indexing-and-a-tag-scan)同版离屏对照。400 条路径提前排空。1,100 条路径在前台退出时报出 1,030 条，约 139 ms 后排空。末次响应 21.85 → 28.50 ms，视口清晰 76.23 → 43.28 ms。每种负载各一次，不据此调整并发。

  **[持续浏览中的后台进度](../research/2026-12-30-gpui-delivery.md#a-local-scan-during-ssd-and-smb-zooms)。** 4 个位置各 200 或 150 条本地临时路径，6 次扫描在前台结束前只进入内嵌读取 26～109 ms，未到 200 ms 进度间隔。保持 800 条路径，前台同序浏览两轮，SSD 和 SMB 退出前分别收到 514、576 条，之后 112.55、84.85 ms 完成。共 16 次离屏进程，80 次放大图层有序，退出无遗留。不能把本地硬链接当成独立物理读取，模拟帧间隔不代表显示器掉帧。

  [持续到末次放大的标签扫描](../research/2026-12-29-browse-admission.md#scanning-through-the-last-zoom)已在同一版 GPUI 三组 30 张混合实拍中对照，另提供 5 张、750 路径的短测。隔离副本共享数据块，不能外推独立照片的物理 I/O、持续索引或其他数据源。

## 八、阶段 5 · 有证据再改变现有行为

1. **整目录缩略图常驻。** 前四阶段保留浏览器整目录 Blob 和已解码图片，保持同目录过滤、回滚及重新挂载的语义。因此只能降低交互期峰值和无效短会话开销，无法承诺超大目录最终内存恒定。若数据证明仍需硬上限，单独比较小目录全保留、大目录分层保留。先明确热滚动、再次读取和断网浏览的取舍，经产品决策后同步修改性能约束、验收和说明。
2. **区域解码。** 只有测量显示整图解码仍主导放大延迟时，按后端验证区域能力。对照同文件原始像素、方向、颜色、跨块接缝和快速平移。不能安全局部解码时保留整图路径。
3. **交付链路。** 只有复制、编码或上传仍主导帧耗时，才进入[原生图片呈现计划](native-image-presentation-plan.md)或 [HIF 优化计划](hif-performance-plan.md)的独立实验。保留现有依赖版本，图片字节不进入 JSON IPC。

## 九、每阶段的回归矩阵和交付

| 场景 | 固定操作 | 重点观察 |
|---|---|---|
| 突然放大 | 切图后 0、50、150、500 ms 分别触发 100%，另测底图出现前和 Full 完成后 | 输入反馈、焦点清晰、整个视口清晰、锚点 |
| 逐张检查 | 连续 30 张逐张放大、缩回、下一张。另测每隔几张才放大 | 第一次与后续放大差异、邻图命中、浪费成本 |
| 快速选片 | 80 ms 间隔连续 100 次，最后一次立即放大。再以 500 ms 间隔对照 | 最终选择、取消后成本、过期结果、首次突然放大 |
| 来回比较 | 2、4、8、12 张循环，放大后从中心拖到角落再折返 | 缓存挤压、瓦片重用、方向切换和 100% 细节 |
| 大目录 | 打开 3 秒就离开、跳至末页、滚动反向、整目录预热后回滚、连续切换 20 次 | 首屏、空白、掉帧、读写字节、回收峰值、最终保留 |
| 混合压力 | 浏览同时执行索引、标签与已启动的人物分析，插入视频播放和定位 | 前台长尾、后台进度、队列积压、关闭耗时 |
| 异常路径 | 慢文件、损坏图片、断网、源变化、旧请求迟到、缓存清空、处理中退出 | 不显示旧图，不丢失订阅者，无泄漏，不修改用户事实 |

### 按改动范围控制测试时间

- 工作区默认测试已含筛选汇总和旧 Full 队列释放。要同时复核连续修订、乱序积压和换流时，单跑 `cargo test --locked --release -p oxyviewer-gpui --features quality-check --bin oxyviewer-gpui -- filtered_selection_update_cost selection_precedes_a_backlog zoom_draw_merges_a_ready_focus_batch --include-ignored --test-threads=1 --nocapture`。本轮复用同一次构建，三项执行共 0.14 秒，编译另计。

- 仅改连拍合入或接手比对时，工作区默认测试已含 `browsing::bursts::tests` 与 `jpeg_decode_handoff_`。另用 [Release 单项计时](../PERF_E2E.md#网格与胶片栏快速检查)和 D850 短巡检。只改配对时，直接复算旧窗口，新增显示条件用 `node --test --test-name-pattern='pre-layout viewport|matches displays|pairs Full input|ambiguous Full inputs' tests/perf/gpui-{perf,zoom-report}.test.mjs`。无需重建诊断版。

- 本轮修改了 Core 的前台保护，缓存命中与内存载荷两项合计 0.40 秒，GPUI 单图三项含 Z50 实拍共 1.74 秒。仅改网格先跑带 `quality-check` 的 `grid_draw_claims_only`，网格共 25 项 0.30 秒。Rust 工作区默认测试含 `oxy-core/contracts` 共 1,574 项通过、144 项默认忽略。WebView 只验 `HeifTileCanvas`，36 项通过，含启动约 0.70 秒。

- 仅改 [Metal 报告](../PERF_E2E.md#macos-单独测量-metal-呈现时间)时运行 `node --test tests/perf/gpui-metal.test.mjs`，共 6 项。本轮连同其他离线回放检查共 192 项，执行 0.35 秒。只有探针、渲染器或计时口径变化时才重建诊断版，单选居中、平移或切图中的相应场景。独立编译首次约 4 分钟，不计入日常测试。

- 当前 GPUI JPEG 两条改动分别是 `d27daa6b`（放大等主图时转色）和 `ae07f228`（主图合入后提交 Full）。前者工作区 Rust 1,601 项通过、146 项默认跳过。后者只改 GPUI，复用编译并跑 GPUI 全部日常用例。两次均通过格式和 Clippy。WebView 的 `Loupe` 和 `Thumbnail` 共 96 项通过。仅核对绘制暂停、取消和晚到结果时，另选 [HeifTileCanvas](../../apps/desktop/src/components/loupe/HeifTileCanvas.test.tsx) 的 6 项，本次 0.57 秒。

- 仅改 GPUI 批次保存、组内就绪率或取消归还，复用旧报告，直接运行 `node --test tests/perf/gpui-perf.test.mjs tests/perf/gpui-zoom-report.test.mjs tests/perf/preview-work.test.mjs`，本轮连同滚动等共 186 项用时 0.41 秒。网格先用 `grid_draw_claims_only`、`retiring_a_thumbnail_`，完整 25 项执行 0.32 秒。JPEG 分段和等待条件先用 `jpeg_fit_`，改像素时才加[两张实拍校验](../PERF_E2E.md#选择后立即放大)，本轮 oxy-media 十项含实拍执行 5.33 秒。48 张同版校准仅在放大基准发生变化时重复。改 JPEG 合入时机先跑[11 项定向检查](../PERF_E2E.md#选择后立即放大)，本次执行 0.99 秒。GPUI 316 项通过、27 项默认跳过，执行 2.07 秒。除非首图或放大出现新回退，不重跑完整实窗清单。

- **[缩短实窗退出检查](../research/2026-12-30-gpui-focus.md#one-early-lease-check)。** 十窗中六窗末帧各有一个 UI 租约，0.498～10.186 ms 后释放，检查实际等了 5358～5517 ms。现仅对末帧有占用的冒烟、滚动和放大窗口增加一次 50 ms 复核。UI 和读租约同时清零才提前结束。未清零仍用原截止时刻，禁止续租、代为释放或隐去失败。缩短等待会改变末帧后胶片栏继续工作的时间，前台样本和排空样本分开看。实测五窗无需等待，一窗短查归零耗时 63.38 ms，另一窗短查仍占用，按原期限终检耗时 5390.97 ms。离屏和三秒退出沿用独立检查。

- 仅改[每帧标记预算](../PERF_E2E.md#网格与胶片栏快速检查)时，选 `mark_budget_`、`zoom_draw_merges_a_ready_focus_batch`。改等待顺序再加 `refilling_the_first_paths`、`waiting_paths_keep`。本次 11 项定向 0.30 秒，GPUI 日常 309 项通过、26 项默认跳过，执行 2.00 秒，均不含编译。压力恢复单选 `resetting_prefetch_withdraws_only_the_speculative_requests`，真实显影按需另跑。带回执交付用 `batch_refresh_`，与帧预算、焦点合并共 5 项执行 0.29 秒。改容量或交付时再加 515 项检查，本次执行 0.59 秒。仅在预算行为变化或里程碑时重做实窗批量负载。

- 本轮本地提交 `ee3d0a27`（压力恢复）和 `e38c7219`（帧预算）。工作区 Rust 1,593 项通过、144 项默认跳过，叠加回执断言后另跑上述 5 项和 515 张检查。格式、依赖及 Clippy 通过。WebView 只跑 `Loupe.test.tsx` 和 `Thumbnail.test.tsx`，96 项通过，用时 1.35 秒。后续日常复用构建，优先按上行过滤，避免改动无关的编译特性。

- 只改 [GPUI 放大交付或排队顺序](../PERF_E2E.md#网格与胶片栏快速检查)时，复用 `quality-check` 构建，按需选 `zoom_draw_merges_a_ready_focus_batch` 或 `refilling_the_first_paths waiting_paths_keep selection_precedes_a_backlog`。整批 515 条刷新仅在涉及名额、排序或释放时追加。只改 [HIF 锐化回放设置](../PERF_E2E.md#选择后立即放大)用离线报告测试。改 Metal 缓冲再执行两项设备测试和对应实拍对照。

- 只改[队列中或活动读取的 XMP](../PERF_E2E.md#网格与胶片栏快速检查)时，单独运行 Core 的四项过滤用例。复用构建后本次执行 0.08 秒，扩展到元数据和相关词表共 51 项 0.51 秒，4 项默认跳过。排队与在读分开复现，窗口核对排空，跳过不相关的全相机重放。

- 仅调整[窗口配对分组](../PERF_E2E.md#网格与胶片栏快速检查)时，五项离线回归约 0.18 秒。366 份有效存档、3,729 次放大旧字段一致，另 1 份模拟报告仍拒绝。含兼容性存档，不能累计为放行样本。

- 改[单标签事务后的摘要](../PERF_E2E.md#网格与胶片栏快速检查)先选 `summary_vocabulary_rechecks_assignment_edits`。需要计时时再选 `summary_vocabulary_cost`。本次 Release 七项含十万关联执行 1.00 秒，编译 1 分 56 秒。合并回归只跑一轮工作区，Rust 1,582 项通过、140 项默认跳过，编译 2 分 43 秒。WebView 标签三文件七项通过，0.83 秒。

- 改 HIF 写入生命周期时先跑[编码与释放回归](../PERF_E2E.md#网格与胶片栏快速检查)。本次含 Metal 实拍的 8 项执行 3.48 秒。WebView 只跑瓦片和进度，40 项 0.85 秒。

- 只改[扫描卷报告](../PERF_E2E.md#放大时并行索引和标签扫描)时跑两项 Node 短测，本次 0.08 秒。改复制、清理或注册时再加 `zoom_scan_` 四项，本次执行 0.07 秒。分卷短测选两张实拍，实物设备和新策略再扩大对照。

- 改排队 XMP 只选 `pending_xmp_` 和 `warm_tail_`，改维护选 `background_prune_`，改解码接手选 `jpeg_decode_handoff_` 和 `developed_raw_can_share`。改词表修订号再加 [schema 2 与事务检查](../PERF_E2E.md#网格与胶片栏快速检查)。本轮第二组 65 项执行 1.08 秒。共享数据库初始化合并后跑一次工作区，Rust 1,578 项通过、136 项默认跳过，格式、依赖和 Clippy 通过。WebView 标签及元数据 4 个文件 18 项通过。另行启用的 200 条扫描在普通测试构建超时，Release 通过，[保留两个版本的失败](../research/2026-12-30-gpui-foreground.md#scanning-200-real-jpeg-paths)。

- [离屏播放和定位](../PERF_E2E.md#放大时并行索引和标签扫描)只在改播放或混合调度时开启。只改报告运行 `node --test --test-name-pattern='playback and seek' tests/perf/gpui-zoom-report.test.mjs`。本轮报告回归 132 项用时 0.25 秒，14 份既有扫描日志前后复算一致。WebView 摘要和胶片栏另测 17 项，约 1 秒。Rust 放大、后台准入、播放与标签定向用例共 33 项通过（其中 1 项随试验撤回），执行共 1.14 秒，共享构建等待和编译约 2 分钟，日常不为报告重建原生库。

- 仅改索引筛选、重试或词表选 [`indexed_filters_`、`summary_retry_`、`summary_vocabulary_`](../PERF_E2E.md#网格与胶片栏快速检查)。十万条关联用例默认跳过，改查询时单独执行。本轮定向 86 项通过，默认跳过 2 项。100 张不同 JPEG 各一轮 Release 实窗，热滚动 P95 均 16.69 ms，最长 16.70 ms，重复申请、错误、退出残留均为零。

- 本轮仅改筛选时选 `path_filters_keep`，播放器遮挡选 `standalone_video_`，直接原图退出选 `direct_thumbnail`、`rejected_full_original_`、`rejected_embedded_full_`。参见[筛选与退出](../research/2026-12-30-gpui-delivery.md#filters-that-only-use-the-path)、[macOS 绘制前取消](../research/2026-12-30-gpui-delivery.md#cancelling-a-cached-jpeg-before-imageio-draws)和[压力回放](../research/2026-12-30-gpui-delivery.md#memory-pressure-during-a-replay)。本轮合并验证 Rust 1,563 项通过、134 项默认跳过，格式、依赖检查和 Clippy 通过。WebView 4 个文件 70 项、离线报告 131 项通过，14 份旧报告复算一致。仅在里程碑追加多组实窗对照。

- 当前日常检查按路径选择。报告改动选 `HEIF completion`，收件箱选 `mark_batch_` 与 `largest_projection_holds_back`，摘要选 `summary_rows_`，预制图选 `selected_full_digest_`，索引选 `provisional_page_`，分组探针选 `zoom_scan_` 与 `offscreen scans|index-only zoom`。复算旧报告 20 份、124 次选择结果不变，探针和关联用例 5 项通过，含质量检查的 Clippy 已通过。合并时 Core 与 GPUI 定向 22 项通过，容量和实拍取消的其他分组见[交付记录](../research/2026-12-30-gpui-delivery.md#byte-budgets-for-queued-marks-and-tags)。分组探针合入后离线报告 129 项、WebView 短测 43 项通过。此前合并时工作区 Rust 1,535 项通过，131 项默认跳过，格式、依赖、Clippy 通过。Metal 比对 40 项无像素差异，100 张实拍实窗热滚动 P95 为 16.68 → 16.69 ms，单对只查回归。

- 上一轮按改动选择[短测](../PERF_E2E.md#网格与胶片栏快速检查)。慢读 1 项 0.06 秒，GPUI 摘要 4 项 0.21 秒。批量编辑日常用小容量，变更名额或释放规则时再加 515 项整批。JPEG 压力和方向 4 项含实拍 5.88 秒，原生 ImageIO 7 项 3.68 秒。离线报告 155 项通过。WebView 元数据与 HEIF 共 6 个文件 68 项、类型、构建通过。仅在本次里程碑合并后跑工作区 Rust 1,526 项通过、131 项默认跳过，格式、依赖、Clippy、界面基准与 40 组 Metal 回读通过。数字均不含编译。HIF 裁块和整帧交接的对照分别保留，独立色彩基准的历史失败没有据此销项。

- 仅改[队列观测](../research/2026-12-30-gpui-return.md#measuring-pending-full-tiles)时用 `tile_queue_` 两项和[两项报告短测](../PERF_E2E.md#网格与胶片栏快速检查)。工作区 Rust 1,514 项通过、129 项默认跳过，格式、依赖和 Clippy 通过。离线报告 147 项 0.22 秒。

- [RAW 邻图接续](../research/2026-12-30-gpui-return.md#one-development-for-two-consecutive-neighbors)单测用 `advancing_to_the_same_raw_neighbor`，改原生交接时再跑[六项短测](../PERF_E2E.md#网格与胶片栏快速检查)。本次含映射与换源八项共 3.50 秒，原生测试必须能访问 Core Image。离线报告 146 项共 0.20 秒，工作区 Rust 1,512 项通过、129 项默认跳过，格式、依赖与 Clippy 通过。

- 仅改[标记和标签分批](../research/2026-12-30-gpui-return.md#a-backlog-of-marks-and-tags)时单跑 `selection_precedes_a_backlog`，本次同组 21 项共 0.41 秒。仅改 [RAW 准备顺序](../research/2026-12-30-gpui-return.md#opening-a-raw-before-taking-the-sensor-permit)时单跑[三项隔离检查](../PERF_E2E.md#网格与胶片栏快速检查)，本次含实拍共七项 3.33 秒。合并后工作区 Rust 1,512 项通过、128 项默认跳过，依赖、格式、两组 Clippy 和 GPUI 质量检查通过。

- [RAW 折返和解码接手](../research/2026-12-30-gpui-return.md)先分清显影在途和已显影 JPEG 在途。前者用[原生检查](../PERF_E2E.md#网格与胶片栏快速检查)，此前五项执行 3.45 秒。后者只改 GPUI 交付时用 `developed_raw_can_share` 与 `jpeg_decode_handoff`。工作区 1,510 项通过、127 项默认跳过。随后 GPUI 257 项通过、22 项默认跳过。Metal 质量检查和两张 TIFF 通过，2043.ARW 的[独立色彩基准](../research/2026-12-30-gpui-return.md#camera-guard)与此前一样超限，4.95 > 3。

<details>
<summary>按改动类型选用的历史短测与复算入口</summary>

- [出队后加入或撤回、迟到取消和内存压力](../PERF_E2E.md#网格与胶片栏快速检查)五项共 0.61 秒。GPUI 日常入口覆盖同组用例，复用构建 314 项通过、27 项默认跳过，用时 4.50 秒。工作区 Rust 1,509 项通过、126 项默认跳过。WebView 只跑受影响的 84 项和一对 WKWebView 锚点检查，类型检查和构建通过。

- 只改 HSP 交接报告时用[两项离线检查](../PERF_E2E.md#网格与胶片栏快速检查)，含启动 0.17 秒。原生交接另跑六项含 RAW 与 HSP 实拍，编译后共 5.33 秒。本次 12 份旧报告复算逐字节一致，离线 145 项通过，工作区 Rust 1,505 项通过、126 项默认跳过。

- 只改 [HSP 放弃绘制](../research/2026-12-30-gpui-hlg.md#five-rapid-selections)时用 [两项取消短测](../PERF_E2E.md#网格与胶片栏快速检查)，执行 0.41 秒，含 Cargo 启动共 0.95 秒。跨原生接口时用同一命令的八项检查。本次工作区 Rust 1,505 项通过、125 项默认跳过。WebView 仅受影响路径 70 项。

- 优化后[选片不足 3 秒](../research/2026-12-30-gpui-hlg.md#completed-runs-under-three-seconds)仍能复算排空成本，12 份实窗报告共 0.10 秒。两版工作线程累计占用中位数 5.946 → 3.026 秒，包含等待。离线套件 143 项通过。单改[胶片栏可见范围或预读重置](../PERF_E2E.md#网格与胶片栏快速检查)时只需 3 个过滤词，带相邻场景的 11 项用时 0.49 秒。日常 307 项复用构建 3.17 秒。

- 只需比较[前 3 秒及排空时的并发](../research/2026-12-30-gpui-warm.md#overlapping-workers-during-the-last-zoom)时，直接运行 `node tests/perf/preview-work.mjs <已有报告…>`。12 份日志重算共 0.05 秒，所有旧字段保持一致。离线性能套件共 142 项通过。

- [只改 GPUI 首图倍率、拖动和锚点](../PERF_E2E.md#网格与胶片栏快速检查)时，保留工作区编译特性，单跑 `--bin oxyviewer-gpui` 下的相关用例。已跑日常入口即可省略。复用构建时 GPUI 日常 306 项、25 项默认跳过，共 3.68 秒。本次跨媒体层的 26 项聚焦回归执行约 1.78 秒，和 Release 同时重编时总共 104.72 秒。[完整记录](../research/2026-12-30-gpui-warm.md#quality-and-fast-checks)含工作区 1,504 项和 WebView 短测 70 项。

- 仅改放大统计时，先复用 [GPUI 放大报告](../PERF_E2E.md#选择后立即放大)。2、4、8、12 张 JPEG 循环的 4 份窗口报告合计 144 次放大，原回放合计 59.55 秒，读入后复算约 9 毫秒。按 `byFormatAndDelay["JPG/150"].byPreview` 区分预览复用。直接处理日志时仅按延迟分组，不推测格式。

- [邻图与索引让行短测](../PERF_E2E.md#网格与胶片栏快速检查)前 3 项测 GPUI，后 4 项测索引。单独检查 HDR 的 2 项实拍测试串行用时 1.94 秒。GPUI 画面基准和 40 项边缘检查通过。5 张实拍空载和带扫描各跑一轮，索引和标签扫描分别在 524 和 565 ms 完成。两轮退出均无遗留租约、读取或丢失的追踪事件。普通 Release 实窗检查在启动前检测到锁屏。

- [GPUI 实窗中途锁屏](../PERF_E2E.md#实窗锁屏与离屏复测)时，仅在一整个采样间隔没有新输出且确认锁屏后提前停止。30 张默认总超时为 660 秒，模拟锁屏的无界面进程在 10.04 秒退出，失败记录保留已收到的采样和追踪，既有成功报告未变。未锁屏或状态未知时不缩短慢图超时。

- 日常 GPUI 浏览和放大合用 [`pnpm test:gpui:browse`](../PERF_E2E.md#网格与胶片栏快速检查)。已覆盖另两个 Rust 入口的全部 154 项默认 GPUI 回归，以及通知、隐藏纹理、预热折返、目录匹配、分卷记录和 RAW 租约。只改槽位交接、远处预热或 JPEG 预算时，按同节过滤 6 项用时 0.59 秒。改动 GPUI 网格通知时另跑事件双通道。分卷报告可复用已有对应字段的日志。

- 首屏用 `pnpm gpui:perf grid 1 目录`，打开后 3 秒退出用 [`pnpm gpui:perf grid-exit 1 目录`](../PERF_E2E.md#gpui-网格首屏与短暂停留)。100 张实拍普通 Release 重访约 3.4 秒。检查预热总消耗和热滚动再用 `scroll`，本次为 6.3～6.6 秒。
- [GPUI 快速检查](../PERF_E2E.md#网格与胶片栏快速检查)复用构建后 3.35 秒，300 项通过、25 项按需运行。只改筛选计数时 4 项 Release 检查 0.06 秒，原生 JPEG 和 TIFF 7 项 2.05 秒，6 项播放遮挡和元数据检查 0.62 秒。工作区 Rust 1,496 项通过、120 项默认跳过。格式、两种 Clippy、依赖、141 项报告与回放测试、40 组 Metal 边缘检查、视频覆盖和[三张实拍画质及预览预算](../research/2026-12-30-browse-pressure.md#window-and-camera-cross-check)通过。WebView 只测受影响的预加载行为，另通过类型检查、884 项前端测试和构建。

- 上轮 [GPUI 快速检查](../PERF_E2E.md#网格与胶片栏快速检查) 284 项通过、23 项默认跳过，复用构建 2.37 秒。按改动范围单跑 GPUI 14 项用时 1.25 秒，媒体 13 项 0.45 秒。工作区 Rust 1,479 项通过、114 项默认跳过，格式、两种 Clippy、依赖、119 项报告测试、45 项 WebView 短测与 TIFF/HSP、订阅和租约聚焦检查通过。GPUI 画面基准、播放和 40 组边缘比较通过。[六张实拍](../research/2026-12-30-gpui-neighbors.md#mixed-work-and-camera-checks)首次和重复预览均在预算内，松下 HSP 与索尼 ARW 仍有两项既有色差失败。

- 此前 [GPUI 快速检查](../PERF_E2E.md#网格与胶片栏快速检查) 279 项通过、22 项默认跳过，复用构建 2.16 秒。仅复核上述改动可选其中 9 项，1.01 秒。工作区 Rust 1,470 项通过、112 项默认跳过，两种 Clippy、格式、依赖、81 项报告测试及 45 项 WebView 短测通过。另测[四张相机画质与服务预算](../research/2026-12-30-gpui-neighbors.md#final-binary)、尼康两张 TIFF 逐块和缓存命中、播放与 40 组 Metal 边缘比较，均通过。

- 上轮 [GPUI 快速检查](../PERF_E2E.md#网格与胶片栏快速检查) 273 项通过、21 项默认跳过，含 13 项 HIF 取消、TIFF 和分块检查。工作区 Rust 1,464 项通过、109 项默认跳过。另测真实 HIF 和 D850 租约、Z6 与 Sigma 全图逐块一致性、播放覆盖和 [4 张相机画质与服务预算](../research/2026-12-30-gpui-cancel.md#camera-and-ui-checks)。两种 Clippy 配置、格式、依赖与 GPUI Metal 画质通过。WebView 抽查 3 个文件 45 项通过，1.28 秒。无 IPC 变化。

- 前一轮 GPUI 日常 263 项通过、19 项忽略，复用构建用时 2.02 秒。只改预读瓦片、撤销或摘要时先跑 10 项，用时 0.48 秒。两组实拍 JPEG 逐块检查合计 12.72 秒。工作区 Rust 1,460 项通过、103 项忽略，两种 Clippy 配置、格式、依赖和 53 项报告测试通过。WebView 抽查 HEIF 瓦片、胶片栏预读和租约，3 个文件 45 项通过。GPUI Metal 画质和视频检查通过，四张实拍 JPEG 的独立相机参考及服务预算通过。前一轮 HSP 和 ARW 的参考误差仍待处理。

- 上轮 GPUI 日常 261 项用时 1.89 秒，默认忽略 17 项。只测平移、瓦片和标签时用 13 项，用时 0.39 秒。HSP、优先级和转码取消的 7 项含实拍，编译后用时 1.21 秒。工作区 Rust 1,458 项通过、101 项忽略，两种 Clippy 配置通过。WebView 只抽查 HEIF 瓦片、胶片栏预读和租约，3 个文件 45 项通过。GPUI 画面基准和视频遮挡通过。混合五张和两张往返都无剩余租约、读取或丢失的追踪事件。复测时锁屏，未补实窗。

- 前一轮复用构建，GPUI 短测 256 项通过、17 项忽略，用时 1.85 秒。只改移除后的像素回收时单跑 8 项，复用编译后合计 0.39 秒。JPEG 接手、RAW 升级和发送标记共用 14 项检查，用时 0.50 秒。2043.ARW 原生首次显影与缓存逐块比对 1.53 秒。邻图内存压力、网格回收、取消复制、连续缩放和同帧平移可单跑同节 9 项，实测 0.49 秒。只改 JPEG 交付顺序和颜色转换可单跑 4 项，用时 0.52 秒。[四张实拍逐块比对](../PERF_E2E.md#网格与胶片栏快速检查)编译后用时 6.08 秒。[RAW 取消和空闲回收](../PERF_E2E.md#网格与胶片栏快速检查)可单独选实拍回归，编译后各 0.06 和 0.95 秒。只查 RAW 许可可单跑 `blocked_neighbor_staging`，编译后用时 0.02 秒。只改交接时按[同节实拍短测](../PERF_E2E.md#网格与胶片栏快速检查)追加 HIF 与 RAW 两项，编译后共 1.23 秒。只改 GPUI 放大报告时单跑 51 项，见[定向命令](../PERF_E2E.md#网格与胶片栏快速检查)。[80 和 500 ms 连续切图](../research/2026-12-29-native-browse.md#replaying-rapid-navigation)可直接复算，100 张巡检每轮只计末张一次放大。工作区 Rust 1,447 项通过、101 项忽略。随后新增两项回收回归，复查 GPUI 二进制 229 项通过、15 项忽略，两种 Clippy 配置均通过。WebView 抽查人物分析控件、胶片栏预读和租约 3 个文件，12 项通过，用时 0.94 秒。放大报告与回放驱动当时 78 项通过。此前 WebView 10 个文件 178 项通过。此前带独立视频夹具的 GPUI 画质基准通过。21 张实拍预览时延达标，19 张 JPEG 与 1531.NEF 的画质通过，2043.ARW 相机参考误差最高通道两版均为 4.95，超过 3。

- 涉及缩略图交接可[单独复测连续 20 次切目录](../research/2026-12-29-gpui-window.md#a-short-folder-switch-check)。`OXY_GPUI_JUMP=switch` 配合 `--perf-scroll --offscreen`，两次 12.26 和 9.78 秒，完整画质检查 14.20 秒。三个会话均检查了全部 21 个目录及退出租约。

- [预读取消和视频覆盖](../PERF_E2E.md#gpui-跨页选择与切目录)短测包含实拍 ARW 时共 9 项，编译后约 0.75 秒。视频覆盖场景可在已有质量检查中传入 `OXY_GPUI_VIDEO_FIXTURE`，不重复启动独立检查。

- 仅改缩略图队列时，运行[满槽与反转短测](../PERF_E2E.md#网格与胶片栏快速检查)。标签、清理和邻图共享预算可共用一次 `cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- manual_tag_scan_yields paused_scan_resumes cancelling_a_deferred_warm prune_ nearest_neighbor_rechecks next_camera_full_consumes_predecoded_pixels --include-ignored`。本机有实拍 ARW，19 项运行约 2.3 秒，编译另计。WebView 仅验证预览调度、滚动采样和胶片栏，25 项通过。

- [GPUI 原始窗口日志复算](../research/2026-12-29-loupe-pan.md#replaying-raw-window-logs)同样支持下方命令。57 份窗口记录的 75 次放大逐项核对通过，读入后统计约 11 ms。单独拒绝 4 份快速切图记录。窗口 JSON、窗口原始日志和离屏记录分组复算，保留原命令确认照片顺序。

- [GPUI 平移日志复算](../research/2026-12-29-loupe-pan.md#reusing-gpui-pan-reports)可对已有报告使用 `node tests/perf/gpui-zoom-report.mjs --pan` 或 `--pan-step`，后接同场景报告路径。18 份旧报告 317 次放大、634 次平移，读入后逐份汇总约 16 ms。不会把适屏和稳定预览耗时相加，未测再次放大时留空。

- GPUI 瓦片、邻图交接、跨页与索引共用一次短测 `cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- jpeg_decode_handoff only_matching_jpeg_full completion_follows_queued pending_tiles_share snapshot_neighbors_stop single_root_yields_to_foreground_between_commits cancelled_index_enumeration portable_scan_reports_batches`。本次复用编译产物准备 1.06 秒，GPUI 7 项运行 0.03 秒，索引 3 项运行 0.49 秒。只测[重复点选](../PERF_E2E.md#选择后立即放大)时给 `--perf-rapid` 连续两次传同一文件。

- [性能探针增量判断完成](../research/2026-12-29-grid-work.md#incremental-completion-checks)只回放一次历史。复用已有 1,100 张 HIF 记录，3,704 条事件的判断耗时从 115～151 ms 降到 0.32～2.59 ms，完成位置相同。仅计离线判断耗时。

- 只改预热补位、空格放大或邻图像素准入时，用[预热与预算短测](../PERF_E2E.md#选择后立即放大)。WebView 22 项约 0.64 秒，Rust 3 项运行约 0.09 秒，编译另计。两组已纳入 `pnpm test:zoom`，本次合计 471 项通过。

- 只改视频定位或音量时复用 [macOS 视频短测](../PERF_E2E.md#macos-视频定位短测)。编译后读回编号帧约 1 秒，跨视频音量偏好、快速控制和关闭共 0.46 秒。原生定位计时和读回分开。

- 只改 GPUI 在途 JPEG 交接时，可用 `cargo test --locked -p oxyviewer-gpui --features quality-check --bin oxyviewer-gpui -- jpeg_decode_handoff only_matching_jpeg_full prefetched_jpeg`。编译完成后四项运行 0.11 秒，含交接时切图及生产者已发送后切图。报告解析用 `node --test tests/perf/gpui-zoom-report.test.mjs`，复用已有日志核对接管双方。

[macOS 回放窗口](../research/2026-12-29-loupe-pan.md#webkit-frame-delivery-on-an-unlocked-console)仅在测试时请求焦点，确认锁屏时放大、滚动和混合浏览提前退出并保留报告。此前两次未收到报告均等到 60 秒，正式构建普通放大 3.05 秒、含 25 步平移 3.49 秒。平移末张已就绪 RAW 仍有 139 ms 响应，未放行。

- `pnpm test:zoom` 已含 RAW 回切探针和 JPEG 适屏回退。已包含首帧前定位和离屏缩略图替换。复用构建后 2.77 秒，共 429 项通过（Node 46、前端 290、Rust 93），含旧地址续租。只核对这两条路径时可用 `pnpm --dir apps/desktop exec vitest run src/lib/diagnostics/navigationCacheProbe.test.ts` 和 `cargo test --locked -p oxy-media --lib jpeg_fit -- --include-ignored`，后者需要本地相机样片。工作区 Rust 本轮 1313 通过、84 忽略，另跑了上述实拍逐像素对照。

- [首个可绘制图层与首次输入](../research/2026-12-29-grid-work.md#first-drawable-layer-and-immediate-input)按同一选择复算。离屏首张实际输入延迟从 37～47 ms 修正到 0.066～0.322 ms，属于探针修正。新旧启动时序分开统计。报告短测用 `node --test tests/perf/gpui-zoom-report.test.mjs`。

- 标签摘要、扫描范围与重复 Ready 可共用一次短测 `cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- summaries_preserve_vocabulary duplicate_ready_summary tag_presence_cycles offscreen_thumbnails_resume scans_elsewhere overflowing_scan_scope tag_presence_filters_assigned`。改动批次调度时再加 [GPUI 空筛选短回放](../PERF_E2E.md)，设置 `OXY_GPUI_JUMP=filtered`。

- [按底图状态复算响应](../research/2026-12-29-grid-work.md#immediate-zoom-with-and-without-a-base)时，GPUI 和 WebView 各输入时序只用 `responseWithBase` 检查两帧目标，`responseWithoutBase` 另报。三轮 90 次 JPEG 放大可直接用旧日志复算。

- [同路径换源](../research/2026-12-29-grid-work.md#replacement-after-enqueue)在入队与解码之间替换文件，旧请求拒绝后再申请新版本。复用工作区编译产物，`cargo test --locked --workspace --features oxy-core/contracts --lib -- resources::preview:: cached_video_poster` 本轮相关 30 项测试本身共约 0.28 秒。

- 视频封面磁盘命中单跑 `cargo test --locked -p oxy-media --lib cached_video_poster`，无需视频运行库。使用已准备的运行库时追加 `video::runtime_tests` 并使用 `--include-ignored`，本轮 macOS Release 共四项约 0.15 秒，不含编译。

- [混合负载复算](../PERF_E2E.md#放大期间插入视频和后台扫描)每组 90 次放大约 0.045 秒。已修正关闭视频后检查第 5 张照片时探针重复打开视频的问题。先跑 `node --test tests/perf/zoom-smoke.test.mjs`，旧日志单列额外释放次数，不与新日志合并。

- WebView 切目录回收可单跑[六项回归](../PERF_E2E.md#webview-切目录与回收)，连同浏览器缓存和投影共 79 项约 0.71 秒。

- 普通邻图复用用 `pnpm --dir apps/desktop exec vitest run src/lib/cache/folderThumbnailCache.test.tsx src/lib/preview/fullPredecode.test.ts src/lib/cache/browserImageCache.test.ts src/lib/projection/imageProjection.test.ts`，本轮 78 项用时 0.53 秒。

- 只改 WebView HIF 监听时运行 `pnpm --dir apps/desktop exec vitest run src/components/loupe/HeifTileCanvas.test.tsx`。本轮 35 项用时 0.45 秒。焦点和视口的[离线复算](../PERF_E2E.md#选择后立即放大)可用已保存的完整日志。

- 只改 HIF 分段计算时运行 `node --test tests/perf/preview-work.test.mjs`。只改 GPUI 队列边界时用 `cargo test --locked -p oxyviewer-gpui pending_tiles_share`，只改 WebView 缓存恢复时用 `pnpm --dir apps/desktop exec vitest run src/components/loupe/HeifTileCanvas.test.tsx -t 'holds the displayed artifact'`。

- [首帧前输入与底图交接](../PERF_E2E.md#选择后立即放大)可分开检查。GPUI 三项编译后约 0.01 秒，WebView 六项约 0.63 秒。

- 只改滚动测速时用[离线复算](../PERF_E2E.md#复算滚动速度与折返)，四项 Node 回归约 0.05 秒。WebView 浏览短测已包含采样和复算。

- GPUI 只改补页游标时，先跑[三项分页短测](../PERF_E2E.md#网格与胶片栏快速检查)，编译后约 0.12 秒。补页期间切换失败用 `OXY_GPUI_JUMP=interrupted` 一次复查恢复、跳页、热滚动与退出。

- 只改网格跳转或缩略图替换时，先跑[折返与租约短测](../PERF_E2E.md#网格与胶片栏快速检查)。只改 Core 速度和范围时，10 项短测已编译后约 0.13 秒。

- 只改 WebView 视口调度时，先用[网格、胶片栏和调度短测](../PERF_E2E.md#网格与胶片栏快速检查)，本次 45 项共 0.95 秒。

- 只改 WebView 可见元数据交接时，先用[摘要与胶片栏短测](../PERF_E2E.md#网格与胶片栏快速检查)，本次 16 项共 0.64 秒。

- 只改 Nikon 机内预览时，先跑[头部和交付检查](../PERF_E2E.md#网格与胶片栏快速检查)，本次三个解析测试用时 0.02 秒，含真实相机和回退的 15 项 Release 检查用时 1.33 秒，均不含编译。

- 只改预览和人物分析统计时，用 `node --test tests/perf/preview-work.test.mjs tests/perf/gpui-zoom-report.test.mjs`，69 项约 0.10 秒。只改 JPEG 原图时按[短测说明](../PERF_E2E.md#选择后立即放大)逐字节比对，14 项 Release 组合检查用时 2.56 秒，不含编译。

- 网格、胶片栏和目录预热先用 [`pnpm test:browse`](../PERF_E2E.md#网格与胶片栏快速检查)，可单选 `:web` 或 `:rust`。已含同批可见项排序、空订阅交接和离线队列关联，复用构建后 284 项通过，约 2.75 秒。只复算旧日志时用 `node tests/perf/scroll-report.mjs --native report.json report.json.stderr.log`，四份旧记录的 447 次申请均已关联。无窗口检查跳页与排空时用 `--perf-scroll --offscreen`，无匹配筛选复查用 `OXY_GPUI_JUMP=filtered`。

- 日常先跑 [`pnpm test:zoom`](../PERF_E2E.md#选择后立即放大)，只改一端时选 `pnpm test:zoom:web` 或 `pnpm test:zoom:rust`。复用工作区编译产物后，198 项检查串行用时 4.00 秒，并行实测 2.28 秒。补充报告、资源恢复和索引让行后共 233 项，实测 2.45 秒。该命令无需窗口，不能替代实际时延测量。
- 只改普通或预读 JPEG 交接用 `cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- jpeg_overlap prefetched_jpeg`，本次 5 项约 0.14 秒，不含编译。
- [GPUI 放大离线复算](../research/2026-12-29-grid-work.md#reusing-gpui-measurements)使用 `node tests/perf/gpui-zoom-report.mjs <同组报告或离屏日志…>`，90 次选择约 0.05～0.30 秒。窗口与离屏分别运行，离屏日志不含文件名，需核对照片顺序。
- 只改统计时用 `node tests/perf/zoom-report.mjs <报告路径…>`，已有的 [3 轮 90 次选片](../research/2026-12-29-loupe-pan.md#rechecking-saved-zoom-reports)复算约 0.05 秒。撤回方案中有一次小缩略图出错后恢复，现已在离线和窗口检查中单列并报错。
- 仅验证早期输入和折返状态时可先跑[单图快捷键、滚轮及几何回归](../research/2026-12-29-loupe-pan.md#relative-zoom)，约 0.65 秒。验证两个旧 Full 占槽时可跑[两个队列回归](../research/2026-12-29-loupe-pan.md#full-workers-and-directory-changes)。
- WebView 放大改动先用 `pnpm perf:zoom` 跑一次 [5 张归档照片快速检查](../PERF_E2E.md#选择后立即放大)。[首次实测](../research/2026-12-28-browse-work.md#short-webview-zoom-checks)应用内耗时 2.4 秒，已分别记录焦点、可见区域和 Full。已就绪 RAW 仍有 158 ms 响应，未通过时延目标。
- 涉及 WebView 平移或适屏时改用 `pnpm perf:zoom --pan`，同一窗口增加边角、折返、适屏和重新放大检查，约 3 秒。只验证 HEIF 缩略图交接时可用[原生单张回归](../research/2026-12-29-loupe-pan.md#shared-thumbnail-lease)。
- 只验证 HEIF 邻图交接时可用 `node tests/perf/perf-e2e.mjs --scenario heif-preload`，三张归档样片按加载事件前进，实测约 1.5 秒。另有[超预算检查](../PERF_E2E.md#ui-cache-return-and-small-thumbnail-pressure)。两者只验证缓存和可见节点，150 ms 往返检查单独运行。
- GPUI 首帧输入先跑 `cargo test --locked -p oxyviewer-gpui --bin oxyviewer-gpui loupe::`，本次编译后 0.01 秒。RAW 缩略图租约先跑[派生读取短回归](../research/2026-12-29-loupe-pan.md#raw-thumbnail-input-leases)，再用两张照片核对退出。
- GPUI 超大 JPEG 平移改动先用 [两张照片的横移折返和像素核对](../PERF_E2E.md#选择后立即放大)。首轮 Release 像素核对约 2.7 秒，不含编译。只改区域解码可单跑原生 11 项，编译后约 0.62 秒。窗口时间与解码时间分开记录。
- [最新快速检查](../research/2026-12-29-loupe-pan.md#short-checks-after-the-jpeg-change)已含边缘色度和锁屏回归。复用编译产物时 291 项共 2.68 秒。确认锁屏后 GPUI 正式窗口测试提前报错，离屏回放仍可继续，不能代替正式窗口结果。
- 只改原图注册或 JPEG 头部时，用 `cargo test --locked -p oxy-media --lib -- cancelled_original original_jpeg_metadata metadata_prefix jpeg_transform::`。只改缓存清理准入时复用 `resources::cache::tests`。大图 `pan-step` 一次覆盖平移、适屏、底图升级和再放大，无需为每步另开进程。

- 只改 GFX 临时底图时，`pnpm test:zoom:rust` 已含段边界测试，复用编译产物时 75 项通过，共 1.42 秒。实图可按[快速检查](../PERF_E2E.md#选择后立即放大)分别选择 `gfx_interim`、`gfx_interval` 或 `gfx_split_preview`。直接对比原图窗口和整个适屏预览时使用 Release，避免调试构建逐像素比对过慢。

- 只改缩略图时可用 [Release 短检查](../PERF_E2E.md#ui-cache-return-and-small-thumbnail-pressure) `node tests/perf/perf-e2e.mjs --folder "$photos" --retain-thumbnails 30 --cold-cache`，数量填目录直下实际照片数。30 张 JPEG 应用内 1.57 秒，检查全部解码保留、四次热跳转和零重复请求。连续滚动另测。
</details>

- 日常修复先跑直接受影响的单元和集成测试，配合一个能复现问题的隔离 Release 场景。按仓库验证矩阵完成对应检查。相同构建、夹具和负载下已通过的结果直接复用。
- 试验先指定一个收益指标和放大保护指标。若没有明确收益，或出现错图、细节损失、明显回退，停止扩大测试，撤回试验。只有准备保留的候选或需要定位的可复现回退才做多轮配对。
- 架构迁移完成、调度或缓存策略改变、像素交付改变等里程碑，再按受影响范围执行整组对照。阶段放行保留原有样本要求。长时内存、全相机清单、不同介质和全表重放只在对应里程碑或最终验收执行。快速检查不能替代放行结果。

覆盖 JPEG、带合格机内 JPEG 的 RAW、需显影的 RAW、HIF、超大照片及视频混合目录。
两端分别记录本地 SSD 和真实网络卷结果。设备、平台或样本缺失时列出缺口，不跨平台推断。

- [x] 就近添加调度、取消、优先级、失效及资源释放回归。按 [CONTRIBUTING 验证矩阵](../../CONTRIBUTING.md#tests-and-verification)及 [Rust 规则](../RUST_STYLE.md)运行适用检查。跨端改动跑前端及 Rust 两组，IPC 变化运行 `pnpm contracts:generate`、`pnpm contracts:check` 和 `pnpm check`。
- [x] WebView 跑 [Release E2E](../PERF_E2E.md) 和新增的未就绪缩放场景。GPUI 使用 `pnpm gpui:perf` 的 `full`、`heif`、`loop` 模式及新增快速切换探针。像素改动执行[相机套件](../../tests/cameras/README.md)和适用的 `pnpm gpui:quality`。现有循环探针等待 Full 完成，不能单独验证连续导航。
- [x] 正式窗口检查 73%、100%、200% 的实际比例、焦点和移动。隔离应用状态，结束后关闭测试实例。每阶段在 [research](../research/README.md) 保存脱敏的对照记录，列出版本、环境、样本、变化、失败、缺口和保留或回退决定。只把验证通过的行为写入当前文档。

# 浏览与媒体性能：重构必须保留的约束

本文总结目录浏览、缩略图、媒体缓存和队列诊断已经验证的关键约束。
修改这些路径时，应同时核对 [性能预算](PERFORMANCE.md)、相邻回归测试及目标平台实测。
这是防止回归的设计依据，不是要求永远保留现有实现；替代方案必须证明同样的正确性和交互行为。

## 1. 首屏与后台工作分开

- 打开目录只返回廉价、非递归、分页文件摘要，不同步完成索引、元数据或媒体生成。
- [Windows 完整扫描](research/2026-12-30-windows-browse.md#ntfs-十万文件首屏与退出复测)只对同一次目录枚举返回的单个文件名复用路径前缀。
  路径拼写和资产 ID 必须与逐项拼接一致。普通文件沿用枚举属性，链接仍复核目标。
  枚举结束后再配对 XMP，取消时不能发布部分结果。
- [索引等待临时名称页补全](research/2026-12-30-gpui-delivery.md#index-progress-after-a-provisional-page)时，在迁移锁外登记需求。
  只有确实等待的目录和已占用扫描锁的在途扫描可以在持续前台压力下分片推进。
  普通复核先在锁外等静默，拿锁后再检查。换根或取消时撤销需求，最终清理仍等空闲。
- 首屏后才持续取得余下分页；页与页之间让出浏览器渲染机会，不能把后台任务放进一个
  连续同步循环，也不能把“第一页请求成功”当作“首屏已经绘制”。
- 调度 intent 只调整工作顺序，不等于已经提交实际媒体任务。整目录预热必须实际调用
  thumbnail 请求，并确认浏览器完成解码和保留；不能只数 native Ready 或磁盘文件。
- 后台预热保留低优先级和有界在途数量；可见/附近图片继续优先。不要只增加线程数来掩盖锁等待。
- WebView 同时按标签有无和星级、颜色或旗标筛选时，标签条件在分页前就生效。
  等匹配页全部成功后，再从无筛选的目录页补齐预热，排除已列出的命中项。
  只按星级、颜色或旗标筛选时复用原有的元数据分页。
  缩略图和 XMP 预热保留顺序页与远端页各自的身份。跳页时从首个变化的页
  复查已经访问过的范围，未访问到的变化不影响当前进度。相同版本移到另一页时
  保留在途预热，移出候选或换源则取消。整批失效仍从头检查。
- WebView 网格只从当前可见候选里提级选中图。不要为选择或翻页发送整目录调度清单。
  同批可见卡片把首位留给活动图，其他卡片沿用空间顺序。首发仍用 Visible，
  由视口调度负责 Loupe 提级和移出后的降级。
  同一微任务内待发的缩略图按仍在订阅的最高优先级和排名排序，避免先挂载的屏外卡片抢占工作线程。
  提交前已经没有订阅者的条目立即移除，后续订阅不能加入不会再启动的请求。
  视口离开后，若在途请求只剩目录预热订阅，按后台优先级继续，完成或取消后释放调度意图。
  网格和胶片栏从挂载范围中取允许启动的候选，再跳过已有对应版本目录副本的路径，
  保留单图自己的优先级。单张失效、替换或整批清空后恢复缺失项的排序。
  折返到同一范围时，只有 Core 已确认的调度可以省略。失败后允许下一次更新重发。
  连续滚动时可推迟后方远处新挂载的网格卡片申请，大幅跳页时才同时收紧前方。
  胶片栏单步跨过至少四屏时只推迟前方最远两张新卡片，后方保留全部十二张。
  连续滚动或停止时恢复申请。胶片栏滚动不改变主图 Full 的订阅。
  不能因越过缓冲边界中断已开始的订阅。速度按真实视口位移和时间计算，
  测量行、静止重绘与胶片栏不能改变网格的运动方向。
  等待中的卡片只观察预热结果，不得提前释放预热器正在交接的资源。
  同一版本的目录副本正在传输时，新挂载的小图可以共用它。等待原生结果的请求仍须允许提级。
  网格和胶片栏单纯滚动时复用上次定位结果和多选集合，
  不为每次虚拟行更新遍历整个目录或整份选择。换页、筛选和选择变化后重新核对相关数据。
- GPUI 只在连续载入的前缀内预热，先取筛选匹配项，再取同目录其他图片。
  筛选结果为空时，每次补页仍能唤醒预热和摘要。选图挤掉旧请求时只补遗漏的下标，
  不回退整目录游标，取消尚未返回的请求仍占用四个槽位之一。
  选中图既未保留也未在途且四槽已满时，可先[领取一个已返回结果](research/2026-12-29-gpui-window.md#a-completed-thumbnail-before-selection)。
  同步领取不等待或补普通请求。原回调必须核对同一通道，不能结算复用下标的新请求。
  显式放大 [JPEG](research/2026-12-29-gpui-window.md#distant-thumbnails-before-the-first-jpeg-tile)
  或 [TIFF 和 HSP](research/2026-12-30-gpui-neighbors.md#distant-thumbnails-during-zoom) 时，
  从放大输入开始保护当前图，包括[底图尚未到达时](research/2026-12-30-gpui-neighbors.md#holding-distant-reads-before-the-first-base)。
  [首块细节进入放大图层](research/2026-12-29-gpui-fit-input.md#the-first-visible-jpeg-tile)前暂停新增远处预热。
  屏外、仅已接收或被不同裁幅遮住的瓦片不算可见。保留选中、可见和邻近请求，不撤销在途读取。
  平移或缩放改变视口时，下一次绘制前不能凭上个视口的瓦片恢复远处预热。
  [空格切倍率或超大 JPEG 改变视口](research/2026-12-29-gpui-fit-input.md#distant-reads-before-the-new-viewport-is-drawn)
  时，上一页完成不能代替本次绘制。已完成的非分页整图仍可直接复用。
  有可见细节、结束放大、完成或失败后恢复原预热位置。分页缺口始终按实际载入范围判断。
  [筛选后不显示胶片栏](research/2026-12-30-gpui-hlg.md#returning-to-a-filtered-folder)也要恢复目录预热。
  单独打开一张照片仍无需申请整目录缩略图。
  虚拟列表测量行不能改写真实视口。只有整个非空视口等待快照补页时才收紧该场景的
  预热准入，保留选中图提级。空筛选、目录卡片和失败待重试的分页仍能继续预热。
  网格与胶片栏共用四槽调度，按各自视口的位移和耗时给附近照片排序。
  使用快照下标跳页时，附近候选在可见范围两侧遇到第一个缺页就停止。
  补入的页面可能改变末页在已加载列表中的位置。即使[最后一个缺页已补齐](research/2026-12-29-grid-work.md#closing-the-last-gap-before-the-viewport)，
  也须在下一轮补位前按原视口重算范围。筛选、分组和目录卡片仍使用各自的显示顺序。
  不能把上一次跳页保留的远端照片排到附近。筛选和折叠连拍仍按显示顺序判断相邻性。
  [连拍续页](research/2026-12-30-gpui-browse-checks.md#updating-the-grid-after-a-burst-page)只重新过滤可能延长的末组和新页。
  用快照下标在折叠后的网格中定位替换范围，保留已闭合组、展开状态和未扫描尾部。
  首次出现组时补齐网格下标，筛选、隐藏和跳页补入仍按完整可见顺序重建。单图和胶片栏不折叠。
  胶片栏仅将与视口相交的缩略图列为可见，边缘预挂载项按附近照片参与排序。
  切换滚动轴、胶片栏自动居中或删除后限幅时清除旧方向，再从新位置采样。
  网格与胶片栏[切换后首次布局前](research/2026-12-29-grid-work.md#switching-between-grid-and-filmstrip)，
  缩略图和摘要都不能沿用另一视图的可见范围。等待新视口时仍允许选中图提级，
  普通预热最多补到一个在途请求。仅真实测量能切换视口归属。
  [胶片栏重新居中](research/2026-12-30-gpui-hlg.md#reading-summaries-after-the-filmstrip-moves)后，
  先构建主图并按新视口选择可见摘要，再推进普通摘要。隐藏胶片栏也要读取当前照片的摘要。
  [网格中重设预读量](research/2026-12-30-gpui-hlg.md#cancelling-a-metadata-batch-in-the-grid)后，
  打开同一次选择的单图预览不能重新激活旧的邻图详情批次。
  即使[四个缩略图槽位都已占用](research/2026-12-29-grid-work.md#reordering-queued-thumbnails-in-a-full-viewport)，
  仍按同一显示顺序、缺页边界和滚动方向重排等待中的请求。只在优先级变化时批量更新，
  同级按原入队顺序处理。选中图单独提级，已经启动的读取不重启。
  [慢滚结束](research/2026-12-29-grid-work.md#ending-a-slow-scroll)后，只有静止范围外仍按附近排队的
  缩略图需要复查。至多保留一个唤醒任务，到期后按最新视口和采样时间重排，
  不补发、不重绘。请求提前完成或目录被替换时取消唤醒。
  独立视频播放成功后立即降低隐藏网格的优先级，图库视频仍保留胶片栏视口。
  [切目录或关闭窗口](research/2026-12-29-gpui-window.md#retiring-a-folder)时关闭旧缩略图的回复通道，
  在复制和像素转换中检查失效。已交付的资源仍须释放 UI 和读租约。
  同一目录中滚出视口的图片保留预热资格。
- GPUI 批量标签写入成功后，对操作时确定的目标[一次更新可见集合](research/2026-12-29-gpui-window.md#updating-a-filtered-selection)。
  每项仍须向 Core 复核，手动移除标签不能抹去其他来源。同批元数据与标签按最终状态筛选，
  标签代次过期时仍应用有效元数据，重新请求受影响的标签。
  摘要只在同一资料库的[词表修订号](research/2026-12-30-gpui-foreground.md#reading-summaries-during-a-tag-scan)不变且仍有读者时复用词表和索引。
  标签定义和有效关联的增删改在同一事务内推进修订号，包括单独调整排序或使用时间。索引和内嵌观察值不改变词表。
  路径关联和内嵌版本每批按同一快照读取。换目录后重新同步父子关系，恢复筛选时复核标签 ID。
  可见项与重试重叠时只请求一次。后到的新失败、修改和扫描仍能重新安排读取。
  [仅标签待读的行积压](research/2026-12-29-gpui-stages.md#rereading-tags-on-the-current-photo)时，
  在每批 64 项内优先核对可见的选中照片，保留已安排的摘要和重试。
  新版摘要的星级、旗标和颜色均未变化时，只推进该行拒绝旧回复的版本，
  [保留多选统计](research/2026-12-29-gpui-stages.md#unchanged-marks-in-newer-summaries)。标签仍单独核对。
  筛选后[状态栏的多选数量](research/2026-12-30-browse-pressure.md#counting-selected-photos-in-a-filtered-grid)和检查器共用失效条件。
  只读数量时不提前汇总标签。检查器须补齐缺失的标记，切换同样大小的选区也要重新核对。
  汇总时可[从较小集合求交集](research/2026-12-31-gpui-revisions.md#filtered-selections)，不改变批量命令的目标顺序。

- 手动标签扫描核对[缺失分支](research/2026-12-29-browse-admission.md#between-missing-tag-branches)
  时，在逐个复查路径前让行。等待期间不占用读写连接和快照锁。恢复后复核取消和路径，
  保留独立根与重新出现的目录，不在已开始的事务中等待前台。

## 2. 快路径中不得遍历整个缓存

本次主要退化来自每次 `DiskMediaCache` 构造都遍历 staging，以及每张图完成后立即全库清理。
缓存越大，每个请求越慢；累计工作接近反复执行 `1 + 2 + ... + N`。

- 构造、命中和逐图回复不得扫描其他源目录。启动清理与发布后的容量维护由一个后台 worker
  合并触发；命中缓存不触发清理。当前实现两次维护至少间隔五秒。
  Core 收到[预览写盘成功回调](research/2026-12-29-browse-admission.md#cache-writes-after-a-selection-change)时，
  即使原投影已被替换也要通知容量维护。失败回调不触发维护，过期投影不得重新发布。
  间隔结束后，如共享前台保护仍生效，维护线程在打开缓存前最多再等约五秒。
  若打开时空闲而[清点结束时已有前台读取](research/2026-12-30-gpui-foreground.md#before-the-first-eviction)，
  取得首个删除锁前让行至多 300 ms。打开时已忙的首批沿用启动准入，不叠加等待。
  [每核验 32 个删除候选](research/2026-12-29-grid-work.md#yielding-between-eviction-batches)，
  如还有候选，下一批开始前再让行至多一个前台静默期（300 ms）。核验后因租约等原因
  跳过的文件也计数。等待期间不持有缓存锁，不延迟用户主动清理或更新配置。
- 后台维护在枚举缓存、检查租约、逐项删除和结束前响应退出信号。
  已删除文件的清单修复必须完成后才能退出。后台无需用量时[跳过淘汰后的全库复扫](research/2026-12-29-browse-admission.md#background-eviction-without-a-second-inventory)。
  需要返回用量时，发生过淘汰尝试就按实际文件重新统计，取消时不得返回部分结果。
- 用共享锁枚举候选；不要在全库遍历期间持有全局独占文件锁。
- 仅首次缺少缓存代次文件时，才获取清理使用的独占锁并再次核对。迟到的初始化不能将清理后的代次写回零。
- 删除之前，必须在短独占区内重新验证 generation、文件状态和最新 lease；只修复涉及的清单。
  候选在枚举后可能被替换、被租用或因 clear 失效，枚举结果不是删除授权。
- [缓存清单发布和修复](research/2026-12-30-gpui-warm.md#writing-one-cache-manifest)合并 JSON 字段写入。
  先显式刷新写缓冲，再同步临时文件、原子替换并同步目录。写入或刷新失败必须返回错误。
- 限频扫描仍是 O(N) 后台 I/O，并非零成本或严格实时容量限制。若改成增量计数，要解决重启、
  并发发布、失败写入和跨进程修改的对账问题，不能只加一个会漂移的内存计数器。
- 低优先级不能改变 OS 文件锁的等待顺序；取消令牌也不会自动中断阻塞式取锁。

## 3. 锁只保护状态，不包住慢操作

- 全局 queue mutex 和 projection map 锁内不得执行 SQLite、文件校验、解码或事件发送。
  把同步操作搬到后台线程，并不意味着它持有的全局锁已经便宜。
- 从 map 取值后需要跨 I/O 或重新写 map 时，先取得拥有所有权的快照再释放读锁。
  不要为了省 `.cloned()`，让读锁跨越潜在写锁获取而产生自锁或长时间阻塞。
- 同图 admission 必须串行或显式预留。仅把数据库操作移出全局锁，会让两个请求分配不同
  validAt，随后错误合并到同一个旧任务。当前按 canonical path/level 使用短生命周期 admission gate。
- I/O 之后重新校验 selection、目录、generation 和取消状态；取锁前的检查不能代替提交前检查。
  入队期间即使已经释放 scheduling scope，也必须记住取消。
- GPUI 选中图的底图或 Full [命中投影后仍可能读文件](research/2026-12-30-gpui-foreground.md#reading-a-selected-file-after-a-projection-hit)。
  Core 只在文件载荷复制和来源复核时继续保护前台。取得保护后再做 I/O，全程不持有准入锁。
  成功、取消和换源均立即归还，不重新计算 300 ms 静默期。共享输入的独立校验、内存载荷、
  邻图预读和后续解码沿用原路径。后台只在原有准入点让行。
- [旧请求迟到取消](research/2026-12-30-gpui-admission.md#a-selected-full-joining-after-dequeue)时，
  无此订阅的同路径排队项保留原序。已出队的 Full 在首次媒体调用前、
  [交付 Interim 时](research/2026-12-30-gpui-neighbors.md#promoting-the-next-full-call)分别在请求锁内核对订阅。
  两次均按原出队位置和仍有效的请求确定优先级，在锁外取得前台保护。
  保留同一生产者和取消令牌。临时提级可随订阅撤回，已开始的调用不重启。
- [TIFF 和 HSP](research/2026-12-29-browse-admission.md#tiff-and-hsp-conversion-priority)沿用分派时的转换优先级。
  预读 Full 不得以当前图优先级排队。macOS 的 HSP 和 HEIF 在等待转码锁时、取锁后都要复查取消。
  [HSP 等待 ImageIO 写锁](research/2026-12-30-gpui-warm.md#waiting-for-the-imageio-writer)前先归还转换许可，
  唤醒后不持写锁等待许可。按原优先级重新申请，两者都可用时才封装 HEVC，原生调用返回前保留许可。
  [大 TIFF 缩略图发布时](research/2026-12-30-gpui-neighbors.md#conversion-space-while-publishing-a-thumbnail)
  只有在缩放和编码缓冲区释放、PNG 已移入最终的共享缓冲区后才缩减预约。保留原文件映射和 PNG 的
  字节额度及原有槽位，等发布返回再归还。不得提前放行仍在使用的内存。
  [JPEG 主图生成缩略图](research/2026-12-30-browse-pressure.md#releasing-jpeg-decode-space-before-publication)也只在编码完成后缩减预约，
  仍保留整个源映射、成品、原 16 MiB 余量及转换槽位。内嵌候选的准入和回退保持不变。
  [大幅 TIFF 的 Full](research/2026-12-30-gpui-cancel.md#staging-a-large-tiff) 先确认预算上限并取得临时文件租约，
  再按原优先级申请转换额度。源映射和 PNG 编码完成后归还额度，再发布缓存。
  [分段计时](research/2026-12-30-gpui-neighbors.md#timing-the-tiff-upgrade)限已启用诊断的生产者，
  只在发布成功后报告。逐行转换会访问映射页，不能将编码区间全部归为 CPU 时间。
  [逐行生成 PNG 期间取消](research/2026-12-30-gpui-neighbors.md#stopping-a-partial-tiff-write)时，
  除了逐行复查，底层文件每次写入前也要复查，防止析构时刷新未写完的块。
  在途写入仍允许返回。只在输出放弃后统计累计写入，不能记成已成功发布。
  已进入的原生调用仍持有额度，直到返回。
  macOS 和 Windows GPUI 选中[正在预读的 HSP](research/2026-12-29-native-browse.md#selecting-an-hsp-during-neighbor-conversion)时，
  有可画缩略图才提前申请普通 Full。已取消的后台转码不能发布，只可交给精确匹配的在等前台。
  接收者重验尺寸、来源和缓存代次，预览与 Full 必须属于同一文件版本。
  macOS 的 [HSP 原图 sRGB 转换](research/2026-12-30-gpui-hlg.md#sharing-the-draw)和 HEIF 共用一组最多四带的并行绘制。
  HSP 一批最多 128 行。HEIF 可预约下一批，另一方逐段推进，不能让后来的 HEIF 整幅退回串行。
  先应用方向，完整绘制后将同一份像素交给 JPEG 编码。分带失败先释放缓冲再以原流程整图重绘。
  [跳过 HSP](research/2026-12-30-gpui-hlg.md#leaving-the-hsp-before-jpeg-encoding)时，解码后、每批绘制结束及编码前在原调用线程检查取消。
  已取消的前台绘制直接退出。已取消的邻图只有在精确匹配的接收者曾登记且已经离开时才在绘制中退出。
  还未登记不能视为已离开。先归还并行名额，取消不得触发串行重绘或写入残缺 JPEG。
  Windows 的 HSP Full 只转换已核验的限幅 HLG 主图。禁用 FFmpeg 自动旋转，按相机方向转一次。
  解码期间轮询取消，退出时回收子进程。位图先核对尺寸与长度，按逻辑顺序每次最多读 32 行
  BGRA 交给带 sRGB ICC 的 JPEG 编码器。每带检查取消，短读不得发布。
  后台转码观察到取消后最多给前台 200 ms 登记，之后仅为同代、
  同请求的在等前台继续。前台取消或已登记的接收者离开时立即响应。未接手的私有文件不可发布。
  [HSP 原图解码追踪](research/2026-12-30-gpui-hlg.md#identifying-the-original-hsp-decoder)从实际调用转码器时开始。等许可、命中缓存或接手成品均不算解码。
  暂存任务号只用于诊断。接收方成功发布后才能报告来源，报告还须核对取消、接受和资源编号。
  只有实测尺寸符合 1620 × 1080 的[原尺寸 SDR 预览](research/2026-12-29-native-browse.md#streaming-the-camera-sdr-preview-during-hsp-full)
  才按分块 PNG 写入估算临时空间。每 64 KiB 复查取消。预览和 Full 仍须一起满足两槽和 256 MiB 总限制。
  [HSP 标准 512 缩略图](research/2026-12-30-gpui-warm.md#a-thumbnail-beside-an-s5-full)按相同的 18 字节每像素预约，
  解码为 810 × 540 后再缩小。保留整个源映射和 16 MiB 余量，照常编码 PNG。其他尺寸的缩略图仍按原估算。
- [缩略图与系统预览写入 PNG](research/2026-12-29-native-browse.md#ownership-at-png-encoding)时移交像素所有权。
  已有 RGBA8 不再复制整帧。保留颜色配置和透明像素，超大 TIFF 的 Full 继续逐行写出。
  [尼康 TIFF 的适屏预览](research/2026-12-30-gpui-neighbors.md#preserving-the-camera-jpeg)
  只有在完整解码校验成功、无需旋转或缩放、没有额外元数据且可保留主图 ICC 时才复用 JPEG。
  嵌入预览不能满足原生细节请求。分析复用这些像素时须在解码后缩放，避免降采样改变输入。
- 新目录或搜索范围不再包含选中图时，立即撤销当前 Full 选择。重新返回同一路径时
  必须使用新代次，阻止旧请求迟到入队。仍在范围内的选中图保留原代次。
- 重排 pending 和提升 active 是两件事。正在执行的低优先级工作若需要取消/重启，必须保留
  有效订阅者，并防止旧完成结果覆盖新结果。不要把重启实现成丢失等待者。
- 移出 projection 锁之后，仍要保持 stateRevision/validAt 的顺序约束。旧 descriptor 恢复
  必须做乐观版本校验，不能覆盖同一 validAt 下后来发布的 Ready/Error。

WebView 连续向前或向后选片时，上一张的第二个邻图可能仍是下一张的首个邻图。
当前图已可用时，允许在同一轮 React 提交中交接浏览器端正在加载的同一资源。
核对目录会话、缓存代次、方向、锐化、源版本、资源 URL 和原有消费者的取消信号。
原生 Full 请求及 Interim 升级仍属于旧选择代次，不能交给新选择。
旧消费者退出后若没有新订阅者，在微任务中取消。HEIF 瓦片会话和已完成候选集仍按选择隔离。

[同一来源的解码锁](research/2026-12-29-gpui-fit-input.md#waiting-for-the-same-source)释放时唤醒等待者。
其他请求仍占用锁时，每次最多等待 25 ms 再检查取消。取得锁后必须再次检查，取消时立即放锁。
不同来源的解码互不持有对方的锁。

RAW 机内图共用同一来源的提取锁。[磁盘查询未命中](research/2026-12-29-gpui-pressure.md#cancelling-a-raw-neighbor-during-lookup)
后复查取消，避免旧邻图在锁内启动提取。原生提取返回后先复查取消，再读元数据或记录失败。
已命中的资源沿用原交付和租约流程。

RAW Full 显影[先取得临时文件租约](research/2026-12-29-native-browse.md#staging-before-the-raw-sensor-permit)，
macOS Core Image 和 ImageIO 还要[复核输入映射与来源版本](research/2026-12-30-gpui-return.md#opening-a-raw-before-taking-the-sensor-permit)，
再按优先级排队申请唯一显影许可。打开映射后与取得许可后都要检查取消。原生后端借用已验证的映射。
原生调用和编码返回后释放许可，回退到下一后端时重新排队。
[RAW 许可等待](research/2026-12-30-gpui-return.md#waiting-for-the-raw-sensor-permit-across-selections)只按申请到取得许可计时。
追踪首个取得许可并完成调用的后端，取消后仍可有记录。发布和退出均可能晚于下一任务的首次解码。
[Canon HDR PQ](research/2026-12-29-native-browse.md#returning-the-canon-hdr-slot-before-geometry)
的缩略图、预览和全尺寸网格以及 Nikon HLG 缩略图和预览均在复核几何前归还各自的许可。
Windows 的独立预览只对已验证的全范围 BT.2020 10 位平面查表。Canon PQ 要求 4:2:2，
Nikon HLG 要求 4:2:0。两者分别使用各自的色表，均不得用于限幅 HSP。
显式请求源 NCLX 并验证解码结果，逐行转换有效画幅并检查取消。色表在构建时生成。
只在候选不合格或缺表时回退到单帧 FFmpeg，取消后不得再启动子进程。
Windows 的 Canon PQ 网格按行优先写成单轨，每个已校验的 IDR 块为一帧，同一子进程复用颜色转换。
临时输出按帧数核对总长度，单独核对 SPS 对齐高度与相机声明高度。
逐行检查取消并写入最终 RGB 画布。每块都要读完编码行，保证下块从位图头开始。
只丢弃已证实的填充，最后一列和最后一行按有效画幅裁边。网格不能充当传感器显影结果。
复核后再次检查取消，再发布缓存。
并发首次创建暂存目录后须复核目录类型，拒绝符号链接。等待许可的时间不计入后端总耗时。

在 macOS Core Image 或 Windows WIC 调用期间取消 RAW Full 升级时，旧请求仍返回取消且不发布。
Windows 在 `CopyPixels` 之前不允许替已取消的请求启动显影。返回后只有同一任务仍有接收方，
才为它保留像素并完成 JPEG 编码。编码中复查接收方，不能持有阻止其退出的强引用。
随私有 JPEG 转交 WIC 实际显影和方向记录，接收方复核 JPEG 尺寸。LibRaw 不参与这条交接。
[切走又返回同一张 RAW](research/2026-12-30-gpui-return.md#a-foreground-request-returning-to-the-same-raw)时，
前台生产者仅可转交明确要求传感器原生细节的终态结果。临时图和其他前台格式不参与。
[同一显影任务已登记的前台等待者](research/2026-12-29-native-browse.md#selecting-a-raw-during-development)优先领取私有 JPEG。
只有后台生产者在没有存活的前台接收方时，才可把终态传感器结果交给
[已经等待该次显影的最新邻图](research/2026-12-30-gpui-return.md#one-development-for-two-consecutive-neighbors)。
两个接收位置只保存弱引用，最多交付一次。HSP 仍只交给前台。
缓存根、代次和完整显影请求必须一致。接收方独立核对来源、尺寸、细节要求和取消状态，使用自己的发布和租约流程。
等待者离开后，工作记录不得持有临时文件。其他后端回退仍须取得显影许可。

普通邻图再次预读时，只有来源、投影版本和有效期一致，原持有组仍在，且缓存自己
仍持有相同描述符的租约和 Full 像素，才可[跳过重复申请](research/2026-12-29-loupe-pan.md#retained-full-neighbors)。
旧持有组释放后，新预读必须成功续租并保留像素才能接管。
以原命令返回的来源版本和有效期为准，在续租前后及解码后复核。
同一资源 ID 或 URL 不足以证明来源未变。仅持久化状态推进时仍可复用。
[曾选中的原图成为邻图](research/2026-12-29-loupe-pan.md#a-selected-full-becoming-a-neighbor)时，
还须核对本次选择的命令响应与 Ready 投影、解码结果及持有组续租成功记录。
该记录只供预读使用，不得延后用户选中时的 Full。选中图被逐出不等于预读失败。
跳过解码、解码期间更换投影或只剩其他读者持有租约时，仍走原生请求。
[普通邻图的像素预算](research/2026-12-29-loupe-pan.md#ordinary-full-under-pixel-pressure)按受保护图像之外的余量判断。
JPEG 可用目录缩略图已验证的原图显示尺寸提前拒绝。不得用缩略图栅格或 RAW 的显示尺寸
推断机内预览成本。若受保护画面连一个新像素的空间都没留下，未知尺寸的邻图也要在
申请 Full 前让行。已驻留的最终图仍可按原流程核验，临时图不能代替升级后的像素。
资源到达时，未缓存且超预算的图片直接归还，保留原有租约失效记录。
邻图预读放弃最后一个本地租约后，投影里的旧地址可能仍在，但已失去原生保护。
选中时立即提交 Full 请求。旧地址需续租成功才能发起浏览器加载，已有像素和新描述符
可以直接使用。同一资源的持久化更新不能替代续租确认。
原生资源 ID 在进程内不复用。只有续租明确返回 false 才能[跳过该 ID 的后续续租和释放](research/2026-12-29-grid-work.md#confirmed-registry-eviction)。
IPC 错误和本地最后一个读者退出都不能证明原生资源已被淘汰。
同目录小图重新挂载时，最近 128 个已归还的地址若无可见像素，先等本次续租结果再读旧地址。
同一地址再次归还需重新确认。新地址、已有像素和主图不等待，原生请求照常立即提交。
单图的[首张底图失效](research/2026-12-29-grid-work.md#first-frame-with-an-expired-base)时，
跳过失效地址，继续显示可用的 Full。底图续租失败不能导致重发健康的 Full 或中断正在进行的请求。
续租结果返回前已显示的底图继续保留，直到更清晰的画面可以接手。
[筛选后保留的当前照片](research/2026-12-29-loupe-pan.md#keeping-a-photo-open-after-filtering)
仍占底图请求首位并保留缓存保护。虚拟位置缺失或来源版本不符时暂停按偏移取邻图。
恢复后使用新的显示位置判断导航方向。
WebView 画廊只在已加载列表或选择变化时重新定位当前项。[调整视口和放大](research/2026-12-29-loupe-pan.md#reusing-the-displayed-photo-during-zoom)
沿用已定位的照片，不重复扫描目录。
快速折返到同一来源时，只有本次查看已挂载的 Full 才能放行邻图预读。
RAW 机内预览只能证明临时画面已到达。最后一名读者离开后升级若已取消，
折返时仍只有 Interim 就重新申请 Full。其他读者仍在或已有终态时不重启。
缓存命中在布局阶段确认。上次查看的完成回调不能隐藏本次的 HEIF 底图。
HEIF 邻图按来源版本和锐化状态参与同一份浏览器预读预算。命中时不得移走主图节点。
超预算时归还未使用的描述符或取消会话。预读完成后立即卸载的节点可能仍为隐藏状态，
前台重新挂载时必须恢复可见性。
已显示的 HEIF 缓存图过期时，保留画面直到替代图加载完成。替代图续租成功后，
旧地址续租失败不能重启 Full。替代地址本身过期时仍需重新申请。
WebView 同时注册 HEIF 瓦片和状态监听。两项都成功后才能请求原生 Full。
中途切图或任一注册失败时撤销已有监听，迟到的监听句柄也必须立即撤销。
HEIF 会话取消或失败后，停止排队与在途瓦片读取，隐藏部分画布，丢弃迟到的位图和完成事件。
终止事件先于会话回复时也要按代次和会话核对，不能启动缓冲的请求。独立底图仍可交付。
后端完成后等已接收的瓦片绘制结束，按成功绘制的矩形核对整张画布。回退解码可能改变
瓦片布局。缺块或失败时保留底图，不得缓存或报告 Full。交付成功后忽略迟到事件。

GPUI 单图在首帧前按舞台中心记录滚轮和捏合的缩放点，按适屏倍率累计相对缩放。
[切图后到下一次布局之前](research/2026-12-30-gpui-neighbors.md#a-gesture-between-navigation-and-layout)，
按接收手势的舞台尺寸和侧栏位置计算锚点。新照片仍清空前一张的倍率和偏移。
只知道缩略图像素时不能据此跳过空格键档位或限制用户输入的百分比。
系统取消捏合或增量无效时，保留原先的空格键和焦点请求。
[缩放后尚无首图](research/2026-12-29-gpui-pressure.md#panning-before-any-image)时保留后续平移，
待有效画面到达后再限位。无缩放意图、空格键档位待定或已重置时不积累位移。
[原图尺寸确定后才发现超出 400%](research/2026-12-30-gpui-warm.md#dragging-at-the-zoom-limit)时，
先按实际倍率和锚点限位，再叠加逻辑像素平移。只在等待原图尺寸时保留最近 128 次后续操作，
同方向平移可合并，超出的旧操作保留累计倍率和偏移。
[相对缩放后切到显式倍率](research/2026-12-29-gpui-fit-input.md#changing-the-zoom-mode-before-layout)时，
保留相对缩放产生的偏移。原图尺寸确定后，先按[相对倍率下的画面边界](research/2026-12-30-gpui-neighbors.md#switching-zoom-modes-at-the-edge-before-the-first-layer)
限制旧偏移，再换算到目标倍率，最后叠加显式倍率下的平移和缩放。
从原始尺寸或显式百分比继续缩放时，[临时缩略图居中绘制](research/2026-12-29-grid-work.md#an-intervening-fit-frame)，
不能用它的适屏边界清掉原图的待处理偏移。
直接切到 100%、输入百分比或从这些倍率继续缩放后，[在临时图上平移](research/2026-12-29-gpui-pressure.md#dragging-before-the-source-size-arrives)
按逻辑像素累计。临时图继续居中，等原图尺寸到达后再对各轴限位。100% 可小于适屏倍率。
原图尺寸可用时，在绘制前应用累计输入和边界限制。适屏或切图清除待处理输入。
[缩放后紧接着平移](research/2026-12-29-gpui-pressure.md#zoom-and-pan-before-the-next-draw)
或[连续改变倍率](research/2026-12-29-gpui-pressure.md#successive-zoom-inputs)时，
按已显示图像的尺寸和屏幕比例对每次缩放限位。不能沿用上一帧的适屏边界，
两次输入之间是否绘制应得到相同偏移。尚未确定原图尺寸的显式倍率仍等原图限位。
[导航图拖动](research/2026-12-29-gpui-pressure.md#dragging-the-navigator-between-zoom-steps)
和主图平移都按最新倍率换算位移。返回适屏后，旧拖动事件不能重新开始平移。
同一选择下，方向已校正且比例相符的预览切换到不同尺寸的 Full 时，按两轴分别映射
最后一次手势在图中的相对位置。平移或以拍摄焦点居中后以视口中心为准，再按新尺寸限位。

GPUI 单图模式[再次点选当前照片](research/2026-12-29-loupe-pan.md#reselecting-the-current-photo)
时，仍更新多选和滚动定位，保留原选片代次、在途 Full、倍率、位置与已交付瓦片。
加载失败、延后预览、恢复目录或明确刷新时仍按原路径加载。
缩略图绘制后登记的 Full 回调需要[复查遮挡状态](research/2026-12-29-gpui-stages.md#covering-a-thumbnail-before-the-next-frame)。
网格或独立视频已覆盖同一选择时，不新启动 Full。保留预读提示，等单图恢复绘制再复核。
非分页 Full 在网格或独立视频显示期间成功完成时，等同一选择重新绘制单图再补一次邻图预读。
独立视频覆盖期间仍接收选中照片详情，退出后按当时的顺序和设置补发邻图详情。
切换选择会丢弃这次待办。已启动的邻图批次不能因反复切换视图而重启。

GPUI [显式放大已预读的 RAW](research/2026-12-29-loupe-pan.md#zooming-a-prefetched-raw-before-fit)时，
若已有缩略图可画，下一帧复核当前选择、倍率、缩略图与预读缓存后可先申请 Full。
路径命中只影响请求时机。仍须核对投影、租约、压缩内容和几何，适屏失败不能撤下独立交付的 Full。

[冷启动 RAW 放大](research/2026-12-29-gpui-window.md#zoom-during-a-cold-raw-preview)只有在目录选图时缺缩略图、
机内 JPEG 满足覆盖条件且缩略图可画后才允许提前申请 Full。绘制后复核选择、倍率、缓存代次及余额。
按两份原尺寸像素、适屏像素和三份压缩输入估算。即使此时邻图已到，也要核对来源版本。
不得用适屏资源替代 Full。换源的临时结果要释放租约并停止等待升级。

GPUI 未裁剪的 RGB JPEG 适屏并行缩放沿 4096 像素长边分成[四段](research/2026-12-29-gpui-window.md#jpeg-fit-scratch-buffers)，
两个线程各复用一份滤镜缓冲区，直接写入同一张目标图的互不重叠区域。采样仍可跨越分界，
奇数边长和接缝像素须与整幅串行缩放一致。辅助线程繁忙时仍直接走串行路径。
每段滤波前检查取消。调用线程[在两段间发现切图](research/2026-12-29-gpui-fit-input.md#cancelling-jpeg-fit-between-strips)时，
通知辅助线程跳过未开始的外侧段。等待已开始的工作结束后再释放资源，不能发布部分图像。

[放大等待 JPEG 适屏图](research/2026-12-30-gpui-focus.md#requesting-full-when-fit-arrives)时，
若已有可绘制底图的居中 100% 图层，第一张适屏主图合入时可走原入口申请 Full。
复查选择代次、当前倍率和位置、网格或视频遮挡、适屏图长边及是否已准备或启动 Full。
仅使用上次绘制的缩放比例计算瓦片优先级。选择锁忙、上次未绘制、已准备并行放大、
长边小于 4096 或目标不确定时仍留给普通绘制。下一帧不得重复提交。

GPUI [居中放大 JPEG](research/2026-12-29-gpui-fit-input.md#centered-jpeg-at-full-submission)
仅在提交 Full 时已确定居中 100% 且视口有效的情况下记录目标。拿到校正方向后的尺寸再按绘制规则
对齐到像素。可随机读取的整图像素先交付与中心 256 × 256 区域相交的瓦片，再交付视口内其余瓦片，
最后补齐屏外。每组保持行序，每块只交付一次，沿用容量、取消和退出检查。
[已转换的预读 JPEG](research/2026-12-30-gpui-tiles.md)按原坐标取出。若按行交付需要超过两批
才覆盖焦点（每批 6 项，首批含 Begin），也用同一分组顺序，否则仍按行交付。
分页另走区域路径。在途放大和平移不重启整图，也不改变这次交付顺序。

[RAW 临时画面升级](research/2026-12-29-gpui-fit-input.md#centered-detail-during-a-raw-upgrade)和
[TIFF 临时画面升级](research/2026-12-30-gpui-cancel.md#centering-a-tiff-upgrade)可能早于用户放大。
完整尺寸到达前，在普通绘制中按选择编号更新已确认的居中 100% 目标，适屏或平移时清除，
选择锁忙则跳过。升级成功后，在开始交付前读取一次，按最终尺寸复用同一顺序。
[命中已显影 RAW](research/2026-12-30-gpui-return.md#focus-on-a-cached-sensor-result)时，
已核验的传感器原始细节也在开始交付前读取一次当前目标。
已开始交付的整图、直接满足 Full 的内嵌预览和预转换帧保持原顺序。

居中 100% 放大时，两类 Full 颜色转换可以借用已有的 JPEG 辅助槽。
[DCF Adobe RGB 大图](research/2026-12-29-native-browse.md#color-conversion-during-a-centered-zoom)
要求正向、未裁剪、无需缩放且匹配内置配置的 RGB8 JPEG。
[TIFF 临时图升级](research/2026-12-30-gpui-neighbors.md#color-conversion-on-the-original-rgba-buffer)
要求无裁剪的带配置 PNG，在转换前复核当前选片的居中目标。保留 RGBA 和原有颜色配置。
仅在至少 32 × 1024² 像素、可用并行度至少四且辅助槽空闲时，按完整像素分两段原地转换。
各段独立使用颜色转换器，
每处理至多 256 × 1024 个像素检查一次选择和退出。等待两段结束，任一段失败或取消均不发布。
辅助槽繁忙或线程未启动则串行处理。普通预读和适屏请求不借用该槽做颜色转换。
[选中 Full 接手邻图解码](research/2026-12-29-native-browse.md#when-a-selected-zoom-joins-the-jpeg-decoder)时，
校验相同来源和压缩字节后传递居中目标，在颜色转换前复查接手者、选择代次及当前请求。

[GPUI 放大仍在等适屏主图](research/2026-12-30-gpui-focus.md#color-conversion-with-and-without-a-full-handoff)时，
仅当已有可画底图、当前为居中 100% 且未准备并行放大、没有预读接手或活动 Full，
才允许选中原图借用同一辅助槽转色。限未裁剪、匹配内置 DCF Adobe RGB 的普通 RGB JPEG，
适屏后至少 8 × 1024² 像素且可用并行度至少四。转色前复查选片和目标，
选择锁或辅助槽忙则串行。复用当前 RGBA 缓冲，分段、取消与回退规则同上。

GPUI 超大 JPEG 缺少可画底图时，只允许使用同一份已校验原图内、方向和裁幅匹配的
临时预览。[单独打开 Nikon JPEG](research/2026-12-29-grid-work.md#one-jpeg-without-a-filmstrip)
时，没有胶片栏和现成缩略图才尝试同一文件内的 1620 × 1080 预览。
沿用相机元数据、分段边界、sRGB 和宽高比检查，按原图方向和显示尺寸处理缩放。
没有合格预览时继续原适屏解码。临时图不进入目录、近期或邻图缓存，
不能标记适屏预览、焦点或视口已清晰。
用户主动放大且临时图已可画时，[首帧回调](research/2026-12-29-loupe-pan.md#explicit-zoom-over-a-standalone-embedded-preview)
复核选择、倍率和在途状态。只有余额可同时容纳压缩原图、临时图、适屏帧、原尺寸
RGBA 缓冲与瓦片时，才可提前申请 Full。仍使用独立租约复核原图。普通打开、已返回
适屏或余额不足时保留原有时机。
缩略图或稳定预览接手、选图切换或当前请求失败时释放其纹理。

GPUI 超大 JPEG 的平移只替换区域请求。同一选择中，当前页完全覆盖目标时直接复用。
否则只保留原图坐标和宽高都相同的瓦片，一次解码覆盖所有缺块的矩形。平移时若缺失瓦片
完全相同，沿用在途请求和序号，按最新视口安装。缺块改变或折返到已覆盖区域时撤销旧请求。
[输入已改变但还没绘制](research/2026-12-30-gpui-neighbors.md#a-page-reply-between-pan-and-draw)时，
保留当前显示页，至多暂存现有区域任务的一份回复。按本帧取整后的几何复核缺块，再构建图层。
撤销时释放暂存结果，过期错误不能遮住画面。普通回复仍立即合并。
新瓦片全部就绪且选择代次和请求序号仍匹配时才能替换。相对缩放回到适屏也要撤销请求并
释放原图瓦片。不得把失效请求或解码失败的部分结果合并到当前页。

GPUI 超大 JPEG 的区域和缺块位置均以裁剪后正向坐标表示。无颜色转换的
[RGB 页](research/2026-12-29-loupe-pan.md#rgb-pages-for-oversized-jpegs)可以直接按块生成 BGRA，
EXIF 5～8 在块内转置。需要颜色配置时仍在正向 RGBA 上完成色彩转换。
解码后、转换每块前和发送前都要检查取消。质量探针的整页 RGBA 对照单独计时。

macOS 和 Windows GPUI 在已确认的本地卷上可[逐块读取 D850 与 Z6 的主图](research/2026-12-30-gpui-neighbors.md#reading-the-selected-tiff-strip)。
[Windows](research/2026-12-30-windows-browse.md#尼康-tiff) 只放行直接指向固定磁盘卷的绝对盘符路径。
逐级检查到普通文件为止，遇到重解析点、路径别名、网络卷或无法核实的来源就走普通 Full。
仅限正向且经过核验的尼康单条带 RGB8 TIFF。适屏命中近期缓存前就绑定源版本。
沿用当前 Full 的选择代次、目录、来源与缓存核验。已有可用投影或在途生产者优先，
无订阅者且已取消的旧任务不阻止新会话。格式回退仍复查原请求的取消、代次与版本。
原生会话占用现有 Full 槽和前台保护。每次读块计入映射、16 MiB 工作空间与最多 4 MiB 输出，
按原 ICC 转换，复核源版本，归还转换许可后才发送。保持全图覆盖和队列反压。
[条带首遍直接填 BGRA](research/2026-12-30-gpui-return.md#packing-a-nikon-strip-during-its-first-pass)，
带 ICC 时按 BGRA 顺序就地转换，保持 alpha 不透明。上传前不得再次交换红蓝通道。
[直读网格](research/2026-12-30-gpui-neighbors.md#centering-a-z6-strip-band)在图像中心上下各保留
四分之一块的余量。Z6 首尾各 476 行，D850 仍从整块开始。排序时同步偏移目标，交付时裁掉
虚拟边距，原图坐标和总像素数不变。每次至多排队 6 块。
不得用适屏像素补齐原图，也不为这条路径写出整图 PNG 或发布可恢复的 Full 投影。
直读按块独立取样。若居中 100% 目标在开始取块后才确认，只允许一次
[优先取未读的焦点与视口块](research/2026-12-30-gpui-neighbors.md#zoom-arriving-between-tiff-reads)。
已交付的行序前缀从剩余坐标中排除。已读完整个焦点时沿用行序，不能重复提交或误报焦点时间。

GPUI 的[大幅 RGB8 PNG](research/2026-12-30-gpui-cancel.md#packing-the-z6-full) 仅在长边超过 4096、
无 ICC、正向、无裁剪且无需缩放时保留三通道，生成每块 BGRA 时补齐不透明度。
原像素上限、邻图准入估算和发送前的取消检查不变。

GPUI 每次 Full 交付只有一个发送者。普通 1024² BGRA 瓦片最多排队 6 块，
原生 HEIF 会话声明边长不超过 512 时最多排队 24 块，逐块核对实际尺寸。
Windows FFmpeg 可以交付大于 1024² 的原生网格块。按本次会话已见的最大交付块
收紧槽位，遇到更小的边缘块也不放宽。单块超过队列预算时，逐块裁为 1024² 以内的
显示瓦片，原生完成计数仍按原事件核对。
两者的队列像素上限均为 24 MiB，不含工作线程正在转换的像素、原生会话或已合并的图像。
UI 每批仍最多合并 6 项。最后一条[完成消息](research/2026-12-29-heif-delivery.md#queueing-completion-after-the-last-tile)
不携带像素，可排在所有瓦片之后的空槽位中。通道满 24 项仍等待，不能越过瓦片。
队列满时，切换选择、关闭接收端和退出都能结束发送等待。
重置单图或关闭窗口时，[先关闭旧 Full 通道](research/2026-12-31-gpui-revisions.md#pending-full-tiles)，
再以非阻塞方式丢弃尚未合并的消息。即使旧接收任务还持有通道，也不能等它调度后才释放排队像素。
开启追踪才在成功发送后[按队尾的实际像素尺寸采样](research/2026-12-30-gpui-return.md#measuring-pending-full-tiles)。
[发送前的容量](research/2026-12-30-gpui-return.md#before-sending-a-tile)只合并同一时刻仍在队列和工作线程中持有的缓冲。
取消可以发生在首块发出前。不要把预制或原生交接的像素作为新分配，也不要与成功发送后的值相加。
每批交付仅记录一条汇总。保留未取瓦片的字节数即可，不持有额外图像。采样值不含已取走但尚未合并的像素。
[接收循环](../apps/desktop-gpui/src/loupe.rs)逐条取出、合并后才取下一条。每条交付流最多有一块已取未合并的瓦片。
[绘制放大画面或处理待生效的空格键](research/2026-12-30-gpui-focus.md#a-focus-tile-queued-before-layout)时，可从当前 Full 通道按序领取至多六条已到更新，含尺寸和结束。
不能等待或为本次合并重复请求绘制。常规接收在同一 UI 线程继续，须同时核对选择和通道。结束时唤醒等待方，重置时丢弃旧通道。
按 1024² 或 512² BGRA 估算，队列加两端各一块的理论上限分别为 32 或 26 MiB。不能据此推断进程峰值。

macOS [ImageIO 输出 RGBA](research/2026-12-30-gpui-delivery.md#drawing-into-the-final-rgba-buffer)时，确定方向后的尺寸并复核取消再申请一次归零的 Rust 缓冲。
C 只在同步调用内借用，所有分带必须在返回前结束。分配失败、绘制失败或取消都由 Rust 收回，禁止跨分配器释放。
保留 sRGB、透明度还原、返回长度与交付前取消检查。
GPUI [已显影或重编码的 JPEG](research/2026-12-30-gpui-delivery.md#cancelling-a-cached-jpeg-before-imageio-draws)只有在方向已应用、颜色转换为 sRGB 时才走此原生路径。
保留压缩数据副本。创建源后、申请最终缓冲前、绘制前及返回后检查取消。取消后不能再进备用解码器。
归零分配失败要能返回。Rust 向全局分配器申请的长度和对齐须与最终向量一致。

macOS 两端共用的 [Metal 锐化](research/2026-12-30-gpui-foreground.md#metal-buffers-for-hif-sharpening)每次至多临时申请 256 MiB RGBA 副本和 64 MiB 亮度。
先写完整的原图亮度，再读亮度邻域并只改各自的 RGB，保留透明度。两次计算都成功后才回写，失败时 CPU 路径仍能读取原图。
macOS 的 GPUI [整帧锐化 HIF](research/2026-12-29-heif-delivery.md#sharing-the-metal-display-frame)
仅在 Metal 成功、尺寸和块数符合会话声明、像素不超过原 256 MiB 拼接限制时共享不可变画面。
每块按会话和代次领取一次，在锁外生成 BGRA。取消时释放未领取的区域，不能因一个尾块保留整帧。
原生单次读取会话取消时也要在锁外释放[未领取的独立 JPEG 和 RGBA](research/2026-12-30-gpui-cancel.md#unread-heif-tiles)，已经取走的瓦片由读取方持有。
macOS 和 Windows 的原生单次读取在关闭锐化时可以原地将独占 RGBA 裁块转换为 BGRA。
仍有并发读者时保留其 RGBA 原样，另行转换上传缓冲。压缩 JPEG 块和共享协议继续走各自的交付路径。
延迟写盘仍核对来源、代次和取消，仅写入 Display 变体。WebView 保留按地址重复读取的能力。
Windows [锐化瓦片拼接后的 RGBA](research/2026-12-30-windows-browse.md#wic-锐化复访)仅在颜色为
`EmbeddedOrUnknown` 时直接交给 libjpeg，沿用 RGB 路径的质量 95 和 4:4:4 采样。
不得附加未经转换的 sRGB 标记。保留取消、同步写盘、禁止覆盖和发布前校验。
启用追踪后，按会话和代次分别记录[撤回、工作线程退出和瓦片仓库归还](research/2026-12-30-gpui-cancel.md#when-the-tile-store-is-empty)。
发布中的暂空不算归还。旧条目在锁外释放后才通知，单次取用与协议共享的清理条件保持独立。
取消[延迟写盘](research/2026-12-30-gpui-cancel.md#cancelling-a-delayed-heif-write)后直接归还 Full 工作线程。
macOS 的锐化帧和瓦片回退图在[等待共享编码器](research/2026-12-30-gpui-cancel.md#waiting-to-write-a-sharpened-frame)
和取得许可时都复核取消。保留未锐化缓存的复用规则。已进入 ImageIO 的编码仍占用许可直至返回。
仅在缓存成功时传路径给清理任务，下一次显示仍要重新验证来源和申请租约。

异步图像结果仍立即合并。首次可见变化立即通知 GPUI，下一次 Viewer 渲染开始前的
后续图像变化共用该次通知。[网格中的摘要、详情和进度](research/2026-12-29-gpui-handoff.md#grid-notifications)
也共用这次通知，各通道仍立即处理有效数据。单图的元数据、输入和选择变化独立通知。
批量通道[再次收到选中图已应用的标记](research/2026-12-30-gpui-return.md#a-selected-photo-receiving-the-same-metadata-twice)时，
仍推进有效版本。没有标记或失败状态变化时跳过额外重绘。与其合并的输入配置、可见进度和其他事件仍要通知。
当[多个文件的标记和标签积压](research/2026-12-30-gpui-return.md#a-backlog-of-marks-and-tags)时，
[标记与标签](research/2026-12-30-gpui-delivery.md#byte-budgets-for-queued-marks-and-tags)每次更新各取至多 256 个路径或 128 KiB，先到为准。
两组都优先取出选中图，超大单项独立交付。预算含键值和路径、颜色的已分配容量。
普通标记只保留修订、状态和展示字段，选中图仍收完整投影。缩短颜色值提前排空时也要唤醒已推迟的摘要。
进度和配置随首批交付。下批已就绪时让出主线程，不阻塞共用的 Core 事件线程。
GPUI 开始绘制后，[普通标记与标签](research/2026-12-30-gpui-focus.md#marks-and-tiles-in-the-same-window)
在两次视图渲染之间共用接收预算。处理四批或累计耗时达到窗口报告周期的十分之一后，
后续普通变更仍按原修订和顺序合并，等下次渲染再唤醒。取不到周期时用 60 Hz。
若没有重绘，只有实际推迟了工作才安排一次定时唤醒，等待一个刷新周期。
有积压时，[切图或清选](research/2026-12-30-gpui-focus.md#a-changed-selection-while-marks-wait)复用已有通知槽复核选中路径。
提前排空后取消定时唤醒。只取走部分路径时保留原期限。
选中项和其他事件可随时唤醒本批。标记接收与 Full、缩略图和选中详情的交付互不等待。
预算只决定是否开始下一批。单批、选中项、进度和其他事件仍可能超时。
[普通路径持续补入](research/2026-12-30-gpui-foreground.md#repeated-changes-to-the-first-paths)时，先从等待或新到的路径中取出选中图，
再按原预算取上批未交付的路径，剩余空间才给新路径。两组共用计数和字节上限。同一路径只保留一份，更新修订不改变等待位置。
[标签复核与元数据重试](research/2026-12-30-gpui-foreground.md#the-current-photo-during-metadata-retries)每批共用 64 个路径名额。
保留本批已选的可见或顺序摘要。再为屏上选中照片的标签复核或重试留一个名额，两者重叠只读一次。
单图视图的当前照片可在胶片栏外。滚出网格的选中项、视频、已移除或被播放器遮挡的照片不提级。
[后台摘要让行](research/2026-12-30-gpui-return.md#pausing-idle-summary-reads-during-a-burst)只影响顺序预热。首次发现积压超过一批时，按当时的批数决定等待轮数，后续写入不能延长本次等待。
重复标记也须能唤醒预热。选中、可见、依赖标记的筛选、重试和已提交标签的核对不等待。检查积压时不等锁。
[只按文件名、扩展名或视频类型筛选](research/2026-12-30-gpui-delivery.md#filters-that-only-use-the-path)时，屏外照片照常让行。
筛选结果为空时也要能恢复预热。叠加评分、旗标、颜色、标签或标签有无条件时仍立即读摘要。
[Core 等待读取的路径](research/2026-12-30-gpui-delivery.md#summary-reads-awaiting-a-worker)另行复核。提交一批后仍有超过 32 条排队时暂停下一批顺序预热。
普通顺序预热还在下一条路径前核对[排队和读取中保留的 XMP 容量](research/2026-12-30-gpui-foreground.md#xmp-held-by-active-readers)。
超过 256 KiB 则先交付已提交部分，保留未提交的后缀和已经读过的间隔。混有选中、可见、筛选、重试或已提交编辑的批次照常执行。
每个请求的 sidecar 或内嵌包按缓冲容量计一次，加入或出队不重复计费。移除待处理请求或读取线程放下该请求时归还。
单条可超出。排队路径和保留字节分别回落到 32 条和 256 KiB 以内时，在队列锁外唤醒。退出时清队并直接唤醒，不等待活动读取结束。
新订阅替换旧订阅，切目录按代次失效。
不能占用可见摘要的提交任务等待。保留选中、筛选、重试、编辑和标签的原有路径。
[GPUI 批量评分、颜色和旗标](research/2026-12-30-gpui-delivery.md#holding-back-post-edit-refreshes)写入和失效后，普通刷新共用 512 个路径名额。
按 256 KiB 预计投影限制新增读取。先预约路径和固定大小，发布时按该次最大投影补计缓冲容量。
已在途读取可以超出预估。空队列允许单个超大项，发布者不等预算。
只在取得路径锁之前等待。选中图先读，其他项按可见优先级排队，保留选中专用线程。
每个读取和对应的标记、标签通知共用名额，最后一次消费、覆盖或失效时归还。退出唤醒等待者。
保持写入顺序、部分成功和错误上报。单张编辑、详情、共用事件线程及 WebView 无须等这个名额。
只有[手动标签扫描进度](research/2026-12-30-gpui-cancel.md#hidden-manual-scan-progress)变化时，
设置和标签目录均关闭的视图无需重绘或重读配置。与进度合并的目录、元数据、输入配置变化仍须处理。
放大时[可见瓦片通知](research/2026-12-29-gpui-pressure.md#visible-tile-updates)使用与绘制相同的设备像素边界。
独立视频覆盖单图时继续合并[缩放提示和底图](research/2026-12-30-gpui-delivery.md#photo-delivery-behind-a-standalone-video)及瓦片，成功的中间结果不要求重绘。
退出独立播放时显示最新画面。图库视频仍通知。错误和 Full 完成时仍通知以处理失败和隐藏纹理。
单图尚无底图时，已有的绘制机会可[直接领取选中缩略图](research/2026-12-29-gpui-window.md#drawing-a-ready-selection)。
只尝试一次非阻塞接收，保留原异步唤醒。每个请求只归还一次槽位，
同一目录、同一下标的重试也必须按回复通道区分，不能被旧回调提前结束。

GPUI 网格按[缩略图返回时的显示范围](research/2026-12-30-gpui-focus.md#scrolling-away-while-a-selected-reply-is-pending)判断是否重绘。
已滚离的选中图仍要接收、保留、补位并按原规则推进摘要，折返时直接取图。
首屏预置范围、视口尚未建立、网格和胶片栏切换期间保留选中项唤醒。
单图仍可用胶片栏以外的选中缩略图作底图，独立播放器的遮挡规则不变。

macOS GPUI 用系统事件处理[内存压力](research/2026-12-29-gpui-window.md#memory-pressure-during-a-photo-comparison)。
Windows GPUI 在专用线程等待[可用内存通知](research/2026-12-30-windows-browse.md#进程与设备采样)。
低内存先触发警告，一秒后仍低或此后再次变低才进入严重状态。中间区间维持限制，
高可用内存通知恢复正常。等待时优先响应退出，UI 不轮询也不等待线程结束。
两端共用缩略图与邻图准入规则。Metal 专用的纹理回收条件仅适用于 macOS。
网格和胶片栏按 UI 收到的最新状态[暂停新的远处缩略图](research/2026-12-30-gpui-admission.md#pausing-distant-thumbnails-under-memory-pressure)。
警告和严重压力下，继续服务选中图、可见和附近的照片。保留在途读取、已有图片、筛选和重试顺序。
切目录保留压力级别，重新计算新目录的范围。恢复正常时，因压力等待的目录从原位置续读，
先允许一个槽位，后台读取每完成一项再增加一个，最多四个。重复绘制和重复正常通知都不增加槽位。
回调改变准入并撤销未接管的远邻发布，不扫描缓存。警告时只允许第一个方向槽位，
严重时新邻图还须满足 128 MiB 的保留上限，暂停打包和写回近期预览。
已开始的[邻图读取和解码](research/2026-12-29-gpui-pressure.md#pressure-during-a-neighbor-read)
在提交前、每块复制和解码取消点复核当前压力上限。共享余量的短时变化
只影响候选的准入和发布，不能取消整个批次。
严重时还会[唤醒已有邻图线程](research/2026-12-29-gpui-pressure.md#idle-memory-pressure)，
不替换待处理的预读批次。该线程开始工作时在同一把锁下复查压力、当前路径和预读方向。
移出未用远邻，保留当前图和不超过 128 MiB 的首个方向槽位，再按下述规则收缩近期预览。
在锁外释放像素。若线程仍在等待原生工作，回收要等它返回。
严重压力持续时，若[网格或图库视频换了选中路径](research/2026-12-29-gpui-pressure.md#grid-selection-after-the-first-trim)
且还有缓存，再尝试唤醒同一线程。[单图换路径后立即切回同一张的网格](research/2026-12-30-gpui-warm.md#returning-to-the-grid-before-fit-starts)时，
在单图选择变化时就发出唤醒。即使适屏请求已失效，也无需等待下次压力通知或新的适屏请求。
下次适屏或 HEIF Full 工作线程按选择代次移出未用邻图及旧预览，在锁外释放。
保留选中图，若它在最近两张内且两张共计不超过 128 MiB，保留这对已有预览。
严重压力下，当前选择拿到[同路径的新文件版本](research/2026-12-29-native-browse.md#replacing-a-file-under-critical-pressure)后，
查找适屏预览时移出旧版本并在锁外释放。已经借出的像素仍有效。仅缓存策略改变时不驱逐。
[文件移除成功](research/2026-12-29-gpui-pressure.md#releasing-hidden-photos-after-successful-removal)
且当前会话确认移出隐藏项后，才按路径释放近期预览和邻图，撤销迟到的打包与摘要写回。
不改撤销期和失败恢复，不取消其他路径、已借出的读取或 Full 解码。像素在锁外释放。
当前 Full 已接管的解码或转换仍按前台预算完成。恢复正常后，每个非空预读批次多放行
一个槽位，首批一张。保留用户设置，不主动补跑。
严重压力下，[已被完整瓦片覆盖的适屏纹理](research/2026-12-29-gpui-handoff.md#releasing-a-hidden-fit-texture)
可在下一次正常绘制时交还给 GPUI。只处理长边超过 512 的独立映射，保留 CPU 画面和所有瓦片。
[网格或独立视频覆盖照片](research/2026-12-29-gpui-pressure.md#the-fit-texture-behind-the-grid)时，
窗口在选择绘制内容前做同一次检查。
正在放大、待处理缩放、拖动、分页、出错或缓存锁忙时跳过，同一选择的同一张图只尝试一次。
不额外唤醒静止窗口。重新放大时导航图可重新上传，后续切回不再驱逐它。

邻图从 RGB 转换的 BGRA 瓦片只保留 CPU 像素，按缓冲区容量计入近期预览与邻图
共用的 256 MiB。逐块检查取消。按行存储，交付时按坐标移交原缓冲，逐块核对边缘尺寸。
最近邻按保留像素预检。[所有支持的邻图](research/2026-12-29-grid-work.md#checking-every-neighbor-after-the-read)
读取后还须复核代次、交付尺寸和最新余额，因为这时适屏帧可能已经入缓存。
最近邻按每像素 4 字节计算。[远邻 JPEG](research/2026-12-29-gpui-window.md#compressed-input-and-rgb-during-neighbor-conversion)
按每像素 7 字节估算 RGB 源和 BGRA，读取后加上压缩缓冲容量。
其他远邻按每像素 4 字节预检保留量。[D850 远邻命中](research/2026-12-30-gpui-neighbors.md#returning-to-a-distant-tiff)
依赖这项区别。压缩输入与直接返回的 RGBA 可能短时共存，单独计量。
原生解码已交给当前 Full 时不再做邻图转换。仍属预读的 RGB 源在
[每块转换前](research/2026-12-29-gpui-window.md#losing-space-while-converting-a-neighbor)按实际方向和尺寸复核余额。
[所有返回 RGB 的远邻](research/2026-12-30-gpui-neighbors.md#rgb-memory-during-predecode)还须计入压缩输入与源图的实际分配容量。
最近一张仍按整张 BGRA 复核。
[同时持有的输入、RGB 和 BGRA 容量](research/2026-12-30-gpui-return.md#buffers-during-neighbor-preparation)仅在预制追踪中按最后完成的一块记录，不能当作长期缓存或进程驻留量。
空间不足只跳过该图，释放局部结果，允许下一张较小的候选继续。失效代次结束整批。
切到网格新选项或图库视频时，[旧选片的适屏帧](research/2026-12-29-grid-work.md#rechecking-the-shared-preview-budget)
即使已经开始打包也不能再写入近期缓存。只撤销旧写入，已缓存的访问记录仍可复用。
[适屏预览打包](research/2026-12-29-gpui-pressure.md#packing-fit-while-the-selection-can-change)
每处理至多 1 MiB 输入复核一次选片、压力和整图预算。发现 alpha 小于 255 的像素后先释放三通道副本，
改按四通道成本复核并保留透明像素下的色值。复制在锁外，写回前另做最终复核。
这是[推测性工作的准入估算](research/2026-12-29-grid-work.md#distant-jpeg-working-set)，不限制当前图的解码。
命中时核对原文件字节摘要和几何后再移交，不在预读阶段创建 GPUI 图像或纹理。
最近一张 JPEG 已解码、[正在转换 BGRA](research/2026-12-29-gpui-window.md#switching-during-jpeg-tile-conversion)
时，下一次单图选择恰好是它才允许继续转换。此时适屏副本不能抢占它的余额。
网格选图、再次切图、改预读设置、清空或当前 Full 先取用时停止未完成的转换。
当前 Full 取用时也撤销[同路径仍在计算摘要的邻图写入](research/2026-12-29-gpui-pressure.md#a-neighbor-finishing-its-digest-after-full)，
命中和未命中都要检查。先核对选片代次，旧 Full 不能撤销或取走重新选中同一张图后的结果。
邻图在线程锁外按 1 MiB 分段计算完整摘要，段间复核停机、写入资格和预算，入缓存前再次核对。
[选中 Full 移出预制图](research/2026-12-30-gpui-delivery.md#cancelling-verification-of-a-prepared-photo)后同样分段核对，结束时再检查一次。
切图、停机或接收端关闭就释放像素并结束。有效选择仍需完整验证，未命中或校验不匹配时沿用正常解码回退。
压力升高不能单独撤回当前图。
[最近邻 JPEG](research/2026-12-30-gpui-return.md#releasing-the-nearest-jpeg-input-before-conversion)在解码交接关闭且登记转换后，若独占压缩输入，先完成摘要并释放输入，再扩展 RGB。
其他读者仍持有输入时沿用后验校验。转换中被选中时仍可按原规则完成，已被 Full 消费的登记不能再次发布。
路径相同只允许首帧复查，不能省略完整像素的来源校验，也不能让 Full 等待转换。
已命中或即将发布的 JPEG 提示也绑定适屏图的来源。压缩输入只保留弱引用，
独立取得 Full 租约后才可复用。输入已释放时仍须核对版本，再读取自己的资源。

GPUI 普通邻图收到[临时 Full](research/2026-12-29-gpui-handoff.md#an-interim-raw-neighbor)后，
释放临时资源并结束这一批预读，保留 Core 正在升级的订阅编号和方向槽位。
切图、停止预读或离开目录时按编号撤销，不能撤销共享同一份显影的其他订阅。
内存警告或严重压力下，若邻图线程[正在等 Core 返回 Full](research/2026-12-30-gpui-neighbors.md#pressure-while-waiting-for-core)，
回调在选片锁外直接撤销这一条远邻订阅。缓存探测与最近邻不受影响。若已收到临时图，
邻图线程在批次之间[单独撤销远邻的升级订阅](research/2026-12-29-gpui-pressure.md#withdrawing-a-distant-upgrade-at-warning)。
在[锁外释放像素后](research/2026-12-30-gpui-warm.md#recovery-while-releasing-neighbor-pixels)重新读取压力级别，再检查选片和订阅。
警告保留已有像素，恢复正常后迟到的唤醒不能因新批次仍限流而误撤订阅。
最近邻和当前 Full 不受此撤销影响。原生调用未返回前仍占用许可。
Full 探测未命中时，不能为保留的临时图注册或续租。重放只可沿用仍有 UI 租约的地址，
原生读者持有的地址可能已经归还。RAW 升级发现最大嵌入图仍不够清晰时，
沿用选择结果直接显影，不再为这次探测发布同一张小图。

GPUI 选中 JPEG、[已显影的 RAW](research/2026-12-30-gpui-return.md#joining-a-developed-jpeg-on-the-way-back)
或[正在解码的 TIFF 主图](research/2026-12-30-gpui-neighbors.md#joining-an-in-flight-tiff-decode)时，
Full 在独立核对来源、投影版本、处理记录、几何和压缩字节后，
可以一次性接管同一份正在解码的邻图。比较和等待都在工作线程、缓存锁外完成。
[比对独立输入](research/2026-12-30-gpui-browse-checks.md#leaving-during-an-input-comparison)前和每段至多 1 MiB 比对成功后检查取消。
同一不可变分配可以跳过字节遍历，仍要核对身份、选择代次和生产者。取消或任一字节不同均不得接管。
只有成功接管后才在锁外[改用生产者的压缩输入](research/2026-12-30-gpui-foreground.md#sharing-compressed-bytes-while-waiting)并放下自己的副本。
仍在读取的适屏图继续持有原副本。接手期间生产者失败时，Full 用已核验的字节回退。
RAW 限已满足原生细节的传感器显影结果。TIFF 限已满足原生细节的完整主图，当前只接手
`Decoded` 的 Full 产物。临时图、机内图、直接分带读取和适屏缓存不使用此身份。
旧等待者退出且生产者尚未交付时，快速折返可重新核验并接管。
同时只允许一个等待者。解码结束先关闭领取入口，即使没有等待者也不得再次交付。
切图或清空时按请求编号和选择代次在缓存锁外[唤醒旧等待者](research/2026-12-29-gpui-handoff.md#waking-a-superseded-jpeg-consumer)。
不得撤回折返后的新接管。退出仍有定时复核。接管失败仍走常规 Full，不能把预读的临时底图交给 Full。
[调整预读张数](research/2026-12-29-grid-work.md#stopping-prefetch-with-a-selected-consumer)时，
撤销正在查询的邻图请求并停止派发旧批次的详情。已接管的解码归当前 Full，
仍可交付一次。禁止新的接管和过期写入，保留同路径的其他订阅者及近期适屏缓存。

WebView 显式放大且当前 Full 尚未显示时，目录预热器暂缓提交下一项，最长 500 ms。
同一次布局替换放大请求时[交接暂停状态](research/2026-12-30-browse-pressure.md#replacing-a-webview-zoom-hold)，
沿用原来的截止时间。旧请求清理不能唤醒已由新请求接管的等待。切目录时仍须复查取消信号。
当前请求和共享订阅继续执行。Full 显示、恢复适屏或离开后从原位置继续。

WebView 的单图适屏、倍率、导航器和拖动边界使用同一组浮点尺寸。舞台大小和内容区
在布局变化时记录。禁止先读取取整后的适屏宽高再乘以倍率，避免在高倍率下露出空边。
滚轮和捏合以最后一次手势位置为锚点，平移后以视口中心为准。同方向、比例差在焦点框
容差内的预览切换时，在同一内容区分别计算两次适屏尺寸，按两轴映射锚点后再限制边界。
不跨方向或明显不同的裁幅推算。显式百分比保持像素倍率。
[首幅图的实际边界可用之前](research/2026-12-30-gpui-admission.md#wheel-input-before-a-portrait-has-dimensions)，
滚轮平移保留同一选择的累计偏移，不按占位图限位。得到边界后按实际尺寸限位，换图时清零。
主图有 Thumbnail 时，导航器沿用主图已显示的 URL 和裁剪，不再独立解码候选图或续租。
HEIF 缓存画面替代主图的 Thumbnail 后，导航器可独立显示已有的缩略图。
先挂载的 Full 解码不能被迟到的缩略图打断。同一选择和 URL 下，缩略图经共享的目录副本
提供临时底图。两者同时可用且没有已显示画面时，仍先显示缩略图。

macOS 的 HEIF 临时底图与 WebView 可以读取同一缩略图。底图工作线程只持有自己的
读租约，不能结束共享描述符的发布宽限期或 WebView 已续订的 UI 租约。原生独占时
取得读租约后仍可立即释放 UI 租约。底图通道传出的 RGBA 资源有独立的交接和释放。
GPUI 网格和快速底图同时等待[同路径的 HEIF 缩略图](research/2026-12-29-native-browse.md#overlapping-heif-thumbnail-reads)时，
先取得读租约的一方允许在等的另一方短暂保留该租约。后者仍要单独解析自己收到的资源编号，
取得自己的读租约或退出等待后立即释放借用。换源不能使用前一份像素。

JPEG、PNG 和 WebP 原文件在读取尺寸和方向后、注册新地址后各检查一次取消。
注册期间失效时，只结束尚未交给订阅者的本次新地址的发布宽限期。
Core 在提交前发现取消、源版本不符或另一投影胜出时，结束本次新地址的初始宽限期。
[直返原图](research/2026-12-30-gpui-delivery.md#closing-a-grid-of-small-originals)仅限调度器刚返回的
Original 与 NotApplicable 组合。小图即使共享生产协调，等待者仍要独立注册原图。
Skipped 可能直接共享地址，不能套用此规则。SQLite 写入后、更新内存投影前重新检查取消。
数据库只保留可恢复的信息。同路径其他地址、已经再次发布或续租的地址、活动读取均受保护。
退出时还要核对写入内存投影之后的交付结果。事件发布和所有订阅回复都未成功时，
才结束本次直返原图的初始宽限期。事件成功仍须逐个回复等待者。

[RAW 内嵌 Full](research/2026-12-29-gpui-window.md#rejected-raw-full-handoffs) 和
[TIFF 内嵌 Full](research/2026-12-30-gpui-cancel.md#rejecting-the-d850-interim)
在持久化排队中或已完成时，Core 拒绝交付也只结束该地址尚未转交的初始宽限期。
检查和释放在同一把注册表锁内完成。已复用、已续租的地址和正在进行的读取继续有效，
持久化照常完成。因反压跳过持久化的结果可能直接转交其他订阅者，不做这项释放。

GPUI 在复制底图、Full 或邻图资源前以及每个 1 MiB 块后[检查取消](research/2026-12-29-loupe-pan.md#cancelling-an-original-read)。
读取开始前仍按完整大小预留容量。取消时丢弃部分结果、归还容量，读租约由调用者释放。
文件读取结束后仍须复核来源，提交前仍须复核选择。单次系统读取或映射缺页可能阻塞。
协议响应和内部缓存读取维持原有方式。

GPUI 仅在[文件来自原始路径](research/2026-12-29-loupe-pan.md#source-size-on-the-original-path)、
读租约指向同一文件且图像事实确认 `SourceFile` 时，复用验证过的完整字节数。
机内预览、显影结果和路径不符的资源仍由文件服务查询原图大小。

从缓存 JPEG 派生 RAW 缩略图时，大图仅供内部读取。磁盘命中持有缓存文件租约，
在途发布命中取得独立读租约。两者都遵守读取数量和字节预算，不为派生输入新建、
延长或结束 UI 租约。缩略图本身仍按正常流程发布。

## 4. 缓存命中是一组有效性证明

缓存不是 `path.exists()`。后续精简仍须保留：

| 边界 | 必须证明的事实 |
| --- | --- |
| Projection | 源版本匹配；结果可显示；当前进程资源仍可用或能被安全恢复 |
| 磁盘 artifact | manifest、policy、representation、尺寸/呈现能力、文件完整性和 generation 均有效 |
| 资源恢复 | 持久化 descriptor 不能跨进程复用；验证文件后重新注册并获得 lease |
| 并发生产 | 等待生产锁之后再次查找，复用其他请求已完成的结果 |
| 清理/发布 | clear 推进 generation，旧生产者不能重新填回已清空的缓存 |
| 发布生命周期 | ready、持久化完成、浏览器解码完成是不同阶段；发布和读取所需 lease 必须连续 |

排队后同一路径可能已指向其他文件。首次返回及临时预览升级时，
[核对结果携带的源版本](research/2026-12-29-grid-work.md#replacement-after-enqueue)与入队版本。
不得把新版本画面交给旧请求，也不得撤销其他订阅者仍可使用的资源。

[视频封面](research/2026-12-29-grid-work.md#video-poster-cache-hits)命中磁盘后仍以 PNG 注册，
描述符和读取租约中的类型须与产物一致。用当前源版本查缓存，只有实际生产者在取得生产锁、
再次查找仍未命中后才准备解码输入。打开视频和发布封面时保留源版本检查。
GPUI 独立播放器覆盖整个窗口时，保留网格或胶片栏的顺序和在途任务，
[新补入的普通缩略图按后台预热处理](research/2026-12-29-grid-work.md#hidden-grid-during-standalone-video)。
[独立播放期间返回的缩略图](research/2026-12-30-gpui-cancel.md#thumbnails-behind-a-standalone-player)照常合并、释放槽位和补位，
省去被播放器遮挡的缩略图重绘通知。[选中图详情和标签摘要](research/2026-12-30-browse-pressure.md#metadata-behind-a-standalone-player)
也照常更新，不单独唤醒被遮挡的界面。退出播放时按保留的视口和最新数据重绘。
图库内播放仍按实际可见的胶片栏调度和刷新。

HIF 小 JPEG 的准备成本可能大于真正提取字节的成本。当前把多个候选合并为一次清单读取，
取得生产锁后仍要复查缓存。若未命中，在[读取 Sony 清单](research/2026-12-30-gpui-cancel.md#leaving-a-queued-hif-thumbnail)前后复查取消，读取失败时同样检查。
不要恢复被绕过的 ManifestIndex/LRU：文件修改时间不是跨进程一致性令牌。
也不要因为本地单张 Sony HIF 的提取很便宜，就删除其他格式需要的解码和磁盘缓存协议。

## 5. 浏览器保留整个当前文件夹的缩略图

这是明确的产品选择，不应在“统一缓存”重构中被通用 LRU 悄悄改变。

- 当前目录缩略图拥有独立 Blob URL 和已解码 `Image`，不受 full/loupe 的通用图片 LRU 淘汰。
  虚拟列表只减少 DOM 数量，不应顺带驱逐这些保留像素。
- 最长边不超过 512 的已编码小图直接保留 Blob 和解码结果；不要无条件重复执行
  JPEG → Canvas → PNG → Image。较大原图仍须缩小，避免整目录保留全分辨率像素。
- 保留 contentRect 与 displaySize 的区别，验证方向、裁剪和尺寸；缓存命中不能改变可见画面。
- 浏览器副本就绪后释放 native lease，不为所有目录图片长期钉住原生 registry。
  传输负责释放对应的原生来源。虚拟列表重新挂载同一份 Blob 时，不再重复释放该来源。
  新到的其他描述符仍按订阅者和租约归属处理。
- [热缩略图重新挂载](research/2026-12-29-grid-work.md#query-subscriptions-during-warm-remounts)
  直接显示对应版本的目录副本，继续监听投影并释放未采用的新描述符。失效后恢复常规请求。
  首次加载仍由原订阅完成交接。主图和跨目录历史沿用完整的加载流程。
- [折返时旧地址失效](research/2026-12-29-grid-work.md#replacing-an-expired-filmstrip-image)后，
  加载失败标记只属于当时的照片和地址。替换资源在首次提交时就要取得租约，
  不能先当成无人使用的资源释放，再等下一次渲染恢复。底图与 Full 分开处理。
- WebView 排队传输取消时立即移出队列并归还该订阅持有的租约，无需等其他读取完成。
  已启动的读取在实际结束前仍占用槽位。同源预热在请求原生资源前先复用正在读取的
  目录副本。发起者离开时保留其余订阅，最后一个订阅取消才中断读取。源变化和
  目录清理仍直接使旧读取失效。
- 切目录、显式失效和源变化时释放对应图片与 URL；异步完成必须经过 generation/key 校验。
  单纯清空 map 不足以阻止迟到任务重新写入，也不能回收仍存活的 Blob URL。
  WebView 切换目录时同步断开旧图、取消读取并归还租约。只有超过 128 张时可
  [分批撤销旧 Blob URL](research/2026-12-29-grid-work.md#retiring-webview-folder-urls)，
  跨目录累计最多等待 4,096 个地址和 16 MiB 编码数据。超出部分同步撤销。
  页面隐藏或退出、显式清理、通用像素缓存超预算时排空。单项删除与替换同步释放。
- 原生 Full 重新注册期间，加载事件可能只有上一份结果的元数据，没有可读 URL。
  同一来源的目录缩略图继续可用。来源变化或者浏览器可变路径被替换时仍须失效。
- 内存随目录规模增长是该选择的代价。RGBA 估算不含 Blob、浏览器和 GPU 开销；不能把估算写成进程总内存。

## 6. 诊断不能反过来阻塞产品

[GPUI 内存压力记录](research/2026-12-30-gpui-delivery.md#memory-pressure-during-a-replay)仅在追踪开启时写入已有缓冲。
macOS 实窗与离屏分别订阅。处理器接收和网格应用分别计时，允许多个信号只应用最后一个。
只有订阅记录时不能推断压力正常。丢行、无追踪或历史样本缺字段时不得补造恢复。

GPUI [离屏并行扫描](research/2026-12-30-gpui-foreground.md#counting-ui-delivery-during-a-scan)的对照、仅索引、索引和标签三组使用与实窗相同的元数据接收任务。
只在回放时累计已接受的选中投影和批量通道取出的条目。前台结束时固定计数，排空期不追补。
旧版只观察 Core 事件，不与启用接收的回放混合。扫描进度不能证明界面出现过积压。

GPUI [离屏内存采样](research/2026-12-30-gpui-neighbors.md#compressed-input-and-live-pixels)
只尝试一次获取近期预览与邻图的共享锁。忙帧明确标记缺样，不用其他帧补齐逻辑总量。
采样时间在锁内取得，图集、设备计数与输出均在锁外处理。压缩输入、解码源图和已提交瓦片
只在可证明同时持有的区间内合计，不叠加异步峰值。

媒体转换和分析输入的[预算快照](research/2026-12-30-browse-pressure.md#overlapping-conversion-reservations)
只在启用回放追踪时维护。准入沿用已有锁，仅更新整数计数。生成报告时一次尝试取锁，
不等待工作线程，不增加常驻轮询。两个池各自记录峰值及当时的许可数。多份许可可能预约
同一映射，不能将预算当作实际驻留字节，也不能把两个历史峰值相加。

- 诊断只按需启动；轮询一次最多一条请求。长请求不能被 setInterval 无限制叠加。
- 所有被观察的 queue 和 active request 都必须用非阻塞取锁。只修 preview queue 不够，
  metadata 等队列同样可能正在持锁写数据库。
- 繁忙时保留上次样本并明确标注 stale；第一次尚无样本时不能显示为“空队列”。
- 快照在原生 UI 线程之外执行；分别观察 worker 调度等待、原生采集、IPC 往返和 WebView 渲染。
  一个 RTT 尖峰不能直接归因为解码、数据库或队列锁。

WebView 同时请求已缓存资源时，协议 materialization 在独立的阻塞派发中
短暂等待响应配额。并发数和复制字节预算沿用媒体 registry 的上限。
释放 reservation 会唤醒等待者，等待期内仍持有 read lease。
超过单个响应字节上限的请求直接失败。

## 7. 防回归验证清单

| 修改范围 | 至少覆盖的验证 |
| --- | --- |
| 清理与缓存查找 | 大缓存规模；并发读取/发布/clear；活跃 lease；旧 generation；损坏 artifact；跨实例清单变化 |
| 入队/投影 | 同图合并；I/O 期间取消；切目录/selection；active 提级保留订阅者；迟到状态与 descriptor 恢复 |
| 诊断 | 人为持有 queue 和 active request 锁时立即返回；保留旧样本并标记 stale；无重叠轮询 |
| 浏览器保留 | 超过通用 LRU 数量；虚拟卸载/重挂；源变化与晚到 fetch；大图缩放及 geometry；URL 释放 |
| 最终交互 | 正式构建的真实 WebView；冷目录预热、热滚动、胶片栏、冷预览；原生资源预算与实际可见画面 |

相邻测试包含 `under_budget_prune_does_not_block_on_cache_readers_or_publication_mutex`、
`candidate_lookup_preserves_order_policy_identity_and_miss_generation`、
`cancellation_during_admission_is_retained_after_scope_release`、
`stale_descriptor_restore_cannot_overwrite_a_newer_state_of_the_same_request`、
`snapshot_never_waits_for_queue_or_active_request_locks`、
`busy_snapshot_keeps_the_last_sample_and_marks_it_stale`，以及 `folderThumbnailCache.test.tsx`。

不要只用空缓存微基准、构建成功或 mock 浏览器证明性能。使用增长中的真实缓存，分别报告首屏、
单张 native、整目录浏览器预热、热滚动 readiness 和内存；并标注是否清除了 OS 文件缓存。
测试数据与用户状态隔离，完成后关闭测试实例；公开测量记录去除机器和 NAS 路径。

## 已知结果与未完成预算

2026-09-12 的最终 Windows Release/WebView2 测试：同一 HIF 夹具的 1,100 个路径在 29.3s
全部保留；热滚动新增原生请求为零。快照原生采集最大 34μs，完整往返 P95 为 4ms。
这不是不同照片冷盘/NAS 的性能保证，也不是零 IPC 尖峰保证。

**首屏仍未稳定达到 300ms 目标**：最终 HIF/PNG/胶片栏样本分别为 361.7/316.2/384.8ms。
吞吐提升不能被表述为首屏预算已经解决。后续应独立分析摘要返回后的 WebView 渲染，
不要通过放宽预算或删除观测点掩盖剩余延迟。

详细证据见 [优化与复测](research/hif-thumbnail-optimization-2026-09-12.md) 和
[优化前的锁竞争分析](research/hif-thumbnail-contention-2026-09-12/README.md)。

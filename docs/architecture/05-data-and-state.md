# 05：状态、数据与安全边界

状态归属与 package 图见[架构总览](../ARCHITECTURE.md)和[核心生命周期](11-core-ownership.md)。
本章区分界面意图、请求结果、进程资源、持久用户事实及可重建缓存。

## 界面、请求与权威状态

Zustand 保存 selection、grid/loupe、搜索/排序和面板偏好。React Query 保存请求的
loading/error/retry/abort 生命周期与分页响应。它们不决定哪份媒体或 metadata 结果有效。
Rust projection 持有单调 stateRevision，前端只镜像被接受的版本。刷新同时失效 Rust
投影与界面镜像，旧请求不能覆盖新选择；最近成功查询不跨目录显示。

OxyApp 装配一次共享 Store、功能服务和资源状态；Tauri AppState 只接入该宿主。文件会话
属于 files，目录快照和树调度属于 browse，索引和根目录属于 library。媒体 registry、
resource ID、lease 和 HEIF session 是进程资源，不能在重启后复用旧 URL。

持久 image projection 剥离旧进程 descriptor。恢复时校验 stable file/artifact，再注册
当前进程资源。坏 DTO 按未命中处理，继续保留版本 fence，不能让旧结果反向覆盖。

## SQLite 和拥有方

单个 SQLite 使用共享 writer、独立 browsing WAL reader 和 projection WAL reader。
读者不获取 writer 锁；相关计数、完成标记和结果使用同一读取事务。内存测试库使用单连接。
索引每批最多 256 项/8ms 软时间片，提交后公平交接；单条 SQL/commit 不能中途抢占。
同一父目录还有子目录待写时，后台发现先释放 writer 并报告已提交进度，再按
[前台压力检查下一批](../research/2026-12-29-browse-admission.md#between-two-commits-for-the-same-parent)。
沿用扫描的 300 ms 等待预算和 8 ms 时间片。迁移锁仍覆盖发现过程，多次让行会累积。
持续浏览时，目录列表尚未写完的批次可在提交后给[新根一次发现机会](../research/2026-12-29-native-browse.md#a-root-arriving-between-index-commits)。
同时保留至多两个未写完的列表。已有三个可推进的计划时暂停新发现，等待空闲收尾的根不占名额。
发现取消或失败也消耗该次机会，随后继续原有队列。

storage 是私有机制模块：连接、WAL、表声明宏、schema registry 和版本检查。各功能的
schema/repo 跟随 owning feature。Repo 接收连接/事务执行语句，按列名读取，不开事务、
不判断业务规则。Feature 政策决定单功能事务；跨功能动作进入 app::workflows。

| 类别 | 当前含义 | 清理权限 |
| --- | --- | --- |
| user | 根目录、姓名、人工 tuple、审阅/排除、参考、事件、标签和文件恢复 | cache clear/重建不可删除 |
| cache | 索引、检测、向量、运行账本、建议、快照、投影 | 按 owning declaration 重建 |
| marker | cache format 或单调 allocator | 清缓存保留标记语义 |

每张表在 owning schema 声明一次，创建与清理由同一声明生成；registry 保持依赖顺序，
清理反序。外部创建的 FTS 用 external 声明。不能按表名前缀删除，不能通过删库清缓存。
产品的 preview-clear 只处理当前预览文件，并取消/失效相关请求。

当前数据、模型、配置及预览路径使用 core-v2 namespace，SQLite schema 为 2。
未知/旧/未来非空库先只读验证，拒绝时不打开 writer、不 checkpoint、不迁移或删除。
本轮已移除旧 folder/historical 用户表声明；版本 1 的中间库需单独保留，用新目录验收。
未来升级要明确保护用户声明，不能从“可重建资料库”推导用户事实可丢弃。

## 人物、标签与共同提交

PersonService 使用全局身份；tuple 是照片中的一个人脸/身体实例。同图不同人有独立
决定和参考。匿名分组、检索建议、检测和向量不能自动确立人工身份。旧 folder identity、
history linking、adoption 和兼容命令已经退役，姓名相同也不会隐式合并身份。

person_review、person_geometry 和 person_tags workflows 共同提交版本/幂等校验、
人工变更、参考撤回、人物标签来源、有效标签、持久 XMP 队列和 payload/result 历史。
人物政策返回受影响身份，不直接协调 tags。最终事件失败时全部回滚，重试只重放结果。

manual、sidecar 和 global person 来源独立。最后一个有效 belongs 撤回后才移除该人物
贡献；手工来源仍在。几何变化撤回失效参考并重新核对，明确否定仍被保护。成功提交后
PersonService 唤醒已有 coalescing TagXmpSync；失败不发成功状态，镜像失败留在持久队列。
图库历史可离线读取，不要求照片仍存在；清缓存不会删除姓名、决定、参考或事件。

## 元数据和文件变更

Media 负责 native 标签、方向、尺寸和 capture/focus 归一化；core 负责应用 metadata
解释、同名 sidecar、字段编辑和提供者任务。同名有效 XMP 对显示字段优先；缺失值不
擦除文件值。显式 embedded 写入继续跳过 RAW。部分批量成功必须刷新已写文件。

同名 RAW 和 JPEG 共享一个 XMP。手工编辑和标签镜像按规范化父目录与 XMP 文件名取得
写锁，持锁后读取、合并并原子发布。共享资料库的桌面进程还通过 `core-v2/xmp-locks`
下的文件锁协调，最多使用 1,024 个锁文件。哈希冲突只会让无关文件依次写入。等待期间
响应取消。标签镜像取得锁后重新确认队列，在同一读取快照中取得待写内容和先前管理的值。
写入成功后，用一个短事务记录已写内容并核对是否可以移除队列项，再释放写锁。

首次创建 XMP 时拒绝覆盖已有文件。替换前重新比对原始字节，发现外部改动则停止本次
写入并报告冲突。不同资料库及外部应用不共享文件锁，最终比对和原子替换之间仍存在
并发写入窗口。失败的标签任务保留在持久队列中。

FileService 统一显式 rename/copy/move/trash/permanent-delete。路径、名称、覆盖冲突、
sidecar 和 symlink 语义由 files 检查；这是安全操作边界，不代表 OS 级目录沙箱。
调用涉及用户文件，不能把 SQLite cache policy 当成删除用户文件的许可。

图片删除由前端先隐藏资源，右下角 toast 提供 3 秒撤回窗口，期满才调用 FileService，
沿用目录配置的垃圾桶或永久删除模式。每批独立计时；切目录不提前提交，组件卸载取消
尚未提交的请求。撤回只取消请求并恢复显示，失败显示错误，不自动重试文件动作。

文件系统和 SQLite 不同事务。每文件先记录 prepared，动作完成后记录 filesApplied 和
PathProof；资料提交后才删除恢复记录。未知文件动作不得自动重做；DB-only recovery
重验目标证明，部分批量成功保留。恢复记录是 user，清缓存保留它。

Same-folder rename 用目标 observation/path rebase 证明重绑强源身份，保留匹配事实、
参考和贡献；不匹配事实留存并标记 needsReview，手工标签保留。显式 root recovery
重新规划/校验证明，共同重绑记录及全局贡献，提交后产物复用失败独立计数。

### 后台迁移文件夹

从目录树右键选择「后台迁移文件夹」，指定目标父目录。迁移保留源目录名，并在目标位置
新建同名目录。目标同名项或已有资料冲突会使任务停止。任务支持已注册根目录及其子目录，
应用数据、预览缓存和其他迁移工作目录不能作为迁移范围。
子目录迁移后作为独立入口出现在目录树中。源树中的符号链接、重解析点、挂载边界和未支持的
额外文件系统数据（如命名数据流、扩展属性）会使预检停止。macOS 允许系统自行附加
`com.apple.provenance`。若源对象带有此属性，复制及发布前均须在对应暂存对象上验证
完全相同的字节。应用不写入或移除此属性。其他扩展属性和 ACL 仍会阻止迁移。

CoreRuntime 拥有单路迁移 worker。files 持久记录源、目标和中间路径，并在本地目标卷的暂存
目录复制文件、验证 SHA-256 和同步文件内容。浏览、筛选和标签决定在复制阶段继续使用源路径。
切换时短暂协调文件动作与元数据写入，补齐最后一次扫描发现的变更，再通过同卷排他重命名隔离
源树并发布已验证的目标树。「发布」事务同时提交根目录、路径绑定的标签及人物事实。
前端收到已切换状态后重绑当前子目录、选片和筛选，缓存按需重建。来自旧路径的迟到标签写入会
在事务内拒绝，避免按路径猜测文件身份。

发布前保留复制对象的权限。系统不支持保留权限时，任务失败并保留原件。切换后，完整源树继续
留在同卷的恢复目录，由用户核对后处理。状态栏展示迁移历史与已知中间路径。若事务失败，worker
用已持久化的目录身份验证恢复位置，再尝试排他地恢复源路径。重启会显示中断记录，用户可以显式
恢复尚未切换的源目录，恢复操作保留暂存或已发布的目标副本。

## 调度和观察

后台重工作不在 UI/async 线程。CoreRuntime 拒绝停止后的准入和事件，取消协作任务并
等待真实 worker 退出；native 超时不等于 joined。目录快照有独立排空机制。
ExifTool 安装/配置与人物模型/分析由 core 追踪，等待安装 gate 的动作停止后不开始。

后台人物分组从[解析会话目录和首次查询特征](../research/2026-12-29-browse-admission.md#before-the-initial-feature-query)
起检查前台压力与取消。相邻检查共享同一 8 ms 时间片，连续浏览时每轮让行预算为 300 ms。
进入最终来源复核和发布事务后不再等待前台空闲。

检测线程等待前台时，保存线程可以提交最后一张。恢复后在[领取下一张的事务内](../research/2026-12-30-browse-pressure.md#a-detector-claim-after-the-last-save)
核对目录当前任务和代次。如果同一轮已完成枚举、全部步骤已结算且状态为已完成或失败，
检测线程得到空结果。取消、被替换、指定照片的编码领取和迟到的写入仍按原规则拒绝。

手动标签扫描在目录和照片的检查点先让前台读取。连续选片时最多等待一轮约 300 ms，
随后相邻的廉价检查点共享 8 ms。时间用尽后在下一个检查点再让行，已开始的读取和提交正常完成。
暂停会撤销剩余时间，取消和关闭仍会唤醒等待者。自动标签预热继续等待前台空闲。
预热只保留最后访问的根、目录和快照版本。切走后旧批次不能再登记为已完成。
返回中断的快照会重新排队，返回上次已完成的快照只撤销其他目录的预热。
目录内的镜像请求仍随变更提交，在本批结束后统一唤醒，避免共享 sidecar 的照片彼此影响。
手动扫描核对缺失分支时，从索引与快照的候选集合中逐个移除本次列出的子目录。
排除独立根后，在[复核每条缺失分支](../research/2026-12-29-browse-admission.md#between-missing-tag-branches)前
复用扫描时间片。让行时已释放读连接，尚未加快照锁或开启写事务。恢复后重新检查取消和路径，
仅在磁盘明确返回不存在、事务内根代次及取消检查均通过时回收该分支的快照。

QueueDiagnostics 非阻塞读取五组队列并保留 busy 样本，不扫描目录、不触发 decode。
队列锁不包住 filesystem/SQLite I/O。详情见[性能不变量](../PERFORMANCE_INVARIANTS.md)。

下一章：[扩展、调试与验证](06-extension-guide.md)。

### Tag picker ordering

The add-tag picker supports recent use, most annotated, and tree/name ordering.
The search-row settings control saves the selected ordering locally across restarts.
For a nonempty search without an exact tag name/path match, the search row offers
one-click creation and assignment (including hierarchical paths); there is no
separate creation footer. Creation errors preserve the search for retry.
`CustomTag.usageCount` counts current effective image assignments globally.
`lastUsedAt` is the latest `asset_tags.assigned_at` among those assignments
(including imported and person-derived assignments). Removing assignments updates
both projections. Tree ordering compares path segments, keeps parents
before descendants, and sorts siblings by name. Search matches full tag paths
in every mode.

The [picker revision](../research/2026-12-30-gpui-foreground.md#reading-summaries-during-a-tag-scan)
is a tag-owned marker in schema 2. Opening an existing compatible store adds
the marker and triggers in the schema transaction without rewriting any
assignments. Changes to `custom_tags` or `asset_tags` advance it atomically.
Cache clears preserve it. The revision, current assignments and embedded
observations are read in one snapshot. A revision match permits reuse of
the ordered vocabulary alone. Usage totals remain derived from effective rows.

For a [single-tag assignment](../research/2026-12-30-gpui-foreground.md#one-tag-edited-between-grid-batches),
`set_asset_tag` can record the affected ID and the revisions immediately
before and after its writes. The hint becomes visible only after commit
and only on the matching weakly cached vocabulary. When the next read
snapshot matches the ending revision, recompute that tag's count and
latest assignment time from `asset_tags` in the same snapshot. A missing
reader or any unmatched change requires a full rebuild. The hint holds
no user data beyond the ID and revisions and has no persistent state.

### Deferred tag deletion

Deleting a vocabulary entry and removing a tag from one photo are both deferred
by three seconds behind an undo toast instead of a confirmation dialog, matching
photo deletion. The pending entry hides the tag (its whole subtree for a
vocabulary deletion) immediately; undo only clears the timer, so the original
tag ids, sources and revisions survive. The write itself still runs through the
tag mutation scope, so it stays serialized with other tag edits, and a pending
request blocks a second deletion of the same tag or photo. Removal clears manual
and sidecar sources only: person contributions belong to the person review
workflow and keep the tag on the photo, which the inspector explains in place
of the removal. Shutdown cancels deletions whose window has not expired, the
same way deferred photo deletion is cancelled.

### Tag mirror status

Every tag mutation wakes the coalescing `TagXmpSync` worker, and the worker
publishes `CoreEvent::TagSyncStatusChanged` before and after each drain when the
snapshot differs from the last one it reported. The desktop adapter forwards it
as `tag-sync-status-changed`, so the shell mirrors the queue without polling.
The indicator lives in the inspector header's fixed slot rather than the panel
body: a state row inside the flow would push the tags section past the panel
height, flash a scrollbar for the length of the write, and then retract it. A
slow fallback poll remains for a listener that missed a snapshot.

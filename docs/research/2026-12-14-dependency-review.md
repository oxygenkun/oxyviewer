# 2026-12-14 依赖升级与项目影响

对照提交 `71008c1` 的清单及锁文件。Rust 工具链从项目原先要求的 1.88 提升到
[1.100.1](https://blog.rust-lang.org/2026/11/27/Rust-1.100.1/)，本地和 CI 共用
[`rust-toolchain.toml`](../../rust-toolchain.toml)。应用版本和 SQLite schema 版本保持不变。

## 已经生效

| 范围 | 对 OxyViewer 的影响 |
| --- | --- |
| Tauri 2.11.5 → 2.13.1 | [2.13.1](https://v2.tauri.app/release/tauri/v2.13.1/) 避免将命令包装闭包内联到 `generate_handler!`，修复 Windows Release 注册大量命令时的栈溢出风险。桌面入口在同一处注册了 100 个命令。 |
| rusqlite 0.37 → 0.44，内置 SQLite 3.50.2 → 3.55.0 | 包含 [WAL 重置修复](https://sqlite.org/wal.html#the_wal_reset_bug)。旧问题需要多个连接同时尝试写入或做 checkpoint。[`Store`](../../crates/oxy-core/src/storage.rs) 在进程内串行写入，三个独立读连接只读。并发读取本身不符合触发条件。保留 `fallible_uint` 和原有无符号整数范围检查。 |
| parking_lot 0.12.5 → 0.13.0 | [新版](https://github.com/Amanieu/parking_lot/blob/master/CHANGELOG.md) 调整了竞争时唤醒等待线程的时机。存储写锁、索引和标签处理使用这些锁。需要用并发索引和浏览的等待时间验证效果。 |
| Rust 与 Cargo | [Cargo 1.100](https://blog.rust-lang.org/2026/11/12/Rust-1.100.0/) 的未使用依赖提示暴露了 Windows 上的 `tar` 声明。ExifTool 的 `tar` 和 `flate2` 直接依赖已限定到 Linux、macOS。Windows 继续走 ZIP。 |
| 跨平台依赖 | Tauri 与 Windows 适配层统一使用 `windows` 0.62。Linux 统一为 GTK 0.19，文件拖出暂时固定到 [drag 上游 #110](https://github.com/crabnebula-dev/drag-rs/pull/110)，待兼容版本发布后可改回 crates.io。 |
| 构建和打包 | [Vite 8](https://vite.dev/blog/announcing-vite8) 使用 Rolldown。TypeScript 7 显式加载 Node 类型，jsdom 31 的 CSS 测试按像素单位断言。[Tauri CLI 2.13](https://v2.tauri.app/release/tauri-cli/v2.13.0/) 的 all 目标新增 pacman，Linux CI 显式选择现有的 DEB 和 AppImage。 |

其他更新中，`sha2` 0.11 配合 `hex::encode` 保持小写摘要。[固定测试向量](../../crates/oxy-media/src/source.rs)
覆盖 Windows 和 Unix 不同的路径编码。Windows 的 `zip` 9.9 用于 ExifTool 及 WinML 资源解压，
`libloading` 0.9 用于动态加载。项目的 `ureq` 3.6 仍选择 native TLS。
这些变化没有替换下载校验、模型或本地数据库。React 19.3、TanStack Query 和 Virtual、Radix、
Zustand 和 Lucide 保留原有的界面交互和调度策略。大目录滚动仍需单独验证。

## 下一步值得验证的能力

1. **命令参数检查。** [Tauri 2.13](https://v2.tauri.app/release/tauri/v2.13.0/) 的
   `command_metadata!` 可补充 ts-rs 的类型检查。例如 `start_asset_drag` 的前端参数为
   `paths`、`previewPath`。元数据同时包含框架注入的 `window`、`state`，自动比对时应过滤这些参数。
2. **图片兼容性。** `image` 0.25.10 带入 `tiff` 0.11。优先补充平面 RGB TIFF 及对应的交错像素样本，
   对照颜色、方向和尺寸。平面 CMYK 仍受解码器限制。`libheif-rs` 3.0 继续启用 `v1_21`，
   后续原生库升级将 libheif 从 1.23.4 提升至 1.23.7。
3. **查询计划。** [SQLite 3.55](https://sqlite.org/releaselog/3_55_0.html) 扩展了部分索引充当覆盖索引的能力。
   `tag_observations_nonempty` 只索引路径，当前浏览查询还要读取关键词和文件属性。
   先在大图库副本上用 `EXPLAIN QUERY PLAN` 和耗时验证，再决定是否需要改索引。
4. **桌面集成。** [Tauri 2.13](https://v2.tauri.app/release/tauri/v2.13.0/) 提供
   `browserAcceleratorKeys` 和 `resolve_external_bin`。前者可在 Windows 上控制 F5、Ctrl+R 等默认行为，
   接入前需覆盖输入框和自定义键位。后者适合在桌面层核对打包的 FFmpeg 和 ffprobe 路径，需保留
   `OXY_FFMPEG_DIR` 与成对校验，避免媒体库依赖 Tauri。
5. **Linux 视频。** 新增的 `asset://` 播放路径会直接读取文件，媒体读取不受
   `assetProtocol.scope` 限制。项目保持该协议关闭，继续使用现有 `oxy-media` 资源边界。
6. **临时文件清理。** [Rust 1.100 的 DropGuard](https://blog.rust-lang.org/2026/11/12/Rust-1.100.0/)
   可让新建的临时文件在错误返回时自动清理。现有 `StagedPathCleanup` 已经处理缓存暂存文件，
   无需重复包装。文件夹迁移仍需要持久化恢复记录，进程异常终止时不能依赖析构函数。

## Rust 和 Tauri 升级后的基线

Windows x64 使用仓库中的 Sony `DSC00449.HIF`（4672 × 7008，10 位）。
通过 `pnpm tauri build --no-bundle` 构建，使用 [E2E runner](../PERF_E2E.md)
测量 Release WebView 的 `firstPreviewMs`。每次重新启动应用，冷场景重置隔离的应用缓存，
热场景预热后复用已发布的全图缓存。以下是统一 CRT 后的最终复测，未清理操作系统文件缓存。

| 场景 | 次数 | 中位数 | P95 | 中位数预算 |
| --- | ---: | ---: | ---: | ---: |
| `cold-preview-hif` | 3 | 92.6 ms | 93.2 ms | 800 ms |
| `warm-loupe-hif-artifact` | 3 | 99.9 ms | 105.6 ms | 150 ms |

两个场景均达到预算。冷场景首个全图分块的中位数为 582.7 ms，热场景全图命中为 96.5 ms。
以上是不同缓存条件下的测量，缺少同环境升级前的 E2E 基线，无法量化升级带来的速度变化。

常规回归测试之外，默认跳过的 `fixture_preview_performance_budgets` 直接调用
`system_preview`，在升级前和首轮依赖更新后均请求 550129664 字节，超过 268435456 字节的转换预算。
这条路径与产品优先选择 Sony 内嵌 JPEG 的路径不同。保留原预算和测试断言。
Linux 和 macOS 仅核对 Cargo 依赖解析，未在这两端运行桌面程序或安装包。

Windows 上 Rust 工作区默认并行度和 4 个测试线程均完成过全套测试，832 项通过，30 项按测试声明跳过。
Release 构建并行期间，`completed_session_cache_work_does_not_block_next_selection_decode`
有一次等待首张完成通知超时，单项重跑耗时 1.16 秒并通过。未调整超时或放宽断言。
前端 533 项测试、严格 Clippy、类型契约和应用版本检查通过。
契约生成器仍提示部分 serde 属性被忽略，生成文件未漂移。

Debug 链接测试及契约导出器时，MSVC 曾报告 `LNK4098`。用 `dumpbin /directives` 检查后发现，
`jpeg-static.lib` 请求 `LIBCMT`，而其 C 包装、LibRaw 和 libheif 请求 `MSVCRT`。
[`build.rs`](../../crates/oxy-media/build.rs) 现在根据目标的 `crt-static` 特性设置
`WITH_CRT_DLL`。本机默认目标的 Debug 和 Release 重新编译后，JPEG 静态库均请求 `MSVCRT`，
工作区测试和契约导出器的链接日志中没有再出现 `LNK4098`。

## 原生库升级

| 库 | 版本 | 项目影响 |
| --- | --- | --- |
| [libjpeg-turbo](../../3rdpart/libjpeg-turbo/ChangeLog.md) | 3.1.3 → 3.2.1 | 继续使用 libjpeg API、SIMD 和静态链接。Windows Release 的 `jconfig.h` 确认 3.2.1 和 SIMD，`dumpbin /directives` 确认使用 MSVCRT。未开启 TurboJPEG API 或新增 PNG 解码路径。 |
| [LibRaw](../../3rdpart/libraw/Changelog.txt) | 0.22.2 → 0.22.3 | 修复 Sony YCbCr、Panasonic、CRX 和 X-Trans 插值问题。上游说明 X-Trans 插值修复需要两倍图像内存。需要单独用 RAF 验证峰值，不能从 ARW 或 RW2 推断。 |
| [libheif](https://github.com/strukturag/libheif/releases/tag/v1.23.7) | 1.23.4 → 1.23.7 | 包含上游安全修复。关闭示例和测试后，上游已跳过 heifio，移除原来的源码替换步骤。仍需补齐静态链接的 FFmpeg pkg-config 参数。 |
| [libde265](https://github.com/strukturag/libde265/releases/tag/v1.1.3) | 1.1.1 → 1.1.3 | 改善高位深和 4:4:4 解码。Windows 的新 vcpkg 配方需要显式选择 `libde265`。本次测试不覆盖 4:4:4 或 16 位输入。 |
| [FFmpeg](https://ffmpeg.org/download.html) | 9.0.1 → 9.1 | 新的 RW2 解码器和 gainmap 滤镜可用于后续 RAW/HDR 评估。本次保留最小构建，解码器仍只有 HEVC、MJPEG 和 rawvideo，未启用视频播放。 |

### Windows x64 复测

使用同一张 `DSC00449.HIF`。每个场景各三次，表内为中位数。全图 RGB8 使用
`heif_decode_bench` 的 `rgb8/default`，包含文件打开、解码和像素复制。
其他指标来自前述 Release WebView 场景。未清理操作系统文件缓存。

| 指标 | 原生库升级前 | 升级后 |
| --- | ---: | ---: |
| libheif 全图 RGB8 | 2.49 s | 1.94 s |
| 冷启动首预览 | 92.6 ms | 97.3 ms |
| 冷启动首个全图分块 | 582.7 ms | 546.4 ms |
| 热缓存首预览 | 99.9 ms | 103.6 ms |
| 热缓存全图命中 | 96.5 ms | 101.0 ms |

解码基准进程峰值工作集约为 581 → 579 MiB，覆盖全部五种解码配置。
旧的本机 vcpkg 安装还包含 AOM 和 x265，新构建与 CI 一致，只启用 libde265。
两次 HEVC 解码均使用 libde265。单张样本和不同构建配置无法证明某个库单独带来了提速。
两种首预览均在预算内，升级后 P95 分别为 99.7 和 105.9 ms。

热缓存的两份 JPEG 与升级前逐字节一致，SHA-256 分别为
`e55d9cb8ce847472022cddcd37e689eecd0c13f942bfadcf872972453c985799`（8,330 字节）和
`43b05dfa0684f7138996dff3a984857ccdbc48d36f5b7421c0b67bd7d508b4f0`（4,797,898 字节）。
这项比较覆盖缓存输出。全图测试按产物记录的 sRGB 转换检查 ICC，避免把未做色彩转换的
FFmpeg 或 libheif 输出标记为 sRGB。

项目性能测试目录留存的 `DSC01332.ARW` 和 `PANA4954.RW2` 均通过预览、内嵌 JPEG
字节一致性和全图缓存复用测试。额外用 Release `raw_backend_bench libraw` 绕过内嵌预览和
WIC，分别解码到 4688 × 7028 和 4008 × 6008。

升级后的 Windows 工作区测试通过 833 项，默认跳过 30 项。另行运行的 HIF 全图测试和
两张 RAW 的共六项测试通过。格式、Clippy、契约、发布版本、FFmpeg 源码和二进制配对检查通过。
上述独立的 `fixture_preview_performance_budgets` 仍保留为已知限制。

### Linux x64

WSL Ubuntu 24.04 使用项目脚本构建 FFmpeg 9.1 和 libheif 1.23.7。
独立 C++ 程序通过 `pkg-config --cflags --libs libheif` 链接该静态库，
将同一张 HIF 解码为 4672 × 7008 RGB。未运行 Linux 或 macOS 桌面应用，也未验证安装包。

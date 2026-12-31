# 端到端性能回归测试设计

本文档定义 OxyViewer 的端到端（E2E）性能回归测试方案，目标是在未来重构和
新增功能时，保证 `docs/PERFORMANCE.md` 中的核心交互预算不退化：

可用 `node tests/perf/perf-e2e.mjs --config <scenario-json> --scenario <name>` 传入外部
fixture 配置，避免把私人照片路径写入默认场景。Windows runner 等待测试子进程退出后再清理
隔离状态，对短暂残留的文件句柄做有界重试；不会清理普通用户的 data/cache。
JPEG 合成仍依赖 macOS `sips`，Windows 验证应使用 `file` fixture。真实滚轮采样另见
[JPEG/RAW 小图验收](research/jpeg-thumbnail-scroll-2026-09-12.md)。

用 `pnpm perf:e2e --scenario video-playback --app <打包后的可执行文件>` 验证图库播放。
runner 本地生成 6 秒、320 × 180、24 fps 的无音轨 Y4M，不需要系统编码器。
WebView 选中该文件并进入 Loupe，等待静音播放进度超过 150 ms，再点击暂停、
定位到第 3 秒、继续播放并按 Esc。只有同一会话的原生状态回报进度继续推进，
且关闭命令已返回，才会记录 `video:closed`。测试超时或夹具创建失败会使检查失败。
这个场景检查播放控制和会话关闭。实际画面、音频和首帧显示时间需另行验证。

| 交互 | 预算 | 对应场景 |
| --- | --- | --- |
| 10 万文件目录首屏开始渲染 | ≤ 300 ms | `folder-open-100k` |
| 冷缓存选中图片预览 | ≤ 800 ms | `cold-preview-arw` / `cold-preview-hif` |
| 热缓存 loupe 预览 | ≤ 150 ms | `warm-loupe-jpeg` / `warm-loupe-arw` / `warm-loupe-hif-artifact` |
| loupe 全分辨率（HEIF JPEG / RAW full） | 记录 + 基线回归 | `loupe-full-hif` / `loupe-full-arw` |

## 目录布局

runner、配置、夹具和报告都属于同一个单元，全部放在 `tests/perf/`：

| 路径 | 用途 |
| --- | --- |
| `perf-e2e.mjs` | E2E runner；`pnpm perf:e2e` 的入口，从 `import.meta.url` 推导仓库根，可在任意目录运行 |
| `perf-scroll.mjs` | 独立 CDP 滚轮探针，附着到显式给出的 WebView 调试端口；用于真实滚轮采样 |
| `raw-backend-bench.ps1` | Windows RAW 后端对比基准（WIC / LibRaw）；从仓库根运行，默认写入 `tests/perf/.reports/raw-backend` |
| `scenarios.json` | 场景定义与绝对预算（入库） |
| `baseline.json` | 基线 median（入库，`--update-baseline` 重建） |
| `generated/` | runner 生成的合成夹具（已 gitignore） |
| `.reports/` | 每次运行的 JSON 报告、stderr 日志和隔离 data/cache（已 gitignore） |

Node 入口必须是 `.mjs`：根 `package.json` 没有 `"type": "module"`。

## 为什么不用 tauri-driver / Playwright

- tauri-driver 目前只支持 Linux（WebKitGTK）和 Windows（WebView2）的
  WebDriver 协议；**macOS 的 WKWebView 没有 WebDriver 支持**，而参考机是
  Mac，冷解码预算也主要在 macOS 原生解码路径（ImageIO/Core Image）上。
- Playwright 驱动 vite 浏览器模式必须 mock IPC，测不到 Rust 解码、缓存、
  优先级队列，冷预览指标失真。

因此采用**应用内自驱动 harness**：用环境变量把场景注入真实打包应用，应用
内的 `PerfHarness` 组件像用户一样驱动真实的 store / React Query / IPC /
渲染管线，探针记录时间戳，最后由 Rust 命令把报告写到磁盘。这是真实全链路
E2E（真实后端、真实 IPC、真实 WebView 渲染），且跨平台一致。Windows/Linux
的 CI 后续可以在此之上叠加 tauri-driver 做 UI 级校验，但性能数字以本方案
为准。

## 架构

```
tests/perf/perf-e2e.mjs (Node runner)
  │  1. 准备夹具目录（合成 10 万文件 / 硬链接 RAW、HIF 夹具）
  │  2. coldCache 场景：删除 app_cache_dir/previews
  │  3. 以 OXY_PERF_SCENARIO=<json> 启动 target/release/oxyviewer
  ▼
main.tsx ── get_perf_scenario (Rust, 读 env) ──► 有场景则渲染 <App perfScenario>
  ▼
PerfHarness 组件（真实 UI 路径）
  │  openPath(folder) → 等首屏数据 → 双 rAF 标记首屏 paint
  │  → select(asset) → setView("loupe") → 等 awaitMarks
  ▼
perfProbe（src/lib/diagnostics/perfProbe.ts，未激活时零开销）
  │  埋点：api.ts(openFolder/listAssets/generatedPreview/startHeifDecode)
  │       Thumbnail(image:loaded)                         PerfHarness
  ▼
write_perf_report (Rust, 写 JSON)
  ▼
runner 汇总 N 次运行 → median/p95 → 绝对预算 + 基线回归判定 → 退出码
```

## 探针与指标字典

所有探针使用 `performance.now()`，报告中的 `t` 相对页面加载起点。
`PerfHarness` 注册时回放已有事件一次，后续只对新事件检查未满足的 `awaitMarks`。
已有失败优先于完成，报告仍保留全部事件。

| Mark | 埋点位置 | 含义 |
| --- | --- | --- |
| `harness:start` | PerfHarness | 场景开始（紧接 openFolder 之前） |
| `folder:open-requested` / `folder:open-returned` | api.openFolder | 打开文件夹 IPC 往返 |
| `assets:first-page-returned` | api.listAssets | 第一页（250 条）摘要返回 |
| `harness:first-page-painted` | PerfHarness | 首屏数据提交后双 rAF，近似"开始渲染" |
| `harness:select` | PerfHarness | 选中目标图片（冷/热预览计时起点） |
| `harness:viewport-jump` | PerfHarness | 网格快速跳到目录末端（冷区域计时起点） |
| `preview:queued` / `preview:result` | api.generatedPreview | 预览请求入队 / 后端返回（含 `diagnostics`） |
| `metadata:details` | api.getAssetDetails | 选中图片的详情 IPC 已返回并接收元数据投影（含 `assetName`） |
| `image:loaded` | Thumbnail.onLoad | 某一语义等级上屏（detail 含 `stage` / `renderLevel`） |
| `image:loaded@full` | Thumbnail | HEIF/RAW 完整 JPEG 上屏 |
| `heif:base-painted` | HeifTileCanvas | 临时底图写入画布，记录像素宽高与画布的 CSS 像素边界 `bounds` |
| `heif:first-tile-painted` / `heif:all-tiles-painted` | HeifTileCanvas | 首批和全部分块帧回调，视口不变时比较各层 `bounds`，检查位置与大小是否稳定 |
| `image:source-committed` | Thumbnail | 新资源 URL 已提交给待显示的 img |
| `image:load-event` | Thumbnail | img load；包含 Resource Timing 和原生 dispatch/materialize Server-Timing |
| `image:decode-complete` | Thumbnail | img.decode 完成；decodeAfterLoadMs 为 load 之后的解码等待 |
| `harness:done` | PerfHarness | 场景结束（complete / failed / timeout） |

Runner 由 mark 对计算出命名指标，`scenarios.json` 的 `budgets` 引用这些名字：

`Server-Timing` 与 `Timing-Allow-Origin` 仅在显式性能场景中启用；常规请求不增加计时采样。
性能探针扩大 Resource Timing 缓冲到 8192 项，避免整目录预热后默认 250 项缓冲已满。
验证选图读取次数时，在 `awaitMarks` 中同时等待 `image:loaded` 和 `metadata:details`。
Tauri 在写报告时将当前选择的 `media_opens` 记录到对应的 `.stderr.log`。
该值只统计共享输入的原图内容打开次数，范围见 [Performance](PERFORMANCE.md)。

`image:loaded` 是现有解码就绪/状态更新标记，不能等同于 GPU present；最终画面另做截图检查。

| 指标 | 计算 |
| --- | --- |
| `firstPageMs` | `harness:first-page-painted` − `folder:open-requested` |
| `firstPreviewMs` | 目标资产首个 `image:loaded` − `harness:select` |
| `previewMs` | `image:loaded`（stage=preview）− `harness:select` |
| `fullMs` | `image:loaded`（stage=full）− `harness:select`（仅记录，不计入 800 ms 预算） |
| `heifFirstTileMs` / `heifAllTilesMs` | 对应 mark − `harness:select` |
| `viewportJumpPreviewMs` | 目标网格缩略图上屏 − `harness:viewport-jump` |
| `gridScrollFirstMs` / `gridScrollAllMs` | 连续滚动停止后首张 / 全部可见图片 ready；取每轮最慢停止位置 |
| `backendDecodeMs` 等 | 取自 `preview:result` / `heif:backend-*` 的 diagnostics，仅记录 |

## 场景与图片矩阵

任意真实目录可使用 `node tests/perf/perf-e2e.mjs --folder '<path>' --grid-scroll --cold-cache --runs 3`。
`grid-scroll` 每段连续滚动 32 次、间隔 16 ms，依次停在 45%、100%、20%，再检查整个实际可见
视口的 displayed images。每 25 ms 采样，15 秒内未补齐则失败；只记录耗时，不默认给任意 NAS
套用本地 SSD 预算。`--grid-scroll` 不与 `--scroll-end` / `--select-name` 混用。
混合网格的文件夹卡片以 `folders` 单列，`count`、`displayed` 和 `assets` 只统计图片或视频封面。
仅含文件夹且没有待加载占位符时仍记录全屏就绪时间，`firstReadyMs` 为空，不计入首张耗时。
这补充了原资源预算压力测试每次滚动等待 350 ms、主要检查内存上限的场景。
案例与前后对照见 [NAS HIF grid 延迟](research/nas-hif-grid-latency-2026-09-09.md)。

场景定义在 `tests/perf/scenarios.json`，起步矩阵：

| 场景 | 图片类型 | 冷/热 | 关键预算 |
| --- | --- | --- | --- |
| `folder-open-100k` | 10 万个合成 PNG（列表基准与格式无关） | 冷 | firstPageMs ≤ 300 |
| `folder-switch` | 起始目录和 20 个子目录各 96 张 PNG | 冷 | 新目录首图可画、旧首图消失、末目录完整保留、租约归零 |
| `cold-preview-arw` | `tests/fixtures/DSC00529.ARW` | 冷 | firstPreviewMs ≤ 800 |
| `cold-preview-hif` | `tests/fixtures/DSC00449.HIF` | 冷 | firstPreviewMs ≤ 800 |
| `cold-preview-jpeg` | 合成 JPEG | 冷 | firstPreviewMs ≤ 800（走受控 original resource 路径） |
| `warm-loupe-jpeg` | 同上 | 热（连续第二次，不清应用状态） | firstPreviewMs ≤ 150 |
| `warm-loupe-arw` | 同上 | 热（连续第二次，不清缓存） | firstPreviewMs ≤ 150 |
| `warm-loupe-hif-artifact` | 同上 | 热身生成 Display full JPEG；重开后直接显示完整 artifact | firstPreviewMs ≤ 150；必须命中 full cache 并加载 full 图 |
| `loupe-full-hif` | HIF | 清空缓存后进入 loupe | 完整 JPEG 上屏记录 + 基线回归 |
| `loupe-full-arw` | ARW | 同上（awaitFull） | fullMs 仅记录（全幅显影是秒级，单列预算） |

扩展新格式（CR3/NEF/DNG/TIFF/HEIC…）：把可分发夹具放入 `tests/fixtures`，
在 `scenarios.json` 增加一条 `file` 型场景即可，无需改代码。

## 夹具与缓存管理

- **合成大目录**：runner 生成 `tests/perf/generated/folder-open-100k-100000/`
  （已 gitignore），首个文件为真实 PNG 字节，其余为硬链接，生成一次后复用。
  打开是非递归分页摘要，文件内容不影响列表性能；缩略图失败回退也是 UI
  的一部分。如需真实图片矩阵，把生成器指向样本库即可。
- **单文件场景**：runner 在 `generated/` 下为每个场景建目录并硬链接夹具
  文件，避免每次复制几十 MB。
- **隔离状态**：runner 为每个场景设置 `OXY_PERF_DATA_DIR` / `OXY_PERF_CACHE_DIR`，应用只在同时
  存在 `OXY_PERF_SCENARIO` 时接受覆盖。目录位于 `tests/perf/.reports/.runtime/<scenario>/`，不会打开
  或清除正常用户的 SQLite、设置或 preview cache。
- **冷缓存**：`coldCache: true` 每次运行前删除该场景隔离的 data/cache，不能触及平台默认目录。
- **热缓存**：隔离目录中的 warmup 进程退出后由测量进程重开，验证 SQLite DTO 恢复、当前进程
  resource 重新登记和磁盘 artifact 热命中，而不只是同进程内存命中。runner 必须先验证 warmup
  自身 complete；失败或缺 mark 时拒绝全部“warm”样本。HEIF full 场景还等待明确 settle 时间，检查
  managed artifact 已出现，并要求测量样本同时出现 `heif:full-cache-hit` 与 `image:loaded@full`。

## 判定规则

1. **绝对预算**：`budgets` 中的指标取 N 次运行的 median，超过即失败。预算
   值与 `docs/PERFORMANCE.md` 一一对应，修改预算必须先改文档。
2. **基线回归**：所有记录指标与 `tests/perf/baseline.json` 中的 median 对比，
   退化超过 `regressionFactor`（默认 1.2，即 20%）即失败。首次运行或更换
   参考机后用 `--update-baseline` 重建基线并提交。
3. 任何场景出现 `harness:done reason=timeout`、进程崩溃或缺失必等 mark，
   该次运行记为失败。
4. 建议本机参考机跑 release 包做门禁；CI 共享 Runner 性能抖动大，建议先以
   record-only（只上传报告不判失败）接入，稳定后再开门禁。

## 运行方式

```bash
# 首次：用 Tauri 正式流程构建嵌入前端资源的 release 应用。
# 不要用裸 cargo build；它会保留 devUrl 并打开 localhost:15142。
pnpm tauri build --no-bundle

# 跑全部场景（每个场景默认 3 次）
pnpm perf:e2e

# 单场景、自定义次数、查看每次明细
node tests/perf/perf-e2e.mjs --scenario cold-preview-arw --runs 5 --verbose

# 用真实本机目录验收快速跳到未缓存区域（目标文件应位于末屏）
node tests/perf/perf-e2e.mjs --folder /path/to/arw-folder --select-name DSC09999.ARW \
  --scroll-end --cold-cache --runs 1 --verbose

# 先生成或复用十万项夹具，再独立测量首屏后跳到最后一张图
node tests/perf/perf-e2e.mjs --scenario folder-open-100k --runs 3
node tests/perf/perf-e2e.mjs --folder "$PWD/tests/perf/generated/folder-open-100k-100000" \
  --select-name IMG_100000.png --scroll-end --cold-cache --runs 3 --verbose

# 重建基线（换参考机或有意的性能变化后）
node tests/perf/perf-e2e.mjs --update-baseline
```

本机目录模式沿用冷预览的 800 ms 交互预算：滚动到末屏时检查
`viewportJumpPreviewMs`，仅选择文件时检查 `firstPreviewMs`。

## 重构防回归工作流

1. 重构前：`node tests/perf/perf-e2e.mjs --update-baseline`（或确认仓库基线在
   本机有效）。
2. 重构后：`pnpm perf:e2e`。任一绝对预算或基线回归失败即视为重构引入了
   性能退化。
3. 结果符合预期时，把关键数字追加到 `docs/PERFORMANCE.md` 的
   historical verification log。

## 已知边界与后续工作

- `harness:first-page-painted` 用双 rAF 近似"开始渲染"，不替代真实
  First Contentful Paint；如需更精确可叠加 PerformanceObserver。
- HEIF 全分辨率 JPEG、RAW 全幅显影目前是"记录 + 基线回归"，待
  `docs/PERFORMANCE.md` 给出正式预算后再升级为绝对预算。
- Windows/Linux 可叠加 tauri-driver 做 UI 行为校验；性能数字仍以应用内
  探针为准。
- 10 万文件目录在 2026-09-02 的首次 release 计时约为 2.3 s，尚未达到
  300 ms 预算；优化后应在相同场景重跑并更新 `docs/PERFORMANCE.md`。


## Resource registry 压力验收

```bash
pnpm tauri build --no-bundle
node tests/perf/perf-e2e.mjs --scenario resource-stress-grid --scenario resource-stress-hif --runs 1
```

grid 生成 600 个独立路径的 JPEG，使用生产的高密度竖图网格和固定 overscan，逐视口滚动，
要求至少 500 个不同文件实际触发 image onLoad。HIF 使用真实 fixture 的 80 个独立路径，先每 120 ms
切换选择，再要求末尾 8 张各自 Full 实际显示。测试不更改照片内容；生成的路径位于 ignored perf fixture
目录，hardlink 只用于复用输入字节。

脚本使用隔离 data/cache，并在最多 4 个真实 resource URL 读取期间执行 clear 和 prune。它检查 registry
peak entries/encoded bytes 不越过配置，等待发布宽限和一次 10 秒心跳后检查数量回落到 displayed/pending
工作集附近。`resource:stats` / `resource:stress-complete` 包含真实计数与上限；错误写入
`resource:stress-failed` 并使场景失败。每轮 stderr 保存在报告旁的 `.json.stderr.log`，容量耗尽也使压力场景
失败。`get_media_resource_stats` 仅在 debug 或显式 `OXY_PERF_SCENARIO` 下可用，不启动后台采样器。

这些是 macOS packaged WebView 压力场景；Windows/Linux 原生环境须分别运行，不能用本机报告替代。

### UI cache return and small-thumbnail pressure

For a quick Release check, point at a small folder with a known number
of direct photo entries. For example, with exactly 30 photos run

```sh
node tests/perf/perf-e2e.mjs --folder "$photos" --retain-thumbnails 30 --cold-cache
```

This runs once by default and writes `manual-retention.run1.json`. The
count must match before and after four warm jumps. Unavailable images,
image errors and new native preview requests during the jumps fail the
run. `folderWarmMs` includes polling. `warmJumpMaxMs` includes the 40 ms
mount wait. Use `--grid-scroll` separately for continuous motion. Keep
the larger scenarios for stress and milestone checks.

In `folder-thumbnails` and `folder-switch` runs, inspect
`harness:done.detail.folderFrames`. The loading and warm groups give the
count, median, P95 and maximum gaps between animation callbacks in ms.
Each group also counts gaps strictly above 50 ms and above two periods
at 60 and 120 Hz. Both are fixed reference thresholds on the same
samples. Record the actual display refresh rate separately.
Match the first maximum interval's `longest.startMs` and `longest.endMs`
to the existing marks' `t` values on the same WebView clock.
Warm starts with the interval spanning the warmed mark. Switching stops
sampling before waiting for leases. A missing interval or unobserved
clear or revoke operation has null timing. The two retirement peaks
count pending Blob URLs and their encoded bytes independently. Clear
time includes synchronous listener work. Callback gaps alone cannot
identify long tasks or prove when the display presented an image.

`folder-thumbnail-retention-small` exercises the explicit 96-item threshold.
For a private directory use `"resourceStress": "folder-thumbnails"` and set
`expectedAssets` to its number of direct photo entries. The default is 1,100.
The probe waits for the threshold and checks that every listed thumbnail is
decoded before scrolling back and forth.

`node tests/perf/perf-e2e.mjs --scenario heif-preload` uses the three archived
HIF photos with sharpening off. It waits for the second neighbor's Full
event, then selects both neighbors and returns to the first photo. It checks
the retained set and visible DOM layers synchronously, without a frame or
latency assertion. For a private three-file directory use the same scenario
with `"resourceStress": "heif-preload-pressure"` when the first two Full images
fit in 512 MiB but adding the third would exceed it. This variant requires
`heif:preload-budget` for the third and checks both retained photos.

`navigation-cache-jpeg` and `navigation-cache-hif` warm two assets through the
real loupe, then alternate four times (HEIF runs both unsharpened artifact and sharpened
canvas presentations). Each return must commit the correct asset
and a displayed image within 150 ms; JPEG URLs must match their warmed source,
and HEIF must emit `heif:memory-cache-hit` instead of starting a new tile session.
Marks `navigation:cache-return` retain the individual elapsed times.

For a cold RAW return, point a two-file directory fixture at one RAW with
a small embedded JPEG (e.g. camera fixture `2043.ARW`) and one separate JPEG.
Use `"resourceStress": "raw-return"`, `"coldCache": true`, `"runs": 1`,
`"timeoutMs": 20000` and `"awaitMarks": ["resource:stress-complete"]` without
`selectName`. With neighbor predecode disabled, the probe checks that the
embedded Interim is displayed, commits the JPEG selection, then returns
while the RAW is still Interim. It requires a fresh loupe Full request,
a newer projection for the same source and the developed image on screen.
`navigation:raw-interim`, `navigation:raw-away` and `navigation:raw-return`
record the projection versions and request IDs for comparison with
`OXY_PREVIEW_TRACE=1`. A first visit that finishes development before
the switch fails the scenario.

`resource-stress-small-grid` scrolls 600 small JPEGs to exercise native registry
slots independently of the decoded-pixel budget, then runs the existing cache
maintenance/read and resource-settlement checks.

`filmstrip-scroll-hif` exercises the same continuous scroll probe horizontally
with 80 HIF sources. The filmstrip scenario enters Loupe before opening
the folder so a grid mount cannot queue thumbnails ahead of the strip.
For older runs check the initial requests before comparing results. A
grid-first run has a different cold workload. Both scroll probes emit `*:moving` samples (displayed versus
visible images) as well as stopped-viewport readiness. A locked or backgrounded
WebView can clamp timers; such runs are not valid fast-scroll measurements.

## Loupe 大图缩放回归

外部场景配置可使用 `resourceStress: "loupe-zoom"` 和
`awaitMarks: ["resource:stress-complete"]`，fixture 指向单张真实大尺寸 RAW。
探针选择该图并等待 fullReady，然后通过带 Ctrl 修饰的 wheel 事件依次缩放至
50%、73%、91%、100%、150%、200%、400%，检查图片宽高与原始像素尺寸一致，
并记录 `loupe:zoom-sample`（实际宽高、render 宽高、源尺寸、objectFit）。
使用 `node tests/perf/perf-e2e.mjs --config <external-json> --scenario <name>` 运行。

该探针只证明 DOM 几何正确，不能证明最终绘制的像素比例。macOS WKWebView
曾在 DOM 完全正确时将 `object-fit: contain` 的大图拉伸；必须另外在 Release
窗口检查 73% 前后及 100% / 200% 的实际画面，并与同图低倍率的细节比例对照。

## Four-package state and delivery qualification

The runner defaults to `core-v2`: OXY_PERF_CACHE_DIR is an isolated cache root,
with managed previews under core-v2/previews/media-cache-v3. Warmup inspection
uses that actual preview directory. `--state-layout legacy` is only for comparing
an explicitly selected pre-refactor executable; it uses the old isolated preview
path and does not add compatibility to the product.

Await tokens may join alternatives with `|`. The full-HIF scenario accepts
`image:loaded@full|heif:all-tiles-painted`: macOS/artifact delivery and native tile
delivery have different completion marks. Native completion requires the selected
photo, all tiles settled, zero failures and a visible canvas. A thumbnail, hidden
canvas, failed tile or another photo cannot complete that gate. Cached full-HIF
still requires its explicit cache-hit and loaded-full marks.

RAW sources with a qualified native-size camera JPEG may go directly from
thumbnail to full presentation. Cold qualification accepts semantic preview
arrival or a displayed full image; full is a higher-quality completion, not a
missing-preview failure. Warm RAW requires a displayed full image and the
full-level `cached artifact` backend, rather than accepting a thumbnail hit.
The 800/150 ms first-preview budgets are unchanged.

### 标签浏览

在外部场景配置中使用 `"resourceStress": "tag-browser"` 和
`"awaitMarks": ["resource:stress-complete"]`。夹具使用 `directory` 类型，
根目录需要足够多的直属匹配照片以产生可见滚动，并包含至少一个有命中的子目录。
为夹具中的照片准备带同一个层级标签的 XMP。测试使用隔离状态。
它先测普通目录首屏，再扫描标签、打开标签首页和混合 Grid，滚到新照片并等待
解码就绪，随后开始第二次扫描并测量 Loupe 切图。报告会记录切图开始时扫描
是否仍在运行。最后切换到树形视图，验证根目录和逐层导航后切回平铺。
自动采样的 `tags:tree-*` 和 `tags:page-*` 包括 IPC 往返。

### macOS 视频定位短测

已按[播放探针](../CONTRIBUTING.md#experimental-video-playback)准备 Release 运行库时，
第一条会生成临时 24 fps 视频，直接读取每次定位后的首个 IOSurface 中的帧号。
第二条使用两个本地视频的绝对路径，检查切换、音量偏好、打开期间连续控制和关闭。
建议用无声夹具。只改其中一条路径时可单独运行。

```sh
OXY_VIDEO_RUNTIME="$PWD/target/release/video" \
  cargo test --locked --release -p oxy-media --lib first_surface_after_playing_seek -- --ignored
OXY_VIDEO_RUNTIME="$PWD/target/release/video" OXY_VIDEO_FIXTURE="$first" OXY_VIDEO_ALTERNATE="$second" \
  cargo test --locked --release -p oxy-core --features oxy-media/video-probes --lib -- volume_follows_new_clips rapid_controls_during_open shutdown_stops_playback --ignored --test-threads=1
```

统计定位延迟时单跑 `native_playing_seeks`，避免像素读回影响计时。
分别记录单次定位与连续定位最后一次请求到对应代次首帧的延迟，另核对位置偏差和后续播放。

### 放大期间插入视频和后台扫描

在独立的测试目录顶层准备 30 张不同照片，以及 `video-playback` 生成的
`playback.y4m`。可在子目录另放足够多的照片以延长后台扫描。
用 `--config` 分别跑两份目录场景，交替运行顺序。示例中的
`mixed-control` 为对照，另一份使用不同的场景名，并将 `resourceStress`
改为 `mixed-browse`。后者在隔离的库中添加根目录并启动标签扫描。

```json
{
  "scenarios": {
    "photos-video": {
      "fixture": { "type": "directory", "path": "/absolute/path/to/test-folder" },
      "resourceStress": "mixed-control",
      "awaitMarks": ["resource:stress-complete"],
      "coldCache": true, "runs": 1, "timeoutMs": 95000, "budgets": {}
    }
  }
}
```

两组均在第 4 张检查后播放、暂停、定位到第 3 秒并恢复播放。
等同一视频会话释放后继续第 5～30 张，沿用下文的四档延时。
`mixed:progress` 在启动、视频前后及最后一次放大后记录索引和标签进度。
后台组还会等待标签扫描完成和最新索引队列排空。队列快照过期时继续等待。
检查实际重叠时间，短任务可能在播放前已经完成。此场景不启动人物分析。

已有完整日志时，用 `node tests/perf/zoom-report.mjs <同组报告路径…>` 分别复算
`mixed-control` 和 `mixed-browse`。要求 30 次放大记录齐全，第 4 张与第 5 张之间
有同一静音会话播放、暂停、定位、继续播放和释放的记录。后台组须有有效的排空快照。
`sessions[].mixed` 中的 `firstProgressPollMs` 和 `releaseMs` 从选中视频起算，
前者为首次确认播放位置达到 150 ms 的轮询，不能用来判断首帧。另列
`progress` 和 `otherReleases`。旧探针有时会[多打开一次视频](research/2026-12-29-loupe-pan.md#reopening-video-during-the-mixed-probe)，
额外释放次数不同的报告不能合并。缺少焦点或可见区域记录的早期报告无法复算。

### 网格与胶片栏快速检查

只改[连拍续页](research/2026-12-30-gpui-browse-checks.md#updating-the-grid-after-a-burst-page)时，
默认回归选 `browsing::bursts::tests`。已跑工作区测试就只补下面的 Release 计时。
十万条已载入下标，交替执行全量和局部更新，每次核对完整网格顺序。
这里只计分组结果更新下标的时间，未计文件读取、连拍识别、布局或绘制。

```sh
cargo test --locked --release -p oxyviewer-gpui --bin oxyviewer-gpui -- burst_page_cost --ignored --nocapture
```

只改[出队后 Full 提级或迟到取消](research/2026-12-30-gpui-admission.md#a-selected-full-joining-after-dequeue)时，
第一条命令的四项回归运行 0.11 秒，含 Cargo 启动共 1.36 秒，已纳入 `pnpm test:gpui:browse`。
涉及真实 Interim 交付时用第二条，需要 `tests/fixtures/cameras/nikon_d850.tif`，十项含启动共 4.16 秒。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  late_full_cancellation promoted_full_joins first_call_ignores interim_resamples
cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  resources::preview::worker::tests:: --include-ignored --test-threads=1
```

仅改 GPUI 浏览、选片和放大时，先用 `pnpm test:gpui:browse`。一次 Cargo 调用覆盖
网格、胶片栏、翻页、选中图、邻图、标签筛选、摘要回写、服务交接和相关 Core 队列。
沿用工作区的构建配置。复用编译产物时本机用时 4.50 秒，GPUI 225 项、Core 52 项和媒体层 37 项通过，
27 项外部样片、计时或长测默认跳过。包含[缩放前的覆盖、JPEG 瓦片顺序和 HEIF 等待取消](research/2026-12-29-gpui-fit-input.md)、
[标签批次的重叠请求](research/2026-12-29-gpui-stages.md#overlapping-summary-requests)、
[多根索引、Adobe RGB 转换、HEIF 共享读取和 RAW 显影复用](research/2026-12-29-native-browse.md)、
[回到上一个目录、隐藏纹理和文件读取](research/2026-12-29-gpui-handoff.md)、
[邻图转换交接、RAW 调度和 JPEG 接缝](research/2026-12-29-gpui-window.md)，
以及 [HIF 边缘块和代次检查](research/2026-12-29-heif-delivery.md#sharing-the-metal-display-frame)。
按测试名核对，包含 `test:browse:rust` 和 `test:zoom:rust` 在同一构建上默认运行的全部 154 项 GPUI 测试。
只改 GPUI 浏览时可省去这两个入口的重复运行。WebView、原生解码器和窗口验收按改动另测。

只改[缩略图内存压力和恢复](research/2026-12-30-gpui-admission.md#pausing-distant-thumbnails-under-memory-pressure)时，
上方 Full 提级的四项回归加 `memory_pressure_preserves_order` 即可。五项含启动实测 0.61 秒。
涉及 macOS 的信号交付、切目录或恢复唤醒时，用下列三项实测网格和胶片栏。
需要相机目录里的八张 JPEG，使用隔离配置，在 GPUI 测试循环注入压力通知，不改变系统内存压力。
编译后共 0.79 秒。[普通窗口对照](research/2026-12-30-gpui-admission.md#normal-operation-in-a-60-hz-window)另测。
只核对[压力事件合并](research/2026-12-30-gpui-delivery.md#memory-pressure-during-a-replay)时，命令前加 `OXY_PREVIEW_TRACE=1`，
保留 `memory_pressure_pauses_only` 这一项即可。复用已有 debug 构建可省去 `--release`。
实窗与离屏的 `memoryPressure` 均保留进程内时间。只有 `subscribed` 时未观测到切换。
核对 `signal` 和 `grid` 时允许合并，保留没有级别的旧记录。

```sh
cargo test --locked --release --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --bin oxyviewer-gpui -- memory_pressure_pauses_only filmstrip_holds_distant_reads_when_zoom \
  filtered_loupe_resumes --include-ignored --test-threads=1 --nocapture
```

仅修改[首图到达前的限幅和平移](research/2026-12-30-gpui-warm.md#dragging-at-the-zoom-limit)时，
用一个二进制目标即可，已跑日常入口可省略。这个命令保留工作区特性并跳过其余宿主的测试目标。

```sh
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- \
  capped_relative_zoom reset_discards_a_pan switching_from_relative_to_pixel_zoom \
  early_wheel_preserves scroll_after_zoom_before_the_first_image
```

真实相机检查可单独运行 [RAW 邻图升级](research/2026-12-29-gpui-handoff.md#an-interim-raw-neighbor)。
只需核对切图和退出时，可用 [JPEG 切到 RAW 的两张离屏回放](research/2026-12-29-gpui-handoff.md#leases-during-a-raw-upgrade)。

检查[松下 S5 缩略图与当前 Full 共用转换额度](research/2026-12-30-gpui-warm.md#a-thumbnail-beside-an-s5-full)时，
先跑 `cargo test --locked --workspace --features oxy-core/contracts --lib -- hsp_thumbnail_fits_the_camera_preview_workspace`。
本地有 `_PAN0301.HSP` 和 `_PAN0766.HSP` 时可把过滤参数替换为
`hsp_thumbnail_fits --include-ignored --test-threads=1`，单独检查真实发布的额度、像素和 ICC。
macOS 可在同一次命令的 `--include-ignored` 前追加 `hsp_full_waits_for_the_writer cancelled_transcode_stops`，
覆盖[等待写锁、撤销及重新取得额度](research/2026-12-30-gpui-warm.md#waiting-for-the-imageio-writer)。

只改 [macOS HSP 原图颜色转换](research/2026-12-30-gpui-hlg.md#drawing-a-full-panasonic-hsp)时，
使用本机 ImageIO 及 S5、S1R、Nikon HLG、Canon PQ 实拍。前两项比完整 JPEG 和 RGBA，
其余覆盖方向、取消、接收者离开和写锁交接。变更分带调度后另测快速切换，
先确认 HSP 的 `full-2` 实际启动并与下一张重叠。仅打开 HSP 再立即离开可能尚未进入原图转换。

只改取消时保留 `cancelled_hsp_draw` 和 `cancelled_native_stage_requires` 两项，复用构建共 0.95 秒。
测[邻图接手后又离开](research/2026-12-30-gpui-hlg.md#five-rapid-selections)时，
用三张小 JPEG、HSP、目标图依次执行 `rapid 1`。另查 `neighbor-2-1-1` 的收尾时间，
第四张的 `full-4` 可能只等待了几毫秒，不能单凭它判断原生绘制已停止。

```sh
cargo test --locked --release -p oxy-media --lib -- hsp_full_bands_match \
  hdr_preview_bands_match_serial_colorsync_byte_for_byte transcodes_orientation_sensitive_heif \
  cancelled_transcode_stops hsp_full_waits_for_the_writer cancelled_hsp_draw \
  cancelled_native_stage_requires staged_running_handoff_subscribes --include-ignored --test-threads=1
```

仅改 [GPUI 胶片栏、单项筛选或网格预读重置](research/2026-12-30-gpui-hlg.md#reading-summaries-after-the-filmstrip-moves)
时可单跑以下用例。日常入口已覆盖预读重置，前两项需要 `quality-check` 的测试窗口，无需相机照片。

```sh
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --bin oxyviewer-gpui -- filmstrip_summaries_use_the_new_viewport \
  filtered_loupe_resumes opening_the_deferred_grid_preview --test-threads=1
```

仅修改[筛选后的多选计数](research/2026-12-30-browse-pressure.md#counting-selected-photos-in-a-filtered-grid)时，
日常入口已覆盖选择变化和摘要失效。要测十万条合成路径，可单跑
`cargo test --locked --release -p oxyviewer-gpui --bin oxyviewer-gpui -- filtered_target_count --include-ignored --nocapture --test-threads=1`。
核对 `scans=1` 和筛选结果，计时只覆盖查询。
若关注[连续修订时的重新计数](research/2026-12-31-gpui-revisions.md#filtered-selections)，
把过滤词换成 `filtered_selection_update_cost`，检查 32 对计数及每次修订后的耗时。

只改 [Full 临时图升级优先级](research/2026-12-30-gpui-neighbors.md#promoting-the-next-full-call)时，
普通合并、撤回与再次提级已由上面的 `promoted_full_joins` 覆盖。需要实拍时，另跑
`cargo test --locked --workspace --features oxy-core/contracts --lib -- joined_tiff_upgrade --ignored`。
这项检查只需一张 D850 TIFF，复核队列中的订阅者、前台保护和最终尺寸。

只改 [GPUI TIFF 主图直读](research/2026-12-30-gpui-neighbors.md#reading-the-selected-tiff-strip)时，
`pnpm test:gpui:browse` 已包含主图准入、换源、撤销、合并和预览复用的常规检查。
改动媒体像素时运行第一条，与两张相机的完整 PNG 逐块核对。只改交付顺序和取消时，
运行第二条，含满队列时撤销当前会话的实拍检查。均复用工作区构建。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- tiff_full_matches_every_camera_png_tile --ignored
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- cancelling_tiff_after centered_tiff_upgrade --ignored --test-threads=1
```

只改[缩略图发布时的转换额度](research/2026-12-30-gpui-neighbors.md#conversion-space-while-publishing-a-thumbnail)时，
日常入口已覆盖额度缩减、保留槽位及最终归还。以下两项在缩略图交给注册表时核对
实际保留字节和下一块主图所需的空间。D850 缩略图配 Z6，另用
[富士 DSCF1025.JPG 主图生成的缩略图](research/2026-12-30-browse-pressure.md#releasing-jpeg-decode-space-before-publication)配 D850。
两项测试独占转换额度并共用一个注册表观察器，须串行运行。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- publishing_a_d850_thumbnail publishing_a_primary_jpeg_thumbnail --ignored --test-threads=1
```

只改[尼康 TIFF 适屏预览](research/2026-12-30-gpui-neighbors.md#preserving-the-camera-jpeg)时，
日常入口已覆盖 `camera_payload_requires` 的回退条件。用以下单项复核 D850 和 Z 6 的
冷、热缓存、ICC 和全部 RGBA 像素，同时比较 1600、512 两种分析输入。无需跑相机全集。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- nikon_tiff_preview_matches --ignored --nocapture
```

换图时已取消的任务按[独立的选择代次](research/2026-12-30-gpui-neighbors.md#switching-to-a-different-selection)核对。

只改[首图前放大](research/2026-12-30-gpui-neighbors.md#holding-distant-reads-before-the-first-base)、
远邻撤销、标签进度或分页时，下面第一组 14 项用时 1.25 秒。只改
[HIF 写盘与仓库归还](research/2026-12-30-gpui-cancel.md#when-the-tile-store-is-empty)时，
第二组 13 项用时 0.45 秒。按改动选组，两组均无需实拍。时间均为已编译的工作区，
切换构建选项时先预留编译时间。多个模块联调时可合并过滤词，一次运行。

```sh
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --bin oxyviewer-gpui -- region_queue_cancels manual_scan_progress_only_wakes \
  selected_metadata_and_inbox_share pressure_withdraws_only_a_distant_full resetting_prefetch_withdraws \
  filmstrip_holds_distant_reads filmstrip_waits_for_a_visible_zoom_tile space_keeps_filmstrip loupe::scroll::tests::

cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  cancelled_display_write cancelled_transcode_stops writes_jpeg_with_image_io \
  incompatible_quantization_leaves waiting_for_source_lock_observes_cancellation \
  source_lock_handoff_rechecks_cancellation store_observer native_session_cancel_releases_only_unread_tiles \
  cancelled_session_does_not_publish_completion successful_begin_supersedes_old_session
```

只改 [GPUI 放大时接收已排队瓦片](research/2026-12-30-gpui-focus.md#a-focus-tile-queued-before-layout)时，
用隔离测试窗口检查首次绘制、同一选择替换通道、待生效的空格键、视频遮挡和各次输入的覆盖范围。

```sh
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --bin oxyviewer-gpui -- zoom_draw_merges_a_ready_focus_batch video_hides_partial_full_updates \
  target_layer_ input_coverage_ --test-threads=1
```

只改 [HIF 缓存写入方释放整帧](research/2026-12-30-gpui-foreground.md#releasing-the-hif-frame-after-encoding)时，
筛选 `session_writer_releases_its_frame cancelled_display_write failed_output_encoder` 即可。
只改 [macOS 锐化缓冲](research/2026-12-30-gpui-foreground.md#metal-buffers-for-hif-sharpening)时，
可在下例中只保留 `metal_matches_cpu_at_edges_and_tile_boundaries` 和 `native_display_session_shares_one_frame`
两个过滤词，需 Metal 设备和实拍 HIF。改共享显示帧或交付路径再跑整组。用 Release 的
`oxyviewer-gpui --quality` 另查未锐化 HIF 的原生和缓存读回，确认日志有 `HEIF full cache`。
快速切图可能在一秒停留期内取消写入。

```sh
OXY_HIF_FIXTURE="$PWD/tests/fixtures/DSC00449.HIF" \
  cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  session_writer_releases_its_frame cancelled_display_write failed_output_encoder \
  display_full_lookup_is_exact cancelled_transient_session source_replacement_during_session_dwell \
  metal_matches_cpu_at_edges_and_tile_boundaries native_display_session_shares_one_frame \
  --include-ignored --test-threads=1 --nocapture
```

只改离线解析时，可直接运行 `node --test tests/perf/{gpui-zoom-report,preview-work,zoom-smoke}.test.mjs`
或按需选其中一个文件。在 Bash 或 Zsh 下运行，无需打开应用或编译。
[同帧切图与滚轮](research/2026-12-30-gpui-neighbors.md#a-gesture-between-navigation-and-layout)
沿用 `pnpm gpui:quality` 的胶片栏场景。

仅复核 [TIFF 放大、邻图预算和逐视口诊断](research/2026-12-30-gpui-neighbors.md)时，
下列 9 项涵盖颜色转换、缩略图、标签分支、缓存和目标图层。复用构建用时 1.01 秒。
已运行 `pnpm test:gpui:browse` 时不用另跑。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  distant_rgb_ retained_sample_skips filmstrip_holds_only tag_scan_yields_before_rechecking \
  full_tile_source_converts_large_dcf target_layer
```

改动 [HIF 退出、TIFF 转换或 RGB 分块](research/2026-12-30-gpui-cancel.md)时，可先跑以下 13 项。
复用编译产物用时 0.60 秒，另两项实拍检查默认跳过。按测试名比对，这 13 项已全部包含在
`pnpm test:gpui:browse` 中，两种入口选一个即可。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  rejected_embedded_full cancellation_at_publication native_session_cancel_releases \
  cancelled_session_does_not_publish_completion tiff_rejects_cancelled tiff_conversion_preserves \
  full_tile_source_keeps_only_large cancelled_embedded_lookup strip_stream_matches \
  successful_begin_supersedes only_standalone_playback_hides_the_thumbnail_viewport pending_tiles_share
```

改动独立视频覆盖时，单跑以下 7 项，验证隐藏缩略图、瓦片、[元数据通知](research/2026-12-30-browse-pressure.md#metadata-behind-a-standalone-player)、
[缩放提示和底图](research/2026-12-30-gpui-delivery.md#photo-delivery-behind-a-standalone-video)和退出后恢复。
切换到 `quality-check` 可能需要重新编译。复用构建时测试本身用时 1.63 秒。

```sh
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --bin oxyviewer-gpui -- standalone_video_retains_thumbnails video_hides_partial_full_updates \
  standalone_video_keeps_metadata standalone_video_keeps_the_zoom_hint selected_metadata_and_inbox \
  video_between_thumbnail only_standalone_playback_hides_the_thumbnail_viewport --test-threads=1
```

改动跨层租约时，加测 [HIF 等待写盘时切图](research/2026-12-30-gpui-cancel.md#cancelling-a-delayed-heif-write)
和 [D850 邻图拒收](research/2026-12-30-gpui-cancel.md#rejecting-the-d850-interim)。
本机有 `tests/fixtures/DSC00449.HIF` 和 `tests/fixtures/cameras/nikon_d850.tif`，两项运行 0.21 秒，编译另计。

```sh
OXY_HIF_FIXTURE="$PWD/tests/fixtures/DSC00449.HIF" \
  cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  cancelled_heif_dwell cancelled_tiff_full --ignored --test-threads=1
```

修改[预读 JPEG 放大](research/2026-12-30-gpui-tiles.md)、邻图撤销、压力或多选摘要时，
可先只跑下列 10 项。复用编译产物用时 0.48 秒，无需相机样片，已包含在日常检查中。

```sh
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- \
  centered_jpeg_delivers centered_delivery_reports prepared_frames_move neighbor_digest_stops_after_full \
  duplicate_ready_summary jpeg_overlap_rejects pressure_stops_distant resetting_prefetch_withdraws pending_tiles_share
```

涉及显影订阅时，用 `2043.ARW` 复查[邻图线程正在等待](research/2026-12-30-gpui-neighbors.md#pressure-while-waiting-for-core)
或已收到临时图的情况。只测等待中的撤销可省略 `after_raw_neighbor_interim`。只改准入时，
仅保留第一个过滤词，无需相机照片。

```sh
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- \
  pressure_withdraws_only_a_distant_full warning_while_neighbor_waits_for_shared_raw \
  after_raw_neighbor_interim --include-ignored --test-threads=1
```

只改[首图前平移与可见瓦片](research/2026-12-29-gpui-pressure.md#panning-before-any-image)
或[当前照片的标签顺序](research/2026-12-29-gpui-stages.md#rereading-tags-on-the-current-photo)时，
下面的用例已包含在日常入口中，无需照片和窗口。仅检查[重试和标签同时积压](research/2026-12-30-gpui-foreground.md#the-current-photo-during-metadata-retries)
时，可把过滤参数换成 `tag_batch summary_retry_`。核对网格和单图的选择范围时，
额外启用 `oxyviewer-gpui/quality-check` 并追加 `warm_cursor_waits_for_the_latest_reader_wake`。

```sh
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- \
  loupe::scroll::tests:: zoom_tile_notifications_use_the_same panning_after_zoom \
  actual_keeps_a_drag consecutive_zoom_steps tag_batch
```

只改[HSP 邻图接手](research/2026-12-29-native-browse.md#selecting-an-hsp-during-neighbor-conversion)
或[稳定预览的内存估算](research/2026-12-29-native-browse.md#streaming-the-camera-sdr-preview-during-hsp-full)
时按下方过滤。macOS 7 项含 `_PAN0301.HSP` 实拍，编译后共 1.21 秒。
没有这张照片时移除 `--include-ignored`。只测独立视频遮盖时用
本页视频专项中的 `quality-check` 配置，过滤
`video_between_thumbnail_and_full video_hides_partial_full_updates`。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  streamed_hsp_preview hsp_cached_full hsp_selection_joins tiff_conversion_preserves \
  cancelled_native_stage_requires cancelled_transcode_stops png_encoding_preserves \
  --include-ignored --test-threads=1
```

只改 [HSP 原图交接报告](research/2026-12-30-gpui-hlg.md#identifying-the-original-hsp-decoder)时跑第一条，
两项离线检查含启动约 0.17 秒。修改原生交接或追踪时再跑第二条。
后者需要 macOS、`_PAN0301.HSP` 和 `2043.ARW`，六项运行 5.33 秒，编译另计。

```sh
node --test --test-name-pattern='an HSP' tests/perf/gpui-zoom-report.test.mjs tests/perf/zoom-smoke.test.mjs
cargo test --locked --release -p oxy-media --lib -- raw_reuse_only_links \
  selecting_an_hsp_during_conversion selecting_a_raw_during_neighbor_development \
  hsp_full_waits_for_the_writer cancelled_native_stage_requires hsp_cached_full_does_not_replace \
  --include-ignored --test-threads=1
```

只改[连续缩放与导航器](research/2026-12-29-gpui-pressure.md#dragging-the-navigator-between-zoom-steps)、
[新视口绘制前的远邻预热](research/2026-12-29-gpui-fit-input.md#distant-reads-before-the-new-viewport-is-drawn)
或[适屏打包与取消](research/2026-12-29-gpui-pressure.md#packing-fit-while-the-selection-can-change)时，
第一条命令覆盖 11 项，本机复用构建用时 1.02 秒。只改[人物分组读取让行](research/2026-12-29-browse-admission.md#before-the-initial-feature-query)
时用第二条，4 项用时 0.84 秒。两组均无需照片或窗口。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  next_space_cycle_cannot_reuse a_finished_page_only_releases filmstrip_holds_only_distant_reads \
  navigator_drag_uses_the_latest_zoom navigator_frame_tracks_pan panning_after_zoom \
  preview_pixels::packed:: critical_pressure_preserves_the_selected_preview \
  fitting_the_current_photo_preserves jpeg_conversion_keeps_its_space
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  cancelling_grouping_during_foreground_reads cached_feature_grouping_yields_then_finishes \
  retrieval_uses_only_confirmed cancellation_during_grouping_read_admission
```

只改[检测任务让行后收尾](research/2026-12-30-browse-pressure.md#a-detector-claim-after-the-last-save)时，
可在隔离库内单跑以下检查。用通道固定最后一次领取晚于保存的顺序，另查空任务、取消和代次替换。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- \
  preparation_failure_does_not_prevent_other_assets_from_finishing only_a_finished_current_detector_scan
```

只改[移除成功后的预览回收](research/2026-12-29-gpui-pressure.md#releasing-hidden-photos-after-successful-removal)
时可只运行 GPUI 二进制的 8 项检查，含撤销和延迟写回，复用构建用时 0.39 秒。
单独核对实际像素时，将过滤词换为 `standalone_jpeg_interim_yields_to_fit --include-ignored`，
需要本地尼康 Z50 JPEG，用时 0.94 秒。两组都只模拟回收，不对样片执行文件操作。

```sh
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- \
  ::confirmed_removal finishing_delete_retains undo_expires_per_request undo_one_photo \
  critical_pressure_releases_only_the_replaced selected_full_prevents_a_late_neighbor_digest \
  selected_full_leaves_another_path
```

只改[选中图取用邻图像素](research/2026-12-29-gpui-pressure.md#a-neighbor-finishing-its-digest-after-full)时，
保留下面前三个过滤词即可。只改[目录发现让行](research/2026-12-29-browse-admission.md#between-two-commits-for-the-same-parent)时，
保留后四个。两组合跑共 7 项，复用构建后用时 1.18 秒。无需相机样片或窗口。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  selected_full_prevents_a_late_neighbor_digest selected_full_leaves_another_path \
  jpeg_conversion_follows_only_the_next_loupe_selection background_directory_batches_yield \
  cancelled_index_enumeration single_root_yields_to_foreground_between_commits new_root_yields_then_indexes
```

同时改动 [JPEG 解码接手](research/2026-12-29-native-browse.md#when-a-selected-zoom-joins-the-jpeg-decoder)、
[RAW 升级](research/2026-12-29-gpui-fit-input.md#centered-detail-during-a-raw-upgrade)
或[瓦片发送记录](research/2026-12-29-gpui-fit-input.md#timing-the-centered-tiles)时，可先合用下面的 15 项。
本机复用构建用时 0.50 秒。这些用例已包含在上面的日常检查中。只改报告可单跑第二条。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  jpeg_decode_handoff only_matching_jpeg_full centered_jpeg_delivers centered_delivery_reports \
  centered_jpeg_requires raw_upgrade_uses_only_the_last full_tile_source_converts_large_dcf
node --test tests/perf/gpui-zoom-report.test.mjs
```

只查 macOS [网格覆盖照片时的适屏纹理](research/2026-12-29-gpui-pressure.md#the-fit-texture-behind-the-grid)时，
可用以下 Metal 离屏检查。编译后用时 0.22 秒，使用临时配置和合成 JPEG，注入内存压力信号。

```sh
cargo test --locked --release -p oxyviewer-gpui --features quality-check --bin oxyviewer-gpui -- \
  grid_releases_the_hidden_fit_texture_under_pressure --ignored --nocapture
```

只改[邻图压力复核](research/2026-12-29-gpui-pressure.md#pressure-during-a-neighbor-read)、
[网格切换后回收](research/2026-12-29-gpui-pressure.md#grid-selection-after-the-first-trim)、
[缩放后立即平移](research/2026-12-29-gpui-pressure.md#zoom-and-pan-before-the-next-draw)、
[连续缩放](research/2026-12-29-gpui-pressure.md#successive-zoom-inputs)
或取消时的复制量，可用下面的 9 项定向检查。复用构建时用时 0.49 秒。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  pressure_during_a_neighbor_read pressure_preserves_an_in_flight_decode \
  panning_after_zoom filmstrip_waits_for_a_visible_zoom_tile file_read_trace_covers \
  file_reads_keep_the_pin superseded_reads_stop_after_one_block \
  consecutive_zoom_steps_keep idle_pressure_rechecks_a_grid
```

只改 [Adobe RGB 大图转换](research/2026-12-29-native-browse.md#color-conversion-during-a-centered-zoom)
或 [JPEG 交付顺序](research/2026-12-29-gpui-fit-input.md#centered-jpeg-at-full-submission)时，
先跑 5 项定向检查，复用构建用时 0.48 秒。覆盖分段像素、取消、居中条件和交付顺序。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  full_tile_source_converts_large_dcf centered_jpeg
```

需要比对实拍时，使用 `tests/fixtures/cameras` 下的 `nikon_z50.JPG`、`canon_eos_r6.JPG`、
`nikon_z7.JPG` 和 `sony_a7r_iiia.JPG`。按位置和尺寸匹配原顺序下的全部 BGRA 字节，
检查首块包含中心焦点区左上角。四张用时 6.08 秒，编译另计。
对照时另查时间线的 `firstZoomTileLayer - firstTile` 和 `fullMerged`。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  centered_jpeg_matches_row_order_for_every_camera_tile --ignored --test-threads=1
```

只测预读命中时，替换测试名为 `centered_prepared_tiles_match_every_pixel`。
使用 `sony_fx3.JPG` 启动预读，以 Z50、R6、`DSC_0293.JPG` 和 `fujifilm_gfx_50s_ii.JPG`
逐块对照冷解码。里程碑可同时给出两个测试名，实测两组合计 12.72 秒，编译另计。

只改 [RAW 升级后的交付顺序](research/2026-12-29-gpui-fit-input.md#centered-detail-during-a-raw-upgrade)时，
日常先过滤 `raw_upgrade_uses_only_the_last centered_jpeg_requires centered_jpeg_delivers`。
比对实拍时，沿用上方命令，把测试名替换为 `centered_raw_upgrade_matches_row_order`。
需要 `tests/fixtures/cameras/2043.ARW`，覆盖首次显影和第二次命中缓存。编译后原生运行用时 1.53 秒。
[TIFF 升级](research/2026-12-30-gpui-cancel.md#centering-a-tiff-upgrade)使用同一个目标。
实拍检查可单独过滤 `centered_tiff_upgrade_matches_row_order` 并加 `--ignored`，
需要相机目录下的 `nikon_d850.tif` 和 `nikon_z_6.tif`。验证首次放大先送焦点、
缓存命中沿用行序，以及两次每块像素相同。仅调整统计时可直接复算已有日志。
检查 [TIFF 颜色](research/2026-12-30-gpui-neighbors.md#color-conversion-on-the-original-rgba-buffer)
时用下列命令，覆盖 D850 的 ICC、并行和串行逐块对照、Z6 无配置图像及远邻预算。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  full_tile_source_matches_every_nikon distant_camera_tiff_ --ignored --test-threads=1
```

只改[远邻解码前的预算](research/2026-12-30-gpui-neighbors.md#input-capacity-before-a-distant-decode)时，
先过滤 `resources::neighbors::tests`，无需相机样片。实拍只保留 `distant_camera_tiff_`，
用 D850 验证临时输入和 RGBA 同时存在时仍可命中，用 Z6 检查解码后 RGB 与瓦片的重叠。

涉及远邻是否解码时，再用[慢切后的 D850 命中](research/2026-12-30-gpui-neighbors.md#returning-to-a-distant-tiff)复核放大。
在相机目录下取 A 为 `DSCF0075.JPG`、B 为 `canon_eos_800d.JPG`、C 为 `fujifilm_instax_mini_evo.JPG`、
D 为 `nikon_d850.tif`。开启预览和租约追踪，按 A B B B A B B B C D 顺序运行 `tour` 一次，
重复点击用于延长停留。检查第 4 次选择的 `neighbor=1` 与第 6 次的 `predecoded=hit`、焦点和视口时间。
缺少远邻输入时不能归因于预算。重复点击用 `--tour` 报告，普通顺序放大不接受这种日志。

只改[在途 TIFF 解码接手](research/2026-12-30-gpui-neighbors.md#joining-an-in-flight-tiff-decode)时，
用 `tiff_handoff_requires developed_raw_can_share jpeg_decode_handoff only_matching_jpeg_full` 覆盖身份、
取消、过期与回退。仅改[校验中切图](research/2026-12-30-gpui-browse-checks.md#leaving-during-an-input-comparison)时，
其中的 `jpeg_decode_handoff_stops_comparing` 可复现首段后取消、尾字节不符和同一分配。
实窗缩短到 A B B B C D，最后放大 D。先核对第 3 次选择的 `neighbor=0`
与 `full-4` 命中同一产物。接手成功时生产者报 `handed_to=4`，前台报 `predecoded=joined`，
没有另一次 `FullDecodeStarted`。已完成的 `hit` 和直接分带读取要分组。按上面的较长顺序确认
仍能命中已准备的像素。不需要对全部相机重复本项回放。

日常短测使用空文件验证 RAW 取消，使用小像素缓冲验证空闲回收。只核对某条实拍路径时，
可从下列两条命令中选一条，沿用工作区构建。第一条在临时目录中复制 `2043.ARW`，
检查[已取消的邻图没有开始提取](research/2026-12-29-gpui-pressure.md#cancelling-a-raw-neighbor-during-lookup)。
第二条使用 `canon_eos_r6.JPG`、`nikon_z50.JPG`、`sony_fx3.JPG`，
检查[严重压力下的邻图释放与最近邻命中](research/2026-12-29-gpui-pressure.md#idle-memory-pressure)。
两项都要检查时，把两个测试名放在同一条命令的 `--ignored` 前。此次用时分别为 0.06 和 0.95 秒，编译另计。
只在涉及[机内图之后的 RAW 升级订阅](research/2026-12-29-gpui-pressure.md#an-outstanding-raw-upgrade)时，
另选 `pressure_after_raw_neighbor_interim`。同时检查切图可缩短为 `after_raw_neighbor_interim`。
只改[释放像素期间的压力恢复](research/2026-12-30-gpui-warm.md#recovery-while-releasing-neighbor-pixels)时，
单跑 `resetting_prefetch_withdraws_only_the_speculative_requests`，无需相机照片。
另测警告和严重压力下的真实显影时，加 `after_raw_neighbor_interim --include-ignored --test-threads=1`。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  cancelled_embedded_lookup_leaves_camera_preview_available --ignored
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  idle_pressure_preserves_the_nearest_camera_predecode --ignored
```

只改 macOS RAW 显影交接时，运行以下短测。前两项不依赖样本，另四项包含折返、前台接手、邻图接续和 HSP。
复用 Release 构建。实窗只需 `rapid 1` 顺序传入三次 2043.ARW、nikon_z50.JPG、2043.ARW，
核对末次 `full.reusedRawJob` 指向首次选中图、两次 Full 只有一次进入原生显影。必须在显影仍在进行时折返。

```sh
cargo test --locked --release -p oxy-media --lib -- native_stage_only_reuses advancing_to_the_same_raw_neighbor \
  cancelled_native_stage_requires returning_to_a_raw_during_foreground_development \
  selecting_a_raw_during_neighbor_development selecting_an_hsp_during_conversion \
  --include-ignored --test-threads=1
```

改动原生 HEIF 缩略图或 macOS RAW 显影交接时，可将两张实拍的回归合在一次调用中。
需要 `tests/fixtures/DSC00449.HIF` 和 `tests/fixtures/cameras/2043.ARW`。
本次两项分别运行 0.05 和 1.18 秒，编译另计。若只改报告，直接复算
[显影复用](research/2026-12-29-native-browse.md#tracing-reused-development)，无需启动窗口。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  grid_can_read_the_shared_thumbnail_after_the_native_base_leaves \
  selecting_a_raw_during_neighbor_development --ignored --test-threads=1
```

只验证[缓存锁](research/2026-12-29-native-browse.md#staging-before-the-raw-sensor-permit)和
[映射等待](research/2026-12-30-gpui-return.md#opening-a-raw-before-taking-the-sensor-permit)与 RAW 显影许可的先后顺序时，
使用下面的 macOS 隔离测试。两项等待测试独占进程内的许可，第三项检查来源替换。均无需窗口和相机文件。
实拍交接依赖可用的 Core Image，若需一并复查，在 `--include-ignored` 前加入
`selecting_a_raw_during_neighbor_development`。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  blocked_neighbor_staging_leaves_the_raw blocked_neighbor_mapping replaced_raw_source_does_not_reach \
  --include-ignored --test-threads=1
```

只改 [macOS 缓存 JPEG 取消](research/2026-12-30-gpui-delivery.md#cancelling-a-cached-jpeg-before-imageio-draws)时，
用 `cargo test --locked --workspace --features oxy-core/contracts --lib -- cached_jpeg_ image_io_draw_`。
加 `--include-ignored --test-threads=1 --nocapture` 可验证 2043.ARW 显影、绘制前取消与正常返回的容量和时刻。需要 Core Image。

只改 [macOS ImageIO 输出缓冲](research/2026-12-30-gpui-delivery.md#drawing-into-the-final-rgba-buffer)时，先检查分配、取消、透明度和方向。
下面的完整短测还包含 Sony HIF、Nikon HLG、Canon PQ 和首块后取消。需要本机 ImageIO 和相机样片。七项执行 3.68 秒，编译另计。

```sh
cargo test --locked -p oxy-media --lib -- image_io_draw_uses_one cancelled_image_io_skips_open \
  transparent_decode_is_repeatable decodes_repository_heif_fixture transcodes_orientation_sensitive_heif \
  hdr_preview_bands_match_serial native_session_cancel_after_camera_publication --include-ignored --test-threads=1
```

只改 [HDR 解码许可和缓存](research/2026-12-29-native-browse.md#returning-the-canon-hdr-slot-before-geometry)
时，可用下面两项 macOS 测试。第一项用 `AJKC0638.CR3`，第二项还需 `DSC_0090.NEF` 和 `3382.CR3`。编译后共 1.94 秒。
第一项在解码和几何复核阶段分别尝试前台显影，并在复核期间取消后重试。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  hdr_grid_releases_the_raw_slot_before_geometry hdr_preview_and_grid_retain_distinct_cache_identities \
  --ignored --test-threads=1
```

改动网格通知或标记交付时，用包含 `quality-check` 的构建检查实际事件双通道和
[4,096 条标记和标签积压](research/2026-12-30-gpui-return.md#a-backlog-of-marks-and-tags)。
`selection_precedes_a_backlog` 还会逐张核对[乱序到达后的最新修订和评分](research/2026-12-31-gpui-revisions.md#last-mark-delivered)。
只改
[等待顺序](research/2026-12-30-gpui-foreground.md#repeated-changes-to-the-first-paths)时，
可只保留最后一行的三个过滤词，覆盖持续补入、切换选择和容量核算。
只改[连续接收的帧预算](research/2026-12-30-gpui-focus.md#marks-and-tiles-in-the-same-window)时，
在同一构建下单选 `mark_budget_` 和 `zoom_draw_merges_a_ready_focus_batch`。
前者检查两种刷新周期的预算计算、选中项和配置插队、等待中的修订替换、绘制与无绘制恢复，
以及[切图时复核积压](research/2026-12-30-gpui-focus.md#a-changed-selection-while-marks-wait)、排空后无额外唤醒和部分交付后保留原期限。
后者检查焦点瓦片和标签同时就绪时的领取顺序，以及重置后旧通道拒收、新通道继续交付。
默认工作区测试已含 `closing_full_updates` 的 24 MiB 队列释放检查。
这些检查不需要相机照片，不能代替实机刷新率对照。

```sh
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --lib --bin oxyviewer-gpui -- selected_metadata_and_inbox standalone_video_keeps_metadata \
  selection_precedes_a_backlog refilling_the_first_paths waiting_paths_keep
```

只改[内存压力处理](research/2026-12-29-gpui-window.md#memory-pressure-during-a-photo-comparison)时，可用
`cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- memory_pressure:: loupe::warm:: resources::neighbors::`。
macOS 用独立的 Dispatch 数据源模拟事件，另校验系统订阅可取消，不实际施加内存压力。

只改选中缩略图、放大期间预热或邻图转换预算时，可单独运行下列回归。
涉及索引切换时再追加 `library::scheduling:: folder_migration files::migration::`。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  reversing_selection_takes_one filmstrip_holds_only_distant filmstrip_can_keep_warming \
  distant_jpeg_ neighbor_stops_converting
```

只改[最近邻 JPEG 转换与内存压力](research/2026-12-30-gpui-delivery.md#rejected-rgb-row-trimming)时，
用 Z50 和 EOS 200D 原图检查方向、预制前与中途收到严重压力、被选中后继续交付。
两张照片各三次，无需打开窗口。

```sh
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- \
  nearest_jpeg_pressure_during_conversion --ignored --nocapture --test-threads=1
```

运行 `pnpm test:browse` 并行检查 WebView 和 Rust。只改一端时可选
`pnpm test:browse:web` 或 `pnpm test:browse:rust`。覆盖十万项选择与翻页、
视口和共享请求优先级、目录副本传输与失效、取消后补取、筛选与摘要唤醒、
JPEG 缩略图转换和准入。首次 Rust 编译另计。
只改网格跳转或旧图失效时，先检查折返、停止后补取和替换资源首次提交时的租约。
只改 Core 范围规则可单独跑下方第二条。

```sh
pnpm --filter @oxyviewer/desktop exec vitest run src/components/browsing/AssetBrowser.test.tsx src/components/browsing/Thumbnail.test.tsx -t 'defers new distant|nearby card is deferred|new mounts after|first commit after'
cargo test --locked -p oxy-core --features contracts --lib -- resources::motion:: resources::thumbnails::
```

只改视口调度时，下列短测覆盖局部命中、单张失效、反向滚动、桥接失败后重发和胶片栏选中图。

```sh
pnpm --filter @oxyviewer/desktop exec vitest run src/lib/preview/previewScheduling.test.ts src/components/browsing/AssetBrowser.test.tsx src/components/browsing/Filmstrip.test.tsx
```

只改可见摘要合并时可运行下列短测，覆盖胶片栏同路径换图、XMP 复查、
重叠批次失败、刷新与删除后旧回复丢弃。

```sh
pnpm --filter @oxyviewer/desktop exec vitest run src/lib/projection/metadataProjection.test.ts src/components/browsing/Filmstrip.test.tsx
```

复查真实内嵌 JPEG 与渐进 JPEG 时，在相机夹具齐全的环境运行

```sh
OXY_JPEG_FIXTURE="$PWD/tests/fixtures/cameras/canon_eos_r5.JPG" cargo test --locked \
  --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  large_progressive_thumbnail external_jpeg_fixture --include-ignored
```

该检查要求首张实拍可用 MPF 内嵌预览，并用 `L0104435.JPG` 检查过期偏移回退。
两条路径的转换排队时间都应包含在服务总时间中。
只检查 Nikon 机内缩略图时，以下两条命令分别验证相机头和实际交付。
第二条使用 Z 8 和旋转的 Z 50，检查原图路径、读取量、编辑标记和过期索引回退，
并逐像素核对独立打开时的临时底图。

```sh
cargo test --locked -p oxy-metadata-parser --lib -- jpeg_preview::nikon:: --include-ignored
cargo test --locked --release -p oxy-media --lib nikon_mpf -- --ignored
```

跨宿主检查单图缓存、放大和邻图时用下节的 `pnpm test:zoom`。

只需确认滚动和目录排空时，可用隔离配置执行一次离屏 Release 回放。
选择可在 80 秒内预热完毕的非空照片目录。

```sh
OXY_GPUI_JUMP=1 cargo run --locked --release -p oxyviewer-gpui --features quality-check \
  -- --perf-scroll --offscreen path/to/folder
```

三次跳页分别记录目标视口第一张可画和全部可画的 `first_proxy_ms`、
`ready_proxy_ms`。若需要检查无匹配筛选，改用 `OXY_GPUI_JUMP=filtered`。
探针先刷新目录，等缩略图和摘要排空后清除筛选，再跳页。此时三个目标均已预热。
用 `OXY_GPUI_JUMP=gap` 检查完全缺页时的预热。选一个末屏完全落在前 128 项以外的
照片目录，例如 `tests/perf/generated/resource-stress-small-grid-600`。离屏探针先跳至末屏，
推迟补页八帧，记录新申请数 `gap_requests` 和仍在途数量 `pending`。旧请求可以继续完成。
新申请挤占预留槽位时直接报错。`last_photo_ms` 从恢复补页算到末张图片送达网格。

用 `OXY_GPUI_JUMP=interrupted` 检查补页期间连续切换到两个无效位置。
目录至少要有 129 张照片。原目录应保留错误提示并输出完整的 `recovered_prefix`，
随后再跳页。只改游标交接时可先执行下面三项短测。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- browsing::library::paging::
```

各模式最后都检查 100 个热滚动间隔、请求次数、失败和退出租约。
不设置环境变量则只预热和热滚动。模拟帧不用于窗口放行。

只改 GPUI 缩略图排队顺序时，用同一条命令覆盖满槽、方向和筛选变化、
同级先后顺序、独立播放和退出。实机四个请求可能都立即启动，
[短回放](research/2026-12-29-grid-work.md#reordering-queued-thumbnails-in-a-full-viewport)
中的零重取无法单独验证等待队列。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- a_schedule_change_keeps_fifo newest_viewport_demotes full_thumbnail_slots_follow queued_thumbnails_follow slow_prediction_expires only_standalone_playback
```

### 复算滚动速度与折返

仅改 WebView 跳页或筛选后的预热时，以下短测覆盖组合筛选与零匹配、
远端页移动与取消、顺序分页追平、XMP 和缩略图恢复位置。

```sh
pnpm --dir apps/desktop exec vitest run src/App.browsingFormats.test.tsx \
  src/lib/browse/candidatePages.test.ts src/lib/hooks/useViewportAssets.test.tsx \
  src/lib/hooks/useSidecarMetadata.test.tsx src/components/loupe/BackgroundPreviewPreloader.test.tsx
```

仅调整胶片栏调度时先跑对应宿主的短测。前端检查跳转、折返和实际请求，
GPUI 检查水平速度、自动定位及切回网格时的顺序。

```sh
pnpm --dir apps/desktop exec vitest run src/components/browsing/Filmstrip.test.tsx
cargo test --locked -p oxyviewer-gpui --bin oxyviewer-gpui -- filmstrip_
```

WebView 的 `--grid-scroll` 和 `filmstrip-scroll-hif` 在每步等待后记录实际偏移、
对应轴的可见尺寸和观测时间。GPUI 需显式打开 `OXY_GPUI_SCROLL_TRACE=1`，
在采样完成后输出一条 `scroll_trace=`。每次运行单独存放。

```sh
OXY_GPUI_SCROLL_TRACE=1 OXY_GPUI_JUMP=1 cargo run --locked --release -p oxyviewer-gpui --features quality-check \
  -- --perf-scroll --offscreen path/to/folder > target/gpui-scroll.log
node tests/perf/scroll-report.mjs target/gpui-scroll.log
node tests/perf/scroll-report.mjs tests/perf/.reports/manual-folder.run1.json tests/perf/.reports/filmstrip-scroll-hif.run1.json
```

GPUI 同一次回放的 [`loading`](research/2026-12-29-gpui-window.md#grid-loading-and-folder-retirement)
覆盖首个回调至全部预热完成，包含跳转及等待图片的回调。去掉 `--offscreen` 可测实际窗口。
`firstCallbackMs` 单列启动时间。`intervalsMs` 只计相邻回调，不混入随后 100 个热滚动间隔。
`longestInterval` 同时给出终点、间隔、收到的缩略图回复数和处理总微秒数。
`mostReplies`、`longestReplyUs`、`mostWorkUs` 含首个回调之前的回复，
只计 UI 线程接纳回复后保留图片、调度后续请求与通知或唤醒摘要的同步时间。
[绘制时领取已到达的选中图](research/2026-12-30-gpui-focus.md#taking-a-selected-thumbnail-during-grid-draw)
只计该次保留和结算，不重复计入之后的预绘调度。启用 `quality-check` 后可单选 `grid_draw_claims_only`。
绘制和 GPU 上传另计。超过 16,384 次采样时记录丢弃数，复算拒绝不完整记录。
旧日志没有 `loading` 时仍可复算速度。实窗滚动、放大和冒烟检查共用[退出租约复核](research/2026-12-30-gpui-focus.md#one-early-lease-check)。
末帧若仍有 UI 或读取租约，保留 `pending_leases` 和 `pending_reads`，约 50 ms 后额外复核一次。
两项同时为零才提前结束。任一项未清，仍在原发布宽限期加 250 ms 的期限终检，非零按失败处理。
`drain_ms` 是到终检的时间，不代表每个地址的实际释放时刻。与调整前比较应把末帧后的工作单列。
只改这一检查时，沿用同一构建过滤 `lease_check_keeps_the_original_deadline`，再跑
`node --test tests/perf/gpui-zoom-report.test.mjs`。离屏和 `grid-exit` 各自保留独立的关停检查。

WebView 同时输出各段 [`coverage`](research/2026-12-29-grid-work.md#webview-coverage-after-stopping)。
每八步观察一次，`photoSamples` 是可见照片或封面数量大于零的采样次数，
`emptyPhotoSamples` 是其中一张也没加载的次数。`noImageAfterStopMs` 在末步
已有图时为零，否则取停下后第一次观测到图片的耗时。缺少末步或就绪记录、
仅含文件夹时为空。不能由离散采样推算滚动中的连续空白时长。
等待 `resource:stress-complete` 的配置须省略 `selectName`，场景完成事件没有文件名。

每个文件独立报告各段 `viewportsPerSecond`。取两次偏移之差的绝对值，除以本步
视口尺寸和实际间隔秒数。静止步计零，保留上次方向，`reversals` 标出反向的步号。
`jumps` 统计单步至少跨一屏的次数。GPUI 的三次跳页各单列一段，从发起到首次
观察到目标位置，最后一段为 100 步热滚动。段间等待图片的时间不计入速度。

离屏短测用 `OXY_GPUI_JUMP=folders` 在实拍照片前插入模拟文件夹卡片，
让首屏只有文件夹，再跳转到三处照片。文件夹只占网格位置，不读写目录。
首张与整屏就绪只统计可见照片，热滚动覆盖全部卡片。
本次 [30 张 JPEG 短测](research/2026-12-29-grid-work.md#jumping-past-folder-cards)使用同一条离屏命令。
这是[程序化滚动的观测值](research/2026-12-29-grid-work.md#scroll-position-samples)，
不能推断用户手势或屏幕呈现时延。旧报告没有逐步记录时无法复算。
WebView 同一轮保存了 `OXY_PREVIEW_TRACE=1` 的原生日志时，可直接复算派发顺序和排队。
例如执行 `node tests/perf/scroll-report.mjs --native report.json report.json.stderr.log`。
每段从 start 到 ready 按提交顺序统计 `submitted`，用请求编号匹配 `matchedRequests`，
再按作业编号关联 `matchedStarts`。命中和加入已有生产不另计启动。
`visibleInFirstEight` 和 `visibleInFirstEightStarts` 分别统计前八次提交和前八次匹配启动时
处于可见优先级的数量。后者按原生启动时间排序。实际数量小于八时只计已有样本。
`visibleQueueWaitUs` 只用提交时为 visible 且有独立启动记录的原生时间差。
`visibleAtStart` 按原生工作线程开始时的 Visible 优先级另算，包含从 nearby 提级的任务。
`queueWaitUs` 是 Core 入队至启动的微秒数，`mediaCallUs` 是首次媒体调用的微秒数。
后者已包含解码准入等待 `decodeGateWaitMs`，单位为毫秒，不能相加。
每项单列有效样本数，未返回的任务可能只有排队耗时。先检查请求匹配数。
没有可用时间差时报告 null，不据此推断零等待。
参见[末页缩略图排队实测](research/2026-12-29-grid-work.md#where-the-last-grid-page-waits)和[胶片栏示例](research/2026-12-29-grid-work.md#visible-thumbnail-dispatch-order)。
只改统计时运行 `node --test tests/perf/{scroll-report,preview-work}.test.mjs`。

### 选择后立即放大

单图输入、几何或资源交接仅涉及 GPUI 时用 `pnpm test:gpui:browse`。
跨宿主修改用 `pnpm test:zoom` 做无窗口回归。
只改一端可选 `pnpm test:zoom:web` 或 `pnpm test:zoom:rust`。
总入口并行运行两组。前者检查追踪与报告、快捷键、平移、邻图、RAW 中间图折返、资源恢复、目录缩略图和 HEIF 瓦片，
后者检查 GPUI 单图、JPEG 适屏回退、区域解码、边缘颜色与 FPXR 段边界、Full 选择与取消、邻图、缩略图租约和索引让行。
包括[被拒绝的 RAW 内嵌 Full 交接](research/2026-12-29-gpui-window.md#rejected-raw-full-handoffs)、
共享地址保护和持续浏览期间的新根索引。复用构建时本机用时 1.59 秒，126 项通过，14 项默认跳过。
Rust 复用工作区测试的构建配置，
首次编译或源码变化仍有编译成本。这组测试不依赖相机样本，不测实际帧时延。

只改邻图的 BGRA 转换交接，使用第一条命令。涉及 RAW 换源或 Metal 共享整帧时，
按需加跑后两条。第二条需要相机目录的 1332.CR2 和 1382.CR2，第三条需要 macOS、Metal 和 Sony HIF。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  jpeg_conversion_ publishing_only_schedules jpeg_decode_handoff prefetched_jpeg \
  pending_full_and_recent resetting_prefetch prepared_frames
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- \
  raw_zoom_ jpeg_overlap_rejects --include-ignored
OXY_HIF_FIXTURE="$PWD/tests/fixtures/DSC00449.HIF" cargo test --locked --workspace \
  --features oxy-core/contracts --lib --bin oxyviewer-gpui -- native_display_ --include-ignored
```

只改[首图可用前的 WebView 滚轮平移](research/2026-12-30-gpui-admission.md#wheel-input-before-a-portrait-has-dimensions)时，
用以下四种组合检查竖图锚点、连续平移、换图和触边回拖。

```sh
pnpm --filter @oxyviewer/desktop exec vitest run src/components/loupe/Loupe.test.tsx -t 'early vertical anchor|accumulates early wheel pans'
```

仅修改放大期间的目录预热、邻图像素预算或 GPUI 空格补位时，可按宿主单跑对应命令。
WebView 覆盖在途任务、超时恢复、适屏、RAW 交接、保护像素占满与腾出空间。
Rust 覆盖首张 JPEG 到达前的空格输入、回到适屏及胶片栏每次只补一个空槽的规则。

```sh
pnpm --filter @oxyviewer/desktop exec vitest run src/components/loupe/BackgroundPreviewPreloader.test.tsx src/components/loupe/Loupe.test.tsx src/lib/cache/folderThumbnailCache.test.tsx src/lib/cache/browserImageCache.test.ts -t 'waits at dispatch|zoom hold|Fit supersede|RAW point selected|trusted Full dimensions|same live source|declines speculative Full'
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- loupe::tests::space_ filmstrip_can_keep_warming
```

只改 GPUI 首帧前的缩放输入时，先覆盖相对倍率、显式百分比、适屏和临时缩略图。
最后一个过滤条件覆盖[边缘缩放后立即切换倍率](research/2026-12-30-gpui-neighbors.md#switching-zoom-modes-at-the-edge-before-the-first-layer)
的 1×、2× 屏幕比例，不依赖实拍或窗口。

```sh
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- \
  steps_before_source_size steps_from_actual explicit_commands_replace switching_from_relative_to_pixel_zoom
```

仅修改 WebView 单图交接时，可先验证底图加载、解码或续租失败，Full 迟到及已显示底图保留。

```sh
pnpm --filter @oxyviewer/desktop exec vitest run src/components/browsing/Thumbnail.test.tsx -t 'healthy Full|late Full after|painted thumbnail|first Full fails'
```

普通 JPEG 原图的方向、镜像、裁剪、分段取消和 RGB 瓦片边缘已包含在短测中。
本地有相机夹具时，以下命令另将三张旋转照片的完整 RGBA
与原解码、旋转和转换顺序逐字节比较，并核对这三张照片和 60 MP Sigma 的全部 BGRA 瓦片。

```sh
cargo test --locked --release -p oxy-media --lib -- rotated_camera_jpegs full_tile_source_matches_every_sigma_pixel --ignored
```

已有 GPUI 普通放大回放时，直接按输入延迟、底图是否就绪复算毫秒分布和就绪率。
新版在 `input_ms` 同一行记录[放大前的原图覆盖](research/2026-12-29-gpui-fit-input.md#coverage-at-zoom-input)。
`focus_ready` 检查 100% 下中心 256 × 256 设备像素，`viewport_ready` 检查裁到有效画面的整个视口。
两者使用将要绘制的像素位置，不能用缩略图、压缩来源或被不同裁幅遮住的瓦片代替。
`full_ready` 仍单独表示整张已就绪。对应统计为 `focusReadyRate`、`viewportReadyRate` 和 `fullReadyRate`。
前两项缺少目标几何时记为 `unknown`。单组有未知值或混用旧记录时，`targetUnknown` 计入缺失样本，
两项覆盖率均为 `null`。纯旧日志保留原字段，快速切图只统计实际放大的一张。
每轮保留第一次和响应、焦点、视口分别最慢的样本。仅修改统计时可只跑第一条。
GPUI 和 WebView 的各组结果都用 `responseWithBase` 检查输入时已有画面的响应，
用 `responseWithoutBase` 单列到第一张正确画面的等待。缺少对应样本时为 `null`。
GPUI 的 `response` 仍含两组数据。按刷新率检查两帧目标时只用前者，
例如 [0 ms 延迟分组](research/2026-12-29-grid-work.md#immediate-zoom-with-and-without-a-base)的
`byDelay["0"].responseWithBase`。

```sh
node --test tests/perf/gpui-zoom-report.test.mjs
node tests/perf/gpui-zoom-report.mjs tests/perf/.reports/gpui-zoom.json
node tests/perf/gpui-zoom-report.mjs run1.log run2.log run3.log
```

实窗 `zoom`、`pan`、`pan-step`、`rapid` 和 `tour` 默认关闭 HIF 锐化。
可用下例开启。显式设置只接受 `0` 或 `1`。`heif` 仍自行依次跑关闭与开启两组。

```sh
OXY_GPUI_HIF_SHARPEN=1 OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 \
  node tests/perf/gpui-perf.mjs zoom 1 tests/fixtures/DSC00449.HIF
```

窗口报告和失败记录顶层的 `hifSharpen` 为布尔值。旧版窗口脚本固定关闭锐化，
旧报告缺失字段时按关闭处理。不同开关不能合并统计或配对。纯文本日志未记开关，需分开采集和分析。
窗口 JSON 报告检查文件顺序，按清单扩展名和计划延迟分组到 `byFormatAndDelay`。
实际选择到输入的耗时见 `input`。缺少扩展名时格式为 `unknown`。

[回放每次输入对应的图层](research/2026-12-30-gpui-delivery.md#a-draw-for-each-zoom-input)后才计响应、焦点和视口回调。
报告顶层 `proxy=layer` 表示使用这套口径。旧记录标为 `state`，两种口径不能混算。
有图层追踪的会话按 `sessions[].timeline[].views[].layerOrder` 区分顺序正确的 `ordered`、
回调过早的 `earlyCallback`、缺层的 `missing` 和无法关联的 `invalid`。
新口径窗口配对传入追踪时，每步都须有序。关闭追踪也要等本次输入的图层。
这些时间只到图层构建及其后的回调，未测量屏幕呈现。
同一视口的 [`focusMergedAtMs` 和 `focusLayerAtMs`](research/2026-12-30-gpui-focus.md#from-merged-pixels-to-a-layer)
分别记录焦点区域最后一块 Full 瓦片合入和首次构建能显示完整焦点的图层，都从选中时算起。
仅在首次 100% 放大输入之后由新瓦片补齐该区域时记录合并时间。已就绪、分页、没有新瓦片时不补值。
平移、折返和再次放大分别记录焦点图层。适屏只记录目标图层。缺事件时省略对应字段，
事件重复或先后关系无效时该字段为 `null`。不能用完整视口图层的时间代替焦点图层。
仅改报告时跑 `node --test --test-name-pattern='retains old GPUI callbacks|separates layer and state' tests/perf/gpui-zoom-report.test.mjs`。

[批量评分积压](research/2026-12-30-gpui-delivery.md#holding-back-post-edit-refreshes)日常使用小容量检查。
涉及容量、事件交付和刷新优先级时追加 515 张临时图片的整批检查，测试不会修改仓库相机样片。

```sh
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- batch_refresh_leaves_the_selection
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- batch_refresh_at_view_capacity --ignored --nocapture
cargo test --locked --workspace --features oxy-core/contracts --lib -- shutdown_releases_an_edit_waiting partial_batch_refreshes_written
```

只运行与改动对应的命令。[标记队列](research/2026-12-30-gpui-delivery.md#byte-budgets-for-queued-marks-and-tags)
日常用小容量和长标签。只改[预制图核验](research/2026-12-30-gpui-delivery.md#cancelling-verification-of-a-prepared-photo)时
先跑两项切图测试，改动真实像素交接时追加上面的 `nearest_jpeg_pressure_during_conversion`。
[临时页面阻塞索引](research/2026-12-30-gpui-delivery.md#index-progress-after-a-provisional-page)使用两个文件强制进入名称页。
[HEIF 完成计时](research/2026-12-30-gpui-delivery.md#reading-the-heif-handoff-after-native-completion)用已有追踪复算。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- mark_batch_ largest_projection_holds_back batch_refresh_allows_one later_tag_edits_
cargo test --locked --workspace --features oxy-core/contracts --bin oxyviewer-gpui -- selected_full_digest_
cargo test --locked --workspace --features oxy-core/contracts --lib -- provisional_page_ browse::snapshots::deferred::tests
node --test --test-name-pattern='HEIF completion' tests/perf/preview-work.test.mjs tests/perf/gpui-zoom-report.test.mjs
```

只改[标签摘要与筛选](research/2026-12-30-gpui-delivery.md#reusing-a-vocabulary-between-batches)时，
按需选词表、索引筛选或重试用例。第二条仅在修改词表读取时使用，隔离生成十万条关联，
单列初始化、首批、32 个稳定批次、[每批前写一次观察值](research/2026-12-30-gpui-foreground.md#reading-summaries-during-a-tag-scan)的 32 批及改动有效关联后的首批。耗时用于同机对照，未设时间断言。
检查[手工加减同一标签](research/2026-12-30-gpui-foreground.md#one-tag-edited-between-grid-batches)时，
先跑 `summary_vocabulary_rechecks_assignment_edits`。需要 Release 时间再跑
`cargo test --release --locked -p oxy-core --lib -- --ignored --nocapture summary_vocabulary_cost`。
每对先读编辑后的 32 张摘要，再清空测试中的弱引用并重读同一批，核对每个标签及每张照片。
`edited` 与 `full` 使用微秒，不含写入和断言。

```sh
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check --lib --bin oxyviewer-gpui -- \
  summary_vocabulary_ summaries_preserve_vocabulary tag_cache_tables_are_added indexed_filters_ path_filters_keep summary_retry_ summary_rows_
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check --lib -- --ignored --nocapture summary_vocabulary_cost
```

只改[慢读期间的摘要预热](research/2026-12-30-gpui-delivery.md#summary-reads-awaiting-a-worker)时，第一条复核读取受阻、[活动读取保留的 XMP](research/2026-12-30-gpui-foreground.md#xmp-held-by-active-readers)、过期重试、选中详情、切目录和关停。
第二条检查批内暂停、旧唤醒失效、标记积压、胶片栏和最后不足一批的目录。

```sh
cargo test --locked -p oxy-core --features contracts --lib -- pending_xmp_ selection_can_finish_while_another_path_blocks invalidated_pending_details_
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check --bin oxyviewer-gpui -- \
  warm_tail_ warm_cursor_waits_for_the_latest_reader_wake background_summaries_wait_for_duplicate_marks \
  filmstrip_summaries_use_the_new_viewport offscreen_thumbnails_resume_idle_summaries
```

已有两组窗口 JSON 时，可[离线逐次配对](research/2026-12-30-gpui-neighbors.md#pairing-saved-window-samples)。
始终按「基线、候选」成对传入，即使录制先后顺序交替也一样。先用同一版本的重复记录检查波动。
同一次调用使用相同的照片清单、窗口、机器与负载。按录制场景在 `--compare` 后加
`--tour`、`--rapid`、`--pan` 或 `--pan-step`。普通放大省略该参数。

```sh
node tests/perf/gpui-zoom-report.mjs --compare baseline-1.json candidate-1.json baseline-2.json candidate-2.json
node tests/perf/gpui-zoom-report.mjs --compare --pan-step old-pan.json new-pan.json
```

每对文件的会话数、输入次序与场景必须一致。清单、操作、退出检查和已有追踪的完整性会自动核对。
同一选择编号如有预览回调的 `scale`，所有已知值必须为正且一致。缺失值不参与校验。
记录了窗口条件的版本另核对 `window_pt`、`input_view_pt`、`input_scale`、`refresh_ns`
和首次响应的 `layer_view_pt`。每个位置要在所有会话中一致，结果见 `displays`。
输入早于布局时保留 `0x0`，兼容旧 JSON 中的数值 0，不能拿响应时的尺寸回填。
刷新周期可为 `unknown`，这时仍须实机确认刷新率。缺少整套字段的历史记录只与同样的记录比较。
若尺寸有差异，分别查看单份报告，按实测条件分开配对，保留未匹配样本。

先按两端各自的底图、Full、首个图层、适屏复用、预解码和 Core 请求状态查看 `groups`。
格式和延迟的总计以及各组的 `baseline`、`candidate` 均给出输入时的 `fullReadyRate`、
`focusReadyRate` 和 `viewportReadyRate`。任一侧有 `targetUnknown` 时，该侧后两项为 null。
逐组核对可发现不同缓存状态下相互抵消的变化。每组不足 30 对操作或 3 对会话时列出全部 `samples`。达到两项数量后同时给出
首条、最慢条目及 `baselineMs`、`candidateMs`、`deltaMs`。差值为候选减基线，先逐次相减再取分位数。
报告不推断操作系统和 NAS 缓存状态。应单列中断和失败记录，不能将有效样本的分位数作为自动放行结论。

[Core 请求分组](research/2026-12-30-gpui-foreground.md#core-admission-in-matched-window-samples)用
`loupeRequest`、`fullRequest` 区分底图和选中 Full。单版报告的 `byDelay` 和
`byFormatAndDelay` 下，`byCoreRequest` 以“底图/Full”排列。两项都缺证据的整组返回 null。
`hit` 表示复用通过版本检查的投影，`enqueue` 表示新排队，`join_pending` 和 `join_active`
分别表示加入排队或执行中的任务。Full 的 `tiff_strip`、`heif` 须有可核对的原生会话。
缺失或冲突记为 `unknown`。新排队仍可能在磁盘命中，GPUI 已解码像素也需独立核对。

配对报告另按[Full 输入来源](research/2026-12-30-gpui-browse-checks.md#replaying-the-jpeg-comparisons)分组。
`fullInput` 为 `shared` 时只复核已有输入，`read` 表示独立取得载荷，不能推出物理读盘量。
仅采用同一选择内从 Full 请求到像素就绪的完整有序记录，缺失、冲突、分页或直接交付记为 `unknown`。
用 `fullInputMs` 看取得输入的耗时，`fullBytesToPixelsMs` 包含等待接手的时间。
`fullDecodeAtMs` 从选片起算，`fullDecodeMs` 仅计前台 Full 自行解码。
适屏 JPEG 解码另看 `jpegFitDecodeMs`。逐条保留单侧计时，整组每对都有该项才算差值和分位数。
只改分组时可执行以下离线短测。

```sh
node --test --test-name-pattern='Core preview and Full|Core admission unknown|pairs Full input|ambiguous Full inputs|direct TIFF sends|out-of-order TIFF sessions|HEIF.*fallback' tests/perf/gpui-zoom-report.test.mjs
```

直接运行 `--perf-zoom` 留下的[原始窗口日志](research/2026-12-29-loupe-pan.md#replaying-raw-window-logs)
也可逐份传入，每份只含一次运行。合并保留标准输出和错误输出。检查进程退出状态，
复算时还会核对预览总数、`leases=0 reads=0` 和 `core stopped` 的顺序。
macOS 的 `/usr/bin/time -l` 若同时记录了 `peakRssBytes` 和 `peakFootprintBytes`，分别看两者，不能相加。
离屏输入是 `--perf-zoom --offscreen` 的完整日志。两类原始日志均无照片清单，
格式分组为 null，需按录制命令确认照片和顺序相同。
离屏回放可分开保存标准输出和错误输出，进程成功退出后再合成一份日志。避免多线程
同时写入时把选择计时拼到诊断行中间。遇到损坏的计时行应保留原始记录并重测该场景。
报告的 `source` 区分 `window-report`、`window-log` 和 `offscreen`，三者分开运行。
同组保持版本、场景和缓存条件一致。默认只接收逐张放大，平移需要按下文单独指定场景。
快速切换或缺少退出记录的日志不能用作逐张放大。
报告会拒绝错序、阶段缺失或重复、取消和退出租约未归零的记录。
当运行时开启 `OXY_PREVIEW_TRACE=1`，`byLoupeRequest` 按同进程
`loupe-<选择序号>` 的首次请求区分入队、命中、加入已启动或排队的生产。
缺少追踪、丢行或同一标识有多个请求或去向时归入 `unknown`。
`byPreview` 另按适屏帧的 `sample` 和 `preview_reused` 区分已解码像素复用。
核对[相同输入延迟下的复用](research/2026-12-29-gpui-fit-input.md#preview-reuse-at-the-same-zoom-delay)，
可直接查看 `byDelay["150"].byPreview`，有窗口 JSON 清单时还可看 `byFormatAndDelay["JPG/150"].byPreview`。
`reused`、`notReused`、`unknown` 各自统计输入、响应、焦点、视口及就绪率，只显示有样本的组。
同一选择稍后也可能收到复用的适屏帧，输入时是否有底图仍按 `responseWithBase` 和 `responseWithoutBase` 核对。
连续两次帧回调都[核对选择编号](research/2026-12-29-gpui-fit-input.md#preview-callbacks-after-returning-to-a-photo)。
期间切图就停止旧计时，同一选择更新像素仍沿用首次计时。
无记录或多条记录时仍计入总数。Core 命中不保证已解码，也不能证明磁盘缓存温度。

查看某次选片的[时间线](research/2026-12-29-gpui-handoff.md#following-a-selection-through-core)时，
直接复算已有追踪日志。每轮 `sessions[].timeline` 按 `selection` 排列。
没有可用选择起点、追踪丢行或没有追踪时，新版仍保留输入时的覆盖状态，`stagesMs` 为空。
此时若整轮也没有输入覆盖记录，时间线为空。缺少单个端点时仅该项为空。

- `stagesMs` 和请求的 `atMs` 从本次选中起算。输入到焦点清晰用 `focus - input`。
  `firstTile` 和 `fullMerged` 是 GPUI 合并时间，不能据此判定显示器何时呈现。
  `firstZoomTileLayer` 是第一块通过视口和裁幅检查的细节加入放大图层的时刻。可与远处缩略图的
  `Preload` 启动顺序对照。它不保证焦点已覆盖，未采集时省略该字段。
- [`views`](research/2026-12-29-browse-admission.md#matching-a-replay-step-to-a-page) 按同一选择下的
  放大、平移、折返、适屏、再放大列出回放操作。每步的 `inputAtMs` 和 `coveredAtMs` 从选中起算。
  `elapsedMs` 为两者之差。适屏计到预览升级，撤下原尺寸瓦片另见 `fit_proxy_ms`。
  只有明确关联的分页请求才有 `region`。输入前就已发起的请求不再计入这一步的解码耗时。
- [被替换的分页请求](research/2026-12-30-gpui-neighbors.md#replacing-a-queued-page)单列在原选择的
  `cancelledRegions` 中。按 `revision` 查请求与取消时刻。仍在排队时被替换的请求
  `startedAtMs` 为空。上一张图退出后才返回的取消仍按上一张图的选择时间计算。
- `loupe` 是底图请求，等级可能已是 Full。`full` 是独立的细节请求。
  相同 `job` 的 `producer` 只统计一次。排队、首次访问来源、进入解码和工作线程占用沿用
  Core 的微秒字段。首次返回临时图时，`mediaUs` 不含升级，`workerUs` 包含后续工作。
- [大幅 TIFF 的逐行转换](research/2026-12-30-gpui-neighbors.md#timing-the-tiff-upgrade)成功发布后，
  `producer.tiff` 按微秒拆分 `workerUs`。开始到申请暂存文件是 `startToStageUs`，
  包括可能先返回的临时图。取得暂存文件用时 `stagingUs`，等转换额度用时 `admissionUs`。
  `sourceUs` 计打开映射和解析条带，`encodeUs` 包含按行访问像素、编码 PNG 和刷新写缓冲。
  缓存发布计入 `publishUs`，发布返回到任务结束为 `publishToEndUs`。
  共享请求按原生产者计一次。缓存命中、未发布、时间点不全或乱序时省略整组。
  `producer.tiffWrites` 单列其中暂存文件接受的 `bytes` 和底层写调用累计的 `us`。
  写入时间已经包含在 `encodeUs` 里。其余时间仍含映射缺页、像素处理和调度等待。
  字节数按写入文件的逻辑长度统计，物理磁盘写入量和持久化时间需另测。
- GPUI [直接读取 TIFF 条带](research/2026-12-30-gpui-neighbors.md#identifying-a-strip-session)时看
  `timeline[].tiffStrip`。从请求到入队、排队、工作线程占用依次为 `admissionMs`、`queueMs`、
  `workerMs`。首块、居中焦点和视口、全部瓦片发出时刻从选中起算。
  `firstTileHandoffMs` 和 `finalHandoffMs` 分别计发出到 GPUI 合并的间隔。
  切图取消时保留已发生的阶段，按 `requestToCancelMs`、`cancelToEndMs` 查撤回时机和收尾耗时。
  会话标识有歧义、追踪丢行或缺少结束记录时省略该组。
- 同时启用 `OXY_PREVIEW_LEASE_TRACE=1` 后，可核对 `resource`。
  原始入队请求首次返回和结束时地址不同且两者可追踪时，`firstResource` 单列首次返回。
  两者的归还时间均从本次请求起算。共享地址按最后观察到的释放计时。
- `heif` 单列原生会话。会话可能在完成显示后随切图取消。
  同一编号既有原生会话又有普通回退请求时，不把其中一种归给最终画面。
- 启用 `OXY_PREVIEW_TRACE=1` 后，按[同一会话的取消和归还](research/2026-12-30-gpui-cancel.md#when-the-tile-store-is-empty)
  查 `heif` 或 WebView 的 `tiles.native`。从原生请求到取消看 `requestToCancelMs`，
  从取消到工作线程完成看 `cancelToEndMs`。普通单图、邻图生产者和 HEIF 的
  `withdrawal.requestToWithdrawalUs` 是 Core 处理撤回时距请求的微秒数。
  `changed` 仅说明当时是否改变队列中的订阅或会话，共享生产仍可继续。
- `tileStore.requestToReleaseMs` 截止到原生仓库确认归还。单次取用的 `taken` 要求已完成发布且全部取走，
  `cancelled` 表示取消时清空，`discarded` 为丢弃的未取块数。`Shared` 取消后仍可读取，
  直到 `replaced` 或 `shutdown`。采样结束前无归还证据则留空。不能用它推断显示纹理或 GPU 已释放。
  [未领瓦片](research/2026-12-30-gpui-delivery.md#unread-heif-payloads)的 `tileStore.peakTiles` 与 `peakBytes` 是同一代会话各自的最高值。
  `discardedBytes` 为归还时丢弃的有效载荷。`sharedFrameBytes` 已含在字节峰值里。同一张 Metal 显示帧只计一次。
  旧记录或计量不完整时省略四项，零值表示实际观测。不要与独立的 GPUI 发送队列峰值相加。
  仅改报告时跑 `node --test --test-name-pattern='HEIF.*store|HEIF payload' tests/perf/preview-work.test.mjs`。
- [`neighborProducers`](research/2026-12-29-browse-admission.md#matching-neighbor-work-to-the-selection)
  按唯一发起入队的选择记录已启动的邻图 Full。命中或加入同一作业不会重复归属。
  [同一张 RAW 从第二顺位变为最近邻](research/2026-12-30-gpui-return.md#one-development-for-two-consecutive-neighbors)时，
  `neighborProducers[].reusedRawJob` 指向已取消的原生产者。须有明确来源、新资源编号和接收方成功记录。
  仅复算交接时用 `node --test --test-name-pattern="a new neighbor reports|attributes reused RAW" tests/perf/gpui-zoom-report.test.mjs`。
  `rank` 和 `generation` 来自原请求。各 `AtMs` 字段从选中起算，`cancelToEndUs` 表示
  取消至生产结束的微秒数。资源的最后释放和解除读取按 `serial` 统计，可能包含后续选择的复用。
  成功生产后若[首笔读取被取消](research/2026-12-30-gpui-neighbors.md#returning-a-cancelled-read-pin)，
  `resource.cancelledRead` 按同一资源及读取令牌匹配。共享或归属不明时省略。
  `cancelToUnpinUs` 从复制报告取消时起算。仅当该次读取期间明确离开原选择，才给出
  `leaveToUnpinUs`。旧记录中 `copiedBytes` 可为 null，不能当成零。
- `artifact` 拆分[普通 Full 在 GPUI 中的交付](research/2026-12-29-gpui-stages.md#timing-the-selected-full)。
  `inputMs` 区分读取资源（`read`）和复核共享原图（`shared`）。`bytesToPixelsMs` 包含缓存复核、
  等待邻图或自行解码，只有当前工作线程进入解码时才有 `decodeMs`。RAW 显影时间另见 Core 生产记录。
  `inputBytes` 和 `pixelBytes` 是释放输入前观测到的两份缓冲容量。共享输入和预制瓦片不要重复计入。
  `tileDeliveryMs` 从像素可用到最后一块发送成功，包含转换与队列等待。`firstTileHandoffMs`、
  `finalHandoffMs` 分别从首块和末块发送返回到首块合入和 Full 完成合入，端点逆序时为空。
- [居中优先交付](research/2026-12-29-gpui-fit-input.md#timing-the-centered-tiles)时，
  `artifact.centered.focusSentAtMs` 和 `viewportSentAtMs` 从选中起算，记录该次交付目标的
  焦点和视口瓦片全部发送成功的时间。两者可以相同。取消时可能只完成焦点，时序冲突时
  `centered` 为空，行序交付和旧记录省略该字段。后续平移仍按实际视口单独检查覆盖。
- `stagesMs.selectionEnded` 标记宿主撤下旧选择，`fullWorkerEnded` 是 Full 工作线程完成本次交付尝试。
  `fullWorkerAfterLeaveMs` 只统计选择结束后仍未返回的这段时间。提前返回计零，缺端点留空。
  它不代表 CPU 时间或底层原生调用的取消时间。

离屏放大现在先打开空窗口，再在同一次更新内选中首张并执行立即放大。
新日志标记 `offscreen_zoom_start=after_open`，旧日志按 `legacy` 单独复算。
[两种启动时序](research/2026-12-29-grid-work.md#first-drawable-layer-and-immediate-input)不能混算。
开启追踪后，`selectedToInputMs` 从选中算到实际放大指令，`byDelay` 仍按计划延迟分组。
`selectedToFirstLayerMs` 统计选中到构建首个有底图或完整瓦片的图层。
`byFirstLayer` 区分 `thumbnail`、机内临时预览 `interim`、主图 `photo` 和单独完整瓦片 `full`。
单个局部瓦片不算底图。`selectedToBaseReadyMs` 只统计首个主图合并，可能晚于首个图层或缺失。
`zoomInputToResponseProxyMs` 从放大指令算到首次有效响应回调。
以上区间只用同一次选择的唯一追踪端点，不能代表屏幕实际呈现。

同一报告可[分解 GPUI 首次请求原尺寸区域的等待](research/2026-12-29-loupe-pan.md#timing-the-first-native-window)。
`baseReadMs` 包含主图资源的物化与来源复核，可能命中内存。
[普通 RGB JPEG 适屏图](research/2026-12-30-gpui-focus.md#timing-a-fitted-jpeg-before-ui-delivery)在
`timeline[].jpegFit` 中单列 `decodeMs`、`resizeMs`、`orientationRgbaMs` 和 `colorMs`。
方向变换和 RGBA 展开可能一次完成。`bytesToDecodeMs` 从字节就绪到解码开始，
`colorToBaseMs` 含 BGRA 转换、近期缓存处理和交付。缺外部端点时对应项为 null。
不完整、冲突、分页解码和复用已解码像素的选择均不推算内部耗时。
`baseBytesToPageSourceMs` 包含分页来源准备和可选的机内临时预览。
`pageSourceHandoffMs` 从工作线程发出分页来源算到主线程接收。
三项可能与输入和窗口启动重叠，不能再加到响应时间上。

[适屏图转色](research/2026-12-30-gpui-focus.md#color-conversion-with-and-without-a-full-handoff)改动先跑 GPUI
`jpeg_fit_helper_yields_to_prepared_and_active_full`。改像素路径再用 oxy-media
`jpeg_fit_selected_dcf_matches_serial_color` 和 `--ignored --test-threads=1`
核对两张实拍。实窗七图查预读接手，十一图查等待适屏主图。
逐次确认像素来源、Full 请求和输入时间，不能按图序推断命中或合并不同来源。
只改[适屏图到达后提交 Full](research/2026-12-30-gpui-focus.md#requesting-full-when-fit-arrives)时，
GPUI 先用 `jpeg_fit_`、`jpeg_overlap_` 和 `video_between_thumbnail_and_full`。
对缩略图先画、已响应放大且 Full 尚未启动的样本，
在同一条 `timeline` 中用 `full.atMs - stagesMs.baseReady` 核对请求间隔。
另列选片到输入及输入到视口的时间。已启动 Full 或无主图时不要补零。

`inputToRegionRequestMs`、`regionQueueMs`、`regionDecodeMs`、`regionTileMs`、
`regionMergeMs`、`regionToFocusMs` 依次统计放大输入至请求、排队、原生区域解码、
构造瓦片、交付并合入视口、等待焦点帧回调。新日志按首次放大覆盖回调标出的 `revision`
配对同一选择下的 `loupe_region`，只计输入至焦点之间的完整请求。没有 `loupe_view` 的旧日志
要求这段时间内仅有一次有效合入。缺项、重复、逆序、取消、失败或丢行时细分字段为空。

`loupeToFullRequestMs` 统计同轮同次选择从 `loupe-N` 到 `full-N` 的 Core 请求启动间隔。
只使用同一时钟下唯一、顺序有效且追踪无丢行的普通请求。HEIF 独立启动和回退不参与。
`originalSharedCount` 按选择去重统计明确记录 `original=shared` 的原始压缩字节复用。
没有证据时为 `null`，不能将缺失记录推断为未复用，也不能把它计为已解码像素命中。

打开 `OXY_PREVIEW_TRACE=1` 时，选中图校验来源后取用邻图预解码的 Full 像素会输出
`selection=N predecoded=hit`。报告的 `predecodedHitCount` 按进程内的选择编号去重。
没有明确命中或旧日志缺少编号时为 `null`。每轮 `first` 和 `last` 单列 `predecodedHit`，
与适屏预览复用 `preview`、输入时已就绪 `fullReady` 分开。取用像素不保证已显示。

复查[预读放大和整图合并](research/2026-12-30-gpui-tiles.md#recomputing-full-merge-times)时，
读取 `byDelay["0"].byPredecode`，窗口清单还可用 `byFormatAndDelay["JPG/0"].byPredecode`。
其中 `hit` 为取用已解码像素，`joined` 为有双向记录的接管，`unconfirmedJoin` 只有接收端记录。
同组其他选择记为 `unknown`，整组缺少证据时 `byPredecode` 为 `null`。
比较组内的响应、焦点、视口和就绪率。另看 `selectedToFullMergedMs` 和
`zoomInputToFullMergedMs`，分别从选中和放大输入算到同一选择的 `FullMerged`。
后者不计输入前已完成的 Full。缺失、重复、逆序或丢行都不补零，核对分布中的 `count`。
复用现有日志并按录制场景指定参数，例如 `node tests/perf/gpui-zoom-report.mjs --tour run1.log run2.log run3.log`。

JPEG 在途解码接管要同时匹配生产端的 `handed_to=N` 和接收端的
`selection=N predecoded=joined`。`predecodedJoinedCount` 计入接收方，
与已完成的预解码命中分开。只有接收端记录时单列为 `unconfirmedJoinCount`。
配对成功后，`sessions[].timeline[].handedOffFrom` 列出原选择、预读序号和完整解码耗时
`decodeUs`。它可能在选中当前照片前已经开始，与接收端的 `artifact.bytesToPixelsMs`
有重叠。两段时间分开查看。同一路径反复选择仍按同一会话内的编号配对。

`sessions[].timeline[].neighborOrder` 核对[同次选择的准入顺序](research/2026-12-30-gpui-return.md#admission-after-the-current-full)。
按选择、预读序号和代次统计唯一请求，包含命中与合并。只用 `FullMerged` 或小原图直达的 `OriginalAsFull` 判定就绪。
`firstRequestMinusReadyUs` 为首次申请减去就绪时间。负数表示申请早于就绪，零表示同一微秒，
`null` 表示缺项或冲突。单份未完成的原始日志也可单独检查时序，不能据此认定放大成功。

```sh
node --input-type=module -e '
import { readFileSync } from "node:fs"
import { gpuiNeighborOrder } from "./tests/perf/gpui-zoom-report.mjs"
console.table(gpuiNeighborOrder(readFileSync(process.argv[1], "utf8").split(/\r?\n/)))
' "$log"
```

RAW 的 `full.producer.rawPermit` 和 `neighborProducers[].rawPermit` 记录
[首次显影许可](research/2026-12-30-gpui-return.md#waiting-for-the-raw-sensor-permit-across-selections)。
`startToRequestUs` 从工作线程启动到申请，`waitUs` 是申请到取得许可，
`grantToReturnUs` 到释放后的采样点，`returnToEndUs` 到任务结束。它们不包含入队前的时间。
同一生产任务被接手或命中时按任务号只计一次。旧记录、未取得许可及缺失或逆序的事件留空。
首个后端失败后回退的开销可能在尾段。不能把整个尾段算作许可占用。

`neighborWork` 按发起预读的选择统计。只计有 `decode_us` 的返回记录，分别报告
仍选中原图的 `current`、已切图的 `superseded`、已确认接管的 `handedOff` 和
无法配对的 `unconfirmed`。没有记录时为 `null`。直接交给 Full 的原始像素没有
生成邻图缓存帧，此时 `pixelBytes=0` 不代表未解码。
若[切到正在转换的 JPEG](research/2026-12-29-gpui-window.md#switching-during-jpeg-tile-conversion)，
`current=false` 仍指发起预读的旧选择已结束。完整瓦片可以入缓存供新选择校验和领取。
同时查看新选择的 `predecoded=hit`，不要把所有 `superseded` 视为无效工作。
`elapsedMs` 是这些解码和转换的经过时间之和，包含取消前已运行的部分。
不能当作 CPU 时间或阻塞下一张的时间。`sourceBytes` 是送入解码器的压缩数据量，
不能推断物理磁盘读取量。`pixelBytes` 是返回缓冲总量，不能推断缓存峰值。
旧记录缺少某一字节字段时，该组对应总量为 `null`。

`sessions[].resources.neighborPreparations` 按发起的 `selection` 和 `rank` 列出
[预制瓦片的同时占用](research/2026-12-30-gpui-return.md#buffers-during-neighbor-preparation)，包括快切时跳过的选择。
`encodedBytes`、`rgbBytes` 和 `bgraBytes` 均为同一时刻的缓冲容量，`totalBytes` 只加这三项。
`complete` 表示预制完成，是否入缓存或被接手另查。`cancelled`、`skipped`、`error` 可保留中止前的部分。
未完成首块、原位交接或旧日志没有该项。勿与 `neighborWork`、缓存、发送队列或不同转换的峰值累加。
最近邻 JPEG 的 `encodedBytes=0` 表示[在转换前已经释放输入](research/2026-12-30-gpui-return.md#releasing-the-nearest-jpeg-input-before-conversion)，
仍以 `sourceBytes` 记录送入解码的长度。此时 `decodeUs` 包括提前做的缓存校验，不能直接对比纯解码耗时。

启用 `OXY_PREVIEW_TRACE=1` 后，GPUI 实窗和离屏的 `resources.decodeBudgets` 与
`preview-work.mjs` 的 `decodeBudgets` 读取同一份[进程预算快照](research/2026-12-30-browse-pressure.md#overlapping-conversion-reservations)。
`conversion` 是像素转换池，`pixelInput` 是分析输入池。对照 `byteLimit` 和 `slotLimit`，
看同时预约的 `peakBytes`、首次达到该字节峰值时持有的 `activeAtPeakBytes` 和全程最大并发 `peakActive`。
`active`、`activeBytes` 是报告时的剩余许可和字节。锁忙时显示 `unavailable: true`，
旧追踪、丢行和异常记录省略此项。这些估算可能重复计算同一映射，并不覆盖只限制并发数的通道。

每轮 `resources` 分开列出进程峰值 RSS、耗时和离屏像素。macOS 可用
`/usr/bin/time -l` 包住离屏命令。分别捕获标准输出与错误输出，进程退出后再拼接。
直接重定向到同一文件可能把诊断行插进选择事件。
`retainedBytes.peak` 对应同一帧的去重像素总量和各项构成，
`maxima` 是各项独立峰值，不能相加。核对 GPUI 共享缓存的 256 MiB 上限时，
看 [`retainedBytes.warmPeak`](research/2026-12-29-gpui-pressure.md#measuring-the-shared-cache)。
它按同一帧、同一次加锁读取的 `recent` 和 `neighbors` 之和选取峰值，保留两项构成与选择编号。
缓存锁忙时该帧记录 `warm_busy=true`，计入 `warmBusyFrames`，不补零也不沿用旧帧。
`frames` 只统计六项齐全的帧。忙帧仍记录可见像素、图集和设备分配，当帧逻辑合计为 `null`。
若全部帧都忙，`peak`、`warmPeak` 及两个缓存分项的最大值均为 `null`。
缺少离屏像素采样时 `retainedBytes` 为 `null`。

用 `OXY_PREVIEW_TRACE=1` 采集离屏放大时，每帧的 `trace_us` 沿用工作线程的时钟。
[`retainedBytes.inputOverlapPeak`](research/2026-12-30-gpui-neighbors.md#compressed-input-and-live-pixels)
在 `FullBytesReady` 和 `FullPixelsReady` 之间选取压缩输入容量与同帧六类逻辑像素之和的峰值，
不含两个端点。仅采纳能唯一关联普通 Full、读取或校验及交付的选择。未采到重叠时为 `null`。
`inputHandoff` 独立记录压缩输入和解码源图在交接时同时持有的容量之和，含有效次数和峰值明细。
预制瓦片不计入解码源图。证据不足时省略相应字段。两项都不能与下列峰值相加。

[`retainedBytes.sourceOverlapPeak`](research/2026-12-29-gpui-fit-input.md#full-source-pixels-during-tile-delivery)
只在同一选择的 `FullPixelsReady` 和 `FullTilesSent` 之间取样，排除端点和选择结束后的样本。
`total` 是源图容量 `sourceBytes` 与同帧六类逻辑像素 `logicalBytes` 之和。
其中 `tiles` 已计入逻辑像素。预读成品瓦片转移所有权，不能再计为整图源。
未观测到重叠、缺少部分帧时钟或追踪丢行时该项为 `null`。旧日志缺少帧时钟时省略该项。
结果不含未合并的瓦片和解码器内部缓冲，与设备分配、编码缓存和 RSS 分列。

若交付恰好落在两帧之间，查看 [`retainedBytes.delivery`](research/2026-12-29-gpui-fit-input.md#pixels-held-at-the-last-tile-send)。
`count` 是可复算的选择数，`peak` 列出同一次选择在末块发送时的源图容量和全部复制瓦片。
仅采纳从选择到退出的事件完整有序、整图合并后且退出前瓦片字节数稳定且大于零的记录。
原生 HEIF、分页和预制瓦片不计。无法复算时返回 `null`。这个下界与逐帧数据分列，不能相加。

开启 `OXY_PREVIEW_TRACE=1` 后，`sessions[].timeline[].tileQueue` 单列
[成功发送后尚未被取走的瓦片](research/2026-12-30-gpui-return.md#measuring-pending-full-tiles)。
`slots` 是该次发送上限，`sent` 仅统计成功发送的瓦片。`peakBytes`、`tilesAtPeak` 对应同一次采样，
`lastBytes`、`lastTiles` 对应最后一次成功发送，取消时也可能有值。接收方在采样前取走的瓦片不计。
旧日志、追踪丢行、同一选择有多个汇总或尺寸超出上限时不报告。不能把队列与上面的 `delivery` 再相加。
[发送前](research/2026-12-30-gpui-return.md#before-sending-a-tile)另取 `tileQueue.beforeSend` 中
`queuedTiles` 块的缓冲容量 `queuedCapacity` 及工作线程手中一块的 `workerCapacity`，
按两者之和 `totalCapacity` 最大的时刻一起报告。首块在等待发送时取消，`sent` 可为零。
已预制的瓦片或从 HEIF 移交的帧仍只计一份。旧格式没有 `beforeSend`。
只改报告时单跑 `node --test --test-name-pattern="valid post-send queue|counts the source and copied tiles" tests/perf/gpui-zoom-report.test.mjs`。

窗口结束记录含 `peak_encoded` 时，`resources.peakEncodedBytes` 表示该会话媒体注册表中
同时保留的编码数据长度峰值。文件型条目贡献为零。未记录时省略此字段，实测零保留。
它不包含读取文件时的临时缓冲，也没有对应的帧号。不能与像素峰值或 RSS 相加。

单独测量 GPUI 图像纹理分配时，使用 `quality-check` 构建并设置 `OXY_GPUI_ATLAS=1`。
离屏放大按帧采样，离屏滚动仅在结束时输出一次，避免每帧遍历整个目录。

```sh
OXY_GPUI_ATLAS=1 target/release/oxyviewer-gpui --perf-zoom --offscreen "$a" "$b" "$a" "$b" > target/atlas.log
node tests/perf/gpui-zoom-report.mjs target/atlas.log
```

`retainedBytes.atlasPeak` 记录纹理字节峰值帧的选择、已映射图片数、纹理数、
纹理字节和同帧逻辑字节。只查询仍持有的图像第 0 帧，按纹理编号去重。
缺失的映射不会触发上传。旧日志或采样不完整时为 `null`。
一张纹理可能含多个图块和空白空间，结果不涵盖其他 GPU 资源。
单一 Metal 设备的 macOS 还会采集 `currentAllocatedSize`。
`retainedBytes.metalPeak` 记录采到的设备分配峰值、该帧的选择、逻辑像素和图集字节。
多设备、其他平台或采样不完整时该项为 `null`。
设备分配可能包含图集、原生解码和锐化的临时资源，也可能漏掉两帧之间的峰值。
它不代表驻留量。各项与进程 RSS 分别报告，不能相加。
纹理采样和时延对照分轮执行。参见[单设备实测](research/2026-12-29-gpui-window.md#metal-allocation-at-frame-boundaries)。

只改超大 JPEG 区域解码时，以下命令使用五张本地 GFX 100 系列样片，
在 Release 下核对 30 个视口与顺序解码的逐字节差异，并覆盖取消和奇数边界。

```sh
cargo test --locked --release -p oxy-media --lib -- libjpeg::restart:: gfx_interval --include-ignored
```

修改半尺寸解码时，在上面的过滤条件中加入 `gfx_split_preview`，核对五张完整适屏预览。
只改临时底图时，可单跑下列两项实图回归，检查旋转、损坏与编辑回退、
已有缩略图时跳过临时底图以及近期缓存只保存稳定预览。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- gfx_interim --include-ignored
```

只检查单张 Nikon JPEG 时，第一条复用工作区测试构建，覆盖预算边界、无胶片栏、
已有缩略图、适屏预览复用、换源和租约。第二条只传一个路径，检查首次 100% 缩放。
离屏日志中 `interim` 从 0 升至 1749600 字节，适屏预览接手后回到 0。
已有 Release 质量构建时可直接使用最后一条命令，检查回到适屏后再次放大。
原图足够宽时，在下一次绘制前横滑 8 个逻辑像素，复查偏移和原图瓦片复用。
此项需要有合格机内预览且满足提前申请预算的照片。普通 JPEG 应保留原瓦片。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- standalone_jpeg jpeg_overlap space_checks_the_validated_original prefetched_jpeg --include-ignored
cargo run --locked --release -p oxyviewer-gpui --features quality-check \
  -- --perf-zoom --offscreen "$PWD/tests/fixtures/cameras/nikon_z50.JPG"
OXY_GPUI_STANDALONE_JPEG="$PWD/tests/fixtures/cameras/nikon_z50.JPG" target/release/oxyviewer-gpui --quality
```

日常 WebView 改动用 `pnpm perf:zoom` 做一次快速检查。使用包含最新前端的
Release 构建，可加 `--app <可执行文件>`。它只打开一次隔离窗口，非递归读取
[归档夹具](../tests/fixtures/README.md)根目录中的 3 张 HIF 和 2 张 ARW。
保持此目录顶层的照片清单不变。缺文件、顺序变化、计时缺失或最终画面检查失败均报错。
每行时间以 ms 计，`delay` 是计划的输入延迟。已有底图时超过两个 60 Hz 刷新周期的
响应会提示。此处只核对功能并定位慢样本，放行仍需按格式、时序及实际刷新率分组对照。
报告在 `tests/perf/.reports/zoom-smoke.run1.json`。
只改计时校验时运行 `node --test tests/perf/zoom-smoke.test.mjs`，无需启动应用。

涉及平移、锚点或适屏切换时改用 `pnpm perf:zoom --pan`。同一窗口、同一组照片，
每张在 Full 通过 100% 尺寸检查后增加五步。用像素滚动移到左上、反向到右下、
回到中心，再用快捷键适屏和恢复 100%。记录 `corner`、`reverse`、`center`、
`fit`、`again` 各自从输入到几何匹配的时间。照片在 100% 时宽高都要超过舞台。
每步另记同步派发耗时 `dispatchMs`、从输入到首次帧回调的 `firstFrameMs`
和直到几何匹配的回调数 `frames`。超过两个 60 Hz 刷新周期的步骤单列提示。
第一步紧跟在放大检查的同一回调内，等待时间可能包含上一步的首次绘制。
旧报告仍能检查总耗时。计时不增加额外等待。
位移和原始尺寸容差为 1 CSS 像素。临时关闭滚轮缩放，结束后恢复内存中的设置。
报告单独保存在 `tests/perf/.reports/zoom-pan.run1.json`。额外操作会改变下一张的
预读时间，不能把两种模式的时延混合统计。该检查不验证边角颜色或屏幕呈现。

调整统计或复查旧样本时，可直接离线读取同一版本、介质和负载的完整报告，无需启动应用。

```sh
node tests/perf/zoom-report.mjs tests/perf/.reports/zoom-pan.run1.json
```

一次可传多份 `loupe-early` 或多份 `loupe-pan` 报告。工具核对模式、场景、WebView
标识、选择顺序、时序和完成状态，拒绝重复时间戳。内置快速检查沿用归档清单，自定义场景
以第一份报告的照片序列为准。版本、介质、负载及实际文件内容需另行核对。
JSON 保留每轮逐项样本，按输入延迟和扩展名加延迟分别统计次数、P50、P95 和最大值。
实际从选择到输入的耗时见 `selectedToInputMs`，缺失的记录不计入该分布，仍保留在计划延迟组。
响应区分有无底图，`focusReadyRate` 和 `fullReadyRate` 分别按组内总数统计输入时
可画焦点和 Full 的比例，不能据此推断磁盘缓存冷热。样本不足时查看原始值。
两端的 `byReadiness` 按输入时的可画内容分为无底图 `withoutBase`、已有底图但整张尚未就绪
`baseBeforeFull` 和整图就绪 `full`。WebView 另列按键同步调用耗时 `dispatchMs`、
输入到首个帧回调 `firstFrameMs`、此后到倍率和可画内容都满足的耗时 `afterFirstFrameMs`。
首个回调前已经包含按键调用，不能重复相加。逐项 `frames` 是观察到响应时的回调次数。
缺失或时间顺序异常时只排除回调细分，保留完整响应。参见[旧记录复算](research/2026-12-29-loupe-pan.md#slow-responses-with-full-at-input)。
离线汇总和带 `expectedZoomFiles` 的窗口检查发现 `image:error`、HEIF 监听或启动失败、
缓存图片失败、后端失败、瓦片错误或覆盖不全时，即使最终几何正确也以非零状态退出。
按事件计数，同次交付可能出现多条错误。正常清理和主动取消不算失败。完整轮次的计时仍保留。
离线输出的 `sessions[].errors[].photo` 是对应文件的序号，文件名不能唯一匹配时为空。

普通图片的 `sessions[].samples[].fullRequests` 按选择编号和请求编号列出本次选中图的 Full。
同名、折返、迟到和重试均不按文件名或事件相邻关系配对。首张请求可能早于选择标记。
空数组表示探针已覆盖但未见新的前台请求，不能单凭它判断缓存命中。
旧报告和 HEIF 为 null，数组中的 null 表示请求编号或归属不明确。

- `queuedToResultMs`、`queuedToCancelMs` 分别截至浏览器接受返回、订阅方发出取消。
  后者不代表原生工作已停。临时图返回后仍可取消升级。
- `resultBeforeInputMs` 和 `inputToResultMs` 区分结果早于或晚于放大输入。
  `resultToFullFrameMs` 只在最终结果和可见图的投影版本相符时计算，可能包括用户停留。
- 保存同轮 `OXY_PREVIEW_TRACE=1` 的 `.json.stderr.log` 后，`native.admission`
  区分新任务、排队中或运行中的合并和命中。返回时核对 `validAt` 与 Core 作业编号。
  `native.producer` 记录原任务的排队、首次来源访问、首次解码和结束时间。
  原任务可能早已完成，这些微秒值不与浏览器时长相加。没有原生解码入口时保持 null。
- 同时启用 `OXY_PREVIEW_LEASE_TRACE=1` 可核对 `native.resource`。
  命中时按此次返回的资源编号匹配。记录快照时未归还的原生令牌数，以及请求后
  观察到的最后一次解锁和显式释放距请求的微秒数。观察不到、仍有令牌或再次续租时，
  对应时间为空。详见[普通 Full 关联实测](research/2026-12-29-loupe-pan.md#ordinary-full-requests-by-selection)。

`sessions[].neighborFull` 将可归属的普通邻图生产按作业编号去重。同一进程中有选中请求与
原生返回版本匹配时才统计。`confirmed` 表示至少一次选中返回与已验证的最终显示版本相同，
且回调不早于返回。`unconfirmed` 仍可能有复用，例如订阅者已在返回前显示内存图。
两组分别列启动数、收到取消数、观察到资源落盘的任务数、线程占用时间及读取字节样本。
`workerUs` 可包含等待，不能当作 CPU 时间。无租约追踪时 `written` 为空，
未报告源读取量时 `readBytes` 为空。不要用取消或未确认的次数代替浪费量。
参见[放大时第二张邻图的对照](research/2026-12-29-loupe-pan.md#second-neighbor-after-a-zoom-frame)。

HEIF 瓦片样本另有 `sessions[].samples[].tiles`。只有焦点与可见区域来自同一画布代次，
且请求和会话回复的编号一致时才关联。内存中的旧画布可能在本次输入前已经画完。
不同代次、旧日志缺少编号或直接显示缓存图片时，这一项为 null。

- `listenToRequestMs` 计入安装事件监听的等待。`requestToFirstTileMs` 截至会话确认后
  接受第一块，`firstTileToDrawMs` 截至首块成功绘制。并发读取时两块可能不同。
- `focusDrawToFrameMs` 和 `visibleDrawToFrameMs` 从补齐对应区域的最后一次绘制算到
  首次观察到清晰的放大帧回调。已提前绘制时包含等待用户输入的时间，
  看 `focusDrawnBeforeInput` 区分。时间戳相同时无法判断先后。
  `fullFrameToCleanupMs` 截至组件清理，不代表磁盘写入或最后一份原生租约已释放。
- 同一报告旁有 `.json.stderr.log` 且打开 `OXY_PREVIEW_TRACE=1` 时，按请求编号和代次
  读取 `tiles.native`。仅在原生时钟内计算耗时。丢行、跨进程或缺失时不推算传输时间。
  只改复算时可运行 `node --test tests/perf/{zoom-smoke,preview-work}.test.mjs`。

`pnpm perf:e2e --scenario loupe-early-raw --scenario loupe-rapid-hif` 使用隔离配置中的
Actual 快捷键。前者在选择后依次等待 0、50、150、500 ms，后者每 80 ms 切图，
最后一次选择立即放大。内置场景重复同一文件，仅供回归。对照不同照片时用
`--config` 将 fixture 改为 `directory` 并保留 `resourceStress` 值
`loupe-early`（前 30 张）或 `loupe-rapid`（前 100 张）。按 selection 关联
以下事件。耗时从 Actual 输入起算，所有画面数据都是应用帧回调中的代理值。

| 事件 | 口径 |
|---|---|
| `zoom:select`、`zoom:input` | `inputMs` 包括提交选择的时间。输入时分别记录可画底图、中心细节 `focusReady` 及整图 `fullReady`。 |
| `zoom:response` | 首次可画且标签为 100% 的 rAF。HEIF 也计入可见的临时底图或缩略图。仅有瓦片时，输入前的底图和放大后的响应都要求已绘制区域与当前视口有面积交集。 |
| `zoom:focus` | 100% 下舞台中心 256 × 256 设备像素与有效画面相交区域首次具备原始细节。探针不平移，输入前按原图中心判断。 |
| `zoom:visible` | 100% 下整个可见区域具备原始细节。HEIF 按当前画布上成功绘制且可见的瓦片矩形并集判断，排除临时底图。整图交付在最终几何通过时同时记录焦点与可见区域。 |
| `zoom:viewport` | 延续已有字段，等待 Full 并复核最终图像尺寸、倍率和视口覆盖。比较视口首次清晰用 `zoom:visible`。 |

覆盖检查不验证颜色或锐化，像素一致性仍由相机套件检查。旧报告没有独立的焦点与可见区域时间。

`zoom:response` 的 `dispatchMs` 只测同步派发快捷键的耗时，
`firstFrameMs` 与 `elapsed` 均从输入起算，分别到首个回调和满足响应条件的回调。
`frames` 是到响应时实际收到的 rAF 回调次数。即使只收到一次回调也可能
已经超过两个刷新周期。这些时间不能证明屏幕已经呈现画面。

GPUI Release 可用 `pnpm gpui:perf zoom 3 <照片路径…>` 和
`pnpm gpui:perf rapid 3 <照片路径…>`。默认用正式窗口和临时数据目录，
保留邻图预读。rapid 在首个达到 80 ms 的帧回调切图，`pnpm gpui:perf tour 3 <照片路径…>`
把间隔改为 500 ms。两者都仅在最后一张放大。
检查实际 input_ms 和 leave_ms，不将目标间隔当成实测间隔。
response、focus 和 viewport 的 proxy_ms 均从 Actual 起算，分别观察应用帧回调中的
可画图层、中心 256 × 256 原始像素和整个可见区域的分块覆盖。它们不测 GPU
呈现或物理显示延迟。用 OXY_GPUI_BINARY 选择另存的同协议构建，
OXY_GPUI_REPORT_DIR 隔离各版本报告。失败、缺帧和租约未释放均应调查。

`response_layer_ms` 从 Actual 输入计到首次构造出符合该次输入的可画图层。
同期的 `response_proxy_ms` 仍在回调时读取。相减得到图层构造后到回调的间隔，
不能单独归因于 GPU。比较首次响应时核对 `base`、`input_ms`、照片顺序和预读状态，
第二张的目标输入延时为 50 ms，不能并入首张立即放大的样本。
报告中的 `responseLayerMs` 和 `layerToResponseMs` 分别统计这两段。
对照组内任一输入缺少图层时间，就只比较原有时间项。
开启 `OXY_PREVIEW_TRACE=1` 后用 `byFormatAndDelay["TIF/0"].byFirstLayer` 区分
缩略图先到和预览图先到。首个图层相对选图，可能早于放大输入。没有有效记录时单列 `unknown`。

[已有的连续切图记录](research/2026-12-29-native-browse.md#replaying-rapid-navigation)可直接复算。
窗口 JSON、原始窗口日志、离屏日志分开传入，每组保持输入顺序和重复点击位置相同。

```sh
node tests/perf/gpui-zoom-report.mjs --rapid tests/perf/.reports/gpui-rapid.json
node tests/perf/gpui-zoom-report.mjs --tour tests/perf/.reports/gpui-tour.json
node tests/perf/gpui-zoom-report.mjs --tour window1.log window2.log
```

`total` 和各组放大统计每轮只计一次末张输入。`sessions[].navigation` 保留此前各步
实际间隔、分布 `dwellMs` 和途中选图发起的邻图转换。重复点击同图只重计间隔，
不增加选择编号。[离屏结束计数](research/2026-12-29-gpui-stages.md#repeated-input-counts)包含重复输入，
窗口结束计数只含实际选择。`cancelled` 统计离开时尚未完成的选择，不能据此推断原生解码已取消。
有可用选择追踪时，`timeline` 保留全部选择。无场景标记的记录须至少切换或重复点击一次。
所有间隔都达到 500 ms 时，先核对原始命令，避免把慢速巡检混入快速切图。

只改普通 JPEG 放大与适屏交接时，先跑预算边界、原图变更、缓存策略变化、无底图等待和已有预读五项检查。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- jpeg_overlap prefetched_jpeg
```

在带 `quality-check` 的构建中，`selection=N original=shared` 表示 Full 工作线程
在校验租约后复用了适屏解码中的原始压缩字节。它不表示有可画的原始像素。
用同一进程的 `loupe-N` 和 `full-N` 请求日志比较启动间隔，分别报告
`frame_proxy_ms`、焦点和视口清晰、峰值 RSS 及退出租约。

在 `quality-check` 构建中，刚生成的相机 HDR 预览在同一条 `sample` 记录中附加
`hdr_backend`、`hdr_source_wait_ms`、`hdr_probe_ms`、`hdr_queue_ms`、
`hdr_decode_ms`、`hdr_encode_ms` 和 `hdr_total_ms`。计时取整到毫秒。
同文件提取锁等待单列，发生在总计之前。总计从打开候选到发布返回，包含方向处理、
几何复核和缓存发布。不要把并行的详情读取相加。复用像素或读取缓存时不沿用首次生产的计时。
比较 [0637 冷预览](research/2026-12-30-windows-browse.md#冷预览分段复测)时保留超预算的整条记录。

同一目录用 `loupe-tour` 和 `pnpm gpui:perf tour 1 <照片路径…>` 对照 500 ms
间隔。GPUI 的 `pan` 在每张 100% 视口就绪后，移至左上角再回中心，
分别记录覆盖目标区域的应用帧回调。可交替传入相同的几张照片检查往返。

已有窗口 JSON、窗口或离屏原始日志均可[直接复算平移](research/2026-12-29-loupe-pan.md#reusing-gpui-pan-reports)。
按实际命令选 `--pan`（左上角往返）或 `--pan-step`（横移 1,024 像素往返）。
新窗口 JSON 会核对 `scenario`。旧报告和原始日志没有场景名，需按录制命令区分。
两种平移与普通放大分开运行，切图时序和邻图准备时间不同。

```sh
node tests/perf/gpui-zoom-report.mjs --pan tests/perf/.reports/gpui-pan.json
node tests/perf/gpui-zoom-report.mjs --pan-step tests/perf/.reports/gpui-pan-step.json
node tests/perf/gpui-zoom-report.mjs --pan-step window1.log window2.log
```

`panOut` 和 `panBack` 分别从移动、折返开始计时。`fit` 与 `fitPreview` 共用缩回时刻，
分别观察原图瓦片清空与稳定预览就绪，不能相加。`rezoom` 从再次放大计时。
无对应操作时汇总为 `null`。旧记录只测到适屏时，不能与测到再次放大的记录合并。

用 `OXY_PREVIEW_TRACE=1` 追踪时，`sessions[].timeline[].views[]` 的
[`targetLayerAtMs`](research/2026-12-30-gpui-neighbors.md#each-target-layer)
表示从本次选片到应用首次构建覆盖对应视口的图层所用的毫秒数。
减去 `inputAtMs` 可得这次输入到构建的时间，用 `coveredAtMs` 减去它可得构建到应用帧回调的时间。
适屏要求画出稳定预览，其余操作要求 100% 原始细节覆盖目标区域。仅出现第一块瓦片不算覆盖。
旧记录没有该字段。事件重复或超出这次输入至覆盖的区间时值为 `null`。这三个时刻都不代表物理呈现。

超大 JPEG 的局部平移可用下面的短检查。第一条命令需要已构建的 GPUI Release
和足够横移 1,024 原图像素的窗口余量。每张图先等 100% 视口覆盖，再横移一格并返回，
检查两次回调的水平偏移分别为 1,024 和 0。对分区加载的 JPEG 再用相对缩放缩到适屏，
等实际倍率回到适屏且原图瓦片全部释放后记录 `fit_proxy_ms` 和 `fit_tiles=0`。
若此时只有缩略图，继续等待适屏预览。以同一次缩回为起点记录 `fit_preview_proxy_ms`。
再放大到 100%，从这次输入计时至原图重新覆盖视口，记录 `rezoom_proxy_ms`。
只有压缩来源而无原图瓦片时，输入前的 `full_ready` 为假。
第二条复用工作区构建，独立比较横移、纵移和斜向折返后
的所有瓦片与整页重建的像素，使用本地相机夹具，不启动窗口。12 项合计 3.01 秒，含测试启动。
只改[折返时的回包顺序](research/2026-12-30-gpui-neighbors.md#a-page-reply-between-pan-and-draw)时，
删除 `--include-ignored` 即可跳过实拍，仍覆盖回包早于布局、复用同一缺块、撤销和过期错误。

```sh
pnpm gpui:perf pan-step 1 tests/fixtures/cameras/fujifilm_gfx_100rf.JPG \
  tests/fixtures/cameras/fujifilm_gfx_100_ii.JPG
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --bin oxyviewer-gpui -- loupe::region:: --include-ignored --test-threads=1 --nocapture
```

只改 JPEG 区域解码时，可先单独运行
`cargo test --locked --release -p oxy-media --lib -- libjpeg::restart:: preview_pixels::region:: --include-ignored`。
它额外读取本地 GFX100RF 样片，将靠近底边的区域与从头解码逐像素比较，无需启动 GPUI。

只改区域像素交付时可合并运行以下短测。用 8 个 EXIF 方向分别检查有无 ICC 的
裁剪窗口、内部瓦片和边缘。GPUI 的 `pageMs` 截止到生成上传瓦片，之后再将同一份
源像素转成整页 RGBA 做读回核对。对照过程不重复解码 JPEG。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui \
  -- native_tiles_match_full_image loupe::region::
```

#### macOS 单独测量 Metal 呈现时间

仅在需要核对系统呈现时使用[独立 GPUI 探针](research/2026-12-30-gpui-focus.md#matching-a-zoom-layer-to-metal-presentation)。
日常检查用 `node --test tests/perf/gpui-metal.test.mjs`。
先按通常步骤准备原生依赖和 GPUI 构建缓存。[准备脚本](../tests/perf/gpui-metal/prepare.mjs)
离线读取已锁定的本机依赖，复制 GPUI 0.3.0、Apple 渲染器和应用源码到
`target/browse-zoom/metal-*`。只在副本中接入探针。初次独立编译本机约 4 分钟，
同一源码和设置复用编译后的程序。不要将这个程序打包或当作正式版测吞吐。

```sh
(
set -e
manifest=$(node tests/perf/gpui-metal/prepare.mjs)
cargo build --release --offline --locked --manifest-path "$manifest" \
  --target-dir "$PWD/target" -p oxyviewer-gpui-mtl
out=$(mktemp -d "$PWD/target/browse-zoom/timing.XXXXXXXX")
OXY_GPUI_BINARY="$PWD/target/release/oxyviewer-gpui-mtl" \
OXY_GPUI_REPORT_DIR="$out" OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 \
OXY_GPUI_ATLAS=1 OXY_GPUI_HIF_SHARPEN=0 \
node tests/perf/gpui-perf.mjs zoom 1 tests/fixtures/cameras/nikon_d850.tif \
  tests/fixtures/DSC00449.HIF tests/fixtures/cameras/nikon_z50.JPG tests/fixtures/cameras/nikon_z_6.tif
node tests/perf/gpui-zoom-report.mjs "$out/gpui-zoom.json"
)
```

窗口支持 `zoom`、`pan`、`pan-step`、`rapid` 和 `tour`。[平移和连续选片实测](research/2026-12-30-gpui-focus.md#presentation-across-pans-and-timed-visits)
构建一次后直接复用同一个诊断程序。按改动范围选择要运行的场景。
将 `pan-step` 同时换成 `pan` 可测角落折返。将 `rapid` 同时换成 `tour` 可测长停留。

```sh
(
set -e
out=$(mktemp -d "$PWD/target/browse-zoom/timing.XXXXXXXX")
c=tests/fixtures/cameras
export OXY_GPUI_BINARY="$PWD/target/release/oxyviewer-gpui-mtl" OXY_GPUI_REPORT_DIR="$out"
export OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 OXY_GPUI_ATLAS=1 OXY_GPUI_HIF_SHARPEN=0
node tests/perf/gpui-perf.mjs pan-step 1 "$c/fujifilm_gfx_100rf.JPG" "$c/fujifilm_gfx_100_ii.JPG"
node tests/perf/gpui-zoom-report.mjs --pan-step "$out/gpui-pan-step.json"
node tests/perf/gpui-perf.mjs rapid 1 "$c/nikon_z50.JPG" "$c/nikon_z50.JPG" \
  "$c/fujifilm_gfx_50s_ii.JPG" "$c/nikon_z50.JPG" "$c/canon_eos_800d.JPG"
node tests/perf/gpui-zoom-report.mjs --rapid "$out/gpui-rapid.json"
)
```

`metalPresentation=true` 时查看 `sessions[].metal[]`。第一份快照在正常租约检查后采集，仍有回调未到才额外等
50 ms 复查一次。复查另列 `late=true` 和实际间隔。原始耗时和缺值保留。
每个选择在 `selections` 中有 `proxyMs` 与 `response`、`focus`、`viewport`。
从本次输入起算 `layerMs`、`submitMs`、`gpuEndMs`、`presentedMs`。
`panOut`、`panBack`、`fit`、`rezoom` 各自重新计时。适屏的底图 `response` 与
预览 `preview` 共用一个起点。连续切图先按点击次序看 `visits`，包括同图重选。
最后一次放大在 `selections`。即使结果在切图后才到，也归到原来的场景。
没有确认呈现的目标保持为空。新版 `missing` 按目标单列达到覆盖的绘制次数
`drawn`、提交次数 `submitted`、尚未回调 `pending` 和返回零 `zero`。
整窗另外记录未提交、重复提交及 GPU 和呈现回调的缺失或零值。
系统时间表示 Metal 报告呈现该画面，无法测量面板发光。
汇总和 `--compare` 仍按 GPUI 回调计算。带探针的会话不可与普通会话混组。

#### GPUI 网格首屏与短暂停留

只查首帧用 `grid`。只查[大目录短暂停留和关闭](research/2026-12-30-browse-pressure.md#closing-a-folder-after-three-seconds)时，
在已构建的 GPUI Release 上运行下列命令，给出一个包含可正常解码照片的目录。

```sh
OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 pnpm gpui:perf grid-exit 1 /absolute/path/to/photos
node tests/perf/preview-work.mjs tests/perf/.reports/gpui-grid-exit.json
```

`grid-exit` 从请求打开目录起定时 3 秒，继续正常分页和预热，不等待全目录排空。
`grid_first_ms` 是首屏帧回调，`grid_exit_ms` 是执行关闭时的实际耗时，可能晚于 3 秒。
用同一条记录的 `grid_page_ms`（界面接收首个有效页）、`grid_render_ms`（首次进入网格绘制探针）、
`grid_frame1_ms`（第一次帧回调）和 `grid_first_ms`（第二次帧回调）定位慢段。
四者均从打开目录请求起算。未接到有效页时不输出页面耗时。
`grid_core_ms` 是 Core 报告的列表处理时间，`grid_resolve_ms`、`grid_enum_ms`、
`grid_attributes_ms` 和 `grid_sort_ms` 沿用目录进度中的整数毫秒计数。
这些计数不覆盖所有阶段，排序也可能发生在快照构建中，不要把计数之和当成首屏时间。
定时器若提前唤醒，按原截止时间继续等待。已到期就立即关闭，不等待在途请求完成。
`pending` 是尚未领取的缩略图回复通道数。关窗后按正常时限等待工作线程退出，
`grid_join_ms` 包括调度关闭任务和等待退出，不含保存配置与退出进程的耗时。
检查首帧、缩略图错误、正常关闭、读取和界面租约。开启预览追踪时另查丢行和未结生产者。
[切目录和关窗时已送达的缩略图](research/2026-12-30-gpui-focus.md#releasing-a-queued-thumbnail-on-folder-exit)通过
`retiring_a_thumbnail_` 和 `reversing_selection_takes` 检查。关窗时的 `pending` 包含仍在执行的请求，
不能换算为已缓存的图片数。仅改报告时可运行 `node --test tests/perf/scroll-report.test.mjs`。测试总工作量和热滚动仍用 `scroll`。

只改[直返原图的取消](research/2026-12-30-gpui-delivery.md#closing-a-grid-of-small-originals)时，先跑
`cargo test --locked --workspace --features oxy-core/contracts --lib -- direct_thumbnail rejected_full_original_ rejected_embedded_full_`。
其中 `direct_thumbnail` 同时覆盖发布前取消，以及关窗时写入投影后事件和订阅回复均未送达。
复查关窗需用预热三秒仍未完成的小图目录，确认 `pending` 大于零。数千张小图会超出追踪容量，
大目录只核对退出结果，另用 100 张不同实拍开启完整追踪。不能通过额外等待或清空注册表消除残留。

`jump` 接受一个目录，依次跳到 45%、末页和 20%，等待可见缩略图齐备，
再等整目录预热并执行热滚动。60 Hz 下另记超过两帧和 50 ms 的间隔。
窗口遮挡会暂停帧回调，各窗口测试应串行。失败的采样另存为 `.json.failed`。
在 `scroll` 和 `jump` 运行约 3 秒和 15 秒时，探针独立于帧回调记录
`progress_ms`、已载入前缀、缩略图数量、摘要游标和翻页状态。
若窗口提前关闭，后续采样不会执行。游标表示已派发范围，检查
`reading` 才能判断最后一批是否已返回。

#### 放大时并行索引和标签扫描

只改[选中图文件读取保护](research/2026-12-30-gpui-foreground.md#reading-a-selected-file-after-a-projection-hit)时，先跑缓存命中和内存载荷两项。
检查真实读取时，再按下面的三组命令将输入改为 `tests/fixtures/cameras/` 下的
`sony_rx0.JPG`、`sony_rx0_ii.JPG`、`canon_eos_800d.JPG`、`fujifilm_gfx_50s_ii.JPG`，
设置 `OXY_GPUI_ZOOM_SCAN_REPEATS=200`。按 `full-4` 的投影命中、资源编号和读取令牌，
核对 `FullReadStarted`、`file_read` 和最后的 `Unpinned`。映射复制量不能代表物理读盘量。
三组各一次只验证进展和退出，其他分组留给里程碑。

```sh
cargo test --locked -p oxy-core --lib -- cached_loupe_file_read encoded_loupe_read
```

仅用于 `quality-check` 构建的 `--perf-zoom --offscreen`。各组均在计时前按顺序复制输入
到独立临时子目录，每个位置各一份，保留扩展名，不复制旁车。请预留全部输入大小的空间。
前台仍从原路径读图。原目录不会注册到资料库。用相同输入和时序分别对照三种负载。

- `control` 只准备文件，不注册目录。
- `index` 在首次选片前派发临时目录注册和索引。与 `control` 比较注册和索引的合计开销。
- `scan` 在同样注册目录后启动手动标签扫描。与 `index` 比较叠加标签扫描的开销。

三组都启动与实窗相同的选中图元数据和普通更新接收任务。
[`sessions[].scan.uiAtZoomEnd`](research/2026-12-30-gpui-foreground.md#counting-ui-delivery-during-a-scan)
在最后一次前台操作结束时记录选中通道接受的修订数 `selected`、取出的更新批次 `batches`，
以及批内的标记 `marks` 和标签变更 `tags`。同一修订可走两条通道，取出后仍可能因过期或不在当前目录而跳过。
不要把各项相加。旧记录缺少该对象时只表示观察了 Core 事件，不能与新记录合并。
`embeddedAtExit` 是扫描进度，不能用它推算界面收到多少变更。验证持续积压用
`zoom_draw_merges_a_ready_focus_batch`。

默认在临时数据目录下准备副本。要[单独改变扫描卷](research/2026-12-30-gpui-foreground.md#placing-the-scan-on-another-volume)，
同时把 `OXY_GPUI_ZOOM_SCAN_PARENT` 设为已有、可信、允许写入测试照片的目录绝对路径。
只移动副本，配置、数据库与缓存位置不变。对照组也会复制。正常退出仅清理本次创建的子目录。
额外的硬链接需要目标卷支持，移动盘初测保留默认的一份即可。

`sessions[].scan.storage.parent` 是 `profile` 或 `custom`。
`profileVolume` 和按前台输入位置排列的 `foregroundVolumes` 各自相对扫描副本记录
`shared`（同卷）、`separate`（异卷）或 `unknown`（未能判定），不输出卷标识和路径。
同一物理设备可以有多个卷，关系相同也不能证明是同一设备。记录介质和挂载条件，分开汇总。
旧报告缺少 `storage` 时仍可单独读取。不同位置关系、父目录类型及新旧记录不可混组。
单改报告时运行 `node --test --test-name-pattern='scan storage|scan UI deliveries|playback and seek' tests/perf/gpui-zoom-report.test.mjs`。

按改动范围只跑需要对照的组。[首张 HIF 复核](research/2026-12-30-gpui-delivery.md#separating-indexing-from-tag-reads)
保留八张不同照片并交换顺序，记录运行前后的压力、磁盘和系统负载。以下两张只用于检查流程。

只查[两次放大之间的播放和定位](research/2026-12-30-gpui-delivery.md#playback-between-two-zooms)时，
给下面的回放命令另设 `OXY_GPUI_ZOOM_VIDEO`，指向时长至少 3.5 秒的本地可定位短片。
可执行文件旁的 `video` 目录须含项目准备的运行时。前两张照片须不同，关闭平移。
这个离屏步骤已在 macOS 验证。每组都等第一张视口清晰且 Full 完成，再打开独立播放器。
第一次看到尺寸并取得时长后定位至 2500 ms。等播放进度严格越过目标且打开至少 350 ms，
通过 Esc 返回同一张照片，接着才选择第二张。单独复核报告可用
`node --test --test-name-pattern='playback and seek' tests/perf/gpui-zoom-report.test.mjs`。

`sessions[].scan.video` 的 `openedMs`、`firstMs`、`seekMs`、`advancedMs`、`closedMs` 与
`zoomMs` 共用起点，可对照目录、索引和标签的事件时间。`zoomMs` 包含播放停留。
`positionMs` 为播放器的媒体时间。`openToFirstMs` 只到首次观测尺寸，
`seekToAdvanceMs` 只到首次观测播放进度超过目标，两者都不能证明画面呈现时间。
带视频和不带视频的报告分开汇总。

扫描较早结束时，可在运行各组前设置 `export OXY_GPUI_ZOOM_SCAN_REPEATS=150`。
默认 1，每张输入可设 1～1024 条后台路径。多出的路径只硬链接到临时副本，
各组的前台照片、操作次数和计时起点保持不变。重复时要求临时卷支持硬链接。
这可以增加索引和标签任务数，不能模拟等量独立照片的物理读取。
分别捕获两个输出流，避免后台解码信息插入放大记录。

```sh
cargo build --release --locked -p oxyviewer-gpui --features quality-check
for mode in control index scan; do
  OXY_GPUI_ZOOM_SCAN="$mode" OXY_GPUI_ATLAS=1 OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 \
    OXY_GPUI_HIF_SHARPEN=0 target/release/oxyviewer-gpui --perf-zoom --offscreen \
    "$PWD/tests/fixtures/cameras/canon_eos_800d.JPG" "$PWD/tests/fixtures/cameras/sony_a7r_iiia.JPG" \
    > "target/zoom-$mode.out" 2> "target/zoom-$mode.err" || exit 1
  cat "target/zoom-$mode.out" "target/zoom-$mode.err" > "target/zoom-$mode.log" || exit 1
  node tests/perf/gpui-zoom-report.mjs "target/zoom-$mode.log" > "target/zoom-$mode.json" || exit 1
done
```

报告按组复算，拒绝混用不同重复次数、扫描模式和普通回放。`sessions[].scan` 从同一起点记录目录树、索引、
内嵌标签读取、扫描完成事件和前台结束时间。仅索引时不填标签相关字段。前台结束后最多再等 60 秒，额外时间计入
`drainMs`，排除在模拟帧间隔外。任务失败、撤销或计数不符均报错。
扫描组的 `embeddedAtExit` 是结束放大时收到的最近一次内嵌标签处理数，可能落后于工作线程。
旧日志缺少此值时不补零。参见[30 张混合实测](research/2026-12-29-browse-admission.md#zoom-with-an-index-and-a-tag-scan)
与[持续扫描 7,680 条路径](research/2026-12-29-browse-admission.md#scanning-through-the-last-zoom)。
复查 [RAW 折返](research/2026-12-30-gpui-return.md#zoom-with-indexing-and-a-tag-scan)可按顺序传入五个位置，设置每个位置 220 条路径。
复查[前台 SSD 或 SMB 与本地扫描并行](research/2026-12-30-gpui-delivery.md#a-local-scan-during-ssd-and-smb-zooms)时，依次打开三张 HIF 和一张本地 JPEG。
四个位置各 200 条后台路径。若 `zoomMs - embeddedMs` 不足 200 ms，首次定期进度可能尚未发布。
保持 800 条路径，把同一序列传入两次，每个位置改为 100 条，单独成对核对。
`embeddedMs` 记录开始读取内嵌标签时收到的首次事件。不要由 `embeddedAtExit=0` 推断扫描一直没有进展。

#### 实窗锁屏与离屏复测

在 macOS 上，`gpui:perf`、`gpui:smoke` 和 WebView 放大、混合浏览及网格或胶片栏滚动场景
会在启动前检查当前控制台的锁屏状态。WebView 性能回放首次显示测试窗口时会请求焦点，
避免[窗口已显示但收不到帧回调](research/2026-12-29-loupe-pan.md#webkit-frame-delivery-on-an-unlocked-console)。
确认锁屏时直接报错，保留已有报告。无法确认时照常运行。

`gpui:perf` 每隔 5 秒检查一次标准输出是否增长，`loop` 的间隔另加设置的停留时间。
仅当整个间隔没有新输出时复查 macOS 控制台。若确认运行中锁屏，结束该次测试进程，
在 `.json.failed` 写入 `displayLocked`、已有采样和启用的追踪，保留上次成功报告。
只在全部轮次和 HEIF 变体成功后一次性替换 `.json`。放大回放和离线报告共用逐张时序校验，
检查目标、离开和归还。每个窗口的追踪完整性和图层顺序仍需用 `--compare` 检查。
中途失败时 `.json.failed` 分开保存场景、清单、`requestedRuns`、此前完整的 `completedSamples`
和本次失败的 `run`（零起算）、`variant`、测量与追踪。`failure` 区分 `timeout`（含 `timeoutMs`）、
驱动收到的 SIGINT 或 SIGTERM、子进程 `signal`、`displayLocked`、`zoom_stall` 和 `invalidReplay` 等。
首次启动前确认锁屏时保留已有文件。相同输出目录只保留最近一次完整批次与最近一次失败，
各次对照请分设 `OXY_GPUI_REPORT_DIR`。不要把失败批次的前几轮计入放行样本。
可用 `node --test tests/perf/gpui-perf.test.mjs tests/perf/zoom-smoke.test.mjs` 检查上述行为，无需打开窗口。
其他实窗命令运行中锁屏仍可能导致超时。

GPUI 实窗放大回放另检查[帧回调中断](research/2026-12-30-gpui-neighbors.md#when-display-callbacks-stop)。
连续 10 秒收不到帧回调，并且窗口不可见或非分页 Full 已交付时，回放主动失败并请求关闭。
`.json.failed` 的 `zoom_stall` 是当时的选片编号，同时保存静默时长、可见性、瓦片数和各计时点是否已到达。
开启 `OXY_PREVIEW_TRACE=1` 时可检查关闭时的追踪。已有完整计时的失败样本同样排除。
窗口可见且 Full 未完成或仍在分页时沿用原超时。正常浏览和离屏测试不启动该计时器。

用 `quality-check` 构建可以在无窗口时复查同一组选择、倍率、覆盖和租约断言。
保持照片顺序，按需重复路径。两条命令分别跑逐张放大往返和 80 ms 连续切图。

```sh
OXY_GPUI_PAN=1 cargo run --locked --release -p oxyviewer-gpui --features quality-check \
  -- --perf-zoom --offscreen path/to/a.JPG path/to/b.JPG
cargo run --locked --release -p oxyviewer-gpui --features quality-check \
  -- --perf-rapid --offscreen path/to/a.JPG path/to/b.JPG
```

在 `--perf-rapid` 后连续传入同一路径两次，可复查重复点选当前胶片。
用 `OXY_GPUI_SLOW_TOUR=1` 等待约 500 ms 再重复，或在该路径前加一张不同照片，
减少窗口启动对 80 ms 间隔的影响。保留原选片时输出 `reselect` 和实际 `after_ms`，
下一次输入以本次点击重新计时，不重复记录首个图层，也不把保留的 Full 标为取消。
`offscreen_finished` 统计输入路径数，原生 `Selected` 统计实际新选择。
窗口短测可用 `pnpm gpui:perf rapid 1 a.JPG a.JPG b.JPG b.JPG a.JPG`。
脚本按顺序检查 `reselect` 和 `leave_ms`，仅相邻同路径可沿用选择编号。
这个序列有五次输入，保留两次在途选择时结束标记为 `smoke complete: 3 previews`。
[这类重复点选](research/2026-12-29-loupe-pan.md#reselecting-the-current-photo)单列，不能混入逐张放大报告。

指定 `OXY_GPUI_PAN=step` 可离屏复查大图横移、折返和适屏回收。
指定 `OXY_GPUI_SLOW_TOUR=1` 将快速切图间隔改为 500 ms。每条 `offscreen`
记录一次采样。近期像素和邻图分别记入 `recent` 和 `neighbors`。
应用保留的可画像素按 `photo`、`interim`、`tiles`、`grid` 的顺序对图像 ID 去重，以字节计。
`interim` 单列临时相机预览，不能算作稳定适屏预览或原图细节。
这些值不含解码临时分配、在途传输或 GPU 纹理。核对 `offscreen_finished`
的选择总数和两种租约。此模式使用隔离配置、模拟帧和真实工作线程，
没有真实窗口的事件订阅和刷新节奏。不要把这些耗时混入窗口预算。

#### WebView 切目录与回收

WebView 的 `folder-switch` 通过常规打开入口切换目录。每次检查新目录的
首个缩略图 URL 已在可画节点上，并记录 `folder-switch:ready`。最后一个目录
等待所有缩略图就绪，在 5 秒发布保护期和心跳结束后检查租约，最多等 11 秒。
该检查不测合成器呈现或独立 WebView 进程的内存。

`zoom:input`、`zoom:viewport` 和目录探针中的 `browserImages` 记录通用图片
缓存的条目数与逻辑 RGBA 字节。整目录缩略图单独计数。在
`folder-thumbnails:warmed`、`folder-switch:ready` 及对应的结束事件中，
`encodedBytes` 是保留的 Blob 字节，`decodedBytes` 按宽 × 高 × 4 估算。
切目录时 `retiringUrls` 和 `retiringBytes` 单列已断开、待撤销的地址数和编码字节。
`thumbnail:retired` 记录入队后的积压，`thumbnail:revoke-slice` 记录分批撤销数量、
耗时和剩余字节。最终检查还要求排空旧地址。只改回收时可先运行
`pnpm --dir apps/desktop exec vitest run src/lib/cache/folderThumbnailCache.test.tsx -t 'large folder|queued Blob|tiny pending'`。

`unavailable` 检查加载状态、固有尺寸和 URL。浏览器仍可自行回收解码面，
这些数值不能证明页面占用了等量物理内存。读取注入的
`window.__oxyPerfInspect()` 时，目录统计位于 `retained`，会遍历保留项。

`OXY_GPUI_LOOP_DWELL_MS=2000 pnpm gpui:perf loop 75 <12 个路径>`
在每次 Full 后额外停留两秒。loop 使用 smoke 模式，关闭推测性邻图。
macOS 非 loop 记录独立进程的 user、kernel、wall 秒数和峰值 RSS。

Windows 上另跑一次带采样的回放。使用与普通回放相同的 Release 程序和照片顺序，
报告目录单独指定。以下环境变量仅在子进程中生效。

```powershell
node --test tests/perf/gpui-windows.test.mjs
powershell.exe -NoProfile -Command {
    $env:OXY_GPUI_WINDOWS_RESOURCES = '1'
    $env:OXY_GPUI_LOOP_DWELL_MS = '2000'
    $env:OXY_GPUI_REPORT_DIR = Join-Path $env:TEMP ("oxy-gpui-" + [guid]::NewGuid())
    pnpm gpui:perf loop 2 tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
    exit $LASTEXITCODE
}
```

每轮由一个独立 PowerShell 进程观察目标 PID。退出后 `seconds` 记录墙钟、用户态和内核态秒数。
`resident` 每条记录含工作集 `bytes`、当时系统报告的历史峰值 `peakWorkingSet`
与累计 CPU 秒数。`sampledPeakRss` 只取已采到的工作集最大值。`delivered` 是收到样本时
驱动已读到的 Full 行数。按 `elapsedMs` 检查实际间隔，不能假定等距采样。
`gpu` 按适配器实例分别记录 `dedicatedBytes` 和 `sharedBytes`，不与工作集相加。
GPU 查询串行执行，每次结束后至少间隔一秒。短回放可能早于查询结束。
无计数器、进程提前退出或无法启动观察进程时，缺失值记为 `null`，无样本的序列为空。
诊断开销会影响计时，正式帧延迟对照关闭该开关。

`OXY_PREVIEW_TRACE=1` 单独开启一次追踪回放，Core 最多记录 16,384 条事件。
用 requestId 和 job 关联入队、合并、实际生产和取消尾时，先检查 dropped。
GPUI 报告含 trace 和邻图预算、解码数据，WebView 原生事件在 stderr 日志。
若 GPUI 退出超时，`.json.failed` 中的追踪可包含 `event=shutdown_timeout`。
这是截止时刻的快照。没有返回事件的请求仍可能在执行，不能按零耗时处理。
Core 时间以自身起点为准。报告仍含宿主路径，分享前须脱敏。

可用 `node tests/perf/preview-work.mjs <报告或日志路径> ...` 离线汇总。
支持 GPUI 的 JSON 和 `.json.failed`，以及 WebView 每个进程的 stderr。
每次运行输出一行 JSON。先核对 `dropped`、`ambiguous`、`unmatchedEnds`
和 `openAtSnapshot`。缺少末尾计数时 `dropped` 为 null。

- 同时设 `OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1` 可在短回放中记录
  共享注册表的原生持有、读取、归还和续租。仍使用同一份 16,384 行预算。
  用 `serial` 对照同一进程的 `media_return`、`end`、`hit` 和 `lease`。
  同一工作再次命中时可能已换资源编号。`leases.linkedResources` 按编号去重。
  `publications` 与 `reads` 统计注册和读取的次数，`openPins` 是尚未观察到归还的持有数，
  `unmatchedEnds` 单列没有对应起点的归还。两者都不能替代退出时的注册表检查。
  `released` 统计最后一次显式归还后未再观察到续租的资源数。
  新记录区分 UI 续租 `Renewed` 与再次交付的宽限期 `Refreshed`。
  两者都会使旧归还时间失效。旧日志无法排除宽限期被延长的情形。
  `readTailAfterReleaseUs` 取每个资源跨越该次归还的读取中最晚结束的正尾时。
  记录点在注册表解锁后，同微秒按记录顺序复算，不能推断系统实际回收时刻。
  未开启、日志截断或丢行时 `leases` 为 null。[混合回放](research/2026-12-29-grid-work.md#following-native-pins-after-ui-release)
  可用 `node --test tests/perf/preview-work.test.mjs` 检查复算逻辑。
  `leases.cacheWrites` 按资源编号统计异步缓存发布。成功的 `completed` 只累计写入或复制
  图像数据的逻辑 `bytes`，已有编码文件直接复用记 0。分阶段交付的原生文件按
  缓存副本的复制长度计，文件系统可能共享数据块。清单、租约、原生临时输出、
  另存的 HEIF 会话和失败前的部分写入不在此数内。写入失败和队列反压跳过分别计入
  `failed` 和 `skipped`。写入完成后注册表仍可能切换失败。未看到任何结果时
  `cacheWrites` 为 null，仅见失败或跳过时 `bytes` 为 null。快照不会等待后台写入。
- [分卷观察](research/2026-12-29-gpui-handoff.md#where-reads-and-queueing-occur)用同一份日志的
  `storage.volumes`。卷号只在本进程内可比，缺失为 null，不能按编号推断介质。
  普通任务的 `queueWaitUs` 从入队到启动，按照片来源卷归组。
  `peakQueued` 是已启动任务这些时间段的最大重叠数，只反映积压下界。
  命中、加入、未启动的取消和原生 HEIF 会话不计入。
  同时开启租约跟踪时，`file_read` 按实际提供文件的卷归组，本地缓存可能另占一行。
  `mapped` 和 `stream` 分列映射与流式路径，`elapsedUs` 计容量预留后打开并复制完整文件的时间，
  不含最后的来源复核。每次读取单独计数，`bytes` 只累加完整复制的逻辑长度。
  取消和错误各列次数。[取消前的复制量](research/2026-12-29-gpui-handoff.md#cancelled-file-reads)
  用 `copied_bytes` 记录，原始行的 `bytes` 仍是预约长度。只有同卷同模式的取消记录都提供复制量，
  才另列 `cancelledBytes`。这两项都不能推算物理磁盘读取量。
  内存编码、内部直接缓存读取及解码器自己的文件访问不在此列。
  旧日志、丢事件或配对异常时不要推断卷级积压。可单跑 `node --test tests/perf/preview-work.test.mjs`。
- `heifSessions` 按请求标识关联已启动的 HEIF 瓦片会话。可用
  `node --test tests/perf/preview-work.test.mjs` 单独验证复算。原生端记录每次
  `heif_attempt`、首块发布和全部发布。多次尝试时不推断是哪次产生首块。
  `decodeMs` 和 `publishMs` 来自后端，可能包含首块之后的工作。
  GPUI 另记录选图、首个主图底图、放大、首块合并、焦点与视口帧回调和整图合并。
  首块不保证覆盖焦点。`completeToFullMergeMs` 从后端发布完成算起，不含缓存落盘。
  `cancelled` 表示工作线程收到取消，可能发生在已交付整图后的缓存处理期间。
  丢行时不关联，缺少端点时对应间隔为 null。不能用 WebView 的前端时钟补算。
- 已启动人物分析时，另设 `OXY_ANALYSIS_TIMING=1`。GPUI 开启预览追踪时也会
  保存 `analysis_timing` 行，WebView 可直接复算 stderr。`peopleAnalysisMs`
  单列前台让行等待 `prepare_admission`、领取、推理、保存和三个阶段间等待的毫秒分布。领取和接收含最后一次空结果，
  不能从样本数推算完成照片数。只有分析日志时仅输出该字段。
  分析没有共享的预览作业编号，不把 JPEG 解码耗时按时间相近归给分析。
- 按初始请求分组。优先读 HEIF 目的及 GPUI 请求标识，其余用入口的
  资源等级与优先级推断。目录预热只统计 Thumbnail 的 Preload。
  同一匿名标识多次出现时，无法关联的工作归入 unknown。
- GPUI 单图首个选片至最后离开达到 3 秒时，`loupeWork.first3s` 和 `throughDrain` 比较
  [同一份追踪的前段和全程](research/2026-12-30-browse-pressure.md#work-in-the-first-three-seconds)。
  [选片持续不足 3 秒](research/2026-12-30-gpui-hlg.md#completed-runs-under-three-seconds)时，
  报告 `loupeWork.selectionSpanUs` 和 `throughDrain`，不输出 `first3s`。即使收尾超过 3 秒也不补足选片时间。
  `spanUs` 从首次选中算到区间结束，全程延伸到末次离开和最后一个已启动生产者返回两者中较晚者。
  `workerUs` 累加区间内各工作线程的占用，包含等待。并行时可超过墙钟时间。
  [`busyUs` 和 `parallelUs`](research/2026-12-30-gpui-warm.md#overlapping-workers-during-the-last-zoom)分别累计至少一个、
  至少两个生产者在途的经过时间。后者包含在前者内，三个线程同时工作一毫秒各项也只计一毫秒。
  二者包含等待，不能当作 CPU 时间。旧窗口报告可直接复算。
  `cancelledWorkerUs` 是其中最终取消的任务在区间内的占用，含取消前的工作。
  `completed` 是返回数，`inFlight` 是区间结束时仍在工作的数量，不含排队任务。
  这不等于 3 秒切目录或关闭的成本。丢行、缺失起止、重复编号、关闭超时和未排空时省略。
- `requests` 统计消费者，`joins` 统计加入在途工作的次数，`hits` 统计命中。
  按消费者区分加入运行中的 `activeJoins` 和加入排队中的 `pendingJoins`。
  `starts` 只统计生产实际开始，包含 `sessions` 个原生 Full 会话。
  同一次 HEIF 转用缓存产物走普通队列时只记一个请求。
- `startPriorities` 统计生产实际开始时的优先级，保留初始请求分组。
  例如可见缩略图被选中后提级，仍归在 visible，启动时计入 Loupe。
  `queueWaitUs` 从锁内入队计到开始，包含日志提供时间的原生会话和后续取消的工作。
  `mediaCallUs` 从普通生产开始计到首次 `media_return`，包括准入等待，
  不含后续升级。缺少优先级或时间戳时对应统计为空。
- `media_return` 在同一原生时钟记录首次观测到的来源访问 `source_us` 和解码入口
  `decode_us`。普通预览工作线程开始到两者的间隔分别为 `startToSourceUs` 和
  `startToDecodeUs`。两点均在本次调用内且顺序有效才计入 `sourceToDecodeUs`。
  若首次调用返回临时图且尚未开始解码，升级结束时再检查同一令牌的 `first_decode_us`。
  `interimToDecodeUs` 单列首次媒体返回到首次解码入口的间隔。计入切换和等待，
  不等于显影时间。两次调用都没有解码、首次调用已解码或旧记录无此字段时不计。
  间隔包含头部检查、候选选择和等待许可等工作，不能当作磁盘读取耗时。
  来源访问包括复用映射与读取尺寸。解码入口覆盖缩略图 JPEG 转换、普通栅格转换、
  RAW 显影和 HDR、HEIF 预览与转码，记录的是首次尝试。直接交付原图或机内 JPEG、
  从缓存派生以及未布点的后端可能缺少一项或两项。独立 HEIF 会话另计。
  大幅 TIFF、HSP 也记录打开源映射的时刻。直接读取未压缩 RGB 条带时没有原生解码入口。
- [大幅 TIFF 写到一半取消](research/2026-12-30-gpui-neighbors.md#stopping-a-partial-tiff-write)时，
  `groups.neighbor.tiffPartialWrites` 按最初入队的预读任务统计作业数 `jobs`、累计写入的
  `bytes` 和底层写调用的累计耗时 `us`。其他优先级看各自分组。共享生产按作业计一次。
  统计包括取消前已经写入的内容。未生成暂存文件、任务无法关联或追踪丢行时不补零。
  成功发布的写入另见 `producer.tiffWrites`。
  [快速选片对照](research/2026-12-30-gpui-neighbors.md#one-hundred-rapid-selections)复用两份
  `gpui-rapid.json`。用 `preview-work.mjs` 查 `groups.selected.tiffPartialWrites`，
  再用 `gpui-zoom-report.mjs --compare --rapid` 对照末张放大。确认所有 Full 请求都直接读条带后，
  才能将暂存 PNG 写入记为零。
- macOS 邻图取消或[显影期间切走再折返](research/2026-12-30-gpui-return.md#three-pairs-at-100-percent)后，
  选中请求接手成品且发布成功时，结束事件带原任务号。原任务可能也是选中图。
  [RAW 显影](research/2026-12-29-native-browse.md#tracing-reused-development)用
  `reused_raw_job`，核对升级时的首次解码。[HSP 原图](research/2026-12-30-gpui-hlg.md#identifying-the-original-hsp-decoder)用
  `reused_hsp_job`，核对首次媒体调用中取得写锁并开始转码的时刻。
  在同一进程中核对原任务取消、当前 Full 被接受和发布编号匹配后，
  GPUI 时间线的 `full.reusedRawJob` 或 `full.reusedHspJob` 指向原生产者。
  保留原生产者的占用和取消尾时，接收者不多计一次解码。WebView 还要匹配终态视口
  才将原任务计入已显示的邻图。两种编号同时出现或都缺失时，不根据文件名或重叠时间推断。
- `mediaOutcomes` 按首次媒体调用和源版本复核的结果分类。成功记为 `ok`，
  失败只记录固定类别，不写入路径或后端错误文本。多次尝试取末次失败类别。
  `workerResults` 区分普通工作线程结束时接受或拒绝的结果，独立统计取消。
  接受可能包含 Interim，不代表已显示或已达到原始细节。两项均按生产者计数，
  不计独立 HEIF 会话。旧报告没有结果时为 null，不从缺失的解码时间推断失败。
- `slowestThumbnailWorker` 取当前进程已结束的缩略图生产中占用 Core 工作线程
  最久的一次。用数字作业号 `job` 在原日志中查找，检查来源、启动优先级、排队、
  媒体调用、准入和取消。耗时区间会重叠，不要相加。`workerUs` 不含开始前的
  排队和结束后的 UI 交付，不能据此推算 GPUI 四个槽位的全部占用时间。
- 按生产发起者统计以下分布，缺样本时为 null。`workerUs` 从开始到结束，
  包含 HEIF 会话和取消尾时，按经过的微秒计，不能用作 CPU 时间。
  `consumersAtEnd` 是普通任务结束时剩余的订阅数，含零值，不能据此推断实际显示次数。
  `decodeMs` 和 `decodeGateWaitMs` 取自 `media_return` 的解码和准入等待诊断，
  不含后续的 Interim 升级。
- `peak` 是追踪顺序中同时在执行的生产任务峰值。`tailsUs` 是已返回任务
  从取消到结束的微秒数，包含关闭时取消的末次选择。`readBytes` 只求和有记录的
  `readSamples`，没有样本时为 null。字节数不含独立分析任务，也不代表物理磁盘流量。
- `fullWaits` 只统计最初由选中项发起、已开始且开始时仍有效的 Full 生产。
  普通产物与 HEIF 会话共用 `slots` 个工作线程。入队时刻在解锁前采样，
  允许工作线程先写开始日志。`queuedUs` 从入队算到工作线程的开始记录。
  `saturatedUs` 仅累计这段时间内所有槽位都在处理已取消 Full 的区间，
  含零值。`affected` 是出现这种等待的次数。`cancelledBeforeStart` 单列
  在工作线程记录开始前就已取消的任务。未启动、命中和加入已有任务的请求
  不产生等待样本。快照中仍在执行的 Full 缺少最终取消时刻，只统计最早一条
  未结束 Full 开始前的等待，排除的选中项启动次数记入 `censored`。
  未结束的缩略图使用另一组线程。旧格式、丢行、关联冲突或没有 Full
  开始事件时 `fullWaits` 为 null。
  该交集不含入队前的文件检查，也不能用来预测移除旧任务后的端到端收益。

窗口会被遮挡时可另跑 GPUI 服务层的 30 分钟循环。准备 12 张无需区域
加载的普通相机 JPG，使用绝对目录。每次检查预览、元数据、缩略图和
Full 瓦片覆盖，持有 CPU 瓦片 3 秒，结束检查租约与工作线程。
该测试未创建 GPU 纹理。可用 `OXY_GPUI_SOAK_SECONDS` 调整时长，
至少完成一轮。

```sh
OXY_GPUI_SOAK_DIR=/absolute/path/to/photos cargo test --release --locked \
  -p oxyviewer-gpui --bin oxyviewer-gpui repeated_camera_delivery_drains_after_soak \
  -- --ignored --nocapture --test-threads=1
```

`OXY_GPUI_SOAK_DWELL_MS` 调整每次交付后的停留时间，默认 3000。
设 `OXY_GPUI_SOAK_SECONDS=0` 只跑一轮 12 张。另设
`OXY_GPUI_SOAK_SCAN_DIR` 指向独立、非空的测试目录，可在临时配置里
同时启动该目录的索引和标签扫描。选用支持读取标签的有效照片。
不设置这个变量即可跑相同前台序列的空载对照。

`ready_ms` 包括预览、详情、缩略图和 Full 的 CPU 交付，不能代替窗口放大时延。
`tag_steps` 是当前扫描阶段的计数，进入读取内嵌标签阶段时会重新计数。
`indexing` 表示索引队列仍有待处理或活动项。获取不到新快照时跳过该样本。
最后一次交付后另等最多 60 秒检查扫描和索引排空，应用关闭仍使用 3 秒上限。

只改手动标签扫描让行时，先验证[持续前台读取](research/2026-12-29-grid-work.md#manual-tag-scanning-during-continuous-browsing)、
暂停、取消、关闭和自动预热。短测在临时目录中保持前台占用，要求两轮扫描都完成。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib -- manual_tag_scan_yields paused_scan_resumes cancelling_a_deferred_warm
```

### GPUI 跨页选择与切目录

仅改邻图取消和交接时，先跑[预读开关短测](research/2026-12-29-grid-work.md#stopping-prefetch-with-a-selected-consumer)。
有实拍 `DSC00529.ARW` 时可追加 `next_camera_full_consumes_predecoded_pixels --include-ignored`。

```sh
cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- resetting_prefetch jpeg_decode_handoff only_matching_jpeg_full grid_selection_invalidates_pending_fit
```

只查缩略图可画到下一帧之间打开独立视频的情况，可复用质量构建的测试功能。
用临时 JPEG 和空窗口推进帧回调。视频覆盖时不得新启动隐藏照片的 Full。
按 Escape 后保留倍率，重新绘制时只提交一次。此项无需视频解码。

```sh
cargo test --locked --workspace --features oxy-core/contracts,oxyviewer-gpui/quality-check \
  --lib --bin oxyviewer-gpui -- video_between_thumbnail_and_full
```

若涉及已启动的 Full，给下方质量检查增加 `OXY_GPUI_VIDEO_FIXTURE`，传入本地可播放的短片路径，
并按视频短测指定 `OXY_VIDEO_RUNTIME`。检查在 HIF 回复前启动播放，等待选中详情和 Full，
退出后核对选片代次、首块瓦片和两批延后的邻图工作。没有视频夹具时跳过这一段。

默认质量检查在 20 项胶片栏里显式启动实拍 ARW 的 Full，先派发纵向滚轮、
横向像素滚动和折返，再等待接收完成。核对选择、倍率、Full 起始时间和最终瓦片。
这一项无需额外目录夹具。只改最后缺页定位时，可单独运行
`cargo test --locked --workspace --features oxy-core/contracts --lib --bin oxyviewer-gpui -- pinned_last_page_does_not_finish`。

只改切目录、缩略图取消或租约交接时，先复用 WebView runner 的 `folder-switch` 夹具。
已有开启 `quality-check` 的 Release 构建时可[单独检查目录切换](research/2026-12-29-gpui-window.md#a-short-folder-switch-check)。

```sh
OXY_GPUI_JUMP=switch target/release/oxyviewer-gpui --perf-scroll --offscreen \
  tests/perf/generated/folder-switch
```

检查从根目录开始，输出 21 个 `folder_step`，结束时应有
`offscreen_finished=20 leases=0 reads=0`。此模式不执行普通滚动或跨页场景。
第 0 步是初始化。其余各步比较发出打开请求时的 `at_open` 和实际清理前的 `captured`。
`clear_us` 只计同步清理，不含采集弱引用。`retired_peak` 统计清理返回后仍有强引用的
旧目录图片，包含更早的目录。`retired` 在新目录首张或整批到达时复核。两者不代表 GPU 字节。
里程碑检查再生成 `folder-open-100k` 和 `folder-switch` 两个场景的夹具，运行

```sh
OXY_GPUI_PAGING_FIXTURE="$PWD/tests/perf/generated/folder-open-100k-100000" \
OXY_GPUI_SWITCH_FIXTURE="$PWD/tests/perf/generated/folder-switch" pnpm gpui:quality
```

跨页检查从索引 127 开始 Shift 选择，核对筛选和清除筛选后的文件顺序。
第二个变量开启连续切换 20 个目录的检查。奇数次切换等首图，偶数次等 96 张
缩略图全部到达。逐项核对已交付缩略图的目录和颜色，最后检查旧图强引用与
读租约、UI 租约归零。`first_ms` 截止到首张缩略图进入网格，未计入屏幕呈现。
`retired` 只统计仍有强引用的旧图，不能反映 GPU 驱动实际回收的字节数。

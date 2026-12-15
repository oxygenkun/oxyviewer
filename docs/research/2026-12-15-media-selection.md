# 多格式选图与原图复用

2026-12-15，Apple Silicon Mac，Release，独立应用数据和缓存目录。保留系统和 NAS 缓存。
每次选择同一路径、同一文件版本时，`media_opens` 记录共享读取层成功打开原图内容的次数。
计数不包含文件状态检查、独立 XMP、缓存产物、Windows WIC 或外部 FFmpeg 进程。
内存映射的缺页仍可能带来多次磁盘或网络读取。

## 选图结果

两轮 GPUI 预览和一轮 Tauri WebView 测试共 18 次选择，全部为一次打开。
下表单位为毫秒。GPUI 的首张图片包含启动开销。两端样本路径和计时点不同，
数据只用于复核本次运行，不适合用来比较两端速度或估计尾延迟。

| 格式 | GPUI 详情，两轮 | Tauri 详情 | Tauri 首次大图加载 |
| --- | ---: | ---: | ---: |
| JPEG | 128.22 / 55.87 | 22 | 93 |
| PNG | 4.39 / 4.09 | 23 | 93 |
| TIFF | 4.29 / 4.87 | 21 | 124 |
| WebP | 4.58 / 5.40 | 17 | 68 |
| Sony HIF | 7.25 / 7.10 | 17 | 62 |
| Sony ARW | 34.55 / 20.41 | 14 | 128 |

## 复测方法

- 普通图片使用性能套件的 1600 × 1200 合成 JPEG 和对应 PNG、TIFF、WebP。
  HIF 使用 `DSC00449.HIF`。GPUI 预览的 ARW 为 SMB 上 43,663,360 字节、无相邻 XMP 的
  [同一张照片](2026-12-15-gpui-raw-inspector.md)。其他 ARW 测试使用本地 `DSC00529.ARW`。
- `pnpm gpui:perf preview 2` 后按表格顺序传入六张图片，读取 `details_ms` 和
  `media_opens`。用本地文件同序运行 `pnpm gpui:perf loop 2`，同一进程交付 12 次全尺寸图像，
  单次打开次数最多为一，退出时租约和未结束的读取任务均为零。
- `pnpm perf:e2e --config <config>` 使用六个独立的单文件场景，启用 `coldCache`、`enterLoupe`，
  同时等待 `metadata:details` 和 `image:loaded`，HIF 另等 `heif:first-tile-painted`。
  两个时间均从 `harness:select` 算起。由各报告的 `.stderr.log` 核对打开次数。
  六个场景均满足 800 ms 的冷预览预算。上述标记不代表屏幕实际显示时间。
- 显式运行 `writes_raw_backend_comparison_artifacts`，用同一个本地 ARW 检查
  Core Image、ImageIO、LibRaw 的 512 px、4096 px 和原尺寸输出。

## HIF 全尺寸复验

首次测试中，锐化场景有一次在详情和小图返回后超时，当时另一个 Release 构建仍在运行。
采样时主线程正在等待事件，未能确定原因。单独复跑成功。构建结束后执行
`pnpm gpui:perf heif 3 tests/fixtures/DSC00449.HIF`，普通和锐化各三轮均通过。
每轮首次通过 ImageIO 返回分块，第二次读取缓存图，12 次选择的共享输入打开次数均为一。

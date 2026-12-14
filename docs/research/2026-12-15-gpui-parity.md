# GPUI 桌面行为核对与复测

2026-12-15，macOS 27.0.1，arm64，Metal。详见[逐模块核对表](../tasks/gpui-parity.md)。按用户要求跳过人物模块。工作区包含既有 GPUI 重构，测量针对本地工作区。未在 Windows、Linux 或多台物理显示器上复测。

## 自动化回归

| 范围 | 本次结果 |
| --- | --- |
| Tauri 前端 | `pnpm check`、`pnpm test`、`pnpm build` 通过。91 个文件共 533 项测试，构建仍有大于 500 kB 的分块提示。 |
| Rust 工作区 | `cargo test --locked --workspace --features oxy-core/contracts` 通过 899 项，默认忽略 28 项。其中 GPUI 通过 48 项，忽略 3 项相机测试。 |
| GPUI Release | 使用 DSC00529.ARW 内嵌 JPEG 和仓库相机样片重跑含忽略项的 GPUI 套件，51 项全部通过。与上一行有重叠。 |
| 静态检查 | 格式、Clippy、依赖检查和 `git diff --check` 通过。ts-rs 仍报告无法解析部分 serde 属性。 |
| Kit 与 Metal | 26 个离屏场景及紧凑菜单共保存 27 张图。检查了空目录词表、组合输入、方向键选标签、两次退格、导航小窗拖动、照片和单张标签撤销。撤销场景使用临时路径，未对用户文件执行删除。 |
| 像素检查 | 36 次图像回读和 4 组分块覆盖检查均报告 0 个不匹配像素。另测 HIF 两条显示路径，RGB 平均绝对误差为 0.899、0.738、1.028，最大值为 18、10、26，按 8 位通道计。 |

在已还原仓库相机样片和本地性能目录后，可按以下顺序复测。质量检查使用单独的构建特性，运行性能探针前重新生成普通 Release。

```sh
pnpm native:prepare
pnpm deps:check
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --features oxy-core/contracts,oxyviewer-gpui/quality-check -- -D warnings
cargo test --locked --workspace --features oxy-core/contracts
samples=$(mktemp -d)
exiftool -b -JpgFromRaw tests/fixtures/DSC00529.ARW > "$samples/camera.jpg"
OXY_CAMERA_JPEG="$samples/camera.jpg" cargo test --locked --release -p oxyviewer-gpui -- --include-ignored
OXY_GPUI_SNAPSHOTS="$samples" pnpm gpui:quality
pnpm gpui:build
pnpm gpui:perf grid 10 tests/perf/generated/folder-open-100k-100000
pnpm gpui:perf scroll 3 tests/perf/generated/resource-stress-small-grid-600
pnpm gpui:smoke tests/fixtures/DSC00529.ARW tests/fixtures/DSC00449.HIF
```

## 普通 Release 窗口

各次启动使用隔离的应用配置，保留系统文件缓存。记录的是窗口帧回调，无法由此推算物理显示器的呈现延迟。各轮均正常关闭，脚本检查 Core 停止信号。

| 场景 | 结果 | 与[性能预算](../PERFORMANCE.md)的关系 |
| --- | --- | --- |
| 十万文件，首批 128 项 | 最终构建 10 轮中位数 177.04 ms。首轮 323.87 ms，余下 9 轮 163.76–183.31 ms。进程峰值 RSS 最大 228.22 MiB。 | 9 轮在 300 ms 以内，首轮超出。 |
| 600 张预热滚动 | 3 轮各移动 100 次。帧回调间隔 P95 为 16.73、16.71、16.71 ms，最大 16.96 ms。每轮保留 600 张，重复请求和错误均为 0。 | 帧回调不能直接证明主线程各任务的时长。 |
| 600 项已加载数据筛选 | 3 轮 P95 为 77.04、74.67、74.96 µs，最大 107.96 µs。 | 只计筛选条件执行，未计后台元数据补齐或重新绘制。 |
| DSC00529.ARW、DSC00449.HIF | 预览回调分别为 468.11、517.57 ms。两张元数据均返回，退出时 UI 租约和活动读取均为 0。 | 本轮两个回调均低于 800 ms。未测热缓存 150 ms 目标。 |

最终构建的首屏原始值按顺序为 323.87、173.76、173.80、180.04、174.03、173.19、183.31、183.02、181.69、163.76 ms。较早一次单测为 642.65 ms，上一组 10 轮的首轮为 640.92 ms，中位数为 172.05 ms。[前一日记录](2026-12-14-gpui-quality.md)也出现过首轮超时。仅凭这些回调不能确定原因，首屏预算仍需跟踪。

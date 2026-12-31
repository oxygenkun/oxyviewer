# Research and Verification Records

This directory contains dated experiments, measurements, diagnoses, and local
qualification evidence. Reports state their fixture, platform, cache, and
measurement limits; they do not define current product behavior by themselves.

- [2026-12-31 GPUI filtered selections, last mark delivery and Full tile release](2026-12-31-gpui-revisions.md)
- [2026-12-30 GPUI burst pages, interrupted comparisons and saved zoom pairs](2026-12-30-gpui-browse-checks.md)
- [2026-12-30 Windows camera HDR strategy comparison](2026-12-30-windows-hdr-strategies.md)
- [2026-12-30 Windows GPU paths for camera HDR](2026-12-30-windows-hdr-gpu.md)
- [2026-12-30 Windows browsing and zoom checks](2026-12-30-windows-browse.md)
- [2026-12-30 macOS and Windows browsing paths](2026-12-30-browse-platforms.md)
- [2026-12-30 GPUI focus coverage during zoom](2026-12-30-gpui-focus.md)
- [2026-12-30 GPUI browsing with background work in progress](2026-12-30-gpui-foreground.md)
- [2026-12-30 GPUI zoom callbacks and pending updates](2026-12-30-gpui-delivery.md)
- [2026-12-30 Returning to a RAW during development in GPUI](2026-12-30-gpui-return.md)
- [2026-12-30 GPUI thumbnail admission and Full priority](2026-12-30-gpui-admission.md)
- [2026-12-30 GPUI filmstrip priority and Panasonic HLG zoom](2026-12-30-gpui-hlg.md)
- [2026-12-30 GPUI first frames and thumbnail work](2026-12-30-gpui-warm.md)
- [2026-12-30 Browsing during zoom and playback](2026-12-30-browse-pressure.md)
- [2026-12-30 GPUI memory and TIFF zoom](2026-12-30-gpui-neighbors.md)
- [2026-12-30 GPUI switching away from a photo](2026-12-30-gpui-cancel.md)
- [2026-12-30 GPUI zoom on a prepared JPEG](2026-12-30-gpui-tiles.md)
- [2026-12-29 GPUI zoom before the first photo and cancellation during a switch](2026-12-29-gpui-fit-input.md)
- [2026-12-29 GPUI zoom during a selection change or memory pressure](2026-12-29-gpui-pressure.md)
- [2026-12-29 Background work during GPUI browsing](2026-12-29-browse-admission.md)
- [2026-12-29 GPUI Full delivery and summary reads](2026-12-29-gpui-stages.md)
- [2026-12-29 Native browsing under foreground load](2026-12-29-native-browse.md)
- [2026-12-29 GPUI delivery and cancellation](2026-12-29-gpui-handoff.md)
- [2026-12-29 GPUI first window and batch updates](2026-12-29-gpui-window.md)
  measures when a selected thumbnail reaches the first available draw
  and when zoom detail reaches the viewport.
- [2026-12-29 HEIF tile delivery](2026-12-29-heif-delivery.md)
  separates native decoding, first detail and Full merge in GPUI, and
  compares queue capacity under the same pixel byte limit.
- [2026-12-29 Large selections and filtered warming](2026-12-29-grid-work.md)
  records WebView schedule sizes, partial cache hits, reversals under
  bridge backpressure, trailing grid subscriptions and warmer leases,
  overlapping metadata requests,
  decoded folder retention, lease cleanup,
  GPUI viewport jumps, interrupted paging, capacity while awaiting a page,
  filtered refreshes, scroll position samples from both hosts,
  JPEG rotation and tile memory,
  Nikon MPF thumbnail validation, preview queue waits, explicit JPEG zoom
  during fitted preview conversion, direct rotation into native tiles
  and short regression checks.
- [2026-12-29 Loupe input and thumbnail leases](2026-12-29-loupe-pan.md)
  covers fractional pan limits, shared thumbnail transfers, occupied Full
  workers, late requests after a directory change, GPUI and WebView input
  before the first frame, RAW thumbnail derivation, navigator reuse, HEIF
  coverage checks, the rejected WebKit bitmap transfer, resource restoration,
  single-root indexing under mixed load, relative zoom across rounded previews,
  neighbor retention and eviction, scrolling a large selection, cache
  maintenance admission, sharing a JPEG original during GPUI zoom, temporary
  GFX previews and decoding narrow JPEG windows from restart intervals.
- [2026-12-28 selection and paging](2026-12-28-browse-work.md) covers
  shared neighbor cases, foreground delivery costs, cancelled Full workers,
  WebView image ownership, zoom response and background progress.
- [2026-12-28 ImageIO cancellation and pixel ownership](2026-12-28-imageio-cancellation.md)
  measures native work after selection changes and memory during HDR conversion.
- [2026-12-28 browse and zoom replay](2026-12-28-browse-zoom.md) compares
  Full admission, early pixel zoom, folder warming and GPUI delivery trials.
- [2026-12-22 snapshot paging and desktop workers](2026-12-22-snapshot-paging.md)
  compares repeated page reads, cold directory enumeration, first-page timing, HIF scrolling and shutdown.
- [2026-12-22 in-process video](2026-12-22-in-process-video.md) covers libmpv
  0.42.0, macOS playback and seeking, Linux EGL and Windows verification limits.
- [2026-12-20 macOS video Loupe](2026-12-20-video-loupe.md) covers IOSurface
  delivery, SDR tone mapping, the two desktop windows and release checks.
- [2026-12-19 native video](2026-12-19-native-video.md) covers content probing,
  hardware fallback, full-size frame delivery, HDR and GPU options.
- [2026-12-19 libmpv playback](2026-12-19-video-probe.md) records the macOS
  helper measurements, window checks and remaining distribution work.
- [2026-12-15 GPUI and Tauri HEIF delivery](2026-12-15-gpui-heif.md) measures concurrent base and full delivery, Metal display sharpening, and cold and warm window latency.
- [2026-12-15 GPUI navigation and inspector preloading](2026-12-15-gpui-navigation.md)
  compares folder and selection latency with local camera fixtures.
- [2026-12-15 GPUI desktop UI audit](2026-12-15-gpui-ui-audit.md)
  separates rendered results, pointer states and remaining system checks for
  each of the 40 non-people scenarios.
- [2026-12-15: GPUI module comparison](2026-12-15-gpui-parity.md)
  — desktop behavior tests, GPU readback and Release browsing measurements.

- [2026-12-14: GPUI quality and parity](2026-12-14-gpui-quality.md)
  — simulated HiDPI GPU readback, camera pixels and P7/P9/P10 progress.

- [2026-12-14: GPUI P3–P6 comparison](2026-12-14-gpui-p3-p6.md)
  — grid, Loupe, HEIF delivery, camera pixels, XMP and library management.

- [2026-12-14: GPUI core integration](2026-12-14-gpui-p2.md)
  — persistent roots, selection changes, metadata and Release window checks.

- [2026-12-14: GPUI single-photo prototype](2026-12-14-gpui-p0.md)
  — macOS Release preview, resource lifetime and Tauri reference measurements.

- [2026-12-14: Rust 1.100.1 and Tauri 2.13 dependency review](2026-12-14-dependency-review.md)
  — Windows command dispatch, SQLite WAL, GTK compatibility, native codecs and HIF measurements.

- [2026-10-16: bounded embedded-metadata write concurrency](2026-10-16-embedded-metadata-concurrency-validation.md)
  — 1/2/4-session component and release core SMB comparisons, directory-read
  contention, two-session default, cancellation/partial successes, and visible
  macOS Release WKWebView cancel/resume/unchanged checks on NAS copies.

- [2026-10-16: embedded metadata batch and unchanged-skip validation](2026-10-16-embedded-metadata-sync-validation.md)
  — implemented batching, exact XMP lists and per-path invalidation; release
  core comparison on local/SMB HIF copies and visible macOS WebView checks.

- [2026-10-15: sidecar markings and keyword validation](2026-10-15-sidecar-markings-validation.md)
  — real HIF/XMP parity, direct-summary release timings, background tag import
  and visible macOS WebView checks.

- [2026-10-15: NAS embedded-metadata write diagnosis and optimization proposal](2026-10-15-embedded-metadata-write-diagnosis.md)
  — real HIF copies, process reuse versus SMB rewrite costs, duplicate keyword
  reproduction, and paired local-staging measurements; phase one is implemented
  in the subsequent validation above, while local staging remains deferred.

- [2026-10-14: four-package core refactor implementation and qualification](2026-10-14-core-layout-refactor-validation.md)
  — completed ownership changes, Windows Release WebView/real media and DirectML comparisons,
  regression coverage, incremental build costs and measurement limits.
- [2026-10-13: code organization and major refactoring proposal](2026-10-13-code-organization-report.md)
  — accepted bili-sync reference and four-package proposal; implemented in the report above.

- [2026-10-02: global people browsing and in-photo review](2026-10-02-people-experience.md)
  — visual iterations, cross-folder history, independent multi-person review and Windows Release limits.

- [2026-09-29: analysis input bottleneck and precision-preserving SIMD resampling](2026-09-29-analysis-input-optimization.md)
  — stage attribution, rejected integer-rounding trial, pixel/embedding parity and Release comparison.
- [2026-09-29: standalone ORT DirectML and bounded analysis pipeline](2026-09-29-ort-directml-pipeline.md)
  — current Windows policy, GPU profiling, real decode/infer/SQLite Release comparison.
- [2026-09-29: Windows ML CPU / RTX / DirectML / OpenVINO speed comparison](2026-09-29-winml-backend-speed.md)
  — 16 real photos, repeated Release measurements, startup costs and Intel GPU feature divergence.
- [2026-09-29: Windows ML automatic EP acquisition and RTX inference](2026-09-29-winml-auto-ep.md)
  — vendor priority, real JPEG detection/embedding, CPU parity and DirectML fallback.
- [2026-09-28: shared analysis/media input contract and real format measurements](2026-09-28-analysis-media-input.md)
- [2026-09-28: third-party AdaFace ONNX source parity](2026-09-28-adaface-third-party-onnx.md)
  — WebFace12M versus WebFace4M correction, 204 identical named parameters and 32-crop author-weight parity.

- [2026-09-28: model downloads and folder analysis in the desktop UI](2026-09-28-person-download-folder-ui.md)
  — real downloads, cancellation, 60 MP JPEG detection/embeddings, manual-negative preservation and restart checks.

- [2026-09-24: official AdaFace source and ONNX export](2026-09-24-official-adaface-source.md)
  — pinned upstream checkpoint, verified export, feature-space mismatch and default-install gaps.

- [2026-09-24: Rust, Windows ML and tract ONNX backends](2026-09-24-rust-windows-ml-onnx.md)
  — self-contained runtime and EP constraints; local SCRFD/AdaFace tract CPU probe.

- [2026-09-24: cross-platform ORT backend design](2026-09-24-cross-platform-ort-backends.md)
  — shared SCRFD/AdaFace contracts, Windows and macOS provider boundaries and Mac validation gaps.

- [2026-09-23: manual people workflow stage one](2026-09-23-person-manual-workflow.md)
  — model-independent boxes, per-instance review, paged person filtering and persistence.

- [2026-09-23: one versus three onsite reference photos](2026-09-23-fewshot-onsite-filter.md)
  — matched candidate pools, quality/pose reference selection and score aggregation.

- [2026-09-23: one-shot onsite face filtering](2026-09-23-oneshot-onsite-filter.md)
  — one selected photo as reference, face-only retrieval, pose buckets,
  threshold transfer and missing-feature diagnostics.

- [2026-09-23: anonymous E3–E6 structural validation](2026-09-23-anonymous-e3-e6-validation.md)
  — prototype, core merge, neighbor centralization and sparse graph ablations;
  main test and whole-burst back-view holdouts.

- [2026-09-23: anonymous E2 quality ablation and aggregation pipeline](2026-09-23-anonymous-e2-pipeline.md)
  — frozen-feature quality-score tests, back-view holdouts, and the E3–E6
  experiment sequence and safety gates.

- [2026-09-23: anonymous E0–E1, onsite and post-production](2026-09-23-anonymous-e0-e1.md)
  — latest reviewed snapshot; automatic/manual boxes, LVFace-T/S CPU/CUDA,
  task-specific clustering, back-view holdouts and reproducible audit artifacts.

- [2026-09-23: dataset01 reviewed minidataset E0 pilot](2026-09-23-reviewed-minidataset-e0.md)
  — original metadata copied into JPEG proxies; frozen reviewed subset,
  capture-time splits, retrieval/clustering results and cold/warm reproducibility.

For current requirements, return to the [documentation index](../README.md),
[performance budgets](../PERFORMANCE.md), or
[performance invariants](../PERFORMANCE_INVARIANTS.md).

- [Folder person clustering and review integration (2026-09-29)](2026-09-29-person-clustering-workflow.md): global identities, tuple review, anonymous grouping, explicit-reference retrieval, migration and Release NAS/WebView evidence.

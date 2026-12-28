# OxyViewer documentation

## Using OxyViewer

- [macOS first launch](MACOS_INSTALLATION.md) · [Supported formats](FORMAT_SUPPORT.md)
- [Keyboard and mouse bindings](INPUT.md) · [Example input.toml](examples/input.toml)
- [Experimental GPUI viewer](GPUI.md) · [People workflow](PERSON_WORKFLOW.md)

## Development

Start with [setup and build commands](../CONTRIBUTING.md#development-setup)
and the [verification matrix](../CONTRIBUTING.md#tests-and-verification).

| Task | Guides |
| --- | --- |
| Change a feature or IPC boundary | [Architecture](ARCHITECTURE.md) · [Topics](architecture/README.md) · [Decisions](adr/README.md) |
| Edit Rust or desktop UI | [Rust style](RUST_STYLE.md) · [UI style](UI_STYLE.md) · [GPUI checks](../CONTRIBUTING.md#experimental-gpui-viewer) |
| Change browsing, caching or scheduling | [Invariants](PERFORMANCE_INVARIANTS.md) · [Budgets](PERFORMANCE.md) · [Benchmarks](PERF_E2E.md) · [Queue diagnostics](DEBUG_QUEUE_OBSERVABILITY.md) |
| Verify media decoding | [Decode checklist](MEDIA_DECODE_CHECK_SHEET.md) · [Camera tests](../tests/cameras/README.md) · [Video tests](../CONTRIBUTING.md#experimental-video-playback) |
| Package native dependencies | [Components](../3rdpart/README.md) · [FFmpeg](FFMPEG_PACKAGING.md) · [Video runtime](../3rdpart/video/README.md) · [Third-party notices](../THIRD_PARTY_NOTICES.md) |

## Project status

See the [roadmap](ROADMAP.md) and [active plans](tasks/README.md) for open work.
[Research reports](research/README.md) record results for specific builds and
fixtures. Use the current guides above for requirements.

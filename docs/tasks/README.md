# Active and Deferred Plans

This directory contains work that is not complete. Current contracts live in
the architecture, format, and performance documents; a task plan cannot
override them.

- [Shared loading policy and browsing performance](browse-zoom-performance-plan.md) consolidates
  shared decisions in Core before tuning scrolling, zoom readiness and resource use in both hosts.
- [Tauri and GPUI behavior comparison](gpui-parity.md) tracks module-level differences, acceptance cases and verification evidence.
  See the [40-case UI audit](../research/2026-12-15-gpui-ui-audit.md) for per-case results and outstanding checks.
- [HIF foreground and background acceleration](hif-performance-plan.md): active
  follow-up work for persistent decoding and broader qualification.
- [Native image presentation](native-image-presentation-plan.md): deferred
  long-term investigation with explicit measurement gates.
- [Video playback](video-playback-plan.md) tracks the libmpv Loupe
  in Tauri and GPUI, mixed browsing, posters and release gates.
- [Video LUT preview](video-lut-design.md) describes the shared LUT list, file import,
  per-video selection and GPU rendering for both hosts.
- [Top search and tag filtering](top-search-tag-filter-design.md): basic hierarchical custom-tag search is implemented;
  tracks the remaining interaction refinements and full native qualification.
- [Tag browser implementation plan](tag-browser-plan.md) covers browsing cached tags
  across registered roots, navigating matching folders, and sharing scan results with normal browsing.
- [Folder drag-and-drop import](folder-drop-import-plan.md): implemented in
  0.1.3 (register, index, and status-bar feedback); remaining work is the
  real-device matrix and release-build comparison.


Completed implementation plans are archived in
[archive/plans](../archive/plans/README.md). Dated measurements and diagnoses
belong under [research](../research/README.md).

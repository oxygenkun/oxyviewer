# OxyViewer

## Goal and deliverables

Resolve the requested user scenario while preserving existing data and behavior
outside the change. For implementation, deliver the change, focused regression
coverage and any affected [current documentation](docs/README.md). Follow the
[workspace Rust rules](docs/RUST_STYLE.md) for Rust changes. Preserve unrelated
edits and keep native inputs pinned unless the task requires a change.

## Project boundaries

- Follow the [architecture](docs/ARCHITECTURE.md). Tauri and GPUI adapt the UI,
  `oxy-core` owns application policy and scheduling, `oxy-media` owns native
  execution, pixels and leases, and `oxy-metadata-parser` stays independent.
  Keep image bytes out of JSON IPC.
- For storage, people, tags and files, follow the [data contracts](docs/architecture/05-data-and-state.md).
  Features own schemas, rules and repositories. Named `app::workflows` own
  cross-feature transactions. Preserve independent human decisions and tag
  sources. Commit mirror requests with the change and wake workers after commit.
- Only confirmed user actions may delete user facts. Cache operations, indexing
  and analysis must preserve them. Never drop a database or delete by table
  prefix. Keep `core-v2` isolated and reject incompatible populated databases
  read-only before writer/WAL setup. Upgrades require a data-preserving design.
- Route discovery and file actions through `oxy-core::files`. Preserve per-file
  proofs, partial successes and DB-only recovery. Never replay an uncertain
  filesystem action automatically.
- Before changing browsing, caches, queues, scheduling or diagnostics, read
  [performance invariants](docs/PERFORMANCE_INVARIANTS.md). Keep folder open
  cheap, paged and non-recursive. Keep heavy work off UI and async threads,
  and I/O outside queue locks. Preserve cancellation, ordering, leases,
  stale-result rejection and shutdown timeouts.
- For GPUI interactions, use GPUI Kit controls backed by GPUI Base or compose
  the pinned Base primitives. Only consider custom behavior if neither can
  meet a concrete OxyViewer requirement. Explain the gap and ask the user
  to approve the interaction design before implementing it.

## Acceptance

- Exercise the changed scenario using isolated state. Run the applicable
  [verification matrix](CONTRIBUTING.md#tests-and-verification), including both
  frontend and Rust checks for cross-boundary changes. Fix failures caused by
  the change and rerun affected checks.
- For IPC, keep camelCase types with their owner, export via `oxy-core::contracts`
  and update `apps/desktop/src/lib/api.ts` and the browser demo for command
  changes. Run `pnpm contracts:generate` and `pnpm contracts:check` for contract
  changes. Use the generators for all generated artifacts.
- Inspect visible changes in the running app. For browsing or media performance,
  compare a release build on a representative real fixture with the
  [performance budgets](docs/PERFORMANCE.md). Close instances started for checks.
- Report observed results and verification gaps. When committing, stage and
  verify each coherent group separately.

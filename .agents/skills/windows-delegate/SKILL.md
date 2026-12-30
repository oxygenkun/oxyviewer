---
name: windows-delegate
description: Coordinate OxyViewer Windows work from macOS when the user asks to delegate to Windows Codex (委托 Windows Codex、跨设备协作). Covers remote investigation, isolated development, native verification and Mac patch review. Local Windows questions alone do not request delegation.
---

# Delegate Windows work from macOS

Keep the Mac conversation responsible for the shared design, review and final
integration. Use the Windows Codex project for Windows-specific decisions,
edits and execution. Respect the user's scope throughout. For investigation
only, request read-only evidence and skip worktree creation and integration.

## Route and scope the task

1. Record Mac `git rev-parse HEAD`, `git status --short --branch` and the
   relevant staged, unstaged and new inputs. Define owned files or hunks,
   shared interfaces, a concrete Windows scenario and acceptance checks.
   Avoid concurrent edits to delegated hunks.
2. Discover the Codex app tools and use `list_projects` to identify the remote
   Git project by host and checkout. Resolve ambiguous matches before sending.
   Reuse the task's thread after verifying its host, working directory and
   history with `read_thread`. For a requested new Windows task, use
   `create_thread` with the remote project ID and its existing checkout
   (project environment `local`), then isolate edits as below. Keep the Mac
   thread in place. Never hard-code device, project or conversation IDs.
3. Send only user-authorized work. Include the brief in the first prompt or
   use `send_message_to_thread` on the verified thread. Record host, thread
   and turn IDs. If remote tools or the host are unavailable, report the
   specific gap and continue independent Mac work.

## Windows brief

Adapt this to the request. Include the relevant instructions in the message
because the other checkout may predate this skill.

> Confirm Windows host, repository root, HEAD and initial status. Own only
> [paths/hunks] for [scenario] with [interface contract]. Follow AGENTS.md
> and the checkout's verification rules. For edits, create a fresh detached
> worktree with `git worktree add --detach <unique-path> <verified-base>`.
> Verify its root and clean status before editing. Keep the original checkout
> and other agents' work intact. Flag baseline or interface conflicts.
> Implement and run [named tests and checks] natively with isolated state.
> Return the actual base, worktree, toolchain, commands, exit codes, named
> results, failures, both statuses and a patch limited to the agreed paths with blob IDs.
> Leave changes available for review. No commits, pushes or cleanup unless
> requested.

Prefer the Mac commit. Verify availability with `git cat-file -e <sha>^{commit}`
(quote the revision in PowerShell). Account for uncommitted inputs separately.
If unavailable, compare the relevant implementation, tests and dependencies
against an accessible revision. Use it only for a self-contained change with
equivalent inputs. Otherwise transfer the required reviewed delta through an
authorized channel or limit the task to diagnosis. Keep prerequisite changes
separate from the returned patch. Never assume two branches named main match.

## Verify on Windows

- Check `rustc -Vv` for the Windows target. Follow
  [setup and checks](../../../CONTRIBUTING.md) and
  [Rust rules](../../../docs/RUST_STYLE.md). A fresh worktree may lack
  submodules, native libraries and sidecars. Initialize the pinned submodules
  or populate them from local Git caches at the recorded gitlinks. Set the
  pinned `VCPKG_ROOT` for each shell and run `pnpm deps:check`. After a root
  change, inspect the actual `libheif-sys` link search path. Follow the
  documented rebuild steps in the task’s private Cargo target if stale.
- For a Rust regression, run the focused test first, e.g.
  `cargo test --locked -p oxy-core --lib <test-name>`. Require the named
  test to pass. Zero matches, an extracted `rustc --test` harness or a
  successful build alone cannot establish Cargo coverage. For full Rust
  verification run `cargo test --locked --workspace --features oxy-core/contracts`.
  Preserve the native exit code before filtering logs. Separate workspace
  failures, package results, ignored tests and UI verification.
- Use `wait_threads` with the host/thread pair and the last cursor, then
  `read_thread` with outputs. Match the requested turn, including follow-ups
  delivered to an active turn. A timeout or pending approval is not completion.
  Surface the blocked action, wait for the host decision and resume the same
  task. Avoid duplicate builds. Request corrections on the same thread.

## Review and integrate on Mac

1. Request `git diff --check HEAD` and raw output from
   `git diff --full-index --no-color --no-ext-diff --no-textconv HEAD -- <owned-paths>`
   in the isolated worktree. Include new files explicitly (intent-to-add only
   for owned new files there). Get `git hash-object` for each delivered file.
   Read untruncated command output, preserving whitespace and the final newline.
   Use an authorized lossless transfer for larger changes. Reject incomplete
   patches, unrelated paths, unexpected modes or unreviewed binary changes.
2. Compare the patch with the tested source and original base. Recheck the
   Mac working tree for concurrent changes. Run `git apply --stat` and
   `git apply --check` on the saved patch before applying with `git apply`.
   Preserve staged work. Resolve overlaps by reviewing both versions and
   revalidating the resulting change. Never force a patch over local edits.
3. Check the resulting diff and `git diff --check`. Compare Git blob IDs
   where baselines match. For differing files compare the exact affected
   functions, tests and context. Send materially changed Windows code back
   for native retesting. Run applicable Mac checks from the verification
   matrix. Report the tested revisions, integrated paths, actual check results,
   remaining approvals or gaps and retained worktree. Distinguish local
   integration from commit or publication.

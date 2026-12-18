---
name: git-commit
description: Group, draft, review or create OxyViewer Git commits. Use for commit requests and message conventions.
---

# OxyViewer commits

Deliver the requested plan, message, review or local commits. A request for
wording or review alone leaves the index and history unchanged.

## Scope

Use status, staged and unstaged diffs, and relevant untracked files to identify
independently revertible changes. Keep tests and required docs with their change.
Preserve unrelated work, including staged changes and overlapping edits.
Resolve clear groupings directly. Ask only if ownership cannot be determined.

## Acceptance

- Match [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/).
  Use an imperative `type(scope): summary` with an optional lowercase scope.
  Use `feat` for features, `fix` for fixes and `!` or a `BREAKING CHANGE:`
  footer for breaking changes. Add a body only where context matters.
- For commits, select paths or hunks explicitly and inspect the exact diff to
  commit. Check each resulting commit and remaining index and worktree against
  the intended group. Report commit IDs and any unresolved discrepancies.

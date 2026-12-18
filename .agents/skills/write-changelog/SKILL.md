---
name: write-changelog
description: Draft, update or verify bilingual OxyViewer release notes and CHANGELOG.md from Git history.
---

# OxyViewer release notes

Deliver the requested draft or changelog edit. Keep version-file edits,
commits, tags and publishing outside the task unless explicitly requested.

## Evidence and scope

Use the requested range or the latest reachable stable `vX.Y.Z` tag (exclusive)
through HEAD. Reconcile tags, manifests and existing notes before inferring a
release. An untagged section alone does not establish publication. Use the
specified version or infer it from SemVer and the project's 0.x practice.

Cover the full committed range including merges. Check patches for actual user
impact, combine related changes, and omit reverted work and internal-only churn.
Include uncommitted work only on request.

## Acceptance

- For a release, place a single `## [X.Y.Z] - YYYY-MM-DD` below `Unreleased`.
  Use the requested date or local date. Update an existing draft in place.
  Preserve published history and unrelated edits.
- Match the current English `Added` / `Fixed` sections and Simplified Chinese
  `新增` / `修复` sections in that order. Omit empty sections. Each pair of
  bullets describes the same observable outcome and is supported by the diff.
- Check comparison links from previous tag to new tag and new tag to HEAD.
  For a file edit, review the diff and inspect the output of
  `node scripts/release/extract-release-notes.mjs vX.Y.Z` for the actual version.
  If version manifests also changed, run `pnpm release:check`.
- Report the range, version and any unresolved evidence gaps.

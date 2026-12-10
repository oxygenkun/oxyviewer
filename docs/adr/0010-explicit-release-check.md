# ADR 0010: Advisory release checks

## Status

Accepted.

## Context

Users need to know which OxyViewer build they are running, where the project
lives, who publishes it, and whether a newer release exists. The application
also supports a user-initiated, hash-pinned ExifTool capability download
([ADR 0007](0007-optional-exiftool-capability.md)).

Three options were considered:

1. **Tauri updater plugin.** Downloads and installs signed updates in place.
   This needs a release manifest, key management, and installer/relinking
   coverage for every platform, and it turns a viewer into a self-updating
   executable.
2. **Link only.** Show the version and a link to the release page. No network
   code at all, but the user must compare versions by hand.
3. **Advisory check.** Ask the GitHub Releases API whether a newer published
   release exists, report it, and let the user open the release page.

## Decision

Accept option 3, with these boundaries:

- The desktop app checks once, one minute after startup, if automatic checking
  is enabled at that point. The About tab stores this preference locally and
  defaults it to enabled. "Check for updates" in About remains available at any
  time. A manual check and a startup check share any request already in flight.
- A newer release adds a dot to the settings gear and an update badge to the
  About tab. About shows the release details and links to the release page.
- The request happens in Rust on a blocking worker with a fixed 15-second
  timeout and a bounded response body, so the settings panel cannot hang on a
  slow or misbehaving network.
- Only the compiled-in project repository is queried:
  `api.github.com/repos/oxygenkun/oxyviewer/releases/latest`. Draft and
  prerelease entries are excluded by that endpoint.
- The reported version comes from the running package (`package_info`), so the
  About panel cannot disagree with the shipped build. Release tags are compared
  as semantic versions after stripping a leading `v`; non-semver tags fall back
  to inequality so a date-stamped nightly still surfaces a notice.
- The author comes from `bundle.publisher` in `tauri.conf.json`, resolved by the
  app's `build.rs` and compiled in. Tauri generates the runtime `BundleConfig`
  without `publisher` and `copyright`, and a packaged app ships no
  `tauri.conf.json`, so the config file cannot be read at run time. The panel
  therefore shows no copyright line rather than a permanently empty one. The
  license still comes from `bundle.license`, which the generated config keeps,
  and is shown as a fixed AGPL link.
- Upgrades are initiated from the release page. A failed manual check reports an
  error in About. A failed startup check is silent.
- The panel cannot open arbitrary URLs. Repository, releases, and license links
  are compiled-in constants, and the release URL returned by the API is accepted
  only when it starts with the project release prefix.

## Consequences

- Users learn about newer releases without the app gaining an update channel,
  code-signing dependency, or rollback obligations.
- The check makes one request per attempt, subject to unauthenticated GitHub
  API rate limits.
- A future automatic updater is still gated on the requirements from ADR 0007:
  an OxyViewer-signed manifest, expanded-payload hashes, a `current` pointer,
  and rollback. This ADR does not weaken that bar.

import { chmodSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";
import { checkDependencies } from "../../../scripts/dependencies.mjs";
import { prepareLocalVideo, withVideoRuntime } from "../../../3rdpart/video/prepare.mjs";
import { buildArgs } from "./tauri-args.mjs";

const require = createRequire(import.meta.url);
const cli = require("@tauri-apps/cli");

// Tauri CLI 2.11.x can leave this helper empty and non-executable on macOS,
// which prevents beforeDevCommand descendants such as Vite from being reaped.
// Keep this byte-for-byte aligned with the CLI's bundled kill-children.sh.
// Remove this workaround after https://github.com/tauri-apps/tauri/issues/15098
// is fixed in the minimum supported CLI version.
const killChildrenScript = `#!/usr/bin/env sh

getcpid() {
    cpids=$(pgrep -P $1|xargs)
    for cpid in $cpids;
    do
        echo "$cpid"
        getcpid $cpid
    done
}

kill $(getcpid $1)
`;

if (process.platform !== "win32") {
  const helperPath = join(tmpdir(), "tauri-stop-dev-processes.sh");
  writeFileSync(helperPath, killChildrenScript, { mode: 0o770 });
  chmodSync(helperPath, 0o770);
}

try {
  const { args, native } = buildArgs(process.argv.slice(2));
  if (native) checkDependencies({ ...native, allowLocalVcpkg: true });
  if (native?.bundled) {
    const config = args.lastIndexOf("--config") + 1;
    await withVideoRuntime(args[config], native.target, overlay => {
      args[config] = JSON.stringify(overlay);
      return cli.run(args, "pnpm tauri");
    });
  } else {
    if (native) prepareLocalVideo({ ...native, optional: true });
    await cli.run(args, "pnpm tauri");
  }
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
}

// Run a real window, including both fit and device-pixel views, then check
// completion explicitly. Some native event loops exit with status 0 on quit.
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { checkWindowDisplay } from "./window-display.mjs";

const photos = process.argv.slice(2);
if (!photos.length) throw new Error("Usage: pnpm gpui:smoke <photo> [photo ...]");
const binary = fileURLToPath(new URL(
  "../../target/release/oxyviewer-gpui" + (process.platform === "win32" ? ".exe" : ""),
  import.meta.url,
));
checkWindowDisplay();
const result = spawnSync(binary, ["--smoke", ...photos], {
  encoding: "utf8",
  timeout: 15000 + 15000 * photos.length,
});
if (result.error) throw result.error;
process.stdout.write(result.stdout);
process.stderr.write(result.stderr);
const lines = result.stdout.split(/\r?\n/);
if (result.status !== 0 || !lines.includes("core stopped")
    || !lines.includes(`smoke complete: ${photos.length} previews`)
    || lines.filter(line => line.startsWith("metadata=")).length !== photos.length
    || lines.filter(line => line.startsWith("sample=")).length !== photos.length) {
  throw new Error("GPUI preview or shutdown check failed");
}

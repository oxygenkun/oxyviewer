import { lstatSync, rmSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";

const root = join(import.meta.dirname, "..");

// target/ also holds test profiles, release bundles and local diagnostics.
const caches = [
  ...["debug", "release"].flatMap(profile =>
    [".fingerprint", "build", "deps", "incremental"].map(dir => `target/${profile}/${dir}`)),
  "target/.rustc_info.json",
  "target/node-compile-cache",
  "apps/desktop/dist",
  "apps/desktop/tsconfig.app.tsbuildinfo",
  "apps/desktop/tsconfig.node.tsbuildinfo",
  ...["node_modules", "apps/desktop/node_modules"].flatMap(dir =>
    [".vite", ".vite-temp", ".vitest", ".vitest-cache"].map(cache => `${dir}/${cache}`)),
];
const nativeCaches = ["target/ffmpeg", "target/libheif", "target/native", "target/video-runtime"];

function existingCache(relative) {
  let path = root;
  for (const part of relative.split("/")) {
    path = join(path, part);
    const entry = lstatSync(path, { throwIfNoEntry: false });
    if (!entry) return false;
    if (entry.isSymbolicLink()) throw new Error(`Refusing to clean through a link: ${path}`);
  }
  return true;
}

try {
  const { values } = parseArgs({
    options: {
      "dry-run": { type: "boolean" },
      native: { type: "boolean" },
      help: { type: "boolean", short: "h" },
    },
  });
  if (values.help) {
    console.log("pnpm cache:clear [--dry-run] [--native]");
    console.log("Clear Rust and frontend build caches. --native also removes cached media dependencies.");
  } else {
    const targets = (values.native ? [...caches, ...nativeCaches] : caches).filter(existingCache);
    for (const relative of targets) {
      if (!values["dry-run"]) rmSync(join(root, relative), { recursive: true, maxRetries: 2 });
      console.log(values["dry-run"] ? "Would remove" : "Removed", relative);
    }
    if (!targets.length) console.log("No build caches found.");
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}

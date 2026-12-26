import { execFileSync } from "node:child_process";
import {
  copyFileSync, lstatSync, mkdirSync, mkdtempDisposableSync, readdirSync, renameSync, unlinkSync, writeFileSync,
} from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, join } from "node:path";
import { withVideoRuntime } from "../../3rdpart/video/prepare.mjs";
import manifest from "../../package.json" with { type: "json" };

const { version } = manifest;
const desktop = join(import.meta.dirname, "../../apps/desktop");
const binary = "oxyviewer-gpui";
const product = "OxyViewer GPUI";
const target = "x86_64-pc-windows-msvc";
const installer = /^OxyViewer-GPUI_\d+\.\d+\.\d+_x64-setup\.exe$/;

function bundleWindows(work, overlay) {
  const config = join(work, "gpui.json");
  writeFileSync(config, JSON.stringify({
    ...overlay,
    productName: product,
    identifier: "app.oxyviewer.gpui",
    mainBinaryName: binary,
    version,
    bundle: {
      ...overlay.bundle,
      windows: { webviewInstallMode: { type: "skip" } },
    },
  }));
  const require = createRequire(join(desktop, "package.json"));
  execFileSync(process.execPath, [
    require.resolve("@tauri-apps/cli/tauri.js"), "bundle", "--bundles", "nsis", "--config", config,
  ], { cwd: desktop, env: { ...process.env, CARGO_TARGET_DIR: work }, stdio: "inherit" });
}

export function publishInstaller(executable, build) {
  if (basename(executable) !== binary + ".exe") throw new Error("Unexpected GPUI executable: " + executable);
  const filename = `OxyViewer-GPUI_${version}_x64-setup.exe`;
  if (!installer.test(filename)) throw new Error("Invalid GPUI version: " + version);
  let directory = dirname(executable);
  if (lstatSync(directory).isSymbolicLink()) throw new Error("Refusing linked release directory: " + directory);
  for (const name of ["bundle", "gpui"]) {
    directory = join(directory, name);
    const stat = lstatSync(directory, { throwIfNoEntry: false });
    if (!stat) mkdirSync(directory);
    else if (!stat.isDirectory()) throw new Error("Expected a directory, not a link or file: " + directory);
  }

  // Keep the Tauri client's binary, NSIS work files and previous packages out of this build.
  using work = mkdtempDisposableSync(join(directory, ".build-"));
  const release = join(work.path, "release");
  mkdirSync(release);
  copyFileSync(executable, join(release, basename(executable)));
  build(work.path);
  const setup = join(release, "bundle/nsis", `${product}_${version}_x64-setup.exe`);
  const result = lstatSync(setup);
  if (!result.isFile() || !result.size) throw new Error("Invalid NSIS output: " + setup);

  const destination = join(directory, filename);
  const previous = readdirSync(directory, { withFileTypes: true })
    .filter(entry => entry.isFile() && installer.test(entry.name) && entry.name !== filename);
  renameSync(setup, destination);
  for (const entry of previous) {
    unlinkSync(join(directory, entry.name));
    console.log("Removed previous GPUI installer:", entry.name);
  }
  console.log("GPUI installer:", destination);
  return destination;
}

export function bundleGpui(executable) {
  return withVideoRuntime(join(desktop, "src-tauri/tauri.bundle.json"), target, overlay =>
    publishInstaller(executable, work => bundleWindows(work, overlay)));
}

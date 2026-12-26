import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempDisposableSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { buildLibraries, digest, ffmpeg, here, mac, mpv, placebo, run, sha, shell, stage, validateConfig, windows } from "./build.mjs";
import { stageLinux, stageMac, stageRuntimeTerms, stageWindows } from "./stage.mjs";

const read = path => readFileSync(path, "utf8");
const scripts = ["build.sh", "build.mjs", "prepare.mjs", "stage.mjs", "source.json", "placebo.json", "mac-no-vulkan.patch", "mpv-lut.patch"];
const output = join(stage, "runtime");
const notices = join(output, "licenses/video");
const video = join(output, "video");
const record = join(notices, "runtime.json");
const files = dir => readdirSync(dir, { recursive: true, withFileTypes: true })
  .filter(file => file.isFile()).map(file => join(file.parentPath, file.name)).sort();
const hashes = dir => files(dir).filter(path => path !== record)
  .map(file => ({ name: relative(dir, file).replaceAll("\\", "/"), sha256: digest(file) }));

function available() {
  if (windows) return existsSync(shell); // MSYS2 tools are on PATH inside the login shell.
  try {
    for (const cmd of ["meson", "ninja", ...(mac ? ["dylibbundler"] : ["patchelf"])]) {
      run("bash", ["-c", 'command -v "$1"', "bash", cmd], {stdio: "ignore"});
    }
    run("pkg-config", ["--exists", "dav1d", "libass"], {stdio: "ignore"});
    return true;
  } catch { return false; }
}

function prepare({ target, optional = false, ensureTools = optional ? available : undefined } = {}) {
  const host = run("rustc", ["--print", "host-tuple"]).trim();
  if (target && host !== target) throw new Error("Build the video runtime on the target architecture");
  const inputs = [...scripts, "FTL.TXT"];
  const recipe = sha(JSON.stringify([host, ffmpeg, ...inputs.map(name => digest(join(here, name)))]));
  if (existsSync(record)) {
    const cache = JSON.parse(read(record));
    if (cache.recipe === recipe && JSON.stringify(hashes(output)) === JSON.stringify(cache.files)) return cache;
  }
  if (ensureTools && !ensureTools()) {
    const message = "Video runtime unavailable. See 3rdpart/video/README.md for prerequisites.";
    if (!optional) throw new Error(message);
    console.warn(message);
    return;
  }
  mkdirSync(stage, { recursive: true });
  using work = mkdtempDisposableSync(join(stage, "build-"));
  console.log("Building private video libraries for", host);
  buildLibraries(host, work.path);
  rmSync(output, { force: true, recursive: true });
  mkdirSync(video, { recursive: true });
  mkdirSync(join(notices, "mpv"), { recursive: true });
  mkdirSync(join(notices, "ffmpeg"), { recursive: true });
  for (const file of scripts) copyFileSync(join(here, file), join(notices, file));
  mkdirSync(join(notices, "libplacebo"), { recursive: true });
  copyFileSync(join(work.path, "libplacebo/LICENSE"), join(notices, "libplacebo/LICENSE"));
  copyFileSync(join(work.path, "libplacebo/3rdparty/fast_float/LICENSE-MIT"), join(notices, "libplacebo/fast_float-LICENSE-MIT"));
  for (const file of ["Copyright", "LICENSE.GPL", "LICENSE.LGPL"]) {
    copyFileSync(join(work.path, "mpv", file), join(notices, "mpv", file));
  }
  copyFileSync(join(here, "../ffmpeg/source.json"), join(notices, "ffmpeg/source.json"));
  for (const file of ["LICENSE.md", "COPYING.LGPLv2.1", "config.h", "config_components.h", "configure-summary.txt"]) {
    copyFileSync(join(work.path, "ffmpeg", file), join(notices, "ffmpeg", file));
  }
  copyFileSync(join(work.path, "mpv-build/config.h"), join(notices, "mpv/config.h"));
  validateConfig(process.platform, read(join(notices, "mpv/config.h")),
    read(join(notices, "ffmpeg/config.h")) + read(join(notices, "ffmpeg/config_components.h")));
  const collect = mac ? stageMac : windows ? stageWindows : stageLinux;
  const dependencies = collect(join(work.path, "prefix"), video, notices);
  stageRuntimeTerms(readdirSync(video), notices);
  const manifest = { host, recipe, mpv, placebo, ffmpeg, dependencies, files: hashes(output) };
  writeFileSync(record, JSON.stringify(manifest, null, 2) + "\n");
  return manifest;
}

export function prepareLocalVideo({ release = false, ...options } = {}) {
  const { target } = options;
  const manifest = prepare(options);
  if (!manifest) return;
  const metadata = JSON.parse(run("cargo", ["metadata", "--locked", "--no-deps", "--format-version", "1"]));
  const dest = join(metadata.target_directory, target ?? "", release ? "release" : "debug", "video");
  if (existsSync(dest) && JSON.stringify(hashes(video)) === JSON.stringify(hashes(dest))) return;
  // This directory is owned by this recipe. Do not leave old ABI versions beside a rebuild.
  rmSync(dest, { recursive: true, force: true });
  cpSync(video, dest, { recursive: true });
  console.log("Prepared libmpv", manifest.mpv.version, dest);
}

// Ad-hoc signatures have no Team ID. Preserve the hardened runtime and
// require normal library validation for every identity that has a Team ID.
export function macVideoBundle(config, libraries, identity) {
  const options = { ...config, frameworks: [...(config.frameworks ?? []), ...libraries] };
  if ((identity || config.signingIdentity) === "-") options.entitlements = "video-adhoc.plist";
  return options;
}

export async function withVideoRuntime(configFile, target, bundleApp) {
  prepare({ target });
  const config = JSON.parse(read(configFile));
  const bundle = config.bundle;
  const resource = file => relative(dirname(configFile), file).replaceAll("\\", "/");
  for (const file of files(notices)) {
    bundle.resources[resource(file)] = relative(output, file).replaceAll("\\", "/");
  }
  if (mac) {
    bundle.macOS = macVideoBundle(bundle.macOS, files(video), process.env.APPLE_SIGNING_IDENTITY);
  } else {
    for (const file of files(video)) bundle.resources[resource(file)] = "video/" + relative(video, file);
    if (!windows) {
      bundle.linux ??= {};
      bundle.linux.deb ??= {};
      bundle.linux.deb.depends = [...(bundle.linux.deb.depends ?? []),
        "libass9", "libdav1d7", "libasound2t64",
        "libpulse0", "libdrm2", "libdisplay-info1", "libegl1", "libva-drm2", "libva2"];
    }
  }
  return await bundleApp(config);
}

if (import.meta.main) {
  prepareLocalVideo({ release: process.argv.includes("--release"), optional: process.argv.includes("--optional") });
}

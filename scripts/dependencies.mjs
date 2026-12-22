import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { prepare as prepareFfmpeg } from "../3rdpart/ffmpeg/prepare.mjs";
import { prepare as prepareLibheif } from "../3rdpart/libheif/prepare.mjs";

const root = join(import.meta.dirname, "..");
const read = (path) => readFileSync(join(root, path), "utf8").trim();
const manifest = JSON.parse(read("package.json"));
const vcpkg = JSON.parse(read("3rdpart/libheif/vcpkg.json"));
const heif = JSON.parse(read("3rdpart/libheif/source.json"));
const run = (program, args) => execFileSync(program, args, { cwd: root, encoding: "utf8" }).trim();

function expect(label, actual, expected) {
  if (!expected || actual !== expected) {
    throw new Error(`${label}: expected ${expected}, got ${actual || "(missing)"}`);
  }
}

export function checkSubmodules(cwd = root, { prepare = false } = {}) {
  const pending = [];
  for (const path of ["3rdpart/libjpeg-turbo", "3rdpart/libraw"]) {
    // Use the gitlink that git submodule update checks out. This also
    // checks an intentional, staged dependency bump before its commit.
    const expected = run("git", ["-C", cwd, "rev-parse", `:${path}`]);
    const directory = join(cwd, path);
    const git = (...args) => run("git", ["-C", directory, ...args]);
    // Git would otherwise resolve HEAD in the parent repository.
    const current = existsSync(join(directory, ".git")) ? git("rev-parse", "HEAD") : undefined;
    const update = prepare && current !== expected;
    if (!update) expect(`${path} (run git submodule update --init --recursive)`, current, expected);
    const dirty = current
      ? git("status", "--porcelain", "--untracked-files=normal", "--ignore-submodules=none",
        ...(update ? ["--ignored=matching"] : []))
      : existsSync(directory) && readdirSync(directory).length;
    if (dirty) {
      throw new Error(`${path} has local changes. Review them before building.`);
    }
    if (!update) continue;
    if (current && !git("for-each-ref", "--contains=HEAD", "--count=1", "--format=%(refname)")) {
      throw new Error(`${path} has an unreferenced commit ${current}. Save it on a branch before building.`);
    }
    pending.push(path);
  }
  if (pending.length) {
    console.log("Preparing pinned submodules:", pending.join(", "));
    execFileSync("git", ["submodule", "update", "--init", "--checkout", "--", ...pending], {
      cwd, stdio: "inherit",
    });
    checkSubmodules(cwd);
  }
}

export function checkWindowsPackages(status) {
  const records = status.trim().split(/\r?\n\r?\n/).map((entry) =>
    Object.fromEntries(entry.split(/\r?\n/).map((line) => line.split(": ", 2))),
  ).filter((entry) => entry.Architecture === vcpkg.triplet && entry.Status === "install ok installed");
  for (const [name, version] of [["libheif", heif.version], ["libde265", vcpkg.libde265]]) {
    const installed = records.find((entry) => entry.Package === name && !entry.Feature);
    expect(`${name}:${vcpkg.triplet}`, installed?.Version, version);
  }
  const features = records.filter((entry) => entry.Package === "libheif" && entry.Feature);
  expect("libheif features", features.map((entry) => entry.Feature).join(","), "libde265");
}

function gitRevision(directory) {
  const result = spawnSync("git", ["-C", directory, "rev-parse", "HEAD"], { encoding: "utf8" });
  return result.status === 0 ? result.stdout.trim() : undefined;
}

export function selectVcpkgRoot(configured, local, revision = gitRevision) {
  const current = configured && revision(configured);
  if (current === vcpkg.revision) return configured;
  if (local && revision(local) === vcpkg.revision) return local;
  if (!configured) throw new Error("Set VCPKG_ROOT to the pinned vcpkg checkout. See CONTRIBUTING.md.");
  throw new Error(
    `vcpkg revision at ${configured}: expected ${vcpkg.revision}, got ${current || "(unavailable)"}. See CONTRIBUTING.md.`,
  );
}

function checkWindows(allowLocalVcpkg) {
  const configured = process.env.VCPKG_ROOT;
  const directory = selectVcpkgRoot(configured, allowLocalVcpkg && join(root, "build/vcpkg"));
  expect("VCPKGRS_TRIPLET", process.env.VCPKGRS_TRIPLET ?? vcpkg.triplet, vcpkg.triplet);
  if ("VCPKGRS_DYNAMIC" in process.env) throw new Error("Unset VCPKGRS_DYNAMIC for static libheif.");
  checkWindowsPackages(readFileSync(join(directory, "installed/vcpkg/status"), "utf8"));
  if (directory !== configured) {
    console.warn(`Using pinned VCPKG_ROOT=${directory} for this invocation (configured: ${configured || "unset"}).`);
    process.env.VCPKG_ROOT = directory;
  }
}

export function checkDependencies({ target, sidecars = false, allowLocalVcpkg = false, prepareSubmodules = false } = {}) {
  expect("Node.js", process.versions.node, manifest.engines.node);
  expect(".nvmrc", read(".nvmrc"), manifest.engines.node);
  if (process.env.npm_config_user_agent) {
    expect("package manager", process.env.npm_config_user_agent.split(" ")[0], manifest.packageManager.replace("@", "/"));
  }
  const rust = read("rust-toolchain.toml").match(/^channel\s*=\s*"([^"]+)"/m)?.[1];
  expect("rustc", run("rustc", ["-V"]).split(" ")[1], rust);
  if (process.env.RUSTC) expect("RUSTC", run(process.env.RUSTC, ["-V"]).split(" ")[1], rust);
  expect("cargo", run("cargo", ["-V"]).split(" ")[1], rust);
  checkSubmodules(root, { prepare: prepareSubmodules });

  // Tauri can query Cargo metadata before it starts the actual build.
  // Resolve the full graph with --locked first, including path dependencies.
  const host = run("rustc", ["--print", "host-tuple"]);
  execFileSync("cargo", ["metadata", "--locked", "--format-version", "1", "--filter-platform", host], {
    cwd: root, stdio: ["ignore", "ignore", "inherit"],
  });
  if (process.platform === "win32") {
    checkWindows(allowLocalVcpkg);
    if (!sidecars) return;
    prepareFfmpeg(target);
  } else {
    const override = Object.keys(process.env).find((key) =>
      /^(SYSTEM_DEPS_LIBHEIF_|(?:HOST_|TARGET_)?PKG_CONFIG_PATH_|(?:HOST|TARGET)_PKG_CONFIG_PATH$)/.test(key));
    if (override) throw new Error(`Unset ${override} to use the pinned libheif prefix.`);
  }
  prepareLibheif(target);
}

if (import.meta.main) {
  try {
    checkDependencies({ sidecars: process.argv.includes("--prepare") });
    console.log("Verified pinned build dependencies.");
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}

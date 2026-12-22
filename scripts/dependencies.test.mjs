import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { prefixDigest } from "../3rdpart/ffmpeg/prepare.mjs";
import { buildArgs } from "../apps/desktop/scripts/tauri-args.mjs";
import { checkSubmodules, checkWindowsPackages, selectVcpkgRoot } from "./dependencies.mjs";
import { runGpui } from "./gpui.mjs";

function temporaryDirectory(t) {
  const path = mkdtempSync(join(tmpdir(), "oxy-deps-"));
  t.after(() => rmSync(path, { recursive: true, force: true }));
  return path;
}

test("Node pins agree with the runtime and pnpm uses the requested version", () => {
  const manifest = JSON.parse(readFileSync("package.json", "utf8"));
  const desktop = JSON.parse(readFileSync("apps/desktop/package.json", "utf8"));
  assert.equal(desktop.engines.node, manifest.engines.node);
  assert.equal(`pnpm@${desktop.engines.pnpm}`, manifest.packageManager);
  assert.equal(readFileSync(".nvmrc", "utf8").trim(), manifest.engines.node);
  assert.equal(process.versions.node, manifest.engines.node);
  if (process.env.npm_config_user_agent) {
    assert.equal(process.env.npm_config_user_agent.split(" ")[0], manifest.packageManager.replace("@", "/"));
  }
});

test("Tauri locks the Cargo runner without changing app arguments or standalone bundle options", () => {
  const { args } = buildArgs(["build", "--bundles", "app"]);
  assert.deepEqual(args.slice(0, 4), ["build", "--bundles", "app", "--config"]);
  assert.match(args[4], /tauri\.bundle\.json$/);
  assert.deepEqual(args.slice(5), ["--", "--locked"]);
  assert.deepEqual(buildArgs(["dev"]).args, ["dev", "--", "--locked"]);
  assert.deepEqual(buildArgs(["-v", "dev"]).args, ["-v", "dev", "--", "--locked"]);
  assert.deepEqual(buildArgs(["dev", "--", "-v", "--", "--locked"]).args,
    ["dev", "--", "--locked", "-v", "--", "--locked"]);
  for (const flag of ["--locked", "--frozen"]) {
    const input = ["dev", "--", flag];
    assert.deepEqual(buildArgs(input).args, input);
  }
  assert.equal(buildArgs(["bundle"]).args.includes("--locked"), false);
  assert.equal(buildArgs(["build", "--help"]).native, undefined);
});

test("local video helper follows the application profile and ignores trailing application flags", () => {
  for (const [args, release] of [
    [["dev"], false],
    [["dev", "--release"], true],
    [["dev", "--", "--", "--release"], false],
    [["build", "--no-bundle"], true],
    [["build", "--debug", "--no-bundle"], false],
    [["build", "-d", "--no-bundle"], false],
  ]) {
    const { native } = buildArgs(args);
    assert.equal(native.bundled, false);
    assert.equal(native.release, release);
  }
  assert.equal(buildArgs(["build"]).native.bundled, true);
  assert.equal(buildArgs(["bundle"]).native.bundled, true);
});

test("GPUI selects the pinned checkout before video and Cargo and preserves trailing arguments", () => {
  const extra = ["--temporary", "photo folder/image.HIF"];
  for (const [mode, args, cargo] of [
    ["dev", extra, ["run", "--locked", "-p", "oxyviewer-gpui", "--", ...extra]],
    ["build", ["--offline"], ["build", "--locked", "--release", "-p", "oxyviewer-gpui", "--offline"]],
    ["quality", [], ["run", "--locked", "--release", "-p", "oxyviewer-gpui", "--features", "quality-check", "--", "--quality"]],
  ]) {
    const calls = [];
    runGpui(mode, args, {
      check: options => calls.push(["check", options]),
      prepare: options => calls.push(["video", options]),
      run: (program, argv) => calls.push([program, argv]),
    });
    const expected = [["check", { allowLocalVcpkg: true }]];
    if (mode !== "quality") expected.push(["video", { optional: true, release: mode === "build" }]);
    expected.push(["cargo", cargo]);
    assert.deepEqual(calls, expected);
  }
});

test("GPUI stops before building if pinned dependency checks fail", () => {
  assert.throws(() => runGpui("dev", [], {
    check() { throw new Error("vcpkg revision mismatch"); },
    prepare: assert.fail,
    run: assert.fail,
  }), /vcpkg revision mismatch/);
});

test("static prefix digest covers headers, link metadata and archives", (t) => {
  const path = temporaryDirectory(t);
  assert.equal(prefixDigest(path), null);
  mkdirSync(join(path, "include"));
  mkdirSync(join(path, "lib/pkgconfig"), { recursive: true });
  for (const file of ["include/header.h", "lib/pkgconfig/lib.pc", "lib/lib.a"]) {
    writeFileSync(join(path, file), "before");
    const digest = prefixDigest(path);
    writeFileSync(join(path, file), "after");
    assert.notEqual(prefixDigest(path), digest);
  }
});

test("rejects dirty submodules and clean checkouts at a different commit", (t) => {
  const root = temporaryDirectory(t);
  const git = (cwd, ...args) => execFileSync("git", [
    "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false", ...args,
  ], { cwd, encoding: "utf8" }).trim();
  git(root, "init", "-q");
  for (const name of ["3rdpart/libjpeg-turbo", "3rdpart/libraw"]) {
    const path = join(root, name);
    mkdirSync(path, { recursive: true });
    git(path, "init", "-q");
    git(path, "commit", "--allow-empty", "-qm", "fixture");
    git(root, "update-index", "--add", "--cacheinfo", "160000", git(path, "rev-parse", "HEAD"), name);
  }
  git(root, "commit", "-qm", "pins");
  checkSubmodules(root);
  const path = join(root, "3rdpart/libraw");
  writeFileSync(join(path, "extra.cpp"), "change");
  assert.throws(() => checkSubmodules(root), /local changes/);
  git(path, "add", "extra.cpp");
  git(path, "commit", "-qm", "change");
  assert.throws(() => checkSubmodules(root), /git submodule update/);
  git(root, "add", "3rdpart/libraw");
  checkSubmodules(root);
  git(root, "reset", "-q", "HEAD", "--", "3rdpart/libraw");
  assert.throws(() => checkSubmodules(root), /git submodule update/);
});

test("Windows keeps a pinned VCPKG_ROOT and only falls back to a matching local revision", () => {
  const { revision } = JSON.parse(readFileSync("3rdpart/libheif/vcpkg.json", "utf8"));
  const lookup = (path) => ({ configured: revision, local: revision, stale: "old" })[path];
  assert.equal(selectVcpkgRoot("configured", "local", lookup), "configured");
  for (const configured of [undefined, "missing", "stale"]) {
    assert.equal(selectVcpkgRoot(configured, "local", lookup), "local");
  }
  assert.throws(() => selectVcpkgRoot("stale", "missing", lookup), /vcpkg revision.*old/);
  assert.throws(() => selectVcpkgRoot(undefined, "stale", lookup), /Set VCPKG_ROOT/);
  assert.throws(() => selectVcpkgRoot("stale", undefined, lookup), /vcpkg revision/);
});

test("Windows requires both pinned packages and the libde265 feature on the same triplet", () => {
  const record = (name, field) => [
    `Package: ${name}`, field, "Architecture: x64-windows-static-md", "Status: install ok installed",
  ].join("\r\n");
  const status = [
    record("libheif", "Version: 1.23.7"), record("libheif", "Feature: libde265"), record("libde265", "Version: 1.1.3"),
  ].join("\r\n\r\n");
  checkWindowsPackages(status);
  assert.throws(() => checkWindowsPackages(status.replace("1.1.3", "1.1.2")), /libde265:/);
  assert.throws(() => checkWindowsPackages(status.replace("Feature: libde265", "Feature: hevc")), /features/);
  assert.throws(() => checkWindowsPackages(status.replace("x64-windows-static-md", "x64-windows")), /libheif:/);
});

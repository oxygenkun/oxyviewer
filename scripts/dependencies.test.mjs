import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { macVideoBundle } from "../3rdpart/video/prepare.mjs";
import { validateConfig } from "../3rdpart/video/build.mjs";
import { stageRuntimeTerms } from "../3rdpart/video/stage.mjs";
import { prefixDigest } from "../3rdpart/ffmpeg/prepare.mjs";
import { buildArgs } from "../apps/desktop/scripts/tauri-args.mjs";
import { checkSubmodules, checkWindowsPackages, selectVcpkgRoot } from "./dependencies.mjs";
import { runGpui } from "./gpui.mjs";
import { publishInstaller } from "./release/gpui-windows.mjs";
import { ensureWindowsVideoTools, prepareGpui } from "./gpui-prepare.mjs";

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

test("local video runtime follows the application profile and ignores trailing application flags", () => {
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

test("GPUI preparation requires video unless launching the development viewer", () => {
  for (const options of [{}, { optionalVideo: true }]) {
    const calls = [];
    prepareGpui({
      ...options,
      check: settings => calls.push(["check", settings]),
      prepare: ({ optional, ensureTools }) => calls.push(["video", optional, typeof ensureTools]),
    });
    assert.deepEqual(calls, [
      ["check", { allowLocalVcpkg: true, prepareSubmodules: true }],
      ["video", options.optionalVideo ?? false, process.platform === "win32" ? "function" : "undefined"],
    ]);
  }
});

test("only GPUI dev runs development setup and all modes preserve trailing arguments", () => {
  const extra = ["--temporary", "photo folder/image.HIF"];
  for (const [mode, args, cargo] of [
    ["dev", extra, ["run", "--locked", "-p", "oxyviewer-gpui", "--", ...extra]],
    ["build", ["--offline"], ["build", "--locked", "--release", "-p", "oxyviewer-gpui", "--offline"]],
    ["quality", [], ["run", "--locked", "--release", "-p", "oxyviewer-gpui", "--features", "quality-check", "--", "--quality"]],
  ]) {
    const calls = [];
    runGpui(mode, args, {
      windows: false,
      setup: options => calls.push(["setup", options]),
      check: options => calls.push(["check", options]),
      prepare: options => calls.push(["video", options]),
      run: (program, argv) => calls.push([program, argv]),
    });
    const expected = mode === "dev"
      ? [["setup", { optionalVideo: true }]]
      : [["check", { allowLocalVcpkg: true, sidecars: false }]];
    if (mode === "build") expected.push(["video", { optional: true, release: true }]);
    expected.push(["cargo", cargo]);
    assert.deepEqual(calls, expected);
  }
});

test("Windows GPUI packages the current Cargo binary with required runtimes unless explicitly skipped", () => {
  const executable = join("custom target", "release", "oxyviewer-gpui.exe");
  const calls = [];
  const hooks = {
    windows: true,
    check: options => calls.push(options.sidecars),
    prepare: options => calls.push(options.optional),
    run: (_, args) => {
      calls.push(args.slice(5));
      return JSON.stringify({ reason: "compiler-artifact", target: { name: "oxyviewer-gpui" }, executable });
    },
    bundle: file => calls.push(file),
  };
  runGpui("build", ["--offline"], hooks);
  assert.deepEqual(calls, [true, false, ["--message-format=json-render-diagnostics", "--offline"], executable]);
  calls.length = 0;
  runGpui("build", ["--no-bundle", "--offline"], hooks);
  assert.deepEqual(calls, [false, true, ["--offline"]]);
  assert.throws(() => runGpui("build", [], { ...hooks, run: () => "{}", bundle: assert.fail }), /one GPUI/);
});

test("GPUI publishes only successful installers and cleans only its old releases", t => {
  const root = temporaryDirectory(t);
  const executable = join(root, "oxyviewer-gpui.exe");
  writeFileSync(executable, "native host");
  const directory = join(root, "bundle/gpui");
  mkdirSync(directory, { recursive: true });
  const version = JSON.parse(readFileSync("package.json")).version;
  const current = `OxyViewer-GPUI_${version}_x64-setup.exe`;
  const previous = "OxyViewer-GPUI_0.0.1_x64-setup.exe";
  const keep = ["OxyViewer_0.0.1_x64-setup.exe", "notes.txt", "OxyViewer-GPUI_backup_x64-setup.exe"];
  for (const name of [current, previous, ...keep]) writeFileSync(join(directory, name), "original");
  const stage = (work, data) => {
    assert.equal(readFileSync(join(work, "release/oxyviewer-gpui.exe"), "utf8"), "native host");
    const nsis = join(work, "release/bundle/nsis");
    mkdirSync(nsis, { recursive: true });
    writeFileSync(join(nsis, `OxyViewer GPUI_${version}_x64-setup.exe`), data);
  };
  assert.throws(() => publishInstaller(executable, work => stage(work, "")), /Invalid NSIS/);
  assert.deepEqual(readdirSync(directory).sort(), [current, previous, ...keep].sort());
  assert.equal(readFileSync(join(directory, current), "utf8"), "original");
  const output = publishInstaller(executable, work => stage(work, "new"));
  assert.equal(readFileSync(output, "utf8"), "new");
  assert.deepEqual(readdirSync(directory).sort(), [current, ...keep].sort());
});

test("GPUI refuses a redirected bundle directory", t => {
  const root = temporaryDirectory(t);
  const other = temporaryDirectory(t);
  symlinkSync(other, join(root, "bundle"), "junction");
  assert.throws(() => publishInstaller(join(root, "oxyviewer-gpui.exe"), assert.fail), /link/);
  assert.deepEqual(readdirSync(other), []);
});

test("Windows GPUI dev uses pacman's own confirmation only for missing video tools", () => {
  const packages = readFileSync("3rdpart/video/msys2-packages.txt", "utf8").trim().split(/\r?\n/);
  assert.ok(packages.every(name => /^[a-z0-9][a-z0-9_-]*$/.test(name)));
  const missing = ["mingw-w64-ucrt-x86_64-dav1d", "mingw-w64-ucrt-x86_64-vulkan-headers"];
  const installed = packages.filter(name => !missing.includes(name));
  const transactions = [];
  let accept = false;
  const execute = (_, args, options) => {
    assert.equal(options.env.MSYSTEM, "UCRT64");
    if (args.at(-1) === "-Qq") return installed.join("\r\n");
    transactions.push([args.slice(4), options.stdio]);
    if (accept) installed.push(...missing);
    else throw new Error("declined");
  };
  assert.equal(ensureWindowsVideoTools({ interactive: false, execute }), false);
  assert.deepEqual(transactions, []);
  assert.equal(ensureWindowsVideoTools({ interactive: true, execute }), false);
  accept = true;
  assert.equal(ensureWindowsVideoTools({ interactive: true, execute }), true);
  assert.equal(ensureWindowsVideoTools({ interactive: true, execute }), true);
  const prompt = [["-S", "--needed", "--", ...missing], "inherit"];
  assert.deepEqual(transactions, [prompt, prompt]);
});

test("GPUI stops before building if pinned dependency checks fail", () => {
  assert.throws(() => runGpui("dev", [], {
    setup() { throw new Error("vcpkg revision mismatch"); },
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

const git = (cwd, ...args) => execFileSync("git", [
  "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false", ...args,
], { cwd, encoding: "utf8" }).trim();

test("rejects dirty submodules and clean checkouts at a different commit", (t) => {
  const root = temporaryDirectory(t);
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

test("GPUI dev initializes missing submodules and restores clean checkouts to staged pins", (t) => {
  const root = temporaryDirectory(t);
  const source = join(root, "source");
  mkdirSync(source);
  git(root, "init", "-q");
  git(source, "init", "-q");
  git(source, "commit", "--allow-empty", "-qm", "first");
  const first = git(source, "rev-parse", "HEAD");
  git(source, "commit", "--allow-empty", "-qm", "second");
  const second = git(source, "rev-parse", "HEAD");
  const jpeg = "3rdpart/libjpeg-turbo";
  const raw = "3rdpart/libraw";
  for (const path of [jpeg, raw]) {
    git(root, "-c", "protocol.file.allow=always", "submodule", "add", "-q", source, path);
  }
  git(root, "commit", "-qm", "pins");
  git(root, "submodule", "deinit", "--", jpeg);
  git(root, "update-index", "--cacheinfo", "160000", first, raw);

  const prepare = () => checkSubmodules(root, { prepare: true });
  const path = join(root, raw);
  git(path, "switch", "-q", "--detach");
  writeFileSync(join(path, "extra.cpp"), "change");
  assert.throws(prepare, /local changes/);
  assert.equal(readFileSync(join(path, "extra.cpp"), "utf8"), "change");
  assert.throws(() => checkSubmodules(root), /libjpeg-turbo.*missing/);
  git(path, "add", "extra.cpp");
  git(path, "commit", "-qm", "local");
  assert.throws(prepare, /unreferenced commit/);
  git(path, "branch", "saved");
  prepare();
  assert.equal(git(join(root, jpeg), "rev-parse", "HEAD"), second);
  assert.equal(git(path, "rev-parse", "HEAD"), first);
  checkSubmodules(root);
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

test("video recipe rejects license drift, missing codecs and incomplete GPU backends", () => {
  const defines = (prefix, value, names) =>
    names.split(" ").map(name => `#define ${prefix}_${name} ${value}\n`).join("");
  const mpv = defines("HAVE", 0, "GPL X11 LUA JAVASCRIPT CPLUGINS") +
    defines("HAVE", 1, "GL EGL VAAPI_DRM CUDA_INTEROP PULSE");
  const ff = defines("CONFIG", 0, "GPL NONFREE VERSION3 NETWORK LIBX264 LIBX265") +
    defines("CONFIG", 1, "H264_DECODER HEVC_DECODER PRORES_DECODER LIBDAV1D_DECODER VP9_DECODER " +
      "AAC_DECODER OPUS_DECODER FLAC_DECODER RAWVIDEO_DECODER MATROSKA_DEMUXER MOV_DEMUXER " +
      "AVI_DEMUXER YUV4MPEGPIPE_DEMUXER MPEGTS_DEMUXER HEVC_VAAPI_HWACCEL H264_VAAPI_HWACCEL");
  validateConfig("linux", mpv, ff);
  for (const flag of ["GPL 0", "X11 0", "LUA 0", "EGL 1"]) {
    assert.throws(() => validateConfig("linux", mpv.replace(flag, flag.slice(0, -1) + "9"), ff), /HAVE_/);
  }
  for (const flag of ["GPL 0", "NONFREE 0", "NETWORK 0", "HEVC_DECODER 1"]) {
    assert.throws(() => validateConfig("linux", mpv, ff.replace(flag, "")), /CONFIG_/);
  }
  for (const [platform, flags, decoder] of [
    ["win32", "D3D11 D3D_HWACCEL WASAPI SHADERC SPIRV_CROSS", "D3D11VA"],
    ["darwin", "GL_COCOA VIDEOTOOLBOX_GL COREAUDIO AVFOUNDATION", "VIDEOTOOLBOX"],
  ]) {
    const config = mpv + defines("HAVE", 1, flags);
    const codecs = ff.replaceAll("VAAPI", decoder);
    validateConfig(platform, config, codecs);
    for (const flag of flags.split(" ")) {
      assert.throws(() => validateConfig(platform, config.replace("HAVE_" + flag + " 1", ""), codecs), /HAVE_/);
    }
    assert.throws(() => validateConfig(platform, config, ff), /CONFIG_/);
  }
});

test("only ad-hoc macOS bundles use the library validation exception", () => {
  const config = { signingIdentity: "-" };
  assert.equal(macVideoBundle(config, []).entitlements, "video-adhoc.plist");
  const signed = macVideoBundle(config, ["libmpv.2.dylib"], "Developer ID Application: Example");
  assert.equal(signed.entitlements, undefined);
  assert.deepEqual(signed.frameworks, ["libmpv.2.dylib"]);
  assert.equal(macVideoBundle({ signingIdentity: "Developer ID Application: Example" }, []).entitlements, undefined);
});

test("supplement the license texts of shipped video dependencies only", t => {
  const notices = temporaryDirectory(t);
  mkdirSync(join(notices, "ffmpeg"));
  writeFileSync(join(notices, "ffmpeg/COPYING.LGPLv2.1"), "LGPL");
  const read = path => readFileSync(join(notices, path), "utf8");
  stageRuntimeTerms(["libmpv.so.2", "libavcodec.so.63"], notices);
  assert.throws(() => read("freetype/FTL.TXT"), { code: "ENOENT" });
  stageRuntimeTerms(["libfreetype.6.dylib", "libintl.8.dylib", "libglib-2.0.0.dylib"], notices);
  assert.match(read("freetype/FTL.TXT"), /The FreeType Project LICENSE/);
  assert.equal(read("gettext/libintl-LGPL-2.1.txt"), "LGPL");
  assert.equal(read("glib/LGPL-2.1-or-later.txt"), "LGPL");
  writeFileSync(join(notices, "glib/LGPL-2.1-or-later.txt"), "upstream");
  stageRuntimeTerms(["libglib-2.0-0.dll"], notices);
  assert.equal(read("glib/LGPL-2.1-or-later.txt"), "upstream");
});

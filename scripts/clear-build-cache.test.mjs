import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "oxy-clean-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const script = join(root, "scripts/clear-build-cache.mjs");
  mkdirSync(dirname(script));
  copyFileSync(join(import.meta.dirname, "clear-build-cache.mjs"), script);
  return {
    root,
    write(path) {
      const file = join(root, path);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, "fixture");
    },
    run: (...args) => spawnSync(process.execPath, [script, ...args], { cwd: dirname(script), encoding: "utf8" }),
  };
}

test("preview and clear only workspace build caches, with native downloads opt-in", t => {
  const { root, write, run } = fixture(t);
  const caches = [
    "target/debug/incremental/x", "target/release/deps/x", "target/debug/build/x",
    "target/release/.fingerprint/x", "apps/desktop/dist/index.html",
    "apps/desktop/tsconfig.app.tsbuildinfo", "apps/desktop/node_modules/.vite/x",
    "node_modules/.vitest-cache/x",
  ];
  const native = ["target/ffmpeg/archive", "target/native/libheif/x", "target/video-runtime/runtime/x"];
  const keep = [
    "target/release/bundle/setup.exe", "target/debug/oxyviewer.exe", "target/test/oxyviewer.sqlite",
    "build/vcpkg/x", "node_modules/.pnpm/x", "apps/desktop/src/generated/commands.ts",
  ];
  const all = [...caches, ...native, ...keep];
  all.forEach(write);
  const check = (paths, expected) => {
    for (const path of paths) assert.equal(existsSync(join(root, path)), expected, path);
  };
  assert.notEqual(run("--unknown").status, 0);
  assert.notEqual(run("target").status, 0);
  const preview = run("--dry-run");
  assert.equal(preview.status, 0, preview.stderr);
  assert.match(preview.stdout, /Would remove target\/debug\/incremental/);
  assert.doesNotMatch(preview.stdout, /target\/ffmpeg/);
  check(all, true);
  assert.equal(run().status, 0);
  check(caches, false);
  check([...native, ...keep], true);
  assert.equal(run("--native").status, 0);
  check(native, false);
  check(keep, true);
  assert.match(run("--native").stdout, /No build caches found/);
});

test("a linked parent aborts cleanup before any deletion", t => {
  const { root, write, run } = fixture(t);
  write("target/debug/deps/x");
  write("other/.vite/x");
  symlinkSync(join(root, "other"), join(root, "node_modules"), "junction");
  const result = run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Refusing to clean through a link/);
  assert.ok(existsSync(join(root, "target/debug/deps/x")));
  assert.ok(existsSync(join(root, "other/.vite/x")));
});

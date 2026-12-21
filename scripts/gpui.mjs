import { execFileSync } from "node:child_process";
import { prepareLocalVideo } from "../3rdpart/video/prepare.mjs";
import { checkDependencies } from "./dependencies.mjs";

const commands = {
  dev: ["run", "--locked", "-p", "oxyviewer-gpui", "--"],
  build: ["build", "--locked", "--release", "-p", "oxyviewer-gpui"],
  quality: ["run", "--locked", "--release", "-p", "oxyviewer-gpui", "--features", "quality-check", "--", "--quality"],
};

export function runGpui(mode, args, {
  check = checkDependencies, prepare = prepareLocalVideo, run = execFileSync,
} = {}) {
  if (!Object.hasOwn(commands, mode)) throw new Error("Use gpui.mjs dev, build or quality");

  // Keep the selected VCPKG_ROOT in the parent of both Cargo invocations.
  check({ allowLocalVcpkg: true });
  if (mode !== "quality") prepare({ optional: true, release: mode === "build" });
  run("cargo", [...commands[mode], ...args], { stdio: "inherit" });
}

if (import.meta.main) {
  try {
    runGpui(process.argv[2], process.argv.slice(3));
  } catch (error) {
    console.error(error.message);
    process.exitCode = error.status || 1;
  }
}
